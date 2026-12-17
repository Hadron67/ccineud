//! Read-only glTF 2.0 binary (GLB) loading into expanded model geometry and
//! raw port annotations.
//!
//! Only the subset used by ccineud models is accepted: a single embedded
//! buffer, dense accessors with standard positive component types, triangle
//! (`TRIANGLES`), line (`LINES`) and marker (`LINE_STRIP`) primitives, flat
//! base colours and a default scene whose node graph is expanded into
//! model-local geometry. Errors carry the archive path and either the GLB byte
//! offset or the JSON line and column.
//!
//! Port markers are nodes reachable from the default scene whose `extras`
//! contain one or more of the role keys `port`, `waypoint_in` and
//! `waypoint_out` with non-negative integer values. A marker node must have no
//! children and must reference a mesh containing exactly one `LINE_STRIP`
//! primitive with exactly three expanded vertices. The three points are
//! `v0 = position - direction - normal`, `v1 = position - direction` and
//! `v2 = position`: the last vertex is the attachment position, the last
//! segment gives the direction and the first segment gives the normal. Both
//! directions are transformed by the linear part of the node world transform
//! and the `(x, y, z) -> (x, -z, y)` glTF-to-game axis conversion, then
//! normalized; a zero-length direction means unconstrained, while a
//! zero-length normal is an error. Marker meshes are excluded from the
//! expanded [`ModelGeometry`] and may not be shared with ordinary nodes.
//!
//! The default scene object's `extras.params` entry is retained verbatim as raw
//! JSON for the content layer, which validates parameter names and types.
//! Other scene `extras` keys and all other object `extras` are ignored.

use crate::annotation::{GlbAnnotation, GlbMarker, GlbRole, RawJson, RawJsonField, RawJsonKind};
use crate::asset::ResourceAsset;
use crate::error::{Location, PackError};
use crate::geometry::{LineSegment, ModelGeometry, Triangle};
use ccineud_util::math::Rgba;

const GLB_MAGIC: &[u8; 4] = b"glTF";
const CHUNK_TYPE_JSON: u32 = 0x4E4F534A;
const CHUNK_TYPE_BIN: u32 = 0x004E4942;

/// Parses one GLB model file whose archive path is `path`.
pub fn parse_model_geometry(bytes: &[u8], path: &str) -> Result<ModelGeometry, PackError> {
    Ok(parse_glb_annotation(bytes, path)?.0)
}

/// Parses one GLB model file into its rendering geometry and raw annotation.
pub fn parse_glb_annotation(
    bytes: &[u8],
    path: &str,
) -> Result<(ModelGeometry, GlbAnnotation), PackError> {
    let container = parse_container(bytes, path)?;
    let json_text = decode_json_chunk(container.json, path)?;
    let doc = parse_json(json_text, path)?;
    let root = doc.root;
    let ctx = Context {
        path,
        json_text,
        doc: &doc,
        bin: container.bin,
        root,
    };
    match &doc.nodes[root].kind {
        JsonKind::Object(_) => {}
        _ => {
            return Err(ctx.err(
                doc.nodes[root].offset,
                "top-level glTF JSON must be an object",
            ));
        }
    }
    check_top_level_extensions(&ctx)?;
    let buffers = parse_buffers(&ctx)?;
    let views = parse_buffer_views(&ctx, &buffers)?;
    let accessors = parse_accessors(&ctx, &views)?;
    let materials = parse_materials(&ctx)?;
    let meshes = parse_meshes(&ctx, &accessors, &views, &materials)?;
    let nodes = parse_nodes(&ctx, meshes.len())?;
    let scene = parse_default_scene(&ctx, nodes.len())?;
    let params = scene_params(&ctx, scene.scene);
    let (geometry, markers) = expand_model(&ctx, &nodes, &meshes, &scene.roots)?;
    validate_roles(&ctx, &markers)?;
    Ok((geometry, GlbAnnotation { markers, params }))
}

impl ResourceAsset for ModelGeometry {
    const EXTENSION: &'static str = ".glb";
    type Annotation = GlbAnnotation;

    fn parse_asset(bytes: &[u8], path: &str) -> Result<(Self, Self::Annotation), PackError> {
        parse_glb_annotation(bytes, path)
    }
}

struct Container<'a> {
    json: &'a [u8],
    bin: Option<&'a [u8]>,
}

fn binary_error(path: &str, offset: usize, message: impl Into<Box<str>>) -> PackError {
    let message = message.into();
    PackError::new(format!("{message} at offset {offset}")).at(Location {
        file: Box::from(path),
        line: 1,
        column: 1,
    })
}

fn parse_container<'a>(bytes: &'a [u8], path: &str) -> Result<Container<'a>, PackError> {
    if bytes.len() < 12 {
        return Err(binary_error(path, 0, "truncated GLB header"));
    }
    if &bytes[0..4] != GLB_MAGIC {
        return Err(binary_error(path, 0, "invalid GLB magic (expected `glTF`)"));
    }
    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if version != 2 {
        return Err(binary_error(
            path,
            4,
            format!("unsupported GLB version {version} (expected 2)"),
        ));
    }
    let declared_length = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if declared_length != bytes.len() {
        return Err(binary_error(
            path,
            8,
            format!(
                "GLB header length {declared_length} does not match file length {}",
                bytes.len()
            ),
        ));
    }
    let mut position = 12usize;
    let mut json: Option<&[u8]> = None;
    let mut bin: Option<&[u8]> = None;
    let mut first_chunk = true;
    while position < bytes.len() {
        if bytes.len() - position < 8 {
            return Err(binary_error(path, position, "truncated GLB chunk header"));
        }
        let chunk_length = u32::from_le_bytes([
            bytes[position],
            bytes[position + 1],
            bytes[position + 2],
            bytes[position + 3],
        ]) as usize;
        let chunk_type = u32::from_le_bytes([
            bytes[position + 4],
            bytes[position + 5],
            bytes[position + 6],
            bytes[position + 7],
        ]);
        let chunk_header = position;
        let data_start = chunk_header + 8;
        if chunk_length % 4 != 0 {
            return Err(binary_error(
                path,
                chunk_header,
                format!("GLB chunk length {chunk_length} is not 4-byte aligned"),
            ));
        }
        let Some(data_end) = data_start.checked_add(chunk_length) else {
            return Err(binary_error(
                path,
                chunk_header,
                "GLB chunk length overflows",
            ));
        };
        if data_end > bytes.len() {
            return Err(binary_error(
                path,
                chunk_header,
                format!("GLB chunk of {chunk_length} bytes extends beyond the end of the file"),
            ));
        }
        match chunk_type {
            CHUNK_TYPE_JSON => {
                if json.is_some() {
                    return Err(binary_error(path, chunk_header + 4, "duplicate JSON chunk"));
                }
                if !first_chunk {
                    return Err(binary_error(
                        path,
                        chunk_header + 4,
                        "the JSON chunk must be the first GLB chunk",
                    ));
                }
                json = Some(&bytes[data_start..data_end]);
            }
            CHUNK_TYPE_BIN => {
                if bin.is_some() {
                    return Err(binary_error(path, chunk_header + 4, "duplicate BIN chunk"));
                }
                bin = Some(&bytes[data_start..data_end]);
            }
            other => {
                return Err(binary_error(
                    path,
                    chunk_header + 4,
                    format!("unknown GLB chunk type 0x{other:08X}"),
                ));
            }
        }
        first_chunk = false;
        position = data_end;
    }
    let Some(json) = json else {
        return Err(binary_error(path, 12, "GLB has no JSON chunk"));
    };
    Ok(Container { json, bin })
}

fn decode_json_chunk<'a>(chunk: &'a [u8], path: &str) -> Result<&'a str, PackError> {
    match std::str::from_utf8(chunk) {
        Ok(text) => Ok(text),
        Err(error) => {
            let valid = error.valid_up_to();
            let prefix = std::str::from_utf8(&chunk[..valid]).unwrap_or("");
            Err(PackError::new(format!(
                "GLB JSON chunk is not valid UTF-8 (invalid byte at chunk offset {valid})"
            ))
            .at(text_location(path, prefix, valid)))
        }
    }
}

struct JsonDoc {
    nodes: Vec<JsonNode>,
    root: usize,
}

struct JsonNode {
    kind: JsonKind,
    offset: usize,
}

enum JsonKind {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<usize>),
    Object(Vec<(String, usize)>),
}

fn text_location(path: &str, text: &str, offset: usize) -> Location {
    let mut offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let mut line = 1u32;
    let mut line_start = 0usize;
    for (index, byte) in text.as_bytes().iter().enumerate() {
        if index >= offset {
            break;
        }
        if *byte == b'\n' {
            line += 1;
            line_start = index + 1;
        }
    }
    let column = text[line_start..offset].chars().count() + 1;
    Location {
        file: Box::from(path),
        line,
        column: column as u32,
    }
}

fn json_error(path: &str, text: &str, offset: usize, message: impl Into<Box<str>>) -> PackError {
    PackError::new(message).at(text_location(path, text, offset))
}

fn skip_whitespace(bytes: &[u8], position: &mut usize) {
    while *position < bytes.len() && matches!(bytes[*position], b' ' | b'\t' | b'\n' | b'\r') {
        *position += 1;
    }
}

enum ArrayState {
    FirstOrEnd,
    ExpectValue,
    CommaOrEnd,
}

enum ObjectState {
    FirstKeyOrEnd,
    ExpectKey,
    Colon,
    Value,
    CommaOrEnd,
}

enum Frame {
    Array {
        start: usize,
        items: Vec<usize>,
        state: ArrayState,
    },
    Object {
        start: usize,
        entries: Vec<(String, usize)>,
        pending_key: Option<(String, usize)>,
        state: ObjectState,
    },
}

