//! Read-only parser for the SVG subset used by single-line symbol shapes.
//!
//! The parser accepts one `<svg>` root with untransformed `<g>` groups and the
//! drawing elements `<path>`, `<line>`, `<polyline>`, `<polygon>`, unrounded
//! `<rect>`, `<circle>` and `<text>`. The XML and SVG parsing are iterative and
//! dependency-free. SVG y coordinates are flipped to the single-line model's
//! y-up coordinates while instructions are emitted.

use std::collections::HashSet;

use ccineud_util::math::{Rgba, Vec2};

use crate::asset::ResourceAsset;
use crate::error::{Location, PackError};
use crate::shape::{DrawInst, StrokeStyle, SymbolShape, TextAlign};

/// Parses one SVG symbol shape whose archive path is `path`.
pub fn parse_symbol_shape(bytes: &[u8], path: &str) -> Result<SymbolShape, PackError> {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => {
            return Err(utf8_error(path, bytes, error.valid_up_to()));
        }
    };
    SvgParser::new(path, text).parse()
}

impl ResourceAsset for SymbolShape {
    const EXTENSION: &'static str = ".svg";

    fn parse_asset(bytes: &[u8], path: &str) -> Result<Self, PackError> {
        parse_symbol_shape(bytes, path)
    }
}

type Rgb = (u8, u8, u8);

#[derive(Copy, Clone)]
struct Style {
    fill: Option<Rgb>,
    fill_opacity: f32,
    stroke: Option<Rgb>,
    stroke_opacity: f32,
    stroke_width: f32,
    font_size: f32,
    text_anchor: TextAlign,
}

impl Default for Style {
    /// SVG initial values: black fill, no stroke, width 1, opaque paints, font
    /// size 16 and start alignment.
    fn default() -> Style {
        Style {
            fill: Some((0, 0, 0)),
            fill_opacity: 1.0,
            stroke: None,
            stroke_opacity: 1.0,
            stroke_width: 1.0,
            font_size: 16.0,
            text_anchor: TextAlign::Left,
        }
    }
}

impl Style {
    fn fill_paint(&self) -> Option<Rgba> {
        self.fill
            .map(|(r, g, b)| Rgba::with_alpha(r, g, b, opacity_byte(self.fill_opacity)))
    }

    fn stroke_paint(&self) -> Option<StrokeStyle> {
        if self.stroke_width <= 0.0 {
            return None;
        }
        self.stroke.map(|(r, g, b)| StrokeStyle {
            color: Rgba::with_alpha(r, g, b, opacity_byte(self.stroke_opacity)),
            width: self.stroke_width,
        })
    }
}

fn opacity_byte(opacity: f32) -> u8 {
    (255.0 * opacity).round().clamp(0.0, 255.0) as u8
}

#[derive(Copy, Clone)]
enum PathSeg {
    Move(f32, f32),
    Line(f32, f32),
}

struct Frame {
    name: Box<str>,
    kind: FrameKind,
}

enum FrameKind {
    /// Root `<svg>` or an untransformed `<g>`; carries the inherited style.
    Group { style: Style },
    /// A drawing element whose only legal children are whitespace.
    Shape,
    /// A `<text>` element collecting its literal character data.
    Text {
        pos: Vec2<f32>,
        size: f32,
        align: TextAlign,
        color: Rgba,
        id: Option<Box<str>>,
        text: String,
    },
}

struct Attr {
    name: Box<str>,
    value: Box<str>,
    offset: usize,
}

struct SvgParser<'a> {
    path: &'a str,
    source: &'a str,
    line_starts: Vec<u32>,
    pos: usize,
    stack: Vec<Frame>,
    draw_insts: Vec<DrawInst>,
    text_ids: HashSet<Box<str>>,
    root_closed: bool,
}

