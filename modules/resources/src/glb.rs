//! Read-only glTF 2.0 binary (GLB) parsing into full syntax, source-coordinate
//! geometry and file-relative positions.
//!
//! Only the subset representable by the generic geometry IR is accepted: a
//! single embedded buffer, dense accessors with standard positive component
//! types, flat base colours and triangle (`TRIANGLES`), line (`LINES`) and line
//! strip (`LINE_STRIP`) primitives. Primitive modes the IR cannot represent
//! (points, line loops, triangle strips and triangle fans) are rejected with
//! their file position.
//!
//! The result keeps the complete supported syntax: every scene with its full
//! `extras`, every node with its children, local transform, mesh reference and
//! full `extras`, and every mesh primitive with its mode, vertices, indices,
//! colour and position. Nodes are not traversed, the default scene is not
//! required and no world transform or axis conversion is applied; geometry is
//! emitted in source coordinates for every mesh.

use std::fmt;

use crate::error::SourceSpan;
use crate::geometry::{LineSegment, ModelGeometry, Triangle};
use ccineud_util::math::Rgba;

const GLB_MAGIC: &[u8; 4] = b"glTF";
const CHUNK_TYPE_JSON: u32 = 0x4E4F534A;
const CHUNK_TYPE_BIN: u32 = 0x004E4942;

/// Failure to parse one GLB file, with its position relative to that file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlbError {
    /// Human-readable explanation.
    pub message: Box<str>,
    /// Byte range of the offending input.
    pub span: SourceSpan,
}

impl fmt::Display for GlbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at byte offset {}", self.message, self.span.start)
    }
}

impl std::error::Error for GlbError {}

/// One raw JSON value with the file position of its syntax.
#[derive(Clone, Debug, PartialEq)]
pub struct RawJson {
    /// Byte range of the value.
    pub span: SourceSpan,
    /// Value payload.
    pub kind: RawJsonKind,
}

/// Payload of one [`RawJson`].
#[derive(Clone, Debug, PartialEq)]
pub enum RawJsonKind {
    /// `null`.
    Null,
    /// Boolean.
    Bool(bool),
    /// Finite JSON number.
    Number(f64),
    /// JSON string.
    String(Box<str>),
    /// JSON array.
    Array(Vec<RawJson>),
    /// JSON object with keys in source order.
    Object(Vec<RawJsonField>),
}

/// One key/value pair of a raw JSON object.
#[derive(Clone, Debug, PartialEq)]
pub struct RawJsonField {
    /// Key text.
    pub name: Box<str>,
    /// Byte range of the value.
    pub span: SourceSpan,
    /// Field value.
    pub value: RawJson,
}

/// One scene of a parsed GLB file.
#[derive(Clone, Debug, PartialEq)]
pub struct GlbScene {
    /// Root node indices of the scene, in source order.
    pub nodes: Vec<usize>,
    /// Complete `extras` value, when present.
    pub extras: Option<RawJson>,
    /// Byte range of the scene object.
    pub span: SourceSpan,
}

/// Local transform of one node, in source syntax.
#[derive(Clone, Debug, PartialEq)]
pub enum GlbTransform {
    /// Column-major 4x4 matrix.
    Matrix([f64; 16]),
    /// Translation, rotation quaternion and scale.
    Trs {
        /// Translation vector.
        translation: [f64; 3],
        /// Rotation quaternion in `(x, y, z, w)` order.
        rotation: [f64; 4],
        /// Scale vector.
        scale: [f64; 3],
    },
}

/// One node of a parsed GLB file.
#[derive(Clone, Debug, PartialEq)]
pub struct GlbNode {
    /// Referenced mesh index, when the node has a mesh.
    pub mesh: Option<usize>,
    /// Child node indices, in source order.
    pub children: Vec<usize>,
    /// Local transform of the node.
    pub transform: GlbTransform,
    /// Complete `extras` value, when present.
    pub extras: Option<RawJson>,
    /// Byte range of the node object.
    pub span: SourceSpan,
}

/// One mesh primitive after accessor expansion.
#[derive(Clone, Debug, PartialEq)]
pub struct GlbPrimitive {
    /// Primitive mode.
    pub mode: GlbPrimitiveMode,
    /// Source vertex positions.
    pub positions: Vec<[f32; 3]>,
    /// Index sequence, when present.
    pub indices: Option<Vec<u32>>,
    /// Flat primitive colour.
    pub color: Rgba,
    /// Byte range of the primitive object.
    pub span: SourceSpan,
}

/// Primitive mode representable by [`ModelGeometry`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum GlbPrimitiveMode {
    /// Independent triangles.
    Triangles,
    /// Independent line segments.
    Lines,
    /// A connected sequence of line segments.
    LineStrip,
}

/// One mesh of a parsed GLB file.
#[derive(Clone, Debug, PartialEq)]
pub struct GlbMesh {
    /// Primitives in source order.
    pub primitives: Vec<GlbPrimitive>,
    /// Byte range of the mesh object.
    pub span: SourceSpan,
}

/// One parsed GLB file: the complete supported syntax, its source-coordinate
/// geometry and file-relative positions.
#[derive(Clone, Debug, PartialEq)]
pub struct Glb {
    /// All scenes, in source order.
    pub scenes: Vec<GlbScene>,
    /// Index of the default scene (`scene`), when present.
    pub default_scene: Option<usize>,
    /// All nodes, in source order.
    pub nodes: Vec<GlbNode>,
    /// All meshes, in source order.
    pub meshes: Vec<GlbMesh>,
    /// Source-coordinate geometry of every mesh primitive.
    pub geometry: ModelGeometry,
}

/// Parses one GLB file from its bytes.
pub fn parse(bytes: &[u8]) -> Result<Glb, GlbError> {
    let container = parse_container(bytes)?;
    let json_text = decode_json_chunk(container.json, container.json_offset)?;
    let doc = parse_json(json_text, container.json_offset)?;
    let root = doc.root;
    let ctx = Context {
        base: container.json_offset,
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
    let (scenes, default_scene) = parse_scenes(&ctx, nodes.len())?;
    let geometry = source_geometry(&meshes);
    Ok(Glb {
        scenes,
        default_scene,
        nodes,
        meshes,
        geometry,
    })
}

struct Container<'a> {
    json: &'a [u8],
    bin: Option<&'a [u8]>,
    json_offset: usize,
}

fn binary_error(start: usize, length: usize, message: impl Into<Box<str>>) -> GlbError {
    GlbError {
        message: message.into(),
        span: SourceSpan { start, length },
    }
}