enum ParseAction {
    Continue,
    ParseValue,
    ReadKey,
    CloseArray,
    CloseObject,
    Fail(&'static str),
}

fn parse_json(text: &str, path: &str) -> Result<JsonDoc, PackError> {
    let bytes = text.as_bytes();
    let mut position = 0usize;
    let mut nodes: Vec<JsonNode> = Vec::new();
    let mut stack: Vec<Frame> = Vec::new();
    let mut pending: Option<usize> = None;
    loop {
        if let Some(id) = pending.take() {
            match stack.last_mut() {
                Some(Frame::Array { items, .. }) => items.push(id),
                Some(Frame::Object {
                    entries,
                    pending_key,
                    ..
                }) => {
                    let Some((key, key_offset)) = pending_key.take() else {
                        return Err(json_error(
                            path,
                            text,
                            position,
                            "internal JSON parser error: object value without key",
                        ));
                    };
                    if entries.iter().any(|(existing, _)| existing == &key) {
                        return Err(json_error(
                            path,
                            text,
                            key_offset,
                            format!("duplicate object key `{key}`"),
                        ));
                    }
                    entries.push((key, id));
                }
                None => {
                    skip_whitespace(bytes, &mut position);
                    if position != bytes.len() {
                        return Err(json_error(
                            path,
                            text,
                            position,
                            "trailing characters after JSON value",
                        ));
                    }
                    return Ok(JsonDoc { nodes, root: id });
                }
            }
        }
        skip_whitespace(bytes, &mut position);
        if stack.is_empty() {
            if position >= bytes.len() {
                return Err(json_error(
                    path,
                    text,
                    position,
                    "unexpected end of JSON input",
                ));
            }
            parse_value(
                bytes,
                text,
                path,
                &mut position,
                &mut nodes,
                &mut stack,
                &mut pending,
            )?;
            continue;
        }
        let action = match stack.last_mut().expect("stack is checked non-empty") {
            Frame::Array { state, .. } => match *state {
                ArrayState::FirstOrEnd => {
                    if position >= bytes.len() {
                        ParseAction::Fail("unexpected end of JSON input")
                    } else if bytes[position] == b']' {
                        ParseAction::CloseArray
                    } else {
                        *state = ArrayState::CommaOrEnd;
                        ParseAction::ParseValue
                    }
                }
                ArrayState::ExpectValue => {
                    if position >= bytes.len() {
                        ParseAction::Fail("unexpected end of JSON input")
                    } else if bytes[position] == b']' {
                        ParseAction::Fail("trailing comma in array")
                    } else {
                        *state = ArrayState::CommaOrEnd;
                        ParseAction::ParseValue
                    }
                }
                ArrayState::CommaOrEnd => {
                    if position >= bytes.len() {
                        ParseAction::Fail("unterminated array")
                    } else if bytes[position] == b',' {
                        *state = ArrayState::ExpectValue;
                        position += 1;
                        ParseAction::Continue
                    } else if bytes[position] == b']' {
                        ParseAction::CloseArray
                    } else {
                        ParseAction::Fail("expected `,` or `]` in array")
                    }
                }
            },
            Frame::Object { state, .. } => match *state {
                ObjectState::FirstKeyOrEnd => {
                    if position >= bytes.len() {
                        ParseAction::Fail("unexpected end of JSON input")
                    } else if bytes[position] == b'}' {
                        ParseAction::CloseObject
                    } else if bytes[position] == b'"' {
                        ParseAction::ReadKey
                    } else {
                        ParseAction::Fail("expected a string key or `}` in object")
                    }
                }
                ObjectState::ExpectKey => {
                    if position >= bytes.len() {
                        ParseAction::Fail("unexpected end of JSON input")
                    } else if bytes[position] == b'"' {
                        ParseAction::ReadKey
                    } else if bytes[position] == b'}' {
                        ParseAction::Fail("trailing comma in object")
                    } else {
                        ParseAction::Fail("expected a string key in object")
                    }
                }
                ObjectState::Colon => {
                    if position >= bytes.len() {
                        ParseAction::Fail("unexpected end of JSON input")
                    } else if bytes[position] == b':' {
                        *state = ObjectState::Value;
                        position += 1;
                        ParseAction::Continue
                    } else {
                        ParseAction::Fail("expected `:` after object key")
                    }
                }
                ObjectState::Value => {
                    if position >= bytes.len() {
                        ParseAction::Fail("unexpected end of JSON input")
                    } else {
                        *state = ObjectState::CommaOrEnd;
                        ParseAction::ParseValue
                    }
                }
                ObjectState::CommaOrEnd => {
                    if position >= bytes.len() {
                        ParseAction::Fail("unterminated object")
                    } else if bytes[position] == b',' {
                        *state = ObjectState::ExpectKey;
                        position += 1;
                        ParseAction::Continue
                    } else if bytes[position] == b'}' {
                        ParseAction::CloseObject
                    } else {
                        ParseAction::Fail("expected `,` or `}` in object")
                    }
                }
            },
        };
        match action {
            ParseAction::Continue => {}
            ParseAction::ParseValue => {
                parse_value(
                    bytes,
                    text,
                    path,
                    &mut position,
                    &mut nodes,
                    &mut stack,
                    &mut pending,
                )?;
            }
            ParseAction::ReadKey => {
                let key_offset = position;
                let key = parse_json_string(bytes, text, path, &mut position)?;
                if let Some(Frame::Object {
                    pending_key, state, ..
                }) = stack.last_mut()
                {
                    *pending_key = Some((key, key_offset));
                    *state = ObjectState::Colon;
                }
            }
            ParseAction::CloseArray => {
                let Some(Frame::Array { start, items, .. }) = stack.pop() else {
                    return Err(json_error(
                        path,
                        text,
                        position,
                        "internal JSON parser error: array frame mismatch",
                    ));
                };
                position += 1;
                let id = nodes.len();
                nodes.push(JsonNode {
                    kind: JsonKind::Array(items),
                    offset: start,
                });
                pending = Some(id);
            }
            ParseAction::CloseObject => {
                let Some(Frame::Object { start, entries, .. }) = stack.pop() else {
                    return Err(json_error(
                        path,
                        text,
                        position,
                        "internal JSON parser error: object frame mismatch",
                    ));
                };
                position += 1;
                let id = nodes.len();
                nodes.push(JsonNode {
                    kind: JsonKind::Object(entries),
                    offset: start,
                });
                pending = Some(id);
            }
            ParseAction::Fail(message) => {
                return Err(json_error(path, text, position, message));
            }
        }
    }
}

fn parse_value(
    bytes: &[u8],
    text: &str,
    path: &str,
    position: &mut usize,
    nodes: &mut Vec<JsonNode>,
    stack: &mut Vec<Frame>,
    pending: &mut Option<usize>,
) -> Result<(), PackError> {
    if *position >= bytes.len() {
        return Err(json_error(
            path,
            text,
            *position,
            "unexpected end of JSON input",
        ));
    }
    let start = *position;
    match bytes[*position] {
        b'{' => {
            *position += 1;
            stack.push(Frame::Object {
                start,
                entries: Vec::new(),
                pending_key: None,
                state: ObjectState::FirstKeyOrEnd,
            });
        }
        b'[' => {
            *position += 1;
            stack.push(Frame::Array {
                start,
                items: Vec::new(),
                state: ArrayState::FirstOrEnd,
            });
        }
        b'"' => {
            let value = parse_json_string(bytes, text, path, position)?;
            let id = nodes.len();
            nodes.push(JsonNode {
                kind: JsonKind::String(value),
                offset: start,
            });
            *pending = Some(id);
        }
        b't' => {
            expect_literal(bytes, text, path, position, b"true")?;
            push_scalar(nodes, pending, JsonKind::Bool(true), start);
        }
        b'f' => {
            expect_literal(bytes, text, path, position, b"false")?;
            push_scalar(nodes, pending, JsonKind::Bool(false), start);
        }
        b'n' => {
            expect_literal(bytes, text, path, position, b"null")?;
            push_scalar(nodes, pending, JsonKind::Null, start);
        }
        b'-' | b'0'..=b'9' => {
            let value = parse_json_number(bytes, text, path, position)?;
            push_scalar(nodes, pending, JsonKind::Number(value), start);
        }
        b']' | b'}' => {
            return Err(json_error(path, text, start, "unexpected closing bracket"));
        }
        b',' | b':' => {
            return Err(json_error(
                path,
                text,
                start,
                "unexpected `,` or `:` in JSON value",
            ));
        }
        _ => {
            let ch = text[start..].chars().next().unwrap_or('?');
            return Err(json_error(
                path,
                text,
                start,
                format!("unexpected character `{ch}` in JSON"),
            ));
        }
    }
    Ok(())
}

fn push_scalar(
    nodes: &mut Vec<JsonNode>,
    pending: &mut Option<usize>,
    kind: JsonKind,
    offset: usize,
) {
    let id = nodes.len();
    nodes.push(JsonNode { kind, offset });
    *pending = Some(id);
}

fn expect_literal(
    bytes: &[u8],
    text: &str,
    path: &str,
    position: &mut usize,
    word: &[u8],
) -> Result<(), PackError> {
    let start = *position;
    if !bytes[start..].starts_with(word) {
        return Err(json_error(
            path,
            text,
            start,
            format!(
                "invalid literal (expected `{}`)",
                String::from_utf8_lossy(word)
            ),
        ));
    }
    let end = start + word.len();
    if end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
        return Err(json_error(path, text, start, "invalid literal"));
    }
    *position = end;
    Ok(())
}

fn parse_json_number(
    bytes: &[u8],
    text: &str,
    path: &str,
    position: &mut usize,
) -> Result<f64, PackError> {
    let start = *position;
    if bytes[*position] == b'-' {
        *position += 1;
    }
    if *position >= bytes.len() {
        return Err(json_error(path, text, start, "invalid number"));
    }
    match bytes[*position] {
        b'0' => {
            *position += 1;
            if *position < bytes.len() && bytes[*position].is_ascii_digit() {
                return Err(json_error(
                    path,
                    text,
                    *position,
                    "invalid number: leading zeros are not allowed",
                ));
            }
        }
        b'1'..=b'9' => {
            while *position < bytes.len() && bytes[*position].is_ascii_digit() {
                *position += 1;
            }
        }
        _ => return Err(json_error(path, text, start, "invalid number")),
    }
    if *position < bytes.len() && bytes[*position] == b'.' {
        *position += 1;
        if *position >= bytes.len() || !bytes[*position].is_ascii_digit() {
            return Err(json_error(
                path,
                text,
                start,
                "invalid number: expected digits after decimal point",
            ));
        }
        while *position < bytes.len() && bytes[*position].is_ascii_digit() {
            *position += 1;
        }
    }
    if *position < bytes.len() && matches!(bytes[*position], b'e' | b'E') {
        *position += 1;
        if *position < bytes.len() && matches!(bytes[*position], b'+' | b'-') {
            *position += 1;
        }
        if *position >= bytes.len() || !bytes[*position].is_ascii_digit() {
            return Err(json_error(
                path,
                text,
                start,
                "invalid number: expected digits in exponent",
            ));
        }
        while *position < bytes.len() && bytes[*position].is_ascii_digit() {
            *position += 1;
        }
    }
    text[start..*position]
        .parse::<f64>()
        .map_err(|_| json_error(path, text, start, "invalid number"))
}

fn parse_json_string(
    bytes: &[u8],
    text: &str,
    path: &str,
    position: &mut usize,
) -> Result<String, PackError> {
    let start = *position;
    if *position >= bytes.len() || bytes[*position] != b'"' {
        return Err(json_error(path, text, start, "expected a JSON string"));
    }
    *position += 1;
    let mut out = String::new();
    loop {
        if *position >= bytes.len() {
            return Err(json_error(path, text, start, "unterminated JSON string"));
        }
        let byte = bytes[*position];
        match byte {
            b'"' => {
                *position += 1;
                return Ok(out);
            }
            b'\\' => {
                *position += 1;
                if *position >= bytes.len() {
                    return Err(json_error(
                        path,
                        text,
                        start,
                        "unterminated escape sequence",
                    ));
                }
                let escape = bytes[*position];
                *position += 1;
                match escape {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{8}'),
                    b'f' => out.push('\u{c}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let quad = parse_hex_quad(bytes, text, path, *position, start)?;
                        *position += 4;
                        let scalar = if (0xD800..=0xDBFF).contains(&quad) {
                            if *position + 2 > bytes.len()
                                || bytes[*position] != b'\\'
                                || bytes[*position + 1] != b'u'
                            {
                                return Err(json_error(
                                    path,
                                    text,
                                    start,
                                    "unpaired high surrogate in JSON string",
                                ));
                            }
                            *position += 2;
                            let low = parse_hex_quad(bytes, text, path, *position, start)?;
                            *position += 4;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err(json_error(
                                    path,
                                    text,
                                    start,
                                    "invalid low surrogate in JSON string",
                                ));
                            }
                            0x1_0000u32
                                + ((u32::from(quad) - 0xD800) << 10)
                                + (u32::from(low) - 0xDC00)
                        } else if (0xDC00..=0xDFFF).contains(&quad) {
                            return Err(json_error(
                                path,
                                text,
                                start,
                                "unpaired low surrogate in JSON string",
                            ));
                        } else {
                            u32::from(quad)
                        };
                        let Some(ch) = char::from_u32(scalar) else {
                            return Err(json_error(
                                path,
                                text,
                                start,
                                "invalid Unicode scalar in JSON string",
                            ));
                        };
                        out.push(ch);
                    }
                    _ => {
                        return Err(json_error(
                            path,
                            text,
                            *position - 1,
                            "invalid escape sequence in JSON string",
                        ));
                    }
                }
            }
            0x00..=0x1f => {
                return Err(json_error(
                    path,
                    text,
                    *position,
                    "unescaped control character in JSON string",
                ));
            }
            b if b < 0x80 => {
                out.push(b as char);
                *position += 1;
            }
            _ => {
                let Some(ch) = text[*position..].chars().next() else {
                    return Err(json_error(
                        path,
                        text,
                        *position,
                        "invalid UTF-8 in JSON string",
                    ));
                };
                out.push(ch);
                *position += ch.len_utf8();
            }
        }
    }
}

fn parse_hex_quad(
    bytes: &[u8],
    text: &str,
    path: &str,
    position: usize,
    string_start: usize,
) -> Result<u16, PackError> {
    if position
        .checked_add(4)
        .map_or(true, |end| end > bytes.len())
    {
        return Err(json_error(
            path,
            text,
            string_start,
            "incomplete unicode escape in JSON string",
        ));
    }
    let mut value = 0u16;
    for index in 0..4 {
        let digit = match bytes[position + index] {
            b'0'..=b'9' => bytes[position + index] - b'0',
            b'a'..=b'f' => bytes[position + index] - b'a' + 10,
            b'A'..=b'F' => bytes[position + index] - b'A' + 10,
            _ => {
                return Err(json_error(
                    path,
                    text,
                    position + index,
                    "invalid unicode escape in JSON string",
                ));
            }
        };
        value = (value << 4) | u16::from(digit);
    }
    Ok(value)
}

struct Context<'a> {
    path: &'a str,
    json_text: &'a str,
    doc: &'a JsonDoc,
    bin: Option<&'a [u8]>,
    root: usize,
}

impl<'a> Context<'a> {
    fn err(&self, offset: usize, message: impl Into<Box<str>>) -> PackError {
        json_error(self.path, self.json_text, offset, message)
    }

    fn offset(&self, id: usize) -> usize {
        self.doc.nodes[id].offset
    }

    fn kind(&self, id: usize) -> &JsonKind {
        &self.doc.nodes[id].kind
    }