impl<'a> SvgParser<'a> {
    fn new(path: &'a str, source: &'a str) -> SvgParser<'a> {
        let mut line_starts = vec![0u32];
        for (index, byte) in source.bytes().enumerate() {
            if byte == b'\n' {
                line_starts.push(index as u32 + 1);
            }
        }
        SvgParser {
            path,
            source,
            line_starts,
            pos: 0,
            stack: Vec::new(),
            draw_insts: Vec::new(),
            text_ids: HashSet::new(),
            root_closed: false,
        }
    }

    fn location(&self, offset: usize) -> Location {
        let mut offset = offset.min(self.source.len());
        while offset > 0 && !self.source.is_char_boundary(offset) {
            offset -= 1;
        }
        let line_index = self
            .line_starts
            .partition_point(|start| *start as usize <= offset)
            .saturating_sub(1);
        let line_start = self.line_starts[line_index] as usize;
        let column = self.source[line_start..offset].chars().count() + 1;
        Location {
            file: Box::from(self.path),
            line: line_index as u32 + 1,
            column: column as u32,
        }
    }

    fn error_at(&self, offset: usize, message: impl Into<Box<str>>) -> PackError {
        PackError::new(message).at(self.location(offset))
    }

    fn parse(mut self) -> Result<SymbolShape, PackError> {
        if self.source.starts_with('\u{feff}') {
            self.pos = '\u{feff}'.len_utf8();
        }
        while self.pos < self.source.len() {
            if self.source.as_bytes()[self.pos] == b'<' {
                self.parse_markup()?;
            } else {
                let start = self.pos;
                let rest = &self.source[start..];
                let length = rest.find('<').unwrap_or(rest.len());
                self.pos = start + length;
                self.handle_text(start, self.pos)?;
            }
        }
        if let Some(frame) = self.stack.last() {
            return Err(self.error_at(
                self.source.len(),
                format!(
                    "unexpected end of file: unclosed element `<{}>`",
                    frame.name
                ),
            ));
        }
        if !self.root_closed {
            return Err(self.error_at(self.source.len(), "missing root `<svg>` element"));
        }
        Ok(SymbolShape {
            draw_insts: self.draw_insts,
        })
    }

    fn handle_text(&mut self, start: usize, end: usize) -> Result<(), PackError> {
        let chunk = &self.source[start..end];
        let is_text = matches!(
            self.stack.last().map(|frame| &frame.kind),
            Some(FrameKind::Text { .. })
        );
        if is_text {
            let decoded = match decode_entities(chunk) {
                Ok(decoded) => decoded,
                Err((offset, message)) => return Err(self.error_at(start + offset, message)),
            };
            if let Some(Frame {
                kind: FrameKind::Text { text, .. },
                ..
            }) = self.stack.last_mut()
            {
                text.push_str(&decoded);
            }
            return Ok(());
        }
        if chunk
            .chars()
            .all(|character| matches!(character, ' ' | '\t' | '\r' | '\n'))
        {
            return Ok(());
        }
        if let Some(frame) = self.stack.last() {
            return Err(self.error_at(
                start,
                format!("character data is not allowed inside `<{}>`", frame.name),
            ));
        }
        Err(self.error_at(
            start,
            "unexpected character data outside the root `<svg>` element",
        ))
    }

    fn skip_whitespace(&mut self) -> bool {
        let source = self.source;
        let bytes = source.as_bytes();
        let start = self.pos;
        while self.pos < bytes.len() && is_xml_whitespace(bytes[self.pos]) {
            self.pos += 1;
        }
        self.pos != start
    }

    fn parse_markup(&mut self) -> Result<(), PackError> {
        let start = self.pos;
        let rest = &self.source[start..];
        if rest.starts_with("<!--") {
            let Some(end) = rest[4..].find("-->") else {
                return Err(self.error_at(start, "unterminated comment"));
            };
            if rest[4..4 + end].contains("--") {
                return Err(self.error_at(start, "`--` is not allowed inside a comment"));
            }
            self.pos = start + 4 + end + 3;
            return Ok(());
        }
        if rest.starts_with("<![CDATA[") {
            return Err(self.error_at(start, "CDATA sections are not supported"));
        }
        if rest.starts_with("<!DOCTYPE") {
            return Err(self.error_at(start, "DOCTYPE declarations are not supported"));
        }
        if rest.starts_with("<!") {
            return Err(self.error_at(start, "unsupported markup declaration"));
        }
        if rest.starts_with("<?") {
            let Some(end) = rest[2..].find("?>") else {
                return Err(self.error_at(start, "unterminated processing instruction"));
            };
            self.pos = start + 2 + end + 2;
            return Ok(());
        }
        if rest.starts_with("</") {
            return self.parse_end_tag();
        }
        self.parse_start_tag()
    }

    fn parse_start_tag(&mut self) -> Result<(), PackError> {
        let tag_start = self.pos;
        let source = self.source;
        let bytes = source.as_bytes();
        self.pos += 1;
        let name_start = self.pos;
        while self.pos < bytes.len() && is_name_char(bytes[self.pos]) {
            self.pos += 1;
        }
        if self.pos == name_start {
            return Err(self.error_at(name_start, "expected an element name after `<`"));
        }
        if !is_name_start(bytes[name_start]) {
            return Err(self.error_at(name_start, "invalid element name"));
        }
        let name: Box<str> = Box::from(&source[name_start..self.pos]);
        let mut attrs: Vec<Attr> = Vec::new();
        let mut had_space = self.skip_whitespace();
        let self_closing = loop {
            if self.pos >= bytes.len() {
                return Err(self.error_at(tag_start, format!("unterminated start tag `<{name}>`")));
            }
            match bytes[self.pos] {
                b'>' => {
                    self.pos += 1;
                    break false;
                }
                b'/' => {
                    if bytes.get(self.pos + 1) == Some(&b'>') {
                        self.pos += 2;
                        break true;
                    }
                    return Err(self.error_at(self.pos, "expected `>` after `/` in a start tag"));
                }
                _ => {
                    if !had_space {
                        return Err(self.error_at(
                            self.pos,
                            format!("expected whitespace before an attribute in `<{name}>`"),
                        ));
                    }
                    let attr_start = self.pos;
                    if !is_name_start(bytes[self.pos]) {
                        return Err(self.error_at(attr_start, "expected an attribute name"));
                    }
                    while self.pos < bytes.len() && is_name_char(bytes[self.pos]) {
                        self.pos += 1;
                    }
                    let attr_name: Box<str> = Box::from(&source[attr_start..self.pos]);
                    self.skip_whitespace();
                    if self.pos >= bytes.len() || bytes[self.pos] != b'=' {
                        return Err(self.error_at(
                            self.pos.min(bytes.len()),
                            format!("expected `=` after attribute `{attr_name}`"),
                        ));
                    }
                    self.pos += 1;
                    self.skip_whitespace();
                    if self.pos >= bytes.len() {
                        return Err(self.error_at(
                            bytes.len(),
                            format!("unterminated attribute `{attr_name}`"),
                        ));
                    }
                    let quote = bytes[self.pos];
                    if quote != b'"' && quote != b'\'' {
                        return Err(self.error_at(
                            self.pos,
                            format!("attribute `{attr_name}` must have a quoted value"),
                        ));
                    }
                    self.pos += 1;
                    let value_start = self.pos;
                    while self.pos < bytes.len() && bytes[self.pos] != quote {
                        if bytes[self.pos] == b'<' {
                            return Err(self.error_at(
                                self.pos,
                                format!("`<` is not allowed in attribute `{attr_name}`"),
                            ));
                        }
                        self.pos += 1;
                    }
                    if self.pos >= bytes.len() {
                        return Err(self.error_at(
                            value_start,
                            format!("unterminated value of attribute `{attr_name}`"),
                        ));
                    }
                    let raw_value = &source[value_start..self.pos];
                    let value = match decode_entities(raw_value) {
                        Ok(value) => value,
                        Err((offset, message)) => {
                            return Err(self.error_at(value_start + offset, message))
                        }
                    };
                    self.pos += 1;
                    if attrs
                        .iter()
                        .any(|attr| attr.name.as_ref() == attr_name.as_ref())
                    {
                        return Err(
                            self.error_at(attr_start, format!("duplicate attribute `{attr_name}`"))
                        );
                    }
                    attrs.push(Attr {
                        name: attr_name,
                        value: value.into_boxed_str(),
                        offset: attr_start,
                    });
                    had_space = self.skip_whitespace();
                }
            }
        };
        self.start_element(name, attrs, self_closing, tag_start)
    }

    fn parse_end_tag(&mut self) -> Result<(), PackError> {
        let tag_start = self.pos;
        let source = self.source;
        let bytes = source.as_bytes();
        self.pos += 2;
        let name_start = self.pos;
        while self.pos < bytes.len() && is_name_char(bytes[self.pos]) {
            self.pos += 1;
        }
        if self.pos == name_start {
            return Err(self.error_at(name_start, "expected an element name in a closing tag"));
        }
        if !is_name_start(bytes[name_start]) {
            return Err(self.error_at(name_start, "invalid closing tag name"));
        }
        let name: Box<str> = Box::from(&source[name_start..self.pos]);
        self.skip_whitespace();
        if self.pos >= bytes.len() {
            return Err(self.error_at(tag_start, format!("unterminated closing tag `</{name}>`")));
        }
        if bytes[self.pos] != b'>' {
            return Err(self.error_at(
                self.pos,
                format!("expected `>` after closing tag name `{name}`"),
            ));
        }
        self.pos += 1;
        let Some(frame) = self.stack.pop() else {
            return Err(self.error_at(tag_start, format!("unexpected closing tag `</{name}>`")));
        };
        if frame.name.as_ref() != name.as_ref() {
            return Err(self.error_at(
                tag_start,
                format!("mismatched closing tag `</{name}>` for `<{}>`", frame.name),
            ));
        }
        self.finish_frame(frame);
        Ok(())
    }

    fn close_top(&mut self) {
        if let Some(frame) = self.stack.pop() {
            self.finish_frame(frame);
        }
    }

    fn finish_frame(&mut self, frame: Frame) {
        if let FrameKind::Text {
            pos,
            size,
            align,
            color,
            id,
            text,
        } = frame.kind
        {
            self.draw_insts.push(DrawInst::Text {
                pos,
                size,
                align,
                id,
                text: text.into_boxed_str(),
                color,
            });
        }
        if self.stack.is_empty() {
            self.root_closed = true;
        }
    }

    fn length_attr(&self, attr: &Attr, value: &str) -> Result<f32, PackError> {
        parse_plain_number(value).ok_or_else(|| {
            self.error_at(
                attr.offset,
                format!(
                    "attribute `{}` must be a finite plain number, found `{}`",
                    attr.name,
                    value.trim()
                ),
            )
        })
    }

    fn start_element(
        &mut self,
        raw_name: Box<str>,
        attrs: Vec<Attr>,
        self_closing: bool,
        offset: usize,
    ) -> Result<(), PackError> {
        let local = local_name(&raw_name).map_err(|message| self.error_at(offset, message))?;
        if self.stack.is_empty() {
            if self.root_closed {
                return Err(self.error_at(
                    offset,
                    format!("unexpected element `<{raw_name}>` after the root `<svg>` element"),
                ));
            }
            if local.as_ref() != "svg" {
                return Err(self.error_at(
                    offset,
                    format!("expected root element `<svg>`, found `<{raw_name}>`"),
                ));
            }
        } else if local.as_ref() == "svg" {
            return Err(self.error_at(offset, "nested `<svg>` elements are not supported"));
        }
        let parent_style = match self.stack.last() {
            None => Style::default(),
            Some(Frame {
                kind: FrameKind::Group { style },
                ..
            }) => *style,
            Some(Frame {
                kind: FrameKind::Text { .. },
                ..
            }) => {
                return Err(self.error_at(
                    offset,
                    format!("unsupported element `<{raw_name}>` inside `<text>`"),
                ))
            }
            Some(Frame {
                kind: FrameKind::Shape,
                name,
            }) => {
                return Err(self.error_at(
                    offset,
                    format!("element `<{name}>` cannot contain child elements"),
                ))
            }
        };
        if !matches!(
            local.as_ref(),
            "svg" | "g" | "path" | "line" | "polyline" | "polygon" | "rect" | "circle" | "text"
        ) {
            return Err(self.error_at(offset, format!("unsupported element `<{local}>`")));
        }

        let mut style = parent_style;
        let mut path_segs: Vec<PathSeg> = Vec::new();
        let mut x1 = 0.0f32;
        let mut y1 = 0.0f32;
        let mut x2 = 0.0f32;
        let mut y2 = 0.0f32;
        let mut x = 0.0f32;
        let mut y = 0.0f32;
        let mut width = 0.0f32;
        let mut height = 0.0f32;
        let mut cx = 0.0f32;
        let mut cy = 0.0f32;
        let mut radius = 0.0f32;
        let mut points: Vec<(f32, f32)> = Vec::new();
        let mut text_id: Option<Box<str>> = None;

        for attr in attrs {
            let attr_name = attr.name.as_ref();
            let attr_value = attr.value.as_ref();
            if is_ignored_attribute(attr_name) {
                continue;
            }
            if let Some(handled) = apply_presentation(attr_name, attr_value, &mut style) {
                handled.map_err(|message| self.error_at(attr.offset, message))?;
                continue;
            }
            match (local.as_ref(), attr_name) {
                ("svg", "width") | ("svg", "height") | ("svg", "version") => {}
                (_, "id") => {
                    if local.as_ref() == "text" {
                        if attr_value.is_empty() {
                            return Err(
                                self.error_at(attr.offset, "text element `id` must not be empty")
                            );
                        }
                        let id: Box<str> = Box::from(attr_value);
                        if !self.text_ids.insert(id.clone()) {
                            return Err(self.error_at(
                                attr.offset,
                                format!("duplicate text element id `{attr_value}`"),
                            ));
                        }
                        text_id = Some(id);
                    }
                }
                (_, "class") => {}
                (_, "viewBox") => {
                    return Err(self.error_at(attr.offset, "`viewBox` is not supported"));
                }
                (_, "transform") => {
                    return Err(self.error_at(attr.offset, "`transform` is not supported"));
                }
                (_, "style") => {
                    return Err(self.error_at(attr.offset, "inline `style` is not supported"));
                }
                ("path", "d") => {
                    path_segs = parse_path_data(attr_value).map_err(|message| {
                        self.error_at(attr.offset, format!("invalid path data: {message}"))
                    })?;
                }
                ("line", "x1") => x1 = self.length_attr(&attr, attr_value)?,
                ("line", "y1") => y1 = self.length_attr(&attr, attr_value)?,
                ("line", "x2") => x2 = self.length_attr(&attr, attr_value)?,
                ("line", "y2") => y2 = self.length_attr(&attr, attr_value)?,
                ("polyline", "points") | ("polygon", "points") => {
                    let values = parse_point_list(attr_value).map_err(|message| {
                        self.error_at(
                            attr.offset,
                            format!("invalid `points` attribute: {message}"),
                        )
                    })?;
                    if values.len() % 2 != 0 {
                        return Err(self.error_at(
                            attr.offset,
                            "`points` must contain whole coordinate pairs",
                        ));
                    }
                    points = values
                        .chunks_exact(2)
                        .map(|pair| (pair[0], pair[1]))
                        .collect();
                }
                ("rect", "x") => x = self.length_attr(&attr, attr_value)?,
                ("rect", "y") => y = self.length_attr(&attr, attr_value)?,
                ("rect", "width") => {
                    let value = self.length_attr(&attr, attr_value)?;
                    if value < 0.0 {
                        return Err(self.error_at(attr.offset, "rect width must not be negative"));
                    }
                    width = value;
                }
                ("rect", "height") => {
                    let value = self.length_attr(&attr, attr_value)?;
                    if value < 0.0 {
                        return Err(self.error_at(attr.offset, "rect height must not be negative"));
                    }
                    height = value;
                }
                ("rect", "rx") | ("rect", "ry") => {
                    let value = self.length_attr(&attr, attr_value)?;
                    if value < 0.0 {
                        return Err(self.error_at(
                            attr.offset,
                            format!("attribute `{attr_name}` must not be negative"),
                        ));
                    }
                    if value > 0.0 {
                        return Err(self.error_at(
                            attr.offset,
                            "rounded rectangles are not supported: `rx` and `ry` must be absent or zero",
                        ));
                    }
                }
                ("circle", "cx") => cx = self.length_attr(&attr, attr_value)?,
                ("circle", "cy") => cy = self.length_attr(&attr, attr_value)?,
                ("circle", "r") => {
                    let value = self.length_attr(&attr, attr_value)?;
                    if value < 0.0 {
                        return Err(
                            self.error_at(attr.offset, "circle radius must not be negative")
                        );
                    }
                    radius = value;
                }
                ("text", "x") => x = self.length_attr(&attr, attr_value)?,
                ("text", "y") => y = self.length_attr(&attr, attr_value)?,
                _ => {
                    return Err(self.error_at(
                        attr.offset,
                        format!("unsupported attribute `{attr_name}` on `<{local}>`"),
                    ))
                }
            }
        }

        if local.as_ref() == "text" {
            let Some(color) = style.fill_paint() else {
                return Err(self.error_at(
                    offset,
                    "text elements require a fill colour; `fill=\"none\"` is not supported",
                ));
            };
            if style.stroke_paint().is_some() {
                return Err(self.error_at(
                    offset,
                    "stroked text is not supported: text must have no stroke",
                ));
            }
            let frame = Frame {
                name: raw_name,
                kind: FrameKind::Text {
                    pos: Vec2::new(x, -y),
                    size: style.font_size,
                    align: style.text_anchor,
                    color,
                    id: text_id,
                    text: String::new(),
                },
            };
            self.stack.push(frame);
            if self_closing {
                self.close_top();
            }
            return Ok(());
        }

        if local.as_ref() == "svg" || local.as_ref() == "g" {
            let frame = Frame {
                name: raw_name,
                kind: FrameKind::Group { style },
            };
            self.stack.push(frame);
            if self_closing {
                self.close_top();
            }
            return Ok(());
        }

        match local.as_ref() {
            "path" => {
                self.draw_insts.push(DrawInst::BeginPath {
                    stroke: style.stroke_paint(),
                    fill: style.fill_paint(),
                });
                for seg in path_segs {
                    match seg {
                        PathSeg::Move(to_x, to_y) => {
                            self.draw_insts
                                .push(DrawInst::MoveTo(Vec2::new(to_x, -to_y)));
                        }
                        PathSeg::Line(to_x, to_y) => {
                            self.draw_insts
                                .push(DrawInst::LineTo(Vec2::new(to_x, -to_y)));
                        }
                    }
                }
                self.draw_insts.push(DrawInst::EndPath);
            }
            "line" => {
                self.draw_insts.push(DrawInst::BeginPath {
                    stroke: style.stroke_paint(),
                    fill: None,
                });
                self.draw_insts.push(DrawInst::MoveTo(Vec2::new(x1, -y1)));
                self.draw_insts.push(DrawInst::LineTo(Vec2::new(x2, -y2)));
                self.draw_insts.push(DrawInst::EndPath);
            }
            "polyline" | "polygon" => {
                if !points.is_empty() {
                    let close = local.as_ref() == "polygon";
                    let first = points[0];
                    self.draw_insts.push(DrawInst::BeginPath {
                        stroke: style.stroke_paint(),
                        fill: style.fill_paint(),
                    });
                    self.draw_insts
                        .push(DrawInst::MoveTo(Vec2::new(first.0, -first.1)));
                    for &(px, py) in &points[1..] {
                        self.draw_insts.push(DrawInst::LineTo(Vec2::new(px, -py)));
                    }
                    if close {
                        self.draw_insts
                            .push(DrawInst::LineTo(Vec2::new(first.0, -first.1)));
                    }
                    self.draw_insts.push(DrawInst::EndPath);
                }
            }
            "rect" => {
                let right = x + width;
                let bottom = y + height;
                if !right.is_finite() || !bottom.is_finite() {
                    return Err(self.error_at(offset, "rect geometry is not finite"));
                }
                if width > 0.0 && height > 0.0 {
                    self.draw_insts.push(DrawInst::BeginPath {
                        stroke: style.stroke_paint(),
                        fill: style.fill_paint(),
                    });
                    self.draw_insts.push(DrawInst::MoveTo(Vec2::new(x, -y)));
                    self.draw_insts.push(DrawInst::LineTo(Vec2::new(right, -y)));
                    self.draw_insts
                        .push(DrawInst::LineTo(Vec2::new(right, -bottom)));
                    self.draw_insts
                        .push(DrawInst::LineTo(Vec2::new(x, -bottom)));
                    self.draw_insts.push(DrawInst::LineTo(Vec2::new(x, -y)));
                    self.draw_insts.push(DrawInst::EndPath);
                }
            }
            "circle" => {
                if radius > 0.0 {
                    self.draw_insts.push(DrawInst::Circle {
                        centre: Vec2::new(cx, -cy),
                        radius,
                        stroke: style.stroke_paint(),
                        fill: style.fill_paint(),
                    });
                }
            }
            _ => {}
        }

        self.stack.push(Frame {
            name: raw_name,
            kind: FrameKind::Shape,
        });
        if self_closing {
            self.close_top();
        }
        Ok(())
    }
}