fn parse_container<'a>(bytes: &'a [u8]) -> Result<Container<'a>, GlbError> {
    if bytes.len() < 12 {
        return Err(binary_error(0, bytes.len(), "truncated GLB header"));
    }
    if &bytes[0..4] != GLB_MAGIC {
        return Err(binary_error(0, 4, "invalid GLB magic (expected `glTF`)"));
    }
    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if version != 2 {
        return Err(binary_error(
            4,
            4,
            format!("unsupported GLB version {version} (expected 2)"),
        ));
    }
    let declared_length = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if declared_length != bytes.len() {
        return Err(binary_error(
            8,
            4,
            format!(
                "GLB header length {declared_length} does not match file length {}",
                bytes.len()
            ),
        ));
    }
    let mut position = 12usize;
    let mut json: Option<&[u8]> = None;
    let mut bin: Option<&[u8]> = None;
    let mut json_offset = None;
    let mut first_chunk = true;
    while position < bytes.len() {
        if bytes.len() - position < 8 {
            return Err(binary_error(
                position,
                bytes.len() - position,
                "truncated GLB chunk header",
            ));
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
                chunk_header,
                4,
                format!("GLB chunk length {chunk_length} is not 4-byte aligned"),
            ));
        }
        let Some(data_end) = data_start.checked_add(chunk_length) else {
            return Err(binary_error(chunk_header, 8, "GLB chunk length overflows"));
        };
        if data_end > bytes.len() {
            return Err(binary_error(
                chunk_header,
                8,
                format!("GLB chunk of {chunk_length} bytes extends beyond the end of the file"),
            ));
        }
        match chunk_type {
            CHUNK_TYPE_JSON => {
                if json.is_some() {
                    return Err(binary_error(chunk_header + 4, 4, "duplicate JSON chunk"));
                }
                if !first_chunk {
                    return Err(binary_error(
                        chunk_header + 4,
                        4,
                        "the JSON chunk must be the first GLB chunk",
                    ));
                }
                json = Some(&bytes[data_start..data_end]);
                json_offset = Some(data_start);
            }
            CHUNK_TYPE_BIN => {
                if bin.is_some() {
                    return Err(binary_error(chunk_header + 4, 4, "duplicate BIN chunk"));
                }
                bin = Some(&bytes[data_start..data_end]);
            }
            other => {
                return Err(binary_error(
                    chunk_header + 4,
                    4,
                    format!("unknown GLB chunk type 0x{other:08X}"),
                ));
            }
        }
        first_chunk = false;
        position = data_end;
    }
    let Some(json) = json else {
        return Err(binary_error(
            12,
            bytes.len().saturating_sub(12),
            "GLB has no JSON chunk",
        ));
    };
    Ok(Container {
        json,
        bin,
        json_offset: json_offset.expect("the JSON chunk records its offset"),
    })
}

fn decode_json_chunk<'a>(chunk: &'a [u8], json_offset: usize) -> Result<&'a str, GlbError> {
    match std::str::from_utf8(chunk) {
        Ok(text) => Ok(text),
        Err(error) => {
            let valid = error.valid_up_to();
            Err(binary_error(
                json_offset + valid,
                1,
                "GLB JSON chunk is not valid UTF-8",
            ))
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
    end: usize,
}

enum JsonKind {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<usize>),
    Object(Vec<(String, usize)>),
}

fn json_error(base: usize, _text: &str, offset: usize, message: impl Into<Box<str>>) -> GlbError {
    GlbError {
        message: message.into(),
        span: SourceSpan {
            start: base + offset,
            length: 1,
        },
    }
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

fn parse_json(text: &str, base: usize) -> Result<JsonDoc, GlbError> {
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
                            base,
                            text,
                            position,
                            "internal JSON parser error: object value without key",
                        ));
                    };
                    if entries.iter().any(|(existing, _)| existing == &key) {
                        return Err(json_error(
                            base,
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
                            base,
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
                    base,
                    text,
                    position,
                    "unexpected end of JSON input",
                ));
            }
            parse_value(
                bytes,
                text,
                base,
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
                    base,
                    &mut position,
                    &mut nodes,
                    &mut stack,
                    &mut pending,
                )?;
            }
            ParseAction::ReadKey => {
                let key_offset = position;
                let key = parse_json_string(bytes, text, base, &mut position)?;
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
                        base,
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
                    end: position,
                });
                pending = Some(id);
            }
            ParseAction::CloseObject => {
                let Some(Frame::Object { start, entries, .. }) = stack.pop() else {
                    return Err(json_error(
                        base,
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
                    end: position,
                });
                pending = Some(id);
            }
            ParseAction::Fail(message) => {
                return Err(json_error(base, text, position, message));
            }
        }
    }
}