    fn field(&self, id: usize, key: &str) -> Option<usize> {
        match &self.doc.nodes[id].kind {
            JsonKind::Object(entries) => entries
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| *value),
            _ => None,
        }
    }

    fn field_non_null(&self, id: usize, key: &str) -> Option<usize> {
        let value = self.field(id, key)?;
        if matches!(self.doc.nodes[value].kind, JsonKind::Null) {
            None
        } else {
            Some(value)
        }
    }

    fn require_field(&self, id: usize, key: &str, what: &str) -> Result<usize, PackError> {
        self.field(id, key).ok_or_else(|| {
            self.err(
                self.offset(id),
                format!("{what} is missing required field `{key}`"),
            )
        })
    }

    fn expect_object(&self, id: usize, what: &str) -> Result<&[(String, usize)], PackError> {
        match &self.doc.nodes[id].kind {
            JsonKind::Object(entries) => Ok(entries),
            _ => Err(self.err(self.offset(id), format!("{what} must be a JSON object"))),
        }
    }

    fn expect_array(&self, id: usize, what: &str) -> Result<&[usize], PackError> {
        match &self.doc.nodes[id].kind {
            JsonKind::Array(items) => Ok(items),
            _ => Err(self.err(self.offset(id), format!("{what} must be a JSON array"))),
        }
    }

    fn expect_string<'b>(&'b self, id: usize, what: &str) -> Result<&'b str, PackError> {
        match &self.doc.nodes[id].kind {
            JsonKind::String(value) => Ok(value),
            _ => Err(self.err(self.offset(id), format!("{what} must be a string"))),
        }
    }

    fn expect_bool(&self, id: usize, what: &str) -> Result<bool, PackError> {
        match &self.doc.nodes[id].kind {
            JsonKind::Bool(value) => Ok(*value),
            _ => Err(self.err(self.offset(id), format!("{what} must be a boolean"))),
        }
    }

    fn number(&self, id: usize, what: &str) -> Result<f64, PackError> {
        match &self.doc.nodes[id].kind {
            JsonKind::Number(value) if value.is_finite() => Ok(*value),
            JsonKind::Number(_) => Err(self.err(self.offset(id), format!("{what} must be finite"))),
            _ => Err(self.err(self.offset(id), format!("{what} must be a number"))),
        }
    }

    fn integer(&self, id: usize, what: &str) -> Result<u64, PackError> {
        let value = self.number(id, what)?;
        if value < 0.0 || value.fract() != 0.0 || value > 9_007_199_254_740_991.0 {
            return Err(self.err(
                self.offset(id),
                format!("{what} must be a non-negative integer"),
            ));
        }
        Ok(value as u64)
    }

    fn index(&self, id: usize, len: usize, what: &str) -> Result<usize, PackError> {
        let value = self.integer(id, what)?;
        let index = usize::try_from(value).map_err(|_| {
            self.err(
                self.offset(id),
                format!("{what} index {value} is out of range"),
            )
        })?;
        if index >= len {
            return Err(self.err(
                self.offset(id),
                format!("{what} index {index} is out of range (count {len})"),
            ));
        }
        Ok(index)
    }
}

fn usize_from_integer(ctx: &Context<'_>, id: usize, what: &str) -> Result<usize, PackError> {
    let value = ctx.integer(id, what)?;
    usize::try_from(value).map_err(|_| ctx.err(ctx.offset(id), format!("{what} is too large")))
}

fn number_array<const N: usize>(
    ctx: &Context<'_>,
    id: usize,
    what: &str,
) -> Result<[f64; N], PackError> {
    let items = ctx.expect_array(id, what)?;
    if items.len() != N {
        return Err(ctx.err(ctx.offset(id), format!("{what} must contain {N} numbers")));
    }
    let mut values = [0.0f64; N];
    for (slot, &item) in values.iter_mut().zip(items.iter()) {
        *slot = ctx.number(item, what)?;
    }
    Ok(values)
}

fn check_top_level_extensions(ctx: &Context<'_>) -> Result<(), PackError> {
    if let Some(required_id) = ctx.field_non_null(ctx.root, "extensionsRequired") {
        let items = ctx.expect_array(required_id, "`extensionsRequired`")?;
        if let Some(&first) = items.first() {
            let name = ctx.expect_string(first, "extension name")?;
            return Err(ctx.err(
                ctx.offset(first),
                format!("unsupported required extension `{name}`"),
            ));
        }
    }
    if let Some(used_id) = ctx.field_non_null(ctx.root, "extensionsUsed") {
        let items = ctx.expect_array(used_id, "`extensionsUsed`")?;
        for &item in items {
            let name = ctx.expect_string(item, "extension name")?;
            if name == "KHR_draco_mesh_compression" || name == "EXT_meshopt_compression" {
                return Err(ctx.err(
                    ctx.offset(item),
                    format!("unsupported compression extension `{name}`"),
                ));
            }
        }
    }
    Ok(())
}

struct BufferInfo {
    byte_length: usize,
}

fn parse_buffers(ctx: &Context<'_>) -> Result<Vec<BufferInfo>, PackError> {
    let Some(field) = ctx.field_non_null(ctx.root, "buffers") else {
        return Ok(Vec::new());
    };
    let items = ctx.expect_array(field, "`buffers`")?;
    let mut buffers = Vec::with_capacity(items.len());
    for (index, &item) in items.iter().enumerate() {
        ctx.expect_object(item, "buffer")?;
        if let Some(uri_id) = ctx.field_non_null(item, "uri") {
            return Err(ctx.err(
                ctx.offset(uri_id),
                format!("buffer {index} uses an external URI, which is not supported"),
            ));
        }
        let length_id = ctx.require_field(item, "byteLength", "buffer")?;
        let byte_length = usize_from_integer(ctx, length_id, "buffer byteLength")?;
        if index != 0 {
            return Err(ctx.err(
                ctx.offset(item),
                format!("buffer {index} has no URI; only buffer 0 may use the GLB BIN chunk"),
            ));
        }
        let Some(bin) = ctx.bin else {
            return Err(ctx.err(
                ctx.offset(item),
                "buffer 0 has no URI but the GLB contains no BIN chunk",
            ));
        };
        if byte_length > bin.len() {
            return Err(ctx.err(
                ctx.offset(item),
                format!(
                    "buffer byteLength {byte_length} exceeds BIN chunk length {}",
                    bin.len()
                ),
            ));
        }
        buffers.push(BufferInfo { byte_length });
    }
    Ok(buffers)
}

struct BufferViewInfo {
    byte_offset: usize,
    byte_length: usize,
    byte_stride: Option<usize>,
}