fn local_name(raw: &str) -> Result<Box<str>, Box<str>> {
    match raw.split_once(':') {
        Some((prefix, local)) => {
            if prefix.is_empty() || local.is_empty() || local.contains(':') {
                Err(format!("invalid qualified name `{raw}`").into_boxed_str())
            } else {
                Ok(Box::from(local))
            }
        }
        None => Ok(Box::from(raw)),
    }
}

fn is_ignored_attribute(name: &str) -> bool {
    name == "xmlns" || name.contains(':') || name.starts_with("data-")
}

fn is_xml_whitespace(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n')
}

fn is_name_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte == b':'
}

fn is_name_char(byte: u8) -> bool {
    is_name_start(byte) || byte.is_ascii_digit() || matches!(byte, b'-' | b'.')
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn parse_paint(value: &str) -> Result<Option<Rgb>, Box<str>> {
    let text = value.trim();
    if text.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    let Some(hex) = text.strip_prefix('#') else {
        return Err(
            format!("expected `none`, `#rgb` or `#rrggbb`, found `{text}`").into_boxed_str(),
        );
    };
    let bytes = hex.as_bytes();
    match bytes.len() {
        3 => {
            let mut channels = [0u8; 3];
            for (index, byte) in bytes.iter().enumerate() {
                let Some(value) = hex_value(*byte) else {
                    return Err(
                        format!("expected `none`, `#rgb` or `#rrggbb`, found `{text}`")
                            .into_boxed_str(),
                    );
                };
                channels[index] = value * 17;
            }
            Ok(Some((channels[0], channels[1], channels[2])))
        }
        6 => {
            let mut channels = [0u8; 3];
            for (index, slot) in channels.iter_mut().enumerate() {
                let Some(high) = hex_value(bytes[index * 2]) else {
                    return Err(
                        format!("expected `none`, `#rgb` or `#rrggbb`, found `{text}`")
                            .into_boxed_str(),
                    );
                };
                let Some(low) = hex_value(bytes[index * 2 + 1]) else {
                    return Err(
                        format!("expected `none`, `#rgb` or `#rrggbb`, found `{text}`")
                            .into_boxed_str(),
                    );
                };
                *slot = high * 16 + low;
            }
            Ok(Some((channels[0], channels[1], channels[2])))
        }
        _ => Err(format!("expected `none`, `#rgb` or `#rrggbb`, found `{text}`").into_boxed_str()),
    }
}

fn apply_presentation(name: &str, value: &str, style: &mut Style) -> Option<Result<(), Box<str>>> {
    let result = match name {
        "fill" => parse_paint(value)
            .map(|paint| style.fill = paint)
            .map_err(|message| format!("attribute `fill`: {message}").into_boxed_str()),
        "stroke" => parse_paint(value)
            .map(|paint| style.stroke = paint)
            .map_err(|message| format!("attribute `stroke`: {message}").into_boxed_str()),
        "stroke-width" => match parse_plain_number(value) {
            Some(width) if width >= 0.0 => {
                style.stroke_width = width;
                Ok(())
            }
            _ => Err(format!(
                "attribute `stroke-width` must be a finite non-negative number, found `{}`",
                value.trim()
            )
            .into_boxed_str()),
        },
        "fill-opacity" => match parse_plain_number(value) {
            Some(opacity) => {
                style.fill_opacity = opacity.clamp(0.0, 1.0);
                Ok(())
            }
            None => Err(format!(
                "attribute `fill-opacity` must be a finite number, found `{}`",
                value.trim()
            )
            .into_boxed_str()),
        },
        "stroke-opacity" => match parse_plain_number(value) {
            Some(opacity) => {
                style.stroke_opacity = opacity.clamp(0.0, 1.0);
                Ok(())
            }
            None => Err(format!(
                "attribute `stroke-opacity` must be a finite number, found `{}`",
                value.trim()
            )
            .into_boxed_str()),
        },
        "font-size" => match parse_plain_number(value) {
            Some(size) if size > 0.0 => {
                style.font_size = size;
                Ok(())
            }
            _ => Err(format!(
                "attribute `font-size` must be a finite positive number, found `{}`",
                value.trim()
            )
            .into_boxed_str()),
        },
        "text-anchor" => match value.trim() {
            "start" => {
                style.text_anchor = TextAlign::Left;
                Ok(())
            }
            "middle" => {
                style.text_anchor = TextAlign::Center;
                Ok(())
            }
            "end" => {
                style.text_anchor = TextAlign::Right;
                Ok(())
            }
            other => Err(format!(
                "attribute `text-anchor` must be `start`, `middle` or `end`, found `{other}`"
            )
            .into_boxed_str()),
        },
        "fill-rule" => {
            let text = value.trim();
            if text.eq_ignore_ascii_case("nonzero") {
                Ok(())
            } else if text.eq_ignore_ascii_case("evenodd") {
                Err(Box::from("`fill-rule=\"evenodd\"` is not supported"))
            } else {
                Err(
                    format!("attribute `fill-rule` must be `nonzero`, found `{text}`")
                        .into_boxed_str(),
                )
            }
        }
        _ => return None,
    };
    Some(result)
}

fn scan_number(bytes: &[u8], start: usize) -> Option<usize> {
    let mut pos = start;
    if matches!(bytes.get(pos), Some(b'+') | Some(b'-')) {
        pos += 1;
    }
    let mut digits = false;
    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
        pos += 1;
        digits = true;
    }
    if pos < bytes.len() && bytes[pos] == b'.' {
        pos += 1;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() {
            pos += 1;
            digits = true;
        }
    }
    if !digits {
        return None;
    }
    if pos < bytes.len() && matches!(bytes[pos], b'e' | b'E') {
        pos += 1;
        if matches!(bytes.get(pos), Some(b'+') | Some(b'-')) {
            pos += 1;
        }
        let exponent_start = pos;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() {
            pos += 1;
        }
        if pos == exponent_start {
            return None;
        }
    }
    Some(pos)
}