fn parse_value(
    bytes: &[u8],
    text: &str,
    base: usize,
    position: &mut usize,
    nodes: &mut Vec<JsonNode>,
    stack: &mut Vec<Frame>,
    pending: &mut Option<usize>,
) -> Result<(), GlbError> {
    if *position >= bytes.len() {
        return Err(json_error(
            base,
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
            let value = parse_json_string(bytes, text, base, position)?;
            let id = nodes.len();
            nodes.push(JsonNode {
                kind: JsonKind::String(value),
                offset: start,
                end: *position,
            });
            *pending = Some(id);
        }
        b't' => {
            expect_literal(bytes, text, base, position, b"true")?;
            push_scalar(nodes, pending, JsonKind::Bool(true), start, *position);
        }
        b'f' => {
            expect_literal(bytes, text, base, position, b"false")?;
            push_scalar(nodes, pending, JsonKind::Bool(false), start, *position);
        }
        b'n' => {
            expect_literal(bytes, text, base, position, b"null")?;
            push_scalar(nodes, pending, JsonKind::Null, start, *position);
        }
        b'-' | b'0'..=b'9' => {
            let value = parse_json_number(bytes, text, base, position)?;
            push_scalar(nodes, pending, JsonKind::Number(value), start, *position);
        }
        b']' | b'}' => {
            return Err(json_error(base, text, start, "unexpected closing bracket"));
        }
        b',' | b':' => {
            return Err(json_error(
                base,
                text,
                start,
                "unexpected `,` or `:` in JSON value",
            ));
        }
        _ => {
            let ch = text[start..].chars().next().unwrap_or('?');
            return Err(json_error(
                base,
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
    end: usize,
) {
    let id = nodes.len();
    nodes.push(JsonNode { kind, offset, end });
    *pending = Some(id);
}

fn expect_literal(
    bytes: &[u8],
    text: &str,
    base: usize,
    position: &mut usize,
    word: &[u8],
) -> Result<(), GlbError> {
    let start = *position;
    if !bytes[start..].starts_with(word) {
        return Err(json_error(
            base,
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
        return Err(json_error(base, text, start, "invalid literal"));
    }
    *position = end;
    Ok(())
}

fn parse_json_number(
    bytes: &[u8],
    text: &str,
    base: usize,
    position: &mut usize,
) -> Result<f64, GlbError> {
    let start = *position;
    if bytes[*position] == b'-' {
        *position += 1;
    }
    if *position >= bytes.len() {
        return Err(json_error(base, text, start, "invalid number"));
    }
    match bytes[*position] {
        b'0' => {
            *position += 1;
            if *position < bytes.len() && bytes[*position].is_ascii_digit() {
                return Err(json_error(
                    base,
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
        _ => return Err(json_error(base, text, start, "invalid number")),
    }
    if *position < bytes.len() && bytes[*position] == b'.' {
        *position += 1;
        if *position >= bytes.len() || !bytes[*position].is_ascii_digit() {
            return Err(json_error(
                base,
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
                base,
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
        .map_err(|_| json_error(base, text, start, "invalid number"))
}

fn parse_json_string(
    bytes: &[u8],
    text: &str,
    base: usize,
    position: &mut usize,
) -> Result<String, GlbError> {
    let start = *position;
    if *position >= bytes.len() || bytes[*position] != b'"' {
        return Err(json_error(base, text, start, "expected a JSON string"));
    }
    *position += 1;
    let mut out = String::new();
    loop {
        if *position >= bytes.len() {
            return Err(json_error(base, text, start, "unterminated JSON string"));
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
                        base,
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
                        let quad = parse_hex_quad(bytes, text, base, *position, start)?;
                        *position += 4;
                        let scalar = if (0xD800..=0xDBFF).contains(&quad) {
                            if *position + 2 > bytes.len()
                                || bytes[*position] != b'\\'
                                || bytes[*position + 1] != b'u'
                            {
                                return Err(json_error(
                                    base,
                                    text,
                                    start,
                                    "unpaired high surrogate in JSON string",
                                ));
                            }
                            *position += 2;
                            let low = parse_hex_quad(bytes, text, base, *position, start)?;
                            *position += 4;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err(json_error(
                                    base,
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
                                base,
                                text,
                                start,
                                "unpaired low surrogate in JSON string",
                            ));
                        } else {
                            u32::from(quad)
                        };
                        let Some(ch) = char::from_u32(scalar) else {
                            return Err(json_error(
                                base,
                                text,
                                start,
                                "invalid Unicode scalar in JSON string",
                            ));
                        };
                        out.push(ch);
                    }
                    _ => {
                        return Err(json_error(
                            base,
                            text,
                            *position - 1,
                            "invalid escape sequence in JSON string",
                        ));
                    }
                }
            }
            0x00..=0x1f => {
                return Err(json_error(
                    base,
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
                        base,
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
    base: usize,
    position: usize,
    string_start: usize,
) -> Result<u16, GlbError> {
    if position
        .checked_add(4)
        .map_or(true, |end| end > bytes.len())
    {
        return Err(json_error(
            base,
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
                    base,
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
    base: usize,
    json_text: &'a str,
    doc: &'a JsonDoc,
    bin: Option<&'a [u8]>,
    root: usize,
}

impl<'a> Context<'a> {
    fn err(&self, offset: usize, message: impl Into<Box<str>>) -> GlbError {
        json_error(self.base, self.json_text, offset, message)
    }

    fn offset(&self, id: usize) -> usize {
        self.doc.nodes[id].offset
    }

    fn span(&self, id: usize) -> SourceSpan {
        let node = &self.doc.nodes[id];
        SourceSpan {
            start: self.base + node.offset,
            length: node.end.saturating_sub(node.offset),
        }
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

    fn require_field(&self, id: usize, key: &str, what: &str) -> Result<usize, GlbError> {
        self.field(id, key).ok_or_else(|| {
            self.err(
                self.offset(id),
                format!("{what} is missing required field `{key}`"),
            )
        })
    }

    fn expect_object(&self, id: usize, what: &str) -> Result<&[(String, usize)], GlbError> {
        match &self.doc.nodes[id].kind {
            JsonKind::Object(entries) => Ok(entries),
            _ => Err(self.err(self.offset(id), format!("{what} must be a JSON object"))),
        }
    }

    fn expect_array(&self, id: usize, what: &str) -> Result<&[usize], GlbError> {
        match &self.doc.nodes[id].kind {
            JsonKind::Array(items) => Ok(items),
            _ => Err(self.err(self.offset(id), format!("{what} must be a JSON array"))),
        }
    }

    fn expect_string<'b>(&'b self, id: usize, what: &str) -> Result<&'b str, GlbError> {
        match &self.doc.nodes[id].kind {
            JsonKind::String(value) => Ok(value),
            _ => Err(self.err(self.offset(id), format!("{what} must be a string"))),
        }
    }

    fn expect_bool(&self, id: usize, what: &str) -> Result<bool, GlbError> {
        match &self.doc.nodes[id].kind {
            JsonKind::Bool(value) => Ok(*value),
            _ => Err(self.err(self.offset(id), format!("{what} must be a boolean"))),
        }
    }

    fn number(&self, id: usize, what: &str) -> Result<f64, GlbError> {
        match &self.doc.nodes[id].kind {
            JsonKind::Number(value) if value.is_finite() => Ok(*value),
            JsonKind::Number(_) => Err(self.err(self.offset(id), format!("{what} must be finite"))),
            _ => Err(self.err(self.offset(id), format!("{what} must be a number"))),
        }
    }

    fn integer(&self, id: usize, what: &str) -> Result<u64, GlbError> {
        let value = self.number(id, what)?;
        if value < 0.0 || value.fract() != 0.0 || value > 9_007_199_254_740_991.0 {
            return Err(self.err(
                self.offset(id),
                format!("{what} must be a non-negative integer"),
            ));
        }
        Ok(value as u64)
    }

    fn index(&self, id: usize, len: usize, what: &str) -> Result<usize, GlbError> {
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

fn usize_from_integer(ctx: &Context<'_>, id: usize, what: &str) -> Result<usize, GlbError> {
    let value = ctx.integer(id, what)?;
    usize::try_from(value).map_err(|_| ctx.err(ctx.offset(id), format!("{what} is too large")))
}

fn number_array<const N: usize>(
    ctx: &Context<'_>,
    id: usize,
    what: &str,
) -> Result<[f64; N], GlbError> {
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

fn check_top_level_extensions(ctx: &Context<'_>) -> Result<(), GlbError> {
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

fn parse_buffers(ctx: &Context<'_>) -> Result<Vec<BufferInfo>, GlbError> {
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
) -> Result<Vec<BufferViewInfo>, GlbError> {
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
) -> Result<Vec<AccessorInfo>, GlbError> {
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

fn parse_materials(ctx: &Context<'_>) -> Result<Vec<MaterialInfo>, GlbError> {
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

fn parse_meshes(
    ctx: &Context<'_>,
    accessors: &[AccessorInfo],
    views: &[BufferViewInfo],
    materials: &[MaterialInfo],
) -> Result<Vec<GlbMesh>, GlbError> {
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
                        1 => GlbPrimitiveMode::Lines,
                        3 => GlbPrimitiveMode::LineStrip,
                        4 => GlbPrimitiveMode::Triangles,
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
                None => GlbPrimitiveMode::Triangles,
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
                GlbPrimitiveMode::Triangles => {
                    if sequence_count != 0 && (sequence_count < 3 || sequence_count % 3 != 0) {
                        return Err(ctx.err(
                            ctx.offset(primitive_id),
                            format!(
                                "TRIANGLES primitive {primitive_index} of mesh {mesh_index} has {sequence_count} vertices; expected 0 or a multiple of 3"
                            ),
                        ));
                    }
                }
                GlbPrimitiveMode::Lines => {
                    if sequence_count % 2 != 0 {
                        return Err(ctx.err(
                            ctx.offset(primitive_id),
                            format!(
                                "LINES primitive {primitive_index} of mesh {mesh_index} has {sequence_count} vertices; expected an even count"
                            ),
                        ));
                    }
                }
                GlbPrimitiveMode::LineStrip => {}
            }
            let color = match ctx.field_non_null(primitive_id, "material") {
                Some(material_id) => {
                    let material_index = ctx.index(material_id, materials.len(), "material")?;
                    materials[material_index].color
                }
                None => Rgba::WHITE,
            };
            primitives.push(GlbPrimitive {
                mode,
                positions,
                indices,
                color,
                span: ctx.span(primitive_id),
            });
        }
        meshes.push(GlbMesh {
            primitives,
            span: ctx.span(mesh_id),
        });
    }
    Ok(meshes)
}

fn read_positions(
    ctx: &Context<'_>,
    accessor: &AccessorInfo,
    views: &[BufferViewInfo],
    accessor_index: usize,
) -> Result<Vec<[f32; 3]>, GlbError> {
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
) -> Result<Vec<u32>, GlbError> {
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

fn parse_nodes(ctx: &Context<'_>, mesh_count: usize) -> Result<Vec<GlbNode>, GlbError> {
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
            .map(|extras_id| raw_json(ctx, extras_id));
        let matrix_field = ctx.field_non_null(item, "matrix");
        let translation_field = ctx.field_non_null(item, "translation");
        let rotation_field = ctx.field_non_null(item, "rotation");
        let scale_field = ctx.field_non_null(item, "scale");
        let transform = if let Some(matrix_id) = matrix_field {
            if translation_field.is_some() || rotation_field.is_some() || scale_field.is_some() {
                return Err(ctx.err(
                    ctx.offset(item),
                    format!(
                        "node {index} specifies both `matrix` and translation, rotation or scale"
                    ),
                ));
            }
            GlbTransform::Matrix(number_array::<16>(ctx, matrix_id, "node matrix")?)
        } else {
            let translation = match translation_field {
                Some(id) => number_array::<3>(ctx, id, "node translation")?,
                None => [0.0, 0.0, 0.0],
            };
            let rotation = match rotation_field {
                Some(id) => {
                    let rotation = number_array::<4>(ctx, id, "node rotation")?;
                    let norm = (rotation[0] * rotation[0]
                        + rotation[1] * rotation[1]
                        + rotation[2] * rotation[2]
                        + rotation[3] * rotation[3])
                        .sqrt();
                    if norm == 0.0 || !norm.is_finite() {
                        return Err(ctx.err(
                            ctx.offset(id),
                            format!(
                                "node {index} has a rotation quaternion that cannot be normalized"
                            ),
                        ));
                    }
                    rotation
                }
                None => [0.0, 0.0, 0.0, 1.0],
            };
            let scale = match scale_field {
                Some(id) => number_array::<3>(ctx, id, "node scale")?,
                None => [1.0, 1.0, 1.0],
            };
            GlbTransform::Trs {
                translation,
                rotation,
                scale,
            }
        };
        nodes.push(GlbNode {
            mesh,
            children,
            transform,
            extras,
            span: ctx.span(item),
        });
    }
    Ok(nodes)
}

fn parse_scenes(
    ctx: &Context<'_>,
    node_count: usize,
) -> Result<(Vec<GlbScene>, Option<usize>), GlbError> {
    let mut scenes = Vec::new();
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
            let extras = ctx
                .field_non_null(item, "extras")
                .map(|extras_id| raw_json(ctx, extras_id));
            scenes.push(GlbScene {
                nodes: scene_nodes,
                extras,
                span: ctx.span(item),
            });
        }
    }
    let default_scene = match ctx.field_non_null(ctx.root, "scene") {
        Some(scene_id) => {
            let scene_value = ctx.integer(scene_id, "default scene index")?;
            let scene_index = usize::try_from(scene_value).map_err(|_| {
                ctx.err(
                    ctx.offset(scene_id),
                    format!("default scene index {scene_value} is out of range"),
                )
            })?;
            if scene_index >= scenes.len() {
                return Err(ctx.err(
                    ctx.offset(scene_id),
                    format!(
                        "default scene index {scene_index} is out of range (scene count {})",
                        scenes.len()
                    ),
                ));
            }
            Some(scene_index)
        }
        None => None,
    };
    Ok((scenes, default_scene))
}

fn raw_json(ctx: &Context<'_>, id: usize) -> RawJson {
    let node = &ctx.doc.nodes[id];
    let span = ctx.span(id);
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
                        span: value_json.span,
                        value: value_json,
                    }
                })
                .collect(),
        ),
    };
    RawJson { span, kind }
}

fn source_geometry(meshes: &[GlbMesh]) -> ModelGeometry {
    let mut geometry = ModelGeometry::default();
    for mesh in meshes {
        for primitive in &mesh.primitives {
            if primitive.positions.is_empty() {
                continue;
            }
            let sequence: Vec<[f32; 3]> = match &primitive.indices {
                Some(indices) => indices
                    .iter()
                    .map(|index| primitive.positions[*index as usize])
                    .collect(),
                None => primitive.positions.clone(),
            };
            match primitive.mode {
                GlbPrimitiveMode::Triangles => {
                    for corners in sequence.chunks_exact(3) {
                        geometry.triangles.push(Triangle {
                            corners: [corners[0], corners[1], corners[2]],
                            color: primitive.color,
                        });
                    }
                }
                GlbPrimitiveMode::Lines => {
                    for pair in sequence.chunks_exact(2) {
                        geometry.lines.push(LineSegment {
                            from: pair[0],
                            to: pair[1],
                            color: primitive.color,
                        });
                    }
                }
                GlbPrimitiveMode::LineStrip => {
                    for pair in sequence.windows(2) {
                        geometry.lines.push(LineSegment {
                            from: pair[0],
                            to: pair[1],
                            color: primitive.color,
                        });
                    }
                }
            }
        }
    }
    geometry
}

#[cfg(test)]
mod tests {
    use super::{parse, Glb, GlbError, GlbPrimitiveMode, GlbTransform, RawJson, RawJsonKind};
    use ccineud_util::math::Rgba;

    const JSON_CHUNK: u32 = 0x4E4F534A;
    const BIN_CHUNK: u32 = 0x004E4942;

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

    fn parse_ok(bytes: &[u8]) -> Glb {
        parse(bytes).expect("GLB should parse")
    }

    fn expect_error(bytes: &[u8]) -> GlbError {
        match parse(bytes) {
            Ok(glb) => panic!("expected an error, parsed {glb:?}"),
            Err(error) => error,
        }
    }

    fn assert_error_contains(error: &GlbError, needle: &str) {
        assert!(
            error.message.contains(needle),
            "message {:?} does not contain {:?}",
            error.message,
            needle
        );
    }

    fn offset_of(bytes: &[u8], needle: &[u8]) -> usize {
        bytes
            .windows(needle.len())
            .position(|window| window == needle)
            .expect("needle occurs in the GLB bytes")
    }

    fn json_field<'a>(value: &'a RawJson, name: &str) -> Option<&'a RawJson> {
        match &value.kind {
            RawJsonKind::Object(fields) => fields
                .iter()
                .find(|field| field.name.as_ref() == name)
                .map(|field| &field.value),
            _ => None,
        }
    }

    fn number(value: &RawJson) -> f64 {
        match value.kind {
            RawJsonKind::Number(number) => number,
            ref other => panic!("expected a number, found {other:?}"),
        }
    }

    fn string(value: &RawJson) -> &str {
        match &value.kind {
            RawJsonKind::String(text) => text,
            other => panic!("expected a string, found {other:?}"),
        }
    }

    #[test]
    fn retains_all_scenes_nodes_and_extras_beyond_the_default_scene() {
        let json = r#"{
  "asset": {"version": "2.0"},
  "buffers": [{"byteLength": 36}],
  "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}],
  "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}],
  "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
  "nodes": [
    {"mesh": 0, "translation": [1, 2, 3], "extras": {"port": 0, "label": "a"}},
    {"mesh": 0, "children": [0], "rotation": [0, 0, 0, 1], "scale": [2, 2, 2], "extras": {"waypoint_in": 1}},
    {"mesh": 0, "extras": {"unreachable": true}}
  ],
  "scenes": [
    {"nodes": [0], "extras": {"params": [{"name": "closed", "typ": "bool"}]}},
    {"nodes": [1], "extras": {"other": {"nested": [1, true, null, "x"]}}}
  ],
  "scene": 1
}"#;
        let bytes = glb(json, &triangle_bin());
        let parsed = parse_ok(&bytes);
        assert_eq!(parsed.default_scene, Some(1));
        assert_eq!(parsed.scenes.len(), 2);
        assert_eq!(parsed.scenes[0].nodes, vec![0]);
        assert_eq!(parsed.scenes[1].nodes, vec![1]);
        assert_eq!(parsed.nodes.len(), 3);
        assert_eq!(parsed.meshes.len(), 1);
        assert_eq!(parsed.geometry.triangles.len(), 1);

        let node0 = &parsed.nodes[0];
        assert_eq!(node0.mesh, Some(0));
        assert_eq!(
            node0.transform,
            GlbTransform::Trs {
                translation: [1.0, 2.0, 3.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0, 1.0],
            }
        );
        let node0_extras = node0.extras.as_ref().expect("node 0 extras");
        assert_eq!(number(json_field(node0_extras, "port").unwrap()), 0.0);
        assert_eq!(string(json_field(node0_extras, "label").unwrap()), "a");
        let extras_text = br#"{"port": 0, "label": "a"}"#;
        assert_eq!(
            node0_extras.span.start,
            offset_of(&bytes, extras_text),
            "extras position is relative to the GLB file"
        );
        assert_eq!(node0_extras.span.length, extras_text.len());

        let node1 = &parsed.nodes[1];
        assert_eq!(node1.children, vec![0]);
        assert_eq!(
            node1.transform,
            GlbTransform::Trs {
                translation: [0.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [2.0, 2.0, 2.0],
            }
        );
        assert_eq!(
            node1.extras.as_ref().unwrap().span.start,
            offset_of(&bytes, br#"{"waypoint_in": 1}"#)
        );

        let node2 = &parsed.nodes[2];
        assert_eq!(node2.mesh, Some(0));
        assert!(matches!(
            json_field(node2.extras.as_ref().unwrap(), "unreachable")
                .unwrap()
                .kind,
            RawJsonKind::Bool(true)
        ));

        let scene_params = json_field(
            parsed.scenes[0].extras.as_ref().expect("scene 0 extras"),
            "params",
        )
        .expect("params");
        let RawJsonKind::Array(params) = &scene_params.kind else {
            panic!("params is an array");
        };
        assert_eq!(params.len(), 1);
        assert_eq!(string(json_field(&params[0], "name").unwrap()), "closed");
        assert_eq!(string(json_field(&params[0], "typ").unwrap()), "bool");

        let scene1_extras = parsed.scenes[1].extras.as_ref().expect("scene 1 extras");
        let other = json_field(scene1_extras, "other").expect("other");
        let nested = json_field(other, "nested").expect("nested");
        let RawJsonKind::Array(items) = &nested.kind else {
            panic!("nested is an array");
        };
        assert!(matches!(items[1].kind, RawJsonKind::Bool(true)));
        assert!(matches!(items[2].kind, RawJsonKind::Null));
        assert_eq!(string(&items[3]), "x");
        assert_eq!(
            parsed.scenes[0].extras.as_ref().unwrap().span.start,
            offset_of(
                &bytes,
                br#"{"params": [{"name": "closed", "typ": "bool"}]}"#
            )
        );
    }

    #[test]
    fn local_transforms_stay_separate_from_source_coordinate_geometry() {
        let json = TRIANGLE_JSON
            .replace(
                r#""nodes": [{"mesh": 0}]"#,
                r#""nodes": [
                  {"mesh": 0, "matrix": [0, 2, 0, 0, -2, 0, 0, 0, 0, 0, 2, 0, 1, 2, 3, 1]},
                  {"mesh": 0, "translation": [10, 20, 30], "rotation": [0, 0, 0.5, 0.5], "scale": [2, 3, 4]}
                ]"#,
            )
            .replace(
                r#""scenes": [{"nodes": [0]}]"#,
                r#""scenes": [{"nodes": [0, 1]}]"#,
            );
        let parsed = parse_ok(&glb(&json, &triangle_bin()));
        assert_eq!(
            parsed.nodes[0].transform,
            GlbTransform::Matrix([
                0.0, 2.0, 0.0, 0.0, -2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 1.0, 2.0, 3.0, 1.0
            ])
        );
        assert_eq!(
            parsed.nodes[1].transform,
            GlbTransform::Trs {
                translation: [10.0, 20.0, 30.0],
                rotation: [0.0, 0.0, 0.5, 0.5],
                scale: [2.0, 3.0, 4.0],
            }
        );
        assert_eq!(parsed.geometry.triangles.len(), 1);
        let triangle = &parsed.geometry.triangles[0];
        assert_eq!(
            triangle.corners,
            [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            "source geometry keeps glTF Y-up coordinates and ignores node transforms"
        );
        assert_eq!(triangle.color, Rgba::WHITE);
    }

    #[test]
    fn expands_supported_modes_in_source_coordinates() {
        let json = r#"{
  "asset": {"version": "2.0"},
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
    {"pbrMetallicRoughness": {"baseColorFactor": [0.5, 0.25, 0.0, 0.5]}}
  ],
  "meshes": [
    {"primitives": [
      {"attributes": {"POSITION": 0, "NORMAL": 0}, "indices": 1, "material": 0}
    ]}
  ],
  "nodes": [{"mesh": 0}],
  "scenes": [{"nodes": [0]}],
  "scene": 0
}"#;
        let mut bin = Vec::new();
        push_f32(
            &mut bin,
            &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0],
        );
        push_u16(&mut bin, &[0, 1, 2, 0, 2, 3]);
        let bytes = glb(json, &bin);
        let parsed = parse_ok(&bytes);
        assert_eq!(parsed.meshes.len(), 1);
        assert_eq!(parsed.meshes[0].primitives.len(), 1);
        let primitive = &parsed.meshes[0].primitives[0];
        assert_eq!(primitive.mode, GlbPrimitiveMode::Triangles);
        assert_eq!(
            primitive.positions,
            [
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [1.0, 1.0, 0.0],
                [0.0, 1.0, 0.0]
            ]
        );
        assert_eq!(primitive.indices, Some(vec![0, 1, 2, 0, 2, 3]));
        assert_eq!(
            primitive.color,
            Rgba {
                r: 188,
                g: 137,
                b: 0,
                a: 128,
            }
        );
        assert_eq!(
            primitive.span.start,
            offset_of(
                &bytes,
                br#"{"attributes": {"POSITION": 0, "NORMAL": 0}, "indices": 1, "material": 0}"#
            )
        );
        assert_eq!(
            primitive.span.length,
            br#"{"attributes": {"POSITION": 0, "NORMAL": 0}, "indices": 1, "material": 0}"#.len()
        );

        assert_eq!(parsed.geometry.triangles.len(), 2);
        assert_eq!(parsed.geometry.lines.len(), 0);
        assert_eq!(
            parsed.geometry.triangles[0].corners,
            [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0]]
        );
        assert_eq!(
            parsed.geometry.triangles[1].corners,
            [[0.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]]
        );
        assert_eq!(parsed.geometry.triangles[0].color, primitive.color);
    }

    #[test]
    fn expands_lines_and_line_strips_in_source_coordinates() {
        let json = r#"{
  "asset": {"version": "2.0"},
  "buffers": [{"byteLength": 52}],
  "bufferViews": [
    {"buffer": 0, "byteOffset": 0, "byteLength": 48},
    {"buffer": 0, "byteOffset": 48, "byteLength": 4}
  ],
  "accessors": [
    {"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3"},
    {"bufferView": 1, "componentType": 5121, "count": 4, "type": "SCALAR"}
  ],
  "meshes": [{"primitives": [
    {"attributes": {"POSITION": 0}, "indices": 1, "mode": 1},
    {"attributes": {"POSITION": 0}, "mode": 3}
  ]}],
  "nodes": [{"mesh": 0}],
  "scenes": [{"nodes": [0]}],
  "scene": 0
}"#;
        let mut bin = Vec::new();
        push_f32(
            &mut bin,
            &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 2.0, 0.0, 0.0, 3.0, 1.0, 0.0],
        );
        bin.extend_from_slice(&[0, 1, 2, 0]);
        let parsed = parse_ok(&glb(json, &bin));
        let lines = &parsed.meshes[0].primitives[0];
        assert_eq!(lines.mode, GlbPrimitiveMode::Lines);
        assert_eq!(lines.indices, Some(vec![0, 1, 2, 0]));
        let strip = &parsed.meshes[0].primitives[1];
        assert_eq!(strip.mode, GlbPrimitiveMode::LineStrip);
        assert_eq!(strip.indices, None);
        assert_eq!(parsed.geometry.triangles.len(), 0);
        assert_eq!(parsed.geometry.lines.len(), 2 + 3);
        assert_eq!(parsed.geometry.lines[0].from, [0.0, 0.0, 0.0]);
        assert_eq!(parsed.geometry.lines[0].to, [1.0, 0.0, 0.0]);
        assert_eq!(parsed.geometry.lines[1].from, [2.0, 0.0, 0.0]);
        assert_eq!(parsed.geometry.lines[1].to, [0.0, 0.0, 0.0]);
        assert_eq!(parsed.geometry.lines[2].from, [0.0, 0.0, 0.0]);
        assert_eq!(parsed.geometry.lines[2].to, [1.0, 0.0, 0.0]);
        assert_eq!(parsed.geometry.lines[3].to, [2.0, 0.0, 0.0]);
        assert_eq!(parsed.geometry.lines[4].to, [3.0, 1.0, 0.0]);
        assert!(parsed
            .geometry
            .lines
            .iter()
            .all(|line| line.color == Rgba::WHITE));
    }

    #[test]
    fn marker_like_extras_and_line_strips_are_not_interpreted() {
        let json = r#"{
  "asset": {"version": "2.0"},
  "buffers": [{"byteLength": 36}],
  "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}],
  "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}],
  "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "mode": 3}]}],
  "nodes": [
    {"extras": {"port": 0, "waypoint_in": 0, "waypoint_out": 0}},
    {"mesh": 0, "children": [], "extras": {"port": 1}}
  ],
  "scenes": [{"nodes": [0, 1], "extras": {"params": [{"name": "closed", "typ": "bool"}]}}],
  "scene": 0
}"#;
        let bytes = glb(json, &triangle_bin());
        let parsed = parse_ok(&bytes);
        assert_eq!(parsed.nodes[0].mesh, None);
        assert_eq!(parsed.nodes[0].children, Vec::<usize>::new());
        let port0 = json_field(parsed.nodes[0].extras.as_ref().unwrap(), "port").unwrap();
        assert_eq!(number(port0), 0.0);
        assert_eq!(parsed.nodes[1].mesh, Some(0));
        assert_eq!(
            parsed.geometry.lines.len(),
            2,
            "line strip geometry is kept, not excluded as a marker mesh"
        );
        assert!(parsed.geometry.triangles.is_empty());
        let params = json_field(parsed.scenes[0].extras.as_ref().unwrap(), "params").unwrap();
        assert!(matches!(params.kind, RawJsonKind::Array(_)));
        assert_eq!(
            parsed.meshes[0].primitives[0].span.start,
            offset_of(&bytes, br#"{"attributes": {"POSITION": 0}, "mode": 3}"#)
        );
    }

    #[test]
    fn unreferenced_meshes_are_part_of_source_geometry() {
        let json = TRIANGLE_JSON
            .replace(MESH, r#"{"primitives": [{"attributes": {"POSITION": 0}}]}"#)
            .replace(
                r#""meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}]"#,
                r#""meshes": [
                  {"primitives": [{"attributes": {"POSITION": 0}}]},
                  {"primitives": [{"attributes": {"POSITION": 0}}]}
                ]"#,
            );
        let parsed = parse_ok(&glb(&json, &triangle_bin()));
        assert_eq!(parsed.meshes.len(), 2);
        assert_eq!(parsed.geometry.triangles.len(), 2);
        assert_eq!(
            parsed.geometry.triangles[0].corners,
            parsed.geometry.triangles[1].corners
        );
    }

    #[test]
    fn does_not_require_a_default_scene_or_traverse_the_node_graph() {
        let json = r#"{
  "asset": {"version": "2.0"},
  "nodes": [
    {"children": [1], "extras": {"port": 0}},
    {"children": [0]}
  ],
  "scenes": [{"nodes": [0]}]
}"#;
        let parsed = parse_ok(&glb(json, &[]));
        assert_eq!(parsed.default_scene, None);
        assert_eq!(parsed.scenes.len(), 1);
        assert_eq!(parsed.nodes.len(), 2);
        assert_eq!(parsed.nodes[0].children, vec![1]);
        assert_eq!(parsed.nodes[1].children, vec![0]);
        assert!(parsed.geometry.triangles.is_empty());
        assert!(parsed.geometry.lines.is_empty());
    }

    #[test]
    fn rejects_unsupported_primitive_modes_at_their_file_position() {
        for mode in [0u32, 2, 5, 6] {
            let json = TRIANGLE_JSON.replace(
                PRIMITIVE,
                &format!(r#"{{"attributes": {{"POSITION": 0}}, "mode": {mode}}}"#),
            );
            let bytes = glb(&json, &triangle_bin());
            let error = expect_error(&bytes);
            assert_error_contains(&error, "unsupported mode");
            let needle = format!(r#""mode": {mode}"#);
            assert_eq!(
                error.span.start,
                offset_of(&bytes, needle.as_bytes()) + r#""mode": "#.len(),
                "mode {mode} is reported at its value offset"
            );
            assert_eq!(error.span.length, 1);
        }
    }

    #[test]
    fn json_and_container_errors_are_file_relative() {
        let bin = triangle_bin();
        let error = expect_error(&glb(
            "{\n  \"asset\": {\"version\": \"2.0\"},\n  \"buffers\": [1,]\n}",
            &bin,
        ));
        assert_error_contains(&error, "trailing comma");
        assert!(
            error.span.start > 20,
            "JSON spans are relative to the GLB file"
        );

        let bytes = glb("{\"scene\": 0} trailing", &bin);
        let error = expect_error(&bytes);
        assert_error_contains(&error, "trailing characters");
        assert_eq!(error.span.start, offset_of(&bytes, b"trailing"));

        let error = expect_error(&glb("{\"a\": 1, \"a\": 2}", &bin));
        assert_error_contains(&error, "duplicate");

        let invalid_utf8 = glb_chunks(&[(JSON_CHUNK, &[b'{', 0xff, b'}', b' '])]);
        let error = expect_error(&invalid_utf8);
        assert_error_contains(&error, "UTF-8");
        assert_eq!(error.span.start, 20 + 1);

        let valid = glb(TRIANGLE_JSON, &bin);
        let mut bad = valid.clone();
        bad[0] = b'x';
        let error = expect_error(&bad);
        assert_eq!(error.span.start, 0);
        assert_error_contains(&error, "magic");

        let mut bad = valid.clone();
        bad[4] = 3;
        let error = expect_error(&bad);
        assert_eq!(error.span.start, 4);
        assert_error_contains(&error, "version");

        let mut bad = valid.clone();
        bad.push(0);
        let error = expect_error(&bad);
        assert_error_contains(&error, "length");

        let mut bad = valid.clone();
        bad[16..20].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        let error = expect_error(&bad);
        assert_eq!(error.span.start, 16);
        assert_error_contains(&error, "chunk type");

        let mut bad = valid.clone();
        bad[12..16].copy_from_slice(&1u32.to_le_bytes());
        let error = expect_error(&bad);
        assert_eq!(error.span.start, 12);
        assert_error_contains(&error, "aligned");

        let duplicate_json = glb_chunks(&[(JSON_CHUNK, b"{}  "), (JSON_CHUNK, b"{}  ")]);
        let error = expect_error(&duplicate_json);
        assert_error_contains(&error, "duplicate");
        assert_eq!(error.span.start, 12 + 8 + 4 + 4);

        let no_json = glb_chunks(&[(BIN_CHUNK, &[0, 0, 0, 0])]);
        let error = expect_error(&no_json);
        assert_error_contains(&error, "no JSON chunk");
        assert_eq!(error.span.start, 12);

        let bin_first = glb_chunks(&[(BIN_CHUNK, &[0, 0, 0, 0]), (JSON_CHUNK, b"{}  ")]);
        let error = expect_error(&bin_first);
        assert_error_contains(&error, "first");
    }

    #[test]
    fn rejects_external_buffer_uri_but_accepts_null_uri() {
        let uri_json = TRIANGLE_JSON.replace(BUFFER, r#"{"byteLength": 36, "uri": "model.bin"}"#);
        let error = expect_error(&glb(&uri_json, &triangle_bin()));
        assert_error_contains(&error, "external URI");

        let null_uri_json = TRIANGLE_JSON.replace(BUFFER, r#"{"byteLength": 36, "uri": null}"#);
        assert!(parse(&glb(&null_uri_json, &triangle_bin())).is_ok());
    }

    #[test]
    fn rejects_extensions() {
        let bin = triangle_bin();

        let required = TRIANGLE_JSON.replace(
            r#""asset": {"version": "2.0"},"#,
            r#""asset": {"version": "2.0"},
  "extensionsRequired": ["KHR_draco_mesh_compression"],"#,
        );
        let error = expect_error(&glb(&required, &bin));
        assert_error_contains(&error, "required extension");

        let compression = TRIANGLE_JSON.replace(
            r#""asset": {"version": "2.0"},"#,
            r#""asset": {"version": "2.0"},
  "extensionsUsed": ["EXT_meshopt_compression"],"#,
        );
        let error = expect_error(&glb(&compression, &bin));
        assert_error_contains(&error, "compression extension");

        let unused_optional = TRIANGLE_JSON.replace(
            r#""asset": {"version": "2.0"},"#,
            r#""asset": {"version": "2.0"},
  "extensionsUsed": ["KHR_materials_unlit"],"#,
        );
        assert!(parse(&glb(&unused_optional, &bin)).is_ok());

        let primitive_extension = TRIANGLE_JSON.replace(
            PRIMITIVE,
            r#"{"attributes": {"POSITION": 0}, "extensions": {"KHR_draco_mesh_compression": {}}}"#,
        );
        let error = expect_error(&glb(&primitive_extension, &bin));
        assert_error_contains(&error, "extension");

        let buffer_view_extension = TRIANGLE_JSON.replace(
            BUFFER_VIEW,
            r#"{"buffer": 0, "byteOffset": 0, "byteLength": 36, "extensions": {"EXT_meshopt_compression": {}}}"#,
        );
        let error = expect_error(&glb(&buffer_view_extension, &bin));
        assert_error_contains(&error, "extension");

        let accessor_extension = TRIANGLE_JSON.replace(
            ACCESSOR,
            r#"{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "extensions": {}}"#,
        );
        let error = expect_error(&glb(&accessor_extension, &bin));
        assert_error_contains(&error, "extension");

        let material_extension = TRIANGLE_JSON.replace(
            r#""meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}]"#,
            r#""materials": [{"extensions": {"KHR_materials_unlit": {}}}],
  "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "material": 0}]}]"#,
        );
        let error = expect_error(&glb(&material_extension, &bin));
        assert_error_contains(&error, "extension");

        let node_extension = TRIANGLE_JSON.replace(
            NODE,
            r#"{"mesh": 0, "extensions": {"KHR_lights_punctual": {}}}"#,
        );
        let error = expect_error(&glb(&node_extension, &bin));
        assert_error_contains(&error, "extension");
    }

    #[test]
    fn rejects_skinning_and_morph_targets() {
        let bin = triangle_bin();

        let skin = TRIANGLE_JSON.replace(NODE, r#"{"mesh": 0, "skin": 0}"#);
        let error = expect_error(&glb(&skin, &bin));
        assert_error_contains(&error, "skinning");

        let node_weights = TRIANGLE_JSON.replace(NODE, r#"{"mesh": 0, "weights": [1.0]}"#);
        let error = expect_error(&glb(&node_weights, &bin));
        assert_error_contains(&error, "morph");

        let targets = TRIANGLE_JSON.replace(
            PRIMITIVE,
            r#"{"attributes": {"POSITION": 0}, "targets": [{"POSITION": 0}]}"#,
        );
        let error = expect_error(&glb(&targets, &bin));
        assert_error_contains(&error, "morph");

        let mesh_weights = TRIANGLE_JSON.replace(
            MESH,
            r#"{"primitives": [{"attributes": {"POSITION": 0}}], "weights": [1.0]}"#,
        );
        let error = expect_error(&glb(&mesh_weights, &bin));
        assert_error_contains(&error, "morph");
    }

    #[test]
    fn rejects_invalid_primitives_and_accessors() {
        let bin = triangle_bin();

        let odd_lines =
            TRIANGLE_JSON.replace(PRIMITIVE, r#"{"attributes": {"POSITION": 0}, "mode": 1}"#);
        let error = expect_error(&glb(&odd_lines, &bin));
        assert_error_contains(&error, "LINES");

        let missing_position = TRIANGLE_JSON.replace(r#"{"POSITION": 0}"#, r#"{"NORMAL": 0}"#);
        let error = expect_error(&glb(&missing_position, &bin));
        assert_error_contains(&error, "POSITION");

        let sparse = TRIANGLE_JSON.replace(
            ACCESSOR,
            r#"{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "sparse": {}}"#,
        );
        let error = expect_error(&glb(&sparse, &bin));
        assert_error_contains(&error, "sparse");

        let missing_view = TRIANGLE_JSON.replace(
            ACCESSOR,
            r#"{"componentType": 5126, "count": 3, "type": "VEC3"}"#,
        );
        let error = expect_error(&glb(&missing_view, &bin));
        assert_error_contains(&error, "sparse");

        let normalized = TRIANGLE_JSON.replace(
            ACCESSOR,
            r#"{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "normalized": true}"#,
        );
        let error = expect_error(&glb(&normalized, &bin));
        assert_error_contains(&error, "normalized");

        let out_of_bounds = TRIANGLE_JSON.replace(r#""count": 3"#, r#""count": 4"#);
        let error = expect_error(&glb(&out_of_bounds, &bin));
        assert_error_contains(&error, "bufferView bounds");

        let bad_stride = TRIANGLE_JSON.replace(
            BUFFER_VIEW,
            r#"{"buffer": 0, "byteOffset": 0, "byteLength": 36, "byteStride": 2}"#,
        );
        let error = expect_error(&glb(&bad_stride, &bin));
        assert_error_contains(&error, "byteStride");

        let bad_position_type = TRIANGLE_JSON.replace(
            ACCESSOR,
            r#"{"bufferView": 0, "componentType": 5123, "count": 3, "type": "VEC3"}"#,
        );
        let error = expect_error(&glb(&bad_position_type, &bin));
        assert_error_contains(&error, "VEC3 FLOAT");
    }

    #[test]
    fn rejects_out_of_range_indices_and_references() {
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
        let error = expect_error(&glb(json, &bin));
        assert_error_contains(&error, "out of range");

        let bin = triangle_bin();
        let bad_child = TRIANGLE_JSON.replace(NODE, r#"{"mesh": 0, "children": [5]}"#);
        let error = expect_error(&glb(&bad_child, &bin));
        assert_error_contains(&error, "out of range");

        let bad_scene_node = TRIANGLE_JSON.replace(SCENE, r#"{"nodes": [5]}"#);
        let error = expect_error(&glb(&bad_scene_node, &bin));
        assert_error_contains(&error, "out of range");

        let bad_scene = TRIANGLE_JSON.replace(r#""scene": 0"#, r#""scene": 2"#);
        let error = expect_error(&glb(&bad_scene, &bin));
        assert_error_contains(&error, "default scene");

        let bad_mesh = TRIANGLE_JSON.replace(NODE, r#"{"mesh": 3}"#);
        let error = expect_error(&glb(&bad_mesh, &bin));
        assert_error_contains(&error, "out of range");
    }

    #[test]
    fn rejects_invalid_node_transforms_and_non_finite_positions() {
        let bin = triangle_bin();

        let both_transforms = TRIANGLE_JSON.replace(
            NODE,
            r#"{"mesh": 0, "translation": [0, 0, 0], "matrix": [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]}"#,
        );
        let error = expect_error(&glb(&both_transforms, &bin));
        assert_error_contains(&error, "both");

        let zero_rotation = TRIANGLE_JSON.replace(NODE, r#"{"mesh": 0, "rotation": [0, 0, 0, 0]}"#);
        let error = expect_error(&glb(&zero_rotation, &bin));
        assert_error_contains(&error, "rotation");

        let mut non_finite_position = Vec::new();
        push_f32(
            &mut non_finite_position,
            &[f32::NAN, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        );
        let error = expect_error(&glb(TRIANGLE_JSON, &non_finite_position));
        assert_error_contains(&error, "non-finite");
    }
}