fn parse_buffer_views(
    ctx: &Context<'_>,
    buffers: &[BufferInfo],
) -> Result<Vec<BufferViewInfo>, PackError> {
    let Some(field) = ctx.field_non_null(ctx.root, "bufferViews") else {
        return Ok(Vec::new());
    };
    let items = ctx.expect_array(field, "`bufferViews`")?;
    let mut views = Vec::with_capacity(items.len());
    for (index, &item) in items.iter().enumerate() {
        ctx.expect_object(item, "bufferView")?;
        if let Some(ext_id) = ctx.field_non_null(item, "extensions") {
            return Err(ctx.err(
                ctx.offset(ext_id),
                format!("bufferView {index} uses an unsupported extension"),
            ));
        }
        let buffer_id = ctx.require_field(item, "buffer", "bufferView")?;
        let buffer_index = ctx.index(buffer_id, buffers.len(), "bufferView buffer")?;
        let byte_offset = match ctx.field_non_null(item, "byteOffset") {
            Some(id) => usize_from_integer(ctx, id, "bufferView byteOffset")?,
            None => 0,
        };
        let length_id = ctx.require_field(item, "byteLength", "bufferView")?;
        let byte_length = usize_from_integer(ctx, length_id, "bufferView byteLength")?;
        let Some(end) = byte_offset.checked_add(byte_length) else {
            return Err(ctx.err(
                ctx.offset(item),
                format!("bufferView {index} range overflows"),
            ));
        };
        let buffer_length = buffers[buffer_index].byte_length;
        if end > buffer_length {
            return Err(ctx.err(
                ctx.offset(item),
                format!(
                    "bufferView {index} range {byte_offset}..{end} exceeds buffer byteLength {buffer_length}"
                ),
            ));
        }
        let byte_stride = match ctx.field_non_null(item, "byteStride") {
            Some(id) => {
                let stride = usize_from_integer(ctx, id, "bufferView byteStride")?;
                if stride < 4 || stride > 252 || stride % 4 != 0 {
                    return Err(ctx.err(
                        ctx.offset(id),
                        format!(
                            "bufferView byteStride {stride} must be a multiple of 4 in the range 4..=252"
                        ),
                    ));
                }
                Some(stride)
            }
            None => None,
        };
        views.push(BufferViewInfo {
            byte_offset,
            byte_length,
            byte_stride,
        });
    }
    Ok(views)
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum AccessorType {
    Scalar,
    Vec2,
    Vec3,
    Vec4,
    Mat2,
    Mat3,
    Mat4,
}

impl AccessorType {
    fn components(self) -> usize {
        match self {
            AccessorType::Scalar => 1,
            AccessorType::Vec2 => 2,
            AccessorType::Vec3 => 3,
            AccessorType::Vec4 => 4,
            AccessorType::Mat2 => 4,
            AccessorType::Mat3 => 9,
            AccessorType::Mat4 => 16,
        }
    }
}

struct AccessorInfo {
    buffer_view: usize,
    byte_offset: usize,
    component_type: u32,
    component_size: usize,
    accessor_type: AccessorType,
    count: usize,
    offset: usize,
}

fn parse_accessors(
    ctx: &Context<'_>,
    views: &[BufferViewInfo],
) -> Result<Vec<AccessorInfo>, PackError> {
    let Some(field) = ctx.field_non_null(ctx.root, "accessors") else {
        return Ok(Vec::new());
    };
    let items = ctx.expect_array(field, "`accessors`")?;
    let mut accessors = Vec::with_capacity(items.len());
    for (index, &item) in items.iter().enumerate() {
        ctx.expect_object(item, "accessor")?;
        if let Some(ext_id) = ctx.field_non_null(item, "extensions") {
            return Err(ctx.err(
                ctx.offset(ext_id),
                format!("accessor {index} uses an unsupported extension"),
            ));
        }
        if let Some(sparse_id) = ctx.field_non_null(item, "sparse") {
            return Err(ctx.err(
                ctx.offset(sparse_id),
                format!("accessor {index} uses sparse storage, which is not supported"),
            ));
        }
        let Some(view_id) = ctx.field_non_null(item, "bufferView") else {
            return Err(ctx.err(
                ctx.offset(item),
                format!(
                    "accessor {index} has no bufferView; sparse accessor storage is not supported"
                ),
            ));
        };
        let view_index = ctx.index(view_id, views.len(), "accessor bufferView")?;
        let component_id = ctx.require_field(item, "componentType", "accessor")?;
        let component_code = ctx.integer(component_id, "accessor componentType")?;
        let component_type = u32::try_from(component_code).map_err(|_| {
            ctx.err(
                ctx.offset(component_id),
                format!("accessor {index} has an unsupported componentType"),
            )
        })?;
        let component_size = match component_type {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            5125 | 5126 => 4,
            _ => {
                return Err(ctx.err(
                    ctx.offset(component_id),
                    format!("accessor {index} has unsupported componentType {component_type}"),
                ));
            }
        };
        let count_id = ctx.require_field(item, "count", "accessor")?;
        let count = usize_from_integer(ctx, count_id, "accessor count")?;
        let type_id = ctx.require_field(item, "type", "accessor")?;
        let type_text = ctx.expect_string(type_id, "accessor type")?;
        let accessor_type = match type_text {
            "SCALAR" => AccessorType::Scalar,
            "VEC2" => AccessorType::Vec2,
            "VEC3" => AccessorType::Vec3,
            "VEC4" => AccessorType::Vec4,
            "MAT2" => AccessorType::Mat2,
            "MAT3" => AccessorType::Mat3,
            "MAT4" => AccessorType::Mat4,
            other => {
                return Err(ctx.err(
                    ctx.offset(type_id),
                    format!("accessor {index} has unsupported type `{other}`"),
                ));
            }
        };
        let byte_offset = match ctx.field_non_null(item, "byteOffset") {
            Some(id) => usize_from_integer(ctx, id, "accessor byteOffset")?,
            None => 0,
        };
        if let Some(normalized_id) = ctx.field_non_null(item, "normalized") {
            if ctx.expect_bool(normalized_id, "accessor normalized")? {
                return Err(ctx.err(
                    ctx.offset(normalized_id),
                    format!("accessor {index} is normalized, which is not supported"),
                ));
            }
        }
        let view = &views[view_index];
        let element_size = component_size * accessor_type.components();
        let stride = view.byte_stride.unwrap_or(element_size);
        if stride < element_size {
            return Err(ctx.err(
                ctx.offset(item),
                format!(
                    "accessor {index} element size {element_size} exceeds bufferView byteStride {stride}"
                ),
            ));
        }
        let Some(combined) = view.byte_offset.checked_add(byte_offset) else {
            return Err(ctx.err(
                ctx.offset(item),
                format!("accessor {index} byte offset overflows"),
            ));
        };
        if combined % component_size != 0 {
            return Err(ctx.err(
                ctx.offset(item),
                format!("accessor {index} is not aligned to its component size"),
            ));
        }
        let fits = if count == 0 {
            byte_offset <= view.byte_length
        } else {
            count
                .checked_sub(1)
                .and_then(|last| last.checked_mul(stride))
                .and_then(|offset| offset.checked_add(byte_offset))
                .and_then(|offset| offset.checked_add(element_size))
                .map_or(false, |end| end <= view.byte_length)
        };
        if !fits {
            return Err(ctx.err(
                ctx.offset(item),
                format!("accessor {index} exceeds its bufferView bounds"),
            ));
        }
        accessors.push(AccessorInfo {
            buffer_view: view_index,
            byte_offset,
            component_type,
            component_size,
            accessor_type,
            count,
            offset: ctx.offset(item),
        });
    }
    Ok(accessors)
}

struct MaterialInfo {
    color: Rgba,
}

fn parse_materials(ctx: &Context<'_>) -> Result<Vec<MaterialInfo>, PackError> {
    let Some(field) = ctx.field_non_null(ctx.root, "materials") else {
        return Ok(Vec::new());
    };
    let items = ctx.expect_array(field, "`materials`")?;
    let mut materials = Vec::with_capacity(items.len());
    for (index, &item) in items.iter().enumerate() {
        let entries = ctx.expect_object(item, "material")?;
        for (key, value_id) in entries {
            if matches!(ctx.kind(*value_id), JsonKind::Null) {
                continue;
            }
            if key == "extensions" {
                return Err(ctx.err(
                    ctx.offset(*value_id),
                    format!("material {index} uses an unsupported extension"),
                ));
            }
            if key.ends_with("Texture") {
                return Err(ctx.err(
                    ctx.offset(*value_id),
                    format!(
                        "material {index} references texture field `{key}`, which is not supported"
                    ),
                ));
            }
        }
        let mut color = Rgba::WHITE;
        if let Some(pbr_id) = ctx.field_non_null(item, "pbrMetallicRoughness") {
            let pbr_entries = ctx.expect_object(pbr_id, "material pbrMetallicRoughness")?;
            for (key, value_id) in pbr_entries {
                if matches!(ctx.kind(*value_id), JsonKind::Null) {
                    continue;
                }
                if key == "extensions" {
                    return Err(ctx.err(
                        ctx.offset(*value_id),
                        format!("material {index} uses an unsupported extension"),
                    ));
                }
                if key.ends_with("Texture") {
                    return Err(ctx.err(
                        ctx.offset(*value_id),
                        format!(
                            "material {index} references texture field `{key}`, which is not supported"
                        ),
                    ));
                }
            }
            if let Some(factor_id) = ctx.field_non_null(pbr_id, "baseColorFactor") {
                let values = number_array::<4>(ctx, factor_id, "baseColorFactor")?;
                color = rgba_from_linear(values);
            }
        }
        materials.push(MaterialInfo { color });
    }
    Ok(materials)
}

fn rgba_from_linear(values: [f64; 4]) -> Rgba {
    fn encode(value: f64) -> u8 {
        let value = value.clamp(0.0, 1.0);
        (value * 255.0).round() as u8
    }
    fn srgb(value: f64) -> f64 {
        let value = value.clamp(0.0, 1.0);
        if value <= 0.003_130_8 {
            12.92 * value
        } else {
            1.055 * value.powf(1.0 / 2.4) - 0.055
        }
    }
    Rgba {
        r: encode(srgb(values[0])),
        g: encode(srgb(values[1])),
        b: encode(srgb(values[2])),
        a: encode(values[3]),
    }
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum PrimitiveMode {
    Triangles,
    Lines,
    LineStrip,
}

struct PrimitiveData {
    mode: PrimitiveMode,
    positions: Vec<[f32; 3]>,
    indices: Option<Vec<u32>>,
    color: Rgba,
}

struct MeshData {
    primitives: Vec<PrimitiveData>,
    offset: usize,
}

fn parse_meshes(
    ctx: &Context<'_>,
    accessors: &[AccessorInfo],
    views: &[BufferViewInfo],
    materials: &[MaterialInfo],
) -> Result<Vec<MeshData>, PackError> {
    let Some(field) = ctx.field_non_null(ctx.root, "meshes") else {
        return Ok(Vec::new());
    };
    let mesh_items = ctx.expect_array(field, "`meshes`")?;
    let mut meshes = Vec::with_capacity(mesh_items.len());
    for (mesh_index, &mesh_id) in mesh_items.iter().enumerate() {
        ctx.expect_object(mesh_id, "mesh")?;
        if let Some(ext_id) = ctx.field_non_null(mesh_id, "extensions") {
            return Err(ctx.err(
                ctx.offset(ext_id),
                format!("mesh {mesh_index} uses an unsupported extension"),
            ));
        }
        if let Some(weights_id) = ctx.field_non_null(mesh_id, "weights") {
            ctx.expect_array(weights_id, "mesh weights")?;
            return Err(ctx.err(
                ctx.offset(weights_id),
                format!("mesh {mesh_index} uses morph target weights, which are not supported"),
            ));
        }
        let primitives_id = ctx.require_field(mesh_id, "primitives", "mesh")?;
        let primitive_items = ctx.expect_array(primitives_id, "mesh primitives")?;
        let mut primitives = Vec::with_capacity(primitive_items.len());
        for (primitive_index, &primitive_id) in primitive_items.iter().enumerate() {
            ctx.expect_object(primitive_id, "mesh primitive")?;
            if let Some(targets_id) = ctx.field_non_null(primitive_id, "targets") {
                return Err(ctx.err(
                    ctx.offset(targets_id),
                    format!(
                        "primitive {primitive_index} of mesh {mesh_index} uses morph targets, which are not supported"
                    ),
                ));
            }
            if let Some(ext_id) = ctx.field_non_null(primitive_id, "extensions") {
                return Err(ctx.err(
                    ctx.offset(ext_id),
                    format!(
                        "primitive {primitive_index} of mesh {mesh_index} uses an unsupported extension"
                    ),
                ));
            }
            let mode = match ctx.field_non_null(primitive_id, "mode") {
                Some(mode_id) => {
                    let mode = ctx.integer(mode_id, "primitive mode")?;
                    match mode {
                        1 => PrimitiveMode::Lines,
                        3 => PrimitiveMode::LineStrip,
                        4 => PrimitiveMode::Triangles,
                        _ => {
                            return Err(ctx.err(
                                ctx.offset(mode_id),
                                format!(
                                    "primitive {primitive_index} of mesh {mesh_index} uses unsupported mode {mode}"
                                ),
                            ));
                        }
                    }
                }
                None => PrimitiveMode::Triangles,
            };
            let attributes_id = ctx.require_field(primitive_id, "attributes", "primitive")?;
            ctx.expect_object(attributes_id, "primitive attributes")?;
            let Some(position_id) = ctx.field(attributes_id, "POSITION") else {
                return Err(ctx.err(
                    ctx.offset(attributes_id),
                    format!(
                        "primitive {primitive_index} of mesh {mesh_index} is missing the POSITION attribute"
                    ),
                ));
            };
            let position_accessor_index =
                ctx.index(position_id, accessors.len(), "POSITION accessor")?;
            let position_accessor = &accessors[position_accessor_index];
            if position_accessor.accessor_type != AccessorType::Vec3
                || position_accessor.component_type != 5126
            {
                return Err(ctx.err(
                    position_accessor.offset,
                    format!(
                        "POSITION accessor {position_accessor_index} must be a VEC3 FLOAT accessor"
                    ),
                ));
            }
            let positions = read_positions(ctx, position_accessor, views, position_accessor_index)?;
            let indices = match ctx.field_non_null(primitive_id, "indices") {
                Some(indices_id) => {
                    let indices_accessor_index =
                        ctx.index(indices_id, accessors.len(), "indices accessor")?;
                    let indices_accessor = &accessors[indices_accessor_index];
                    if indices_accessor.accessor_type != AccessorType::Scalar
                        || !matches!(indices_accessor.component_type, 5121 | 5123 | 5125)
                    {
                        return Err(ctx.err(
                            indices_accessor.offset,
                            format!(
                                "indices accessor {indices_accessor_index} must be an unsigned SCALAR accessor"
                            ),
                        ));
                    }
                    let values =
                        read_indices(ctx, indices_accessor, views, indices_accessor_index)?;
                    for &value in &values {
                        if value as usize >= positions.len() {
                            return Err(ctx.err(
                                indices_accessor.offset,
                                format!(
                                    "indices accessor {indices_accessor_index} contains index {value}, which is out of range for {} vertices",
                                    positions.len()
                                ),
                            ));
                        }
                    }
                    Some(values)
                }
                None => None,
            };
            let sequence_count = indices
                .as_ref()
                .map_or(positions.len(), |values| values.len());
            match mode {
                PrimitiveMode::Triangles => {
                    if sequence_count != 0 && (sequence_count < 3 || sequence_count % 3 != 0) {
                        return Err(ctx.err(
                            ctx.offset(primitive_id),
                            format!(
                                "TRIANGLES primitive {primitive_index} of mesh {mesh_index} has {sequence_count} vertices; expected 0 or a multiple of 3"
                            ),
                        ));
                    }
                }
                PrimitiveMode::Lines => {
                    if sequence_count % 2 != 0 {
                        return Err(ctx.err(
                            ctx.offset(primitive_id),
                            format!(
                                "LINES primitive {primitive_index} of mesh {mesh_index} has {sequence_count} vertices; expected an even count"
                            ),
                        ));
                    }
                }
                PrimitiveMode::LineStrip => {
                    if sequence_count != 3 {
                        return Err(ctx.err(
                            ctx.offset(primitive_id),
                            format!(
                                "LINE_STRIP primitive {primitive_index} of mesh {mesh_index} has {sequence_count} vertices; expected exactly 3"
                            ),
                        ));
                    }
                }
            }
            let color = match ctx.field_non_null(primitive_id, "material") {
                Some(material_id) => {
                    let material_index = ctx.index(material_id, materials.len(), "material")?;
                    materials[material_index].color
                }
                None => Rgba::WHITE,
            };
            primitives.push(PrimitiveData {
                mode,
                positions,
                indices,
                color,
            });
        }
        meshes.push(MeshData {
            primitives,
            offset: ctx.offset(mesh_id),
        });
    }
    Ok(meshes)
}

fn read_positions(
    ctx: &Context<'_>,
    accessor: &AccessorInfo,
    views: &[BufferViewInfo],
    accessor_index: usize,
) -> Result<Vec<[f32; 3]>, PackError> {
    let Some(bin) = ctx.bin else {
        return Err(ctx.err(
            accessor.offset,
            format!("accessor {accessor_index} requires a BIN chunk"),
        ));
    };
    let view = &views[accessor.buffer_view];
    let element_size = accessor.component_size * 3;
    let stride = view.byte_stride.unwrap_or(element_size);
    let base = view
        .byte_offset
        .checked_add(accessor.byte_offset)
        .ok_or_else(|| {
            ctx.err(
                accessor.offset,
                format!("accessor {accessor_index} offset overflows"),
            )
        })?;
    let mut positions = Vec::with_capacity(accessor.count);
    for index in 0..accessor.count {
        let offset = index
            .checked_mul(stride)
            .and_then(|offset| offset.checked_add(base))
            .ok_or_else(|| {
                ctx.err(
                    accessor.offset,
                    format!("accessor {accessor_index} offset overflows"),
                )
            })?;
        let Some(slice) = bin.get(offset..offset.checked_add(element_size).unwrap_or(usize::MAX))
        else {
            return Err(ctx.err(
                accessor.offset,
                format!("accessor {accessor_index} reads beyond the BIN chunk"),
            ));
        };
        let x = f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]);
        let y = f32::from_le_bytes([slice[4], slice[5], slice[6], slice[7]]);
        let z = f32::from_le_bytes([slice[8], slice[9], slice[10], slice[11]]);
        if !x.is_finite() || !y.is_finite() || !z.is_finite() {
            return Err(ctx.err(
                accessor.offset,
                format!("POSITION accessor {accessor_index} contains a non-finite value"),
            ));
        }
        positions.push([x, y, z]);
    }
    Ok(positions)
}

fn read_indices(
    ctx: &Context<'_>,
    accessor: &AccessorInfo,
    views: &[BufferViewInfo],
    accessor_index: usize,
) -> Result<Vec<u32>, PackError> {
    let Some(bin) = ctx.bin else {
        return Err(ctx.err(
            accessor.offset,
            format!("accessor {accessor_index} requires a BIN chunk"),
        ));
    };
    let view = &views[accessor.buffer_view];
    let stride = view.byte_stride.unwrap_or(accessor.component_size);
    let base = view
        .byte_offset
        .checked_add(accessor.byte_offset)
        .ok_or_else(|| {
            ctx.err(
                accessor.offset,
                format!("accessor {accessor_index} offset overflows"),
            )
        })?;
    let mut indices = Vec::with_capacity(accessor.count);
    for index in 0..accessor.count {
        let offset = index
            .checked_mul(stride)
            .and_then(|offset| offset.checked_add(base))
            .ok_or_else(|| {
                ctx.err(
                    accessor.offset,
                    format!("accessor {accessor_index} offset overflows"),
                )
            })?;
        let end = offset.checked_add(accessor.component_size).ok_or_else(|| {
            ctx.err(
                accessor.offset,
                format!("accessor {accessor_index} offset overflows"),
            )
        })?;
        let Some(slice) = bin.get(offset..end) else {
            return Err(ctx.err(
                accessor.offset,
                format!("accessor {accessor_index} reads beyond the BIN chunk"),
            ));
        };
        let value = match accessor.component_type {
            5121 => u32::from(slice[0]),
            5123 => u32::from(u16::from_le_bytes([slice[0], slice[1]])),
            5125 => u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]),
            _ => {
                return Err(ctx.err(
                    accessor.offset,
                    format!("indices accessor {accessor_index} has an unsupported componentType"),
                ));
            }
        };
        indices.push(value);
    }
    Ok(indices)
}