fn parse_plain_number(value: &str) -> Option<f32> {
    let text = value.trim();
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let end = scan_number(bytes, 0)?;
    if end != bytes.len() {
        return None;
    }
    let number = text.parse::<f64>().ok()? as f32;
    number.is_finite().then_some(number)
}

fn parse_path_number(
    data: &str,
    bytes: &[u8],
    pos: &mut usize,
    allow_comma: bool,
) -> Result<f32, Box<str>> {
    while *pos < bytes.len() && is_xml_whitespace(bytes[*pos]) {
        *pos += 1;
    }
    if allow_comma && bytes.get(*pos) == Some(&b',') {
        *pos += 1;
        while *pos < bytes.len() && is_xml_whitespace(bytes[*pos]) {
            *pos += 1;
        }
    }
    let start = *pos;
    let Some(end) = scan_number(bytes, start) else {
        return Err(Box::from("expected a number in path data"));
    };
    let number = data[start..end]
        .parse::<f64>()
        .map_err(|_| Box::from("invalid number in path data"))? as f32;
    if !number.is_finite() {
        return Err(Box::from("path data contains a non-finite number"));
    }
    *pos = end;
    Ok(number)
}

fn parse_path_data(data: &str) -> Result<Vec<PathSeg>, Box<str>> {
    let bytes = data.as_bytes();
    let mut pos = 0usize;
    let mut segs: Vec<PathSeg> = Vec::new();
    let mut command: Option<u8> = None;
    let mut current = (0.0f32, 0.0f32);
    let mut start_point = (0.0f32, 0.0f32);
    let mut open = false;
    let mut first = true;
    while pos < bytes.len() && is_xml_whitespace(bytes[pos]) {
        pos += 1;
    }
    if pos >= bytes.len() {
        return Ok(segs);
    }
    loop {
        while pos < bytes.len() && is_xml_whitespace(bytes[pos]) {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let explicit = bytes[pos].is_ascii_alphabetic();
        if explicit {
            let letter = bytes[pos];
            pos += 1;
            match letter {
                b'M' | b'm' | b'L' | b'l' | b'H' | b'h' | b'V' | b'v' | b'Z' | b'z' => {}
                b'C' | b'c' | b'S' | b's' | b'Q' | b'q' | b'T' | b't' | b'A' | b'a' => {
                    return Err(format!(
                        "curve and arc command `{}` is not supported",
                        letter as char
                    )
                    .into_boxed_str());
                }
                _ => {
                    return Err(
                        format!("unsupported path command `{}`", letter as char).into_boxed_str()
                    )
                }
            }
            command = Some(letter);
        } else {
            match command {
                Some(b'L') | Some(b'l') | Some(b'H') | Some(b'h') | Some(b'V') | Some(b'v') => {}
                _ => return Err(Box::from("expected a path command")),
            }
        }
        let Some(letter) = command else {
            return Err(Box::from("expected a path command"));
        };
        if first {
            if !matches!(letter, b'M' | b'm') {
                return Err(format!(
                    "path data must start with `M` or `m`, found `{}`",
                    letter as char
                )
                .into_boxed_str());
            }
            first = false;
        }
        match letter {
            b'Z' | b'z' => {
                if !open {
                    return Err(Box::from("closepath without an open subpath"));
                }
                segs.push(PathSeg::Line(start_point.0, start_point.1));
                current = start_point;
                open = false;
                command = None;
            }
            b'M' | b'm' => {
                let x = parse_path_number(data, bytes, &mut pos, false)?;
                let y = parse_path_number(data, bytes, &mut pos, true)?;
                let target = if letter == b'm' {
                    (current.0 + x, current.1 + y)
                } else {
                    (x, y)
                };
                if !target.0.is_finite() || !target.1.is_finite() {
                    return Err(Box::from("path coordinates are not finite"));
                }
                current = target;
                start_point = target;
                open = true;
                segs.push(PathSeg::Move(target.0, target.1));
                command = Some(if letter == b'm' { b'l' } else { b'L' });
            }
            b'L' | b'l' => {
                let x = parse_path_number(data, bytes, &mut pos, !explicit)?;
                let y = parse_path_number(data, bytes, &mut pos, true)?;
                let target = if letter == b'l' {
                    (current.0 + x, current.1 + y)
                } else {
                    (x, y)
                };
                if !target.0.is_finite() || !target.1.is_finite() {
                    return Err(Box::from("path coordinates are not finite"));
                }
                if !open {
                    segs.push(PathSeg::Move(current.0, current.1));
                    open = true;
                }
                segs.push(PathSeg::Line(target.0, target.1));
                current = target;
            }
            b'H' | b'h' => {
                let x = parse_path_number(data, bytes, &mut pos, !explicit)?;
                let target = if letter == b'h' {
                    (current.0 + x, current.1)
                } else {
                    (x, current.1)
                };
                if !target.0.is_finite() || !target.1.is_finite() {
                    return Err(Box::from("path coordinates are not finite"));
                }
                if !open {
                    segs.push(PathSeg::Move(current.0, current.1));
                    open = true;
                }
                segs.push(PathSeg::Line(target.0, target.1));
                current = target;
            }
            b'V' | b'v' => {
                let y = parse_path_number(data, bytes, &mut pos, !explicit)?;
                let target = if letter == b'v' {
                    (current.0, current.1 + y)
                } else {
                    (current.0, y)
                };
                if !target.0.is_finite() || !target.1.is_finite() {
                    return Err(Box::from("path coordinates are not finite"));
                }
                if !open {
                    segs.push(PathSeg::Move(current.0, current.1));
                    open = true;
                }
                segs.push(PathSeg::Line(target.0, target.1));
                current = target;
            }
            _ => return Err(Box::from("expected a path command")),
        }
    }
    Ok(segs)
}

fn parse_point_list(text: &str) -> Result<Vec<f32>, Box<str>> {
    let bytes = text.as_bytes();
    let mut pos = 0usize;
    let mut values: Vec<f32> = Vec::new();
    while pos < bytes.len() && is_xml_whitespace(bytes[pos]) {
        pos += 1;
    }
    if pos >= bytes.len() {
        return Ok(values);
    }
    loop {
        let start = pos;
        let Some(end) = scan_number(bytes, start) else {
            return Err(Box::from("expected a number"));
        };
        let value = text[start..end]
            .parse::<f64>()
            .map_err(|_| Box::from("invalid number"))? as f32;
        if !value.is_finite() {
            return Err(Box::from("coordinate is not finite"));
        }
        values.push(value);
        pos = end;
        let mut had_separator = false;
        while pos < bytes.len() && is_xml_whitespace(bytes[pos]) {
            pos += 1;
            had_separator = true;
        }
        if pos < bytes.len() && bytes[pos] == b',' {
            pos += 1;
            had_separator = true;
            while pos < bytes.len() && is_xml_whitespace(bytes[pos]) {
                pos += 1;
            }
            if pos < bytes.len() && bytes[pos] == b',' {
                return Err(Box::from("unexpected `,` between coordinates"));
            }
            if pos >= bytes.len() {
                return Err(Box::from("trailing `,`"));
            }
        }
        if pos >= bytes.len() {
            break;
        }
        if !had_separator {
            return Err(Box::from("expected whitespace or `,` between coordinates"));
        }
    }
    Ok(values)
}

fn is_xml_char(character: char) -> bool {
    matches!(
        character as u32,
        0x9 | 0xA | 0xD | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
    )
}

fn decode_entities(raw: &str) -> Result<String, (usize, Box<str>)> {
    if !raw.contains('&') {
        return Ok(raw.to_owned());
    }
    let bytes = raw.as_bytes();
    let mut output = String::with_capacity(raw.len());
    let mut pos = 0usize;
    while pos < bytes.len() {
        if bytes[pos] != b'&' {
            let character = raw[pos..]
                .chars()
                .next()
                .expect("position is inside the source");
            output.push(character);
            pos += character.len_utf8();
            continue;
        }
        let amp = pos;
        pos += 1;
        let Some(semicolon_rel) = raw[pos..].find(';') else {
            return Err((amp, Box::from("unterminated entity reference")));
        };
        let semicolon = pos + semicolon_rel;
        let name = &raw[pos..semicolon];
        if name.is_empty() {
            return Err((amp, Box::from("empty entity reference")));
        }
        if let Some(number) = name.strip_prefix('#') {
            let (radix, digits) = if let Some(hex) = number
                .strip_prefix('x')
                .or_else(|| number.strip_prefix('X'))
            {
                (16u32, hex)
            } else {
                (10u32, number)
            };
            if digits.is_empty() {
                return Err((amp, Box::from("empty numeric character reference")));
            }
            let mut value = 0u32;
            for character in digits.chars() {
                let Some(digit) = character.to_digit(radix) else {
                    return Err((amp, Box::from("invalid numeric character reference")));
                };
                let Some(next) = value
                    .checked_mul(radix)
                    .and_then(|current| current.checked_add(digit))
                else {
                    return Err((
                        amp,
                        Box::from("numeric character reference is out of range"),
                    ));
                };
                value = next;
            }
            let Some(character) = char::from_u32(value) else {
                return Err((
                    amp,
                    Box::from("numeric character reference is not a character"),
                ));
            };
            if !is_xml_char(character) {
                return Err((
                    amp,
                    Box::from("numeric character reference is not allowed in XML"),
                ));
            }
            output.push(character);
        } else {
            let character = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                _ => {
                    return Err((
                        amp,
                        format!("unknown entity reference `&{name};`").into_boxed_str(),
                    ))
                }
            };
            output.push(character);
        }
        pos = semicolon + 1;
    }
    Ok(output)
}

fn utf8_error(path: &str, bytes: &[u8], offset: usize) -> PackError {
    let offset = offset.min(bytes.len());
    let mut line = 1u32;
    let mut line_start = 0usize;
    for (index, byte) in bytes[..offset].iter().enumerate() {
        if *byte == b'\n' {
            line += 1;
            line_start = index + 1;
        }
    }
    let column = String::from_utf8_lossy(&bytes[line_start..offset])
        .chars()
        .count()
        + 1;
    PackError::new("SVG file is not valid UTF-8").at(Location {
        file: Box::from(path),
        line,
        column: column as u32,
    })
}

#[cfg(test)]
mod tests {
    use super::parse_symbol_shape;
    use crate::asset::ResourceAsset;
    use crate::error::PackError;
    use crate::shape::{DrawInst, StrokeStyle, SymbolShape, TextAlign};
    use ccineud_util::math::{Rgba, Vec2};

    const PATH: &str = "symbols/test.svg";

    fn parse(source: &str) -> SymbolShape {
        parse_symbol_shape(source.as_bytes(), PATH).expect("SVG should parse")
    }

    fn parse_error(source: &str) -> PackError {
        parse_symbol_shape(source.as_bytes(), PATH).expect_err("SVG should be rejected")
    }

    fn black_fill() -> Option<Rgba> {
        Some(Rgba::rgb(0, 0, 0))
    }