#[derive(Copy, Clone)]
struct Mat4 {
    m: [f64; 16],
}

impl Mat4 {
    const IDENTITY: Mat4 = Mat4 {
        m: [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ],
    };

    fn is_finite(&self) -> bool {
        self.m.iter().all(|value| value.is_finite())
    }

    fn multiply(&self, rhs: &Mat4) -> Mat4 {
        let mut result = [0.0f64; 16];
        for column in 0..4 {
            for row in 0..4 {
                let mut sum = 0.0f64;
                for k in 0..4 {
                    sum += self.m[k * 4 + row] * rhs.m[column * 4 + k];
                }
                result[column * 4 + row] = sum;
            }
        }
        Mat4 { m: result }
    }

    fn transform_point(&self, point: [f32; 3]) -> [f64; 3] {
        let x = f64::from(point[0]);
        let y = f64::from(point[1]);
        let z = f64::from(point[2]);
        let m = &self.m;
        let tx = m[0] * x + m[4] * y + m[8] * z + m[12];
        let ty = m[1] * x + m[5] * y + m[9] * z + m[13];
        let tz = m[2] * x + m[6] * y + m[10] * z + m[14];
        let tw = m[3] * x + m[7] * y + m[11] * z + m[15];
        if tw == 1.0 {
            [tx, ty, tz]
        } else if tw == 0.0 || !tw.is_finite() {
            [f64::NAN, f64::NAN, f64::NAN]
        } else {
            [tx / tw, ty / tw, tz / tw]
        }
    }
}

fn trs_matrix(translation: [f64; 3], rotation: [f64; 4], scale: [f64; 3]) -> Mat4 {
    let [x, y, z, w] = rotation;
    let xx = x * x;
    let yy = y * y;
    let zz = z * z;
    let xy = x * y;
    let xz = x * z;
    let yz = y * z;
    let wx = w * x;
    let wy = w * y;
    let wz = w * z;
    Mat4 {
        m: [
            (1.0 - 2.0 * (yy + zz)) * scale[0],
            (2.0 * (xy + wz)) * scale[0],
            (2.0 * (xz - wy)) * scale[0],
            0.0,
            (2.0 * (xy - wz)) * scale[1],
            (1.0 - 2.0 * (xx + zz)) * scale[1],
            (2.0 * (yz + wx)) * scale[1],
            0.0,
            (2.0 * (xz + wy)) * scale[2],
            (2.0 * (yz - wx)) * scale[2],
            (1.0 - 2.0 * (xx + yy)) * scale[2],
            0.0,
            translation[0],
            translation[1],
            translation[2],
            1.0,
        ],
    }
}

struct NodeData {
    local: Mat4,
    mesh: Option<usize>,
    children: Vec<usize>,
    extras: Option<usize>,
    offset: usize,
}

fn parse_nodes(ctx: &Context<'_>, mesh_count: usize) -> Result<Vec<NodeData>, PackError> {
    let Some(field) = ctx.field_non_null(ctx.root, "nodes") else {
        return Ok(Vec::new());
    };
    let items = ctx.expect_array(field, "`nodes`")?;
    let node_count = items.len();
    let mut nodes = Vec::with_capacity(node_count);
    for (index, &item) in items.iter().enumerate() {
        ctx.expect_object(item, "node")?;
        if let Some(skin_id) = ctx.field_non_null(item, "skin") {
            return Err(ctx.err(
                ctx.offset(skin_id),
                format!("node {index} uses skinning, which is not supported"),
            ));
        }
        if let Some(weights_id) = ctx.field_non_null(item, "weights") {
            ctx.expect_array(weights_id, "node weights")?;
            return Err(ctx.err(
                ctx.offset(weights_id),
                format!("node {index} uses morph target weights, which are not supported"),
            ));
        }
        if let Some(ext_id) = ctx.field_non_null(item, "extensions") {
            return Err(ctx.err(
                ctx.offset(ext_id),
                format!("node {index} uses an unsupported extension"),
            ));
        }
        let mesh = match ctx.field_non_null(item, "mesh") {
            Some(mesh_id) => Some(ctx.index(mesh_id, mesh_count, "node mesh")?),
            None => None,
        };
        let children = match ctx.field_non_null(item, "children") {
            Some(children_id) => {
                let child_items = ctx.expect_array(children_id, "node children")?;
                let mut children = Vec::with_capacity(child_items.len());
                for &child in child_items {
                    children.push(ctx.index(child, node_count, "node child")?);
                }
                children
            }
            None => Vec::new(),
        };
        let extras = ctx
            .field_non_null(item, "extras")
            .filter(|id| matches!(ctx.kind(*id), JsonKind::Object(_)));
        let matrix_field = ctx.field_non_null(item, "matrix");
        let translation_field = ctx.field_non_null(item, "translation");
        let rotation_field = ctx.field_non_null(item, "rotation");
        let scale_field = ctx.field_non_null(item, "scale");
        let local = if let Some(matrix_id) = matrix_field {
            if translation_field.is_some() || rotation_field.is_some() || scale_field.is_some() {
                return Err(ctx.err(
                    ctx.offset(item),
                    format!(
                        "node {index} specifies both `matrix` and translation, rotation or scale"
                    ),
                ));
            }
            let matrix = number_array::<16>(ctx, matrix_id, "node matrix")?;
            let local = Mat4 { m: matrix };
            if !local.is_finite() {
                return Err(ctx.err(
                    ctx.offset(matrix_id),
                    format!("node {index} has a non-finite matrix"),
                ));
            }
            local
        } else {
            let translation = match translation_field {
                Some(id) => number_array::<3>(ctx, id, "node translation")?,
                None => [0.0, 0.0, 0.0],
            };
            let mut rotation = match rotation_field {
                Some(id) => number_array::<4>(ctx, id, "node rotation")?,
                None => [0.0, 0.0, 0.0, 1.0],
            };
            if let Some(rotation_id) = rotation_field {
                let norm = (rotation[0] * rotation[0]
                    + rotation[1] * rotation[1]
                    + rotation[2] * rotation[2]
                    + rotation[3] * rotation[3])
                    .sqrt();
                if norm == 0.0 || !norm.is_finite() {
                    return Err(ctx.err(
                        ctx.offset(rotation_id),
                        format!("node {index} has a rotation quaternion that cannot be normalized"),
                    ));
                }
                for component in &mut rotation {
                    *component /= norm;
                }
            }
            let scale = match scale_field {
                Some(id) => number_array::<3>(ctx, id, "node scale")?,
                None => [1.0, 1.0, 1.0],
            };
            let local = trs_matrix(translation, rotation, scale);
            if !local.is_finite() {
                return Err(ctx.err(
                    ctx.offset(item),
                    format!("node {index} has a non-finite transform"),
                ));
            }
            local
        };
        nodes.push(NodeData {
            local,
            mesh,
            children,
            extras,
            offset: ctx.offset(item),
        });
    }
    Ok(nodes)
}

struct DefaultScene {
    roots: Vec<usize>,
    scene: usize,
}

fn parse_default_scene(ctx: &Context<'_>, node_count: usize) -> Result<DefaultScene, PackError> {
    let mut scenes: Vec<(usize, Vec<usize>)> = Vec::new();
    if let Some(field) = ctx.field_non_null(ctx.root, "scenes") {
        let items = ctx.expect_array(field, "`scenes`")?;
        scenes.reserve(items.len());
        for &item in items {
            ctx.expect_object(item, "scene")?;
            let mut scene_nodes = Vec::new();
            if let Some(nodes_id) = ctx.field_non_null(item, "nodes") {
                let node_items = ctx.expect_array(nodes_id, "scene nodes")?;
                scene_nodes.reserve(node_items.len());
                for &node in node_items {
                    scene_nodes.push(ctx.index(node, node_count, "scene node")?);
                }
            }
            scenes.push((item, scene_nodes));
        }
    }
    let Some(scene_id) = ctx.field_non_null(ctx.root, "scene") else {
        return Err(ctx.err(
            ctx.offset(ctx.root),
            "missing default scene (`scene` field is absent)",
        ));
    };
    let scene_value = ctx.integer(scene_id, "default scene index")?;
    let scene_index = usize::try_from(scene_value).map_err(|_| {
        ctx.err(
            ctx.offset(scene_id),
            format!("default scene index {scene_value} is out of range"),
        )
    })?;
    let Some(scene) = scenes.get(scene_index) else {
        return Err(ctx.err(
            ctx.offset(scene_id),
            format!(
                "default scene index {scene_index} is out of range (scene count {})",
                scenes.len()
            ),
        ));
    };
    Ok(DefaultScene {
        roots: scene.1.clone(),
        scene: scene.0,
    })
}

struct Visit {
    node: usize,
    world: Mat4,
}

fn collect_visits(
    ctx: &Context<'_>,
    nodes: &[NodeData],
    roots: &[usize],
) -> Result<Vec<Visit>, PackError> {
    enum Task {
        Enter { node: usize, parent: Mat4 },
        Exit(usize),
    }
    let mut stack: Vec<Task> = Vec::new();
    for &root in roots.iter().rev() {
        stack.push(Task::Enter {
            node: root,
            parent: Mat4::IDENTITY,
        });
    }
    let mut active = vec![false; nodes.len()];
    let mut visits_out = Vec::new();
    let max_visits = nodes.len().saturating_mul(1024).saturating_add(1024);
    let mut visits = 0usize;
    while let Some(task) = stack.pop() {
        match task {
            Task::Enter { node, parent } => {
                if active[node] {
                    return Err(ctx.err(
                        nodes[node].offset,
                        format!("node graph contains a cycle through node {node}"),
                    ));
                }
                active[node] = true;
                let data = &nodes[node];
                let world = parent.multiply(&data.local);
                if !world.is_finite() {
                    return Err(ctx.err(
                        data.offset,
                        format!("node {node} produces a non-finite world transform"),
                    ));
                }
                visits += 1;
                if visits > max_visits {
                    return Err(
                        ctx.err(data.offset, "node graph expands to too many node instances")
                    );
                }
                visits_out.push(Visit { node, world });
                stack.push(Task::Exit(node));
                for &child in data.children.iter().rev() {
                    stack.push(Task::Enter {
                        node: child,
                        parent: world,
                    });
                }
            }
            Task::Exit(node) => {
                active[node] = false;
            }
        }
    }
    Ok(visits_out)
}

fn json_location(ctx: &Context<'_>, offset: usize) -> Location {
    text_location(ctx.path, ctx.json_text, offset)
}

fn raw_json(ctx: &Context<'_>, id: usize) -> RawJson {
    let node = &ctx.doc.nodes[id];
    let location = json_location(ctx, node.offset);
    let kind = match &node.kind {
        JsonKind::Null => RawJsonKind::Null,
        JsonKind::Bool(value) => RawJsonKind::Bool(*value),
        JsonKind::Number(value) => RawJsonKind::Number(*value),
        JsonKind::String(value) => RawJsonKind::String(Box::from(value.as_str())),
        JsonKind::Array(items) => {
            RawJsonKind::Array(items.iter().map(|&item| raw_json(ctx, item)).collect())
        }
        JsonKind::Object(entries) => RawJsonKind::Object(
            entries
                .iter()
                .map(|(name, value)| {
                    let value_json = raw_json(ctx, *value);
                    RawJsonField {
                        name: Box::from(name.as_str()),
                        location: value_json.location.clone(),
                        value: value_json,
                    }
                })
                .collect(),
        ),
    };
    RawJson { location, kind }
}

fn scene_params(ctx: &Context<'_>, scene: usize) -> Option<RawJson> {
    let extras = ctx.field_non_null(scene, "extras")?;
    if !matches!(ctx.kind(extras), JsonKind::Object(_)) {
        return None;
    }
    let params = ctx.field(extras, "params")?;
    Some(raw_json(ctx, params))
}

fn role_key(role: GlbRole) -> &'static str {
    match role {
        GlbRole::Port => "port",
        GlbRole::WaypointIn => "waypoint_in",
        GlbRole::WaypointOut => "waypoint_out",
    }
}

fn node_roles(
    ctx: &Context<'_>,
    node: usize,
    data: &NodeData,
) -> Result<Vec<(GlbRole, u32)>, PackError> {
    let Some(extras) = data.extras else {
        return Ok(Vec::new());
    };
    let mut roles = Vec::new();
    for role in [GlbRole::Port, GlbRole::WaypointIn, GlbRole::WaypointOut] {
        let Some(value) = ctx.field(extras, role_key(role)) else {
            continue;
        };
        let number = ctx.integer(value, role_key(role))?;
        let index = u32::try_from(number).map_err(|_| {
            ctx.err(
                ctx.offset(value),
                format!("{} index {number} is too large", role_key(role)),
            )
        })?;
        if index > u32::from(u16::MAX) {
            return Err(ctx.err(
                ctx.offset(value),
                format!(
                    "{} index {index} does not fit in a model port id",
                    role_key(role)
                ),
            ));
        }
        roles.push((role, index));
    }
    let _ = node;
    Ok(roles)
}