    #[test]
    fn path_commands_and_y_flip() {
        let shape = parse(
            "<svg xmlns=\"http://www.w3.org/2000/svg\"><path d=\"M 0 1 L 2 3 H 4 V 5 Z\"/></svg>",
        );
        assert_eq!(
            shape.draw_insts,
            vec![
                DrawInst::BeginPath {
                    stroke: None,
                    fill: black_fill(),
                },
                DrawInst::MoveTo(Vec2::new(0.0, -1.0)),
                DrawInst::LineTo(Vec2::new(2.0, -3.0)),
                DrawInst::LineTo(Vec2::new(4.0, -3.0)),
                DrawInst::LineTo(Vec2::new(4.0, -5.0)),
                DrawInst::LineTo(Vec2::new(0.0, -1.0)),
                DrawInst::EndPath,
            ]
        );
    }

    #[test]
    fn relative_path_commands_implicit_repeats_and_new_subpath_after_close() {
        let shape = parse("<svg><path d=\"m1 2 3 4 l1 1 h2 v-1 z l1 1\"/></svg>");
        assert_eq!(
            shape.draw_insts,
            vec![
                DrawInst::BeginPath {
                    stroke: None,
                    fill: black_fill(),
                },
                DrawInst::MoveTo(Vec2::new(1.0, -2.0)),
                DrawInst::LineTo(Vec2::new(4.0, -6.0)),
                DrawInst::LineTo(Vec2::new(5.0, -7.0)),
                DrawInst::LineTo(Vec2::new(7.0, -7.0)),
                DrawInst::LineTo(Vec2::new(7.0, -6.0)),
                DrawInst::LineTo(Vec2::new(1.0, -2.0)),
                DrawInst::MoveTo(Vec2::new(1.0, -2.0)),
                DrawInst::LineTo(Vec2::new(2.0, -3.0)),
                DrawInst::EndPath,
            ]
        );
    }

    #[test]
    fn empty_path_is_accepted_as_empty_geometry() {
        let shape = parse("<svg><path d=\"\"/></svg>");
        assert_eq!(
            shape.draw_insts,
            vec![
                DrawInst::BeginPath {
                    stroke: None,
                    fill: black_fill(),
                },
                DrawInst::EndPath,
            ]
        );
    }

    #[test]
    fn presentation_attributes_inherit_through_groups() {
        let shape = parse(
            "<svg fill=\"#fff\" stroke=\"#000\" stroke-width=\"2\" width=\"10\" height=\"20\">\n\
               <g fill-opacity=\"0.5\" stroke-opacity=\"0.25\">\n\
                 <path d=\"M0 0 L1 0\"/>\n\
                 <g fill=\"#f00\" stroke=\"none\"><path d=\"M0 0 L1 1\"/></g>\n\
               </g>\n\
             </svg>",
        );
        let stroke = StrokeStyle {
            color: Rgba::with_alpha(0, 0, 0, 64),
            width: 2.0,
        };
        assert_eq!(
            shape.draw_insts[0],
            DrawInst::BeginPath {
                stroke: Some(stroke),
                fill: Some(Rgba::with_alpha(255, 255, 255, 128)),
            }
        );
        assert_eq!(
            shape.draw_insts[4],
            DrawInst::BeginPath {
                stroke: None,
                fill: Some(Rgba::with_alpha(255, 0, 0, 128)),
            }
        );
    }

    #[test]
    fn line_uses_stroke_only_and_parses_hex_colors() {
        let shape = parse(
            "<svg><line x1=\"0\" y1=\"0\" x2=\"2\" y2=\"3\" fill=\"#abc\" \
             stroke=\"#102030\" stroke-width=\"0.5\"/></svg>",
        );
        assert_eq!(
            shape.draw_insts,
            vec![
                DrawInst::BeginPath {
                    stroke: Some(StrokeStyle {
                        color: Rgba::rgb(0x10, 0x20, 0x30),
                        width: 0.5,
                    }),
                    fill: None,
                },
                DrawInst::MoveTo(Vec2::new(0.0, 0.0)),
                DrawInst::LineTo(Vec2::new(2.0, -3.0)),
                DrawInst::EndPath,
            ]
        );
    }

    #[test]
    fn polyline_and_polygon_close_only_the_polygon() {
        let polyline = parse(
            "<svg><polyline points=\"0,0 1,0 1,1\" fill=\"none\" \
             stroke=\"#000\"/></svg>",
        );
        assert_eq!(
            polyline.draw_insts,
            vec![
                DrawInst::BeginPath {
                    stroke: Some(StrokeStyle {
                        color: Rgba::rgb(0, 0, 0),
                        width: 1.0,
                    }),
                    fill: None,
                },
                DrawInst::MoveTo(Vec2::new(0.0, 0.0)),
                DrawInst::LineTo(Vec2::new(1.0, 0.0)),
                DrawInst::LineTo(Vec2::new(1.0, -1.0)),
                DrawInst::EndPath,
            ]
        );

        let polygon = parse("<svg><polygon points=\"0 0 1 0 1 1\" fill=\"#0f0\"/></svg>");
        assert_eq!(
            polygon.draw_insts,
            vec![
                DrawInst::BeginPath {
                    stroke: None,
                    fill: Some(Rgba::rgb(0, 255, 0)),
                },
                DrawInst::MoveTo(Vec2::new(0.0, 0.0)),
                DrawInst::LineTo(Vec2::new(1.0, 0.0)),
                DrawInst::LineTo(Vec2::new(1.0, -1.0)),
                DrawInst::LineTo(Vec2::new(0.0, 0.0)),
                DrawInst::EndPath,
            ]
        );
    }

    #[test]
    fn rect_expands_to_four_edges_and_circle_maps_to_one_instruction() {
        let rect = parse(
            "<svg><rect x=\"1\" y=\"2\" width=\"3\" height=\"4\" rx=\"0\" \
             fill=\"#ff0000\"/></svg>",
        );
        assert_eq!(
            rect.draw_insts,
            vec![
                DrawInst::BeginPath {
                    stroke: None,
                    fill: Some(Rgba::rgb(255, 0, 0)),
                },
                DrawInst::MoveTo(Vec2::new(1.0, -2.0)),
                DrawInst::LineTo(Vec2::new(4.0, -2.0)),
                DrawInst::LineTo(Vec2::new(4.0, -6.0)),
                DrawInst::LineTo(Vec2::new(1.0, -6.0)),
                DrawInst::LineTo(Vec2::new(1.0, -2.0)),
                DrawInst::EndPath,
            ]
        );

        let circle = parse("<svg><circle cx=\"1\" cy=\"2\" r=\"3\" fill=\"#00ff00\"/></svg>");
        assert_eq!(
            circle.draw_insts,
            vec![DrawInst::Circle {
                centre: Vec2::new(1.0, -2.0),
                radius: 3.0,
                stroke: None,
                fill: Some(Rgba::rgb(0, 255, 0)),
            }]
        );
        assert!(parse("<svg><circle r=\"0\"/></svg>").draw_insts.is_empty());
    }