fn axial_point(point: [f64; 3]) -> [f64; 3] {
    [point[0], -point[2], point[1]]
}

fn normalize(value: [f64; 3]) -> Option<[f64; 3]> {
    let length = (value[0] * value[0] + value[1] * value[1] + value[2] * value[2]).sqrt();
    if !length.is_finite() {
        return None;
    }
    if length == 0.0 {
        return Some([0.0, 0.0, 0.0]);
    }
    Some([value[0] / length, value[1] / length, value[2] / length])
}

fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn expand_model(
    ctx: &Context<'_>,
    nodes: &[NodeData],
    meshes: &[MeshData],
    roots: &[usize],
) -> Result<(ModelGeometry, Vec<GlbMarker>), PackError> {
    let visits = collect_visits(ctx, nodes, roots)?;
    let mut mesh_marker = vec![false; meshes.len()];
    let mut mesh_render = vec![false; meshes.len()];
    let mut geometry = ModelGeometry::default();
    let mut markers = Vec::new();
    for visit in &visits {
        let data = &nodes[visit.node];
        let roles = node_roles(ctx, visit.node, data)?;
        if !roles.is_empty() {
            if !data.children.is_empty() {
                return Err(ctx.err(
                    data.offset,
                    format!("port marker node {} must not have child nodes", visit.node),
                ));
            }
            let Some(mesh_index) = data.mesh else {
                return Err(ctx.err(
                    data.offset,
                    format!("port marker node {} does not reference a mesh", visit.node),
                ));
            };
            let mesh = &meshes[mesh_index];
            if mesh.primitives.len() != 1 {
                return Err(ctx.err(
                    data.offset,
                    format!("port marker mesh {mesh_index} must contain exactly one primitive"),
                ));
            }
            let primitive = &mesh.primitives[0];
            if primitive.mode != PrimitiveMode::LineStrip {
                return Err(ctx.err(
                    data.offset,
                    format!("port marker mesh {mesh_index} must have a LINE_STRIP primitive"),
                ));
            }
            let local: Vec<[f32; 3]> = match &primitive.indices {
                Some(indices) => indices
                    .iter()
                    .map(|index| primitive.positions[*index as usize])
                    .collect(),
                None => primitive.positions.clone(),
            };
            if local.len() != 3 {
                return Err(ctx.err(
                    data.offset,
                    format!("port marker mesh {mesh_index} must expand to exactly three vertices"),
                ));
            }
            let mut points = [[0.0f64; 3]; 3];
            for (slot, vertex) in local.iter().enumerate() {
                let point = axial_point(visit.world.transform_point(*vertex));
                if point.iter().any(|value| !value.is_finite()) {
                    return Err(ctx.err(
                        data.offset,
                        format!("port marker node {} has a non-finite position", visit.node),
                    ));
                }
                points[slot] = point;
            }
            let direction = normalize(sub3(points[2], points[1])).ok_or_else(|| {
                ctx.err(
                    data.offset,
                    format!("port marker node {} has a non-finite direction", visit.node),
                )
            })?;
            let normal = normalize(sub3(points[1], points[0])).ok_or_else(|| {
                ctx.err(
                    data.offset,
                    format!("port marker node {} has a non-finite normal", visit.node),
                )
            })?;
            if normal == [0.0, 0.0, 0.0] {
                return Err(ctx.err(
                    data.offset,
                    format!(
                        "port marker node {} has a zero-length normal segment",
                        visit.node
                    ),
                ));
            }
            let to_f32 = |value: [f64; 3]| -> Result<[f32; 3], PackError> {
                let converted = [value[0] as f32, value[1] as f32, value[2] as f32];
                if converted.iter().any(|component| !component.is_finite()) {
                    Err(ctx.err(
                        data.offset,
                        format!("port marker node {} has a non-finite value", visit.node),
                    ))
                } else {
                    Ok(converted)
                }
            };
            markers.push(GlbMarker {
                location: json_location(ctx, data.offset),
                position: to_f32(points[2])?,
                normal: to_f32(normal)?,
                direction: to_f32(direction)?,
                roles,
            });
            mesh_marker[mesh_index] = true;
            continue;
        }
        if let Some(mesh_index) = data.mesh {
            mesh_render[mesh_index] = true;
            let mesh = &meshes[mesh_index];
            for primitive in &mesh.primitives {
                if primitive.mode == PrimitiveMode::LineStrip {
                    return Err(ctx.err(
                        data.offset,
                        format!(
                            "node {} references LINE_STRIP mesh {mesh_index}; LINE_STRIP is only allowed in port marker meshes",
                            visit.node
                        ),
                    ));
                }
                append_primitive(&mut geometry, primitive, &visit.world, ctx, data.offset)?;
            }
        }
    }
    for (index, mesh) in meshes.iter().enumerate() {
        if mesh_marker[index] && mesh_render[index] {
            return Err(ctx.err(
                mesh.offset,
                format!(
                    "mesh {index} is used by both port marker nodes and ordinary rendering nodes"
                ),
            ));
        }
    }
    Ok((geometry, markers))
}

fn validate_roles(ctx: &Context<'_>, markers: &[GlbMarker]) -> Result<(), PackError> {
    let mut in_count = 0usize;
    let mut out_count = 0usize;
    for role in [GlbRole::Port, GlbRole::WaypointIn, GlbRole::WaypointOut] {
        let mut seen: std::collections::BTreeMap<u32, &Location> =
            std::collections::BTreeMap::new();
        for marker in markers {
            for (assigned_role, index) in &marker.roles {
                if *assigned_role != role {
                    continue;
                }
                if let Some(previous) = seen.insert(*index, &marker.location) {
                    let _ = previous;
                    return Err(PackError::new(format!(
                        "duplicate {} role index {index}",
                        role_key(role)
                    ))
                    .at(marker.location.clone()));
                }
            }
        }
        for (expected, (index, location)) in seen.iter().enumerate() {
            if *index as usize != expected {
                return Err(PackError::new(format!(
                    "{} role indices must be contiguous from 0; expected {expected}, found {index}",
                    role_key(role)
                ))
                .at((*location).clone()));
            }
        }
        match role {
            GlbRole::WaypointIn => in_count = seen.len(),
            GlbRole::WaypointOut => out_count = seen.len(),
            GlbRole::Port => {}
        }
    }
    if in_count != out_count {
        let location = markers
            .first()
            .map(|marker| marker.location.clone())
            .or_else(|| {
                Some(Location {
                    file: Box::from(ctx.path),
                    line: 1,
                    column: 1,
                })
            })
            .expect("location");
        return Err(PackError::new(format!(
            "waypoint_in and waypoint_out roles must have the same count ({in_count} vs {out_count})"
        ))
        .at(location));
    }
    Ok(())
}