    #[test]
    fn text_style_entities_and_identity() {
        let shape = parse(
            "<svg><g font-size=\"20\" text-anchor=\"middle\" fill=\"#ff0000\">\
             <text x=\"1\" y=\"2\" id=\"label\" fill-opacity=\"0.5\">\
             A &amp; B &#65; &#x42;</text></g></svg>",
        );
        assert_eq!(
            shape.draw_insts,
            vec![DrawInst::Text {
                pos: Vec2::new(1.0, -2.0),
                size: 20.0,
                align: TextAlign::Center,
                id: Some(Box::from("label")),
                text: Box::from("A & B A B"),
                color: Rgba::with_alpha(255, 0, 0, 128),
            }]
        );

        let default = parse("<svg><text>plain</text></svg>");
        assert_eq!(
            default.draw_insts,
            vec![DrawInst::Text {
                pos: Vec2::new(0.0, 0.0),
                size: 16.0,
                align: TextAlign::Left,
                id: None,
                text: Box::from("plain"),
                color: Rgba::rgb(0, 0, 0),
            }]
        );
    }

    #[test]
    fn asset_trait_uses_the_svg_extension_and_parser() {
        assert_eq!(SymbolShape::EXTENSION, ".svg");
        let shape = SymbolShape::parse_asset(b"<svg/>", PATH).unwrap();
        assert!(shape.draw_insts.is_empty());
    }

    #[test]
    fn unsupported_attributes_elements_and_colors_are_rejected() {
        for source in [
            "<svg><path d=\"M0 0\" style=\"fill:red\"/></svg>",
            "<svg><path d=\"M0 0\" opacity=\"0.5\"/></svg>",
            "<svg><path d=\"M0 0\" stroke-dasharray=\"1 2\"/></svg>",
            "<svg><path d=\"M0 0\" transform=\"translate(1)\"/></svg>",
            "<svg><path d=\"M0 0\" fill=\"red\"/></svg>",
            "<svg><path d=\"M0 0\" fill=\"rgb(1,2,3)\"/></svg>",
            "<svg><path d=\"M0 0\" fill=\"#abcd\"/></svg>",
            "<svg><path d=\"M0 0\" fill-opacity=\"50%\"/></svg>",
            "<svg><path d=\"M0 0\" stroke-width=\"1px\"/></svg>",
            "<svg><path d=\"M0 0\" stroke-width=\"-1\"/></svg>",
            "<svg><path d=\"M0 0\" font-size=\"1em\"/></svg>",
            "<svg><path d=\"M0 0\" font-size=\"0\"/></svg>",
            "<svg><path d=\"M0 0\" fill-rule=\"evenodd\"/></svg>",
            "<svg><rect width=\"1\" height=\"1\" rx=\"0.5\"/></svg>",
            "<svg><circle r=\"-1\"/></svg>",
            "<svg><polyline points=\"0,0 1\"/></svg>",
            "<svg><polyline points=\"0,0 x\"/></svg>",
            "<svg><text fill=\"none\">x</text></svg>",
            "<svg><text stroke=\"#000\">x</text></svg>",
            "<svg><text id=\"\">x</text></svg>",
            "<svg><path d=\"M0 0\"><title>x</title></path></svg>",
            "<svg><defs><path d=\"M0 0\"/></defs></svg>",
            "<svg><use href=\"#x\"/></svg>",
            "<svg><image href=\"x\"/></svg>",
            "<svg><style>path{fill:red}</style></svg>",
            "<svg><linearGradient id=\"g\"/></svg>",
            "<svg><clipPath id=\"c\"/></svg>",
            "<svg><mask id=\"m\"/></svg>",
            "<svg><filter id=\"f\"/></svg>",
            "<svg><symbol id=\"s\"/></svg>",
            "<svg><text>a<tspan>b</tspan></text></svg>",
            "<svg><g><svg/></g></svg>",
        ] {
            assert!(
                parse_symbol_shape(source.as_bytes(), PATH).is_err(),
                "expected rejection of {source}"
            );
        }
    }

    #[test]
    fn malformed_path_data_is_rejected() {
        for data in [
            "L 0 0",
            "M 0",
            "M0 0 L1",
            "M0 0 C1 1 2 2 3 3",
            "M0 0 A1 1 0 0 0 1 1",
            "M0 0 Z Z",
            "M0 0 X",
            "M0,,0",
            "M0 0, ",
            "M 1e999 0",
        ] {
            let source = format!("<svg><path d=\"{data}\"/></svg>");
            assert!(
                parse_symbol_shape(source.as_bytes(), PATH).is_err(),
                "expected rejection of path data `{data}`"
            );
        }
    }

    #[test]
    fn xml_errors_are_reported_with_file_line_and_column() {
        let error = parse_error("<svg>\n  <path viewBox=\"0 0 1 1\" d=\"M0 0\"/>\n</svg>");
        let location = error.location.expect("viewBox error has a location");
        assert_eq!(location.file.as_ref(), PATH);
        assert_eq!((location.line, location.column), (2, 9));
        assert!(error.message.contains("viewBox"));

        let duplicate =
            parse_error("<svg>\n<text id=\"a\">x</text>\n<text id=\"a\">y</text>\n</svg>");
        let location = duplicate
            .location
            .expect("duplicate id error has a location");
        assert_eq!(location.file.as_ref(), PATH);
        assert_eq!(location.line, 3);
        assert!(duplicate.message.contains("duplicate text element id"));
    }

    #[test]
    fn malformed_xml_is_rejected() {
        for source in [
            "<svg><path d=\"M0 0\"></svg>",
            "<svg><path d=\"M0 0\"/>",
            "<svg><path d='M0 0'/></svg>extra",
            "<svg><!-- unterminated </svg>",
            "<!DOCTYPE svg><svg/>",
            "<svg><path d=\"M0 0\" & /></svg>",
            "<svg><path d=\"M0 0\"/></svg><svg/>",
            "<svg><path d=\"M0 0\" fill=\"#fff></path></svg>",
            "<svg><path d=\"M0 0\" fill=\"#fff\"fill=\"#000\"/></svg>",
        ] {
            assert!(
                parse_symbol_shape(source.as_bytes(), PATH).is_err(),
                "expected rejection of {source}"
            );
        }
    }

    #[test]
    fn invalid_utf8_is_rejected_with_a_location() {
        let error = parse_symbol_shape(&[0xff, 0xfe], "symbols/bad.svg").unwrap_err();
        let location = error.location.expect("UTF-8 error has a location");
        assert_eq!(location.file.as_ref(), "symbols/bad.svg");
        assert_eq!((location.line, location.column), (1, 1));
        assert!(error.message.contains("UTF-8"));
    }
}