fn append_primitive(
    geometry: &mut ModelGeometry,
    primitive: &PrimitiveData,
    world: &Mat4,
    ctx: &Context<'_>,
    node_offset: usize,
) -> Result<(), PackError> {
    if primitive.positions.is_empty() {
        return Ok(());
    }
    let sequence_count = primitive
        .indices
        .as_ref()
        .map_or(primitive.positions.len(), |indices| indices.len());
    if sequence_count == 0 {
        return Ok(());
    }
    let mut transformed = Vec::with_capacity(primitive.positions.len());
    for &position in &primitive.positions {
        let world_point = world.transform_point(position);
        let x = world_point[0] as f32;
        let y = -world_point[2] as f32;
        let z = world_point[1] as f32;
        if !x.is_finite() || !y.is_finite() || !z.is_finite() {
            return Err(ctx.err(
                node_offset,
                "transformed geometry contains a non-finite coordinate",
            ));
        }
        transformed.push([x, y, z]);
    }
    match primitive.mode {
        PrimitiveMode::Triangles => {
            if let Some(indices) = &primitive.indices {
                for triangle in indices.chunks_exact(3) {
                    geometry.triangles.push(Triangle {
                        corners: [
                            transformed[triangle[0] as usize],
                            transformed[triangle[1] as usize],
                            transformed[triangle[2] as usize],
                        ],
                        color: primitive.color,
                    });
                }
            } else {
                for corners in transformed.chunks_exact(3) {
                    geometry.triangles.push(Triangle {
                        corners: [corners[0], corners[1], corners[2]],
                        color: primitive.color,
                    });
                }
            }
        }
        PrimitiveMode::Lines => {
            if let Some(indices) = &primitive.indices {
                for pair in indices.chunks_exact(2) {
                    geometry.lines.push(LineSegment {
                        from: transformed[pair[0] as usize],
                        to: transformed[pair[1] as usize],
                        color: primitive.color,
                    });
                }
            } else {
                for pair in transformed.chunks_exact(2) {
                    geometry.lines.push(LineSegment {
                        from: pair[0],
                        to: pair[1],
                        color: primitive.color,
                    });
                }
            }
        }
        PrimitiveMode::LineStrip => {
            return Err(ctx.err(
                node_offset,
                "LINE_STRIP primitives are only allowed in port marker meshes",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::parse_model_geometry;
    use crate::asset::ResourceAsset;
    use crate::error::PackError;
    use crate::geometry::ModelGeometry;
    use ccineud_util::math::Rgba;

    const JSON_CHUNK: u32 = 0x4E4F534A;
    const BIN_CHUNK: u32 = 0x004E4942;
    const PATH: &str = "models/test.glb";

    const PRIMITIVE: &str = r#"{"attributes": {"POSITION": 0}}"#;
    const ACCESSOR: &str =
        r#"{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}"#;
    const BUFFER: &str = r#"{"byteLength": 36}"#;
    const BUFFER_VIEW: &str = r#"{"buffer": 0, "byteOffset": 0, "byteLength": 36}"#;
    const MESH: &str = r#"{"primitives": [{"attributes": {"POSITION": 0}}]}"#;
    const NODE: &str = r#"{"mesh": 0}"#;
    const SCENE: &str = r#"{"nodes": [0]}"#;

    const TRIANGLE_JSON: &str = r#"{
  "asset": {"version": "2.0"},
  "buffers": [{"byteLength": 36}],
  "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}],
  "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}],
  "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
  "nodes": [{"mesh": 0}],
  "scenes": [{"nodes": [0]}],
  "scene": 0
}"#;

    fn pad_to_four(data: &mut Vec<u8>, pad: u8) {
        while data.len() % 4 != 0 {
            data.push(pad);
        }
    }

    fn glb_chunks(chunks: &[(u32, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        for (chunk_type, data) in chunks {
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&chunk_type.to_le_bytes());
            out.extend_from_slice(data);
        }
        let length = out.len() as u32;
        out[8..12].copy_from_slice(&length.to_le_bytes());
        out
    }

    fn glb(json: &str, bin: &[u8]) -> Vec<u8> {
        let mut json_bytes = json.as_bytes().to_vec();
        pad_to_four(&mut json_bytes, b' ');
        if bin.is_empty() {
            return glb_chunks(&[(JSON_CHUNK, &json_bytes)]);
        }
        let mut bin_bytes = bin.to_vec();
        pad_to_four(&mut bin_bytes, 0);
        glb_chunks(&[(JSON_CHUNK, &json_bytes), (BIN_CHUNK, &bin_bytes)])
    }

    fn push_f32(bin: &mut Vec<u8>, values: &[f32]) {
        for value in values {
            bin.extend_from_slice(&value.to_le_bytes());
        }
    }

    fn push_u16(bin: &mut Vec<u8>, values: &[u16]) {
        for value in values {
            bin.extend_from_slice(&value.to_le_bytes());
        }
    }

    fn push_u32(bin: &mut Vec<u8>, values: &[u32]) {
        for value in values {
            bin.extend_from_slice(&value.to_le_bytes());
        }
    }

    fn triangle_bin() -> Vec<u8> {
        let mut bin = Vec::new();
        push_f32(&mut bin, &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        bin
    }

    fn parse(bytes: &[u8]) -> ModelGeometry {
        parse_model_geometry(bytes, PATH).expect("GLB should parse")
    }

    fn expect_error(bytes: &[u8], path: &str) -> PackError {
        match parse_model_geometry(bytes, path) {
            Ok(geometry) => panic!("expected an error, parsed {geometry:?}"),
            Err(error) => error,
        }
    }

    fn assert_has_path(error: &PackError, path: &str) {
        let location = error
            .location
            .as_ref()
            .expect("error should carry a location");
        assert_eq!(location.file.as_ref(), path);
        assert!(location.line >= 1);
        assert!(location.column >= 1);
    }

    fn assert_error_contains(error: &PackError, needle: &str) {
        assert!(
            error.message.contains(needle),
            "message {:?} does not contain {:?}",
            error.message,
            needle
        );
    }

    fn assert_close(actual: [f32; 3], expected: [f32; 3]) {
        for index in 0..3 {
            assert!(
                (actual[index] - expected[index]).abs() < 1e-5,
                "coordinate {actual:?} differs from {expected:?}"
            );
        }
    }

    #[test]
    fn resource_asset_uses_glb_extension() {
        assert_eq!(<ModelGeometry as ResourceAsset>::EXTENSION, ".glb");
        let (geometry, _) = <ModelGeometry as ResourceAsset>::parse_asset(
            &glb(TRIANGLE_JSON, &triangle_bin()),
            PATH,
        )
        .unwrap();
        assert_eq!(geometry.triangles.len(), 1);
    }

    #[test]
    fn non_indexed_triangle_is_translated_and_converted_to_z_up() {
        let json = TRIANGLE_JSON.replace(NODE, r#"{"mesh": 0, "translation": [1, 2, 3]}"#);
        let geometry = parse(&glb(&json, &triangle_bin()));
        assert_eq!(geometry.lines.len(), 0);
        assert_eq!(geometry.triangles.len(), 1);
        assert_eq!(geometry.triangles[0].color, Rgba::WHITE);
        let corners = geometry.triangles[0].corners;
        assert_close(corners[0], [1.0, -3.0, 2.0]);
        assert_close(corners[1], [2.0, -3.0, 2.0]);
        assert_close(corners[2], [1.0, -3.0, 3.0]);
    }

    #[test]
    fn indexed_triangle_reads_material_colour_and_ignores_extras() {
        let json = r#"{
  "asset": {"version": "2.0"},
  "extras": {"name": "must not be read as model metadata"},
  "buffers": [{"byteLength": 60}],
  "bufferViews": [
    {"buffer": 0, "byteOffset": 0, "byteLength": 48},
    {"buffer": 0, "byteOffset": 48, "byteLength": 12}
  ],
  "accessors": [
    {"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3"},
    {"bufferView": 1, "componentType": 5123, "count": 6, "type": "SCALAR"}
  ],
  "materials": [
    {"extras": {"name": "ignored"}, "pbrMetallicRoughness": {"baseColorFactor": [0.5, 0.25, 0.0, 0.5]}}
  ],
  "meshes": [
    {"extras": {"name": "ignored"}, "primitives": [
      {"attributes": {"POSITION": 0, "NORMAL": 1}, "indices": 1, "material": 0}
    ]}
  ],
  "nodes": [{"mesh": 0, "extras": {"ignored": true}}],
  "scenes": [{"nodes": [0]}],
  "scene": 0
}"#;
        let mut bin = Vec::new();
        push_f32(
            &mut bin,
            &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0],
        );
        push_u16(&mut bin, &[0, 1, 2, 0, 2, 3]);
        let geometry = parse(&glb(json, &bin));
        assert_eq!(geometry.triangles.len(), 2);
        assert_eq!(geometry.lines.len(), 0);
        let color = Rgba {
            r: 188,
            g: 137,
            b: 0,
            a: 128,
        };
        assert_eq!(geometry.triangles[0].color, color);
        assert_eq!(geometry.triangles[1].color, color);
        assert_eq!(
            geometry.triangles[0].corners,
            [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0]]
        );
        assert_eq!(
            geometry.triangles[1].corners,
            [[0.0, 0.0, 0.0], [1.0, 0.0, 1.0], [0.0, 0.0, 1.0]]
        );
    }

    #[test]
    fn indexed_lines_use_u8_indices_and_default_white() {
        let json = r#"{
  "asset": {"version": "2.0"},
  "buffers": [{"byteLength": 40}],
  "bufferViews": [
    {"buffer": 0, "byteOffset": 0, "byteLength": 36},
    {"buffer": 0, "byteOffset": 36, "byteLength": 4}
  ],
  "accessors": [
    {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"},
    {"bufferView": 1, "componentType": 5121, "count": 4, "type": "SCALAR"}
  ],
  "meshes": [{"primitives": [
    {"attributes": {"POSITION": 0}, "indices": 1, "mode": 1}
  ]}],
  "nodes": [{"mesh": 0}],
  "scenes": [{"nodes": [0]}],
  "scene": 0
}"#;
        let mut bin = Vec::new();
        push_f32(&mut bin, &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 2.0, 0.0, 0.0]);
        bin.extend_from_slice(&[0, 1, 2, 0]);
        let geometry = parse(&glb(json, &bin));
        assert_eq!(geometry.triangles.len(), 0);
        assert_eq!(geometry.lines.len(), 2);
        assert_eq!(geometry.lines[0].color, Rgba::WHITE);
        assert_eq!(geometry.lines[0].from, [0.0, 0.0, 0.0]);
        assert_eq!(geometry.lines[0].to, [1.0, 0.0, 0.0]);
        assert_eq!(geometry.lines[1].from, [2.0, 0.0, 0.0]);
        assert_eq!(geometry.lines[1].to, [0.0, 0.0, 0.0]);
    }

    #[test]
    fn non_indexed_lines_are_converted_to_z_up() {
        let json = r#"{
  "asset": {"version": "2.0"},
  "buffers": [{"byteLength": 48}],
  "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 48}],
  "accessors": [{"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3"}],
  "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "mode": 1}]}],
  "nodes": [{"mesh": 0}],
  "scenes": [{"nodes": [0]}],
  "scene": 0
}"#;
        let mut bin = Vec::new();
        push_f32(
            &mut bin,
            &[0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 2.0, 0.0, 0.0, 2.0, 1.0, 0.0],
        );
        let geometry = parse(&glb(json, &bin));
        assert_eq!(geometry.triangles.len(), 0);
        assert_eq!(geometry.lines.len(), 2);
        assert_eq!(geometry.lines[0].from, [0.0, 0.0, 0.0]);
        assert_eq!(geometry.lines[0].to, [0.0, 0.0, 1.0]);
        assert_eq!(geometry.lines[1].from, [2.0, 0.0, 0.0]);
        assert_eq!(geometry.lines[1].to, [2.0, 0.0, 1.0]);
    }

    #[test]
    fn node_trs_and_matrix_produce_the_same_world_geometry() {
        let json = r#"{
  "asset": {"version": "2.0"},
  "buffers": [{"byteLength": 36}],
  "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}],
  "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}],
  "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
  "nodes": [
    {
      "mesh": 0,
      "translation": [1, 2, 3],
      "rotation": [0, 0, 0.7071067811865476, 0.7071067811865476],
      "scale": [2, 2, 2]
    },
    {
      "mesh": 0,
      "matrix": [0, 2, 0, 0, -2, 0, 0, 0, 0, 0, 2, 0, 1, 2, 3, 1]
    }
  ],
  "scenes": [{"nodes": [0, 1]}],
  "scene": 0
}"#;
        let geometry = parse(&glb(json, &triangle_bin()));
        assert_eq!(geometry.triangles.len(), 2);
        let expected = [[1.0, -3.0, 2.0], [1.0, -3.0, 4.0], [-1.0, -3.0, 2.0]];
        for triangle in &geometry.triangles {
            for (corner, expected_corner) in triangle.corners.iter().zip(expected.iter()) {
                assert_close(*corner, *expected_corner);
            }
        }
        assert_eq!(geometry.triangles[0].color, Rgba::WHITE);
    }

    #[test]
    fn default_scene_selects_its_nodes() {
        let json = TRIANGLE_JSON
            .replace(
                r#""nodes": [{"mesh": 0}]"#,
                r#""nodes": [{"mesh": 0}, {"mesh": 0, "translation": [10, 0, 0]}]"#,
            )
            .replace(
                r#""scenes": [{"nodes": [0]}]"#,
                r#""scenes": [{"nodes": [0]}, {"nodes": [1]}]"#,
            )
            .replace(r#""scene": 0"#, r#""scene": 1"#);
        let geometry = parse(&glb(&json, &triangle_bin()));
        assert_eq!(geometry.triangles.len(), 1);
        assert_eq!(geometry.triangles[0].corners[0], [10.0, 0.0, 0.0]);
        assert_eq!(geometry.triangles[0].corners[1], [11.0, 0.0, 0.0]);
        assert_eq!(geometry.triangles[0].corners[2], [10.0, 0.0, 1.0]);
    }

    #[test]
    fn nested_node_transforms_compose_from_parent_to_child() {
        let json = TRIANGLE_JSON.replace(
            r#""nodes": [{"mesh": 0}]"#,
            r#""nodes": [{"children": [1], "translation": [1, 2, 3]}, {"mesh": 0, "scale": [2, 2, 2]}]"#,
        );
        let geometry = parse(&glb(&json, &triangle_bin()));
        assert_eq!(geometry.triangles.len(), 1);
        let corners = geometry.triangles[0].corners;
        assert_close(corners[0], [1.0, -3.0, 2.0]);
        assert_close(corners[1], [3.0, -3.0, 2.0]);
        assert_close(corners[2], [1.0, -3.0, 4.0]);
    }

    #[test]
    fn legal_byte_stride_is_respected() {
        let json = r#"{
  "asset": {"version": "2.0"},
  "buffers": [{"byteLength": 48}],
  "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 48, "byteStride": 16}],
  "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}],
  "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
  "nodes": [{"mesh": 0}],
  "scenes": [{"nodes": [0]}],
  "scene": 0
}"#;
        let mut bin = Vec::new();
        for x in [0.0f32, 1.0, 2.0] {
            push_f32(&mut bin, &[x, 0.0, 0.0, 12345.0]);
        }
        let geometry = parse(&glb(json, &bin));
        assert_eq!(geometry.triangles.len(), 1);
        assert_eq!(
            geometry.triangles[0].corners,
            [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]]
        );
    }

    #[test]
    fn material_clamps_base_colour_channels() {
        let json = TRIANGLE_JSON.replace(
            r#""meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}]"#,
            r#""materials": [{"pbrMetallicRoughness": {"baseColorFactor": [2.0, -1.0, 0.5, 2.0]}}],
  "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "material": 0}]}]"#,
        );
        let geometry = parse(&glb(&json, &triangle_bin()));
        assert_eq!(
            geometry.triangles[0].color,
            Rgba {
                r: 255,
                g: 0,
                b: 188,
                a: 255,
            }
        );
    }

    #[test]
    fn rejects_malformed_glb_container() {
        let bin = triangle_bin();
        let valid = glb(TRIANGLE_JSON, &bin);
        let path = "broken/container.glb";

        let mut bad = valid.clone();
        bad[0] = b'x';
        let error = expect_error(&bad, path);
        assert_has_path(&error, path);
        assert!(error.message.contains("offset"));

        let mut bad = valid.clone();
        bad[4] = 3;
        let error = expect_error(&bad, path);
        assert!(error.message.contains("version"));
        assert!(error.message.contains("offset"));

        let mut bad = valid.clone();
        bad.push(0);
        let error = expect_error(&bad, path);
        assert!(error.message.contains("length"));

        let mut bad = valid.clone();
        let wrong = (valid.len() as u32 - 4).to_le_bytes();
        bad[8..12].copy_from_slice(&wrong);
        let error = expect_error(&bad, path);
        assert!(error.message.contains("length"));

        let mut bad = valid.clone();
        bad[16..20].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        let error = expect_error(&bad, path);
        assert!(error.message.contains("chunk type"));
        assert!(error.message.contains("offset"));

        let mut bad = valid.clone();
        bad[12..16].copy_from_slice(&1u32.to_le_bytes());
        let error = expect_error(&bad, path);
        assert!(error.message.contains("aligned"));
        assert!(error.message.contains("offset"));

        let duplicate_json = glb_chunks(&[(JSON_CHUNK, b"{}  "), (JSON_CHUNK, b"{}  ")]);
        let error = expect_error(&duplicate_json, path);
        assert!(error.message.contains("duplicate"));
        assert!(error.message.contains("offset"));

        let bin_first = glb_chunks(&[(BIN_CHUNK, &[0, 0, 0, 0]), (JSON_CHUNK, b"{}  ")]);
        let error = expect_error(&bin_first, path);
        assert!(error.message.contains("first"));

        let no_json = glb_chunks(&[(BIN_CHUNK, &[0, 0, 0, 0])]);
        let error = expect_error(&no_json, path);
        assert!(error.message.contains("no JSON chunk"));
    }

    #[test]
    fn json_errors_carry_line_and_column() {
        let bin = triangle_bin();
        let path = "broken/json.glb";
        let error = expect_error(
            &glb(
                "{\n  \"asset\": {\"version\": \"2.0\"},\n  \"buffers\": [1,]\n}",
                &bin,
            ),
            path,
        );
        assert_has_path(&error, path);
        let location = error.location.as_ref().unwrap();
        assert_eq!(location.line, 3);
        assert_error_contains(&error, "trailing comma");

        let error = expect_error(&glb("{\"scene\": 0} trailing", &bin), path);
        assert_error_contains(&error, "trailing characters");
        assert_has_path(&error, path);

        let error = expect_error(&glb("{\"a\": 1, \"a\": 2}", &bin), path);
        assert_error_contains(&error, "duplicate");

        let invalid_utf8 = glb_chunks(&[(JSON_CHUNK, &[b'{', 0xff, b'}', b' '])]);
        let error = expect_error(&invalid_utf8, path);
        assert_has_path(&error, path);
        assert!(error.message.contains("UTF-8"));
    }

    #[test]
    fn rejects_external_buffer_uri_but_accepts_null_uri() {
        let path = "models/uri.glb";
        let uri_json = TRIANGLE_JSON.replace(BUFFER, r#"{"byteLength": 36, "uri": "model.bin"}"#);
        let error = expect_error(&glb(&uri_json, &triangle_bin()), path);
        assert_has_path(&error, path);
        assert_error_contains(&error, "external URI");

        let null_uri_json = TRIANGLE_JSON.replace(BUFFER, r#"{"byteLength": 36, "uri": null}"#);
        assert!(parse_model_geometry(&glb(&null_uri_json, &triangle_bin()), path).is_ok());
    }

    #[test]
    fn rejects_extensions() {
        let bin = triangle_bin();
        let path = "models/extensions.glb";

        let required = TRIANGLE_JSON.replace(
            r#""asset": {"version": "2.0"},"#,
            r#""asset": {"version": "2.0"},
  "extensionsRequired": ["KHR_draco_mesh_compression"],"#,
        );
        let error = expect_error(&glb(&required, &bin), path);
        assert_has_path(&error, path);
        assert_error_contains(&error, "required extension");

        let compression = TRIANGLE_JSON.replace(
            r#""asset": {"version": "2.0"},"#,
            r#""asset": {"version": "2.0"},
  "extensionsUsed": ["EXT_meshopt_compression"],"#,
        );
        let error = expect_error(&glb(&compression, &bin), path);
        assert_error_contains(&error, "compression extension");

        let unused_optional = TRIANGLE_JSON.replace(
            r#""asset": {"version": "2.0"},"#,
            r#""asset": {"version": "2.0"},
  "extensionsUsed": ["KHR_materials_unlit"],"#,
        );
        assert!(parse_model_geometry(&glb(&unused_optional, &bin), path).is_ok());

        let primitive_extension = TRIANGLE_JSON.replace(
            PRIMITIVE,
            r#"{"attributes": {"POSITION": 0}, "extensions": {"KHR_draco_mesh_compression": {}}}"#,
        );
        let error = expect_error(&glb(&primitive_extension, &bin), path);
        assert_error_contains(&error, "extension");

        let buffer_view_extension = TRIANGLE_JSON.replace(
            BUFFER_VIEW,
            r#"{"buffer": 0, "byteOffset": 0, "byteLength": 36, "extensions": {"EXT_meshopt_compression": {}}}"#,
        );
        let error = expect_error(&glb(&buffer_view_extension, &bin), path);
        assert_error_contains(&error, "extension");

        let accessor_extension = TRIANGLE_JSON.replace(
            ACCESSOR,
            r#"{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "extensions": {}}"#,
        );
        let error = expect_error(&glb(&accessor_extension, &bin), path);
        assert_error_contains(&error, "extension");

        let material_extension = TRIANGLE_JSON.replace(
            r#""meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}]"#,
            r#""materials": [{"extensions": {"KHR_materials_unlit": {}}}],
  "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "material": 0}]}]"#,
        );
        let error = expect_error(&glb(&material_extension, &bin), path);
        assert_error_contains(&error, "extension");

        let node_extension = TRIANGLE_JSON.replace(
            NODE,
            r#"{"mesh": 0, "extensions": {"KHR_lights_punctual": {}}}"#,
        );
        let error = expect_error(&glb(&node_extension, &bin), path);
        assert_error_contains(&error, "extension");
    }

    #[test]
    fn rejects_skinning_and_morph_targets() {
        let bin = triangle_bin();
        let path = "models/unsupported.glb";

        let skin = TRIANGLE_JSON.replace(NODE, r#"{"mesh": 0, "skin": 0}"#);
        let error = expect_error(&glb(&skin, &bin), path);
        assert_has_path(&error, path);
        assert_error_contains(&error, "skinning");

        let node_weights = TRIANGLE_JSON.replace(NODE, r#"{"mesh": 0, "weights": [1.0]}"#);
        let error = expect_error(&glb(&node_weights, &bin), path);
        assert_error_contains(&error, "morph");

        let targets = TRIANGLE_JSON.replace(
            PRIMITIVE,
            r#"{"attributes": {"POSITION": 0}, "targets": [{"POSITION": 0}]}"#,
        );
        let error = expect_error(&glb(&targets, &bin), path);
        assert_error_contains(&error, "morph");

        let mesh_weights = TRIANGLE_JSON.replace(
            MESH,
            r#"{"primitives": [{"attributes": {"POSITION": 0}}], "weights": [1.0]}"#,
        );
        let error = expect_error(&glb(&mesh_weights, &bin), path);
        assert_error_contains(&error, "morph");
    }

    #[test]
    fn rejects_invalid_primitives_and_accessors() {
        let bin = triangle_bin();
        let path = "models/invalid.glb";

        let mode =
            TRIANGLE_JSON.replace(PRIMITIVE, r#"{"attributes": {"POSITION": 0}, "mode": 0}"#);
        let error = expect_error(&glb(&mode, &bin), path);
        assert_has_path(&error, path);
        assert_error_contains(&error, "unsupported mode");

        let odd_lines =
            TRIANGLE_JSON.replace(PRIMITIVE, r#"{"attributes": {"POSITION": 0}, "mode": 1}"#);
        let error = expect_error(&glb(&odd_lines, &bin), path);
        assert_error_contains(&error, "LINES");

        let missing_position = TRIANGLE_JSON.replace(r#"{"POSITION": 0}"#, r#"{"NORMAL": 0}"#);
        let error = expect_error(&glb(&missing_position, &bin), path);
        assert_error_contains(&error, "POSITION");

        let sparse = TRIANGLE_JSON.replace(
            ACCESSOR,
            r#"{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "sparse": {}}"#,
        );
        let error = expect_error(&glb(&sparse, &bin), path);
        assert_error_contains(&error, "sparse");

        let missing_view = TRIANGLE_JSON.replace(
            ACCESSOR,
            r#"{"componentType": 5126, "count": 3, "type": "VEC3"}"#,
        );
        let error = expect_error(&glb(&missing_view, &bin), path);
        assert_error_contains(&error, "sparse");

        let normalized = TRIANGLE_JSON.replace(
            ACCESSOR,
            r#"{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "normalized": true}"#,
        );
        let error = expect_error(&glb(&normalized, &bin), path);
        assert_error_contains(&error, "normalized");

        let out_of_bounds = TRIANGLE_JSON.replace(r#""count": 3"#, r#""count": 4"#);
        let error = expect_error(&glb(&out_of_bounds, &bin), path);
        assert_error_contains(&error, "bufferView bounds");

        let bad_stride = TRIANGLE_JSON.replace(
            BUFFER_VIEW,
            r#"{"buffer": 0, "byteOffset": 0, "byteLength": 36, "byteStride": 2}"#,
        );
        let error = expect_error(&glb(&bad_stride, &bin), path);
        assert_error_contains(&error, "byteStride");

        let bad_position_type = TRIANGLE_JSON.replace(
            ACCESSOR,
            r#"{"bufferView": 0, "componentType": 5123, "count": 3, "type": "VEC3"}"#,
        );
        let error = expect_error(&glb(&bad_position_type, &bin), path);
        assert_error_contains(&error, "VEC3 FLOAT");
    }

    #[test]
    fn rejects_out_of_range_indices_and_references() {
        let path = "models/ranges.glb";
        let json = r#"{
  "asset": {"version": "2.0"},
  "buffers": [{"byteLength": 48}],
  "bufferViews": [
    {"buffer": 0, "byteOffset": 0, "byteLength": 36},
    {"buffer": 0, "byteOffset": 36, "byteLength": 12}
  ],
  "accessors": [
    {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"},
    {"bufferView": 1, "componentType": 5125, "count": 3, "type": "SCALAR"}
  ],
  "meshes": [{"primitives": [
    {"attributes": {"POSITION": 0}, "indices": 1}
  ]}],
  "nodes": [{"mesh": 0}],
  "scenes": [{"nodes": [0]}],
  "scene": 0
}"#;
        let mut bin = triangle_bin();
        push_u32(&mut bin, &[0, 1, 3]);
        let error = expect_error(&glb(json, &bin), path);
        assert_has_path(&error, path);
        assert_error_contains(&error, "out of range");

        let bin = triangle_bin();
        let bad_child = TRIANGLE_JSON.replace(NODE, r#"{"mesh": 0, "children": [5]}"#);
        let error = expect_error(&glb(&bad_child, &bin), path);
        assert_error_contains(&error, "out of range");

        let bad_scene_node = TRIANGLE_JSON.replace(SCENE, r#"{"nodes": [5]}"#);
        let error = expect_error(&glb(&bad_scene_node, &bin), path);
        assert_error_contains(&error, "out of range");

        let bad_scene = TRIANGLE_JSON.replace(r#""scene": 0"#, r#""scene": 2"#);
        let error = expect_error(&glb(&bad_scene, &bin), path);
        assert_has_path(&error, path);
        assert_error_contains(&error, "default scene");

        let bad_mesh = TRIANGLE_JSON.replace(NODE, r#"{"mesh": 3}"#);
        let error = expect_error(&glb(&bad_mesh, &bin), path);
        assert_error_contains(&error, "out of range");
    }

    #[test]
    fn rejects_cycles_missing_scene_and_non_finite_transforms() {
        let bin = triangle_bin();
        let path = "models/structure.glb";

        let cycle = TRIANGLE_JSON.replace(
            r#""nodes": [{"mesh": 0}]"#,
            r#""nodes": [{"mesh": 0, "children": [1]}, {"children": [0]}]"#,
        );
        let error = expect_error(&glb(&cycle, &bin), path);
        assert_has_path(&error, path);
        assert_error_contains(&error, "cycle");

        let missing_scene = TRIANGLE_JSON.replace(r#""scene": 0"#, r#""extras": {}"#);
        let error = expect_error(&glb(&missing_scene, &bin), path);
        assert_has_path(&error, path);
        assert_error_contains(&error, "missing default scene");

        let both_transforms = TRIANGLE_JSON.replace(
            NODE,
            r#"{"mesh": 0, "translation": [0, 0, 0], "matrix": [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]}"#,
        );
        let error = expect_error(&glb(&both_transforms, &bin), path);
        assert_error_contains(&error, "both");

        let zero_rotation = TRIANGLE_JSON.replace(NODE, r#"{"mesh": 0, "rotation": [0, 0, 0, 0]}"#);
        let error = expect_error(&glb(&zero_rotation, &bin), path);
        assert_error_contains(&error, "rotation");

        let huge_translation =
            TRIANGLE_JSON.replace(NODE, r#"{"mesh": 0, "translation": [1e308, 0, 0]}"#);
        let error = expect_error(&glb(&huge_translation, &bin), path);
        assert_has_path(&error, path);
        assert_error_contains(&error, "non-finite");

        let mut non_finite_position = Vec::new();
        push_f32(
            &mut non_finite_position,
            &[f32::NAN, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        );
        let error = expect_error(&glb(TRIANGLE_JSON, &non_finite_position), path);
        assert_has_path(&error, path);
        assert_error_contains(&error, "non-finite");
    }

    #[test]
    fn marker_nodes_derive_ports_and_default_scene_params_stay_raw() {
        use super::parse_glb_annotation;

        let json = r#"{
  "asset": {"version": "2.0"},
  "buffers": [{"byteLength": 36}],
  "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}],
  "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}],
  "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "mode": 3}]}],
  "nodes": [{"mesh": 0, "extras": {"port": 0}}],
  "scenes": [{"nodes": [0], "extras": {"params": [{"name": "closed", "typ": "bool"}]}}],
  "scene": 0
}"#;
        let mut bin = Vec::new();
        // Game points v0=(0,0,0), v1=(0,1,0), v2=(0,1,1); glTF (x, y, z) -> game (x, -z, y).
        push_f32(&mut bin, &[0.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 1.0, -1.0]);
        let (geometry, annotation) =
            parse_glb_annotation(&glb(json, &bin), PATH).expect("GLB parses");
        assert!(geometry.triangles.is_empty());
        assert!(geometry.lines.is_empty());
        assert_eq!(annotation.markers.len(), 1);
        let marker = &annotation.markers[0];
        assert_eq!(marker.position, [0.0, 1.0, 1.0]);
        assert_eq!(marker.normal, [0.0, 1.0, 0.0]);
        assert_eq!(marker.direction, [0.0, 0.0, 1.0]);
        assert_eq!(marker.roles.len(), 1);
        assert!(annotation.params.is_some());
    }

    #[test]
    fn marker_nodes_reject_missing_meshes_and_zero_normals() {
        use super::parse_glb_annotation;

        let missing = r#"{
  "asset": {"version": "2.0"},
  "nodes": [{"extras": {"port": 0}}],
  "scenes": [{"nodes": [0]}],
  "scene": 0
}"#;
        assert!(parse_glb_annotation(&glb(missing, &[]), PATH).is_err());
        let zero_normal = r#"{
  "asset": {"version": "2.0"},
  "buffers": [{"byteLength": 36}],
  "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}],
  "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}],
  "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "mode": 3}]}],
  "nodes": [{"mesh": 0, "extras": {"port": 0}}],
  "scenes": [{"nodes": [0]}],
  "scene": 0
}"#;
        let mut bin = Vec::new();
        push_f32(&mut bin, &[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        assert!(parse_glb_annotation(&glb(zero_normal, &bin), PATH).is_err());
    }
}
