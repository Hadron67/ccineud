//! Read-only parser for SVG files.
//!
//! The parser returns the complete XML element tree of one SVG file together
//! with the generic drawing IR that the file declares in source coordinates:
//!
//! * every element retains its raw name (including a namespace prefix), its
//!   complete attribute list with file-internal byte offsets, its parent, the
//!   ordered direct character data and child elements, and the range of drawing
//!   instructions emitted for the element;
//! * [`Svg::shape`] contains the drawing instructions in the file's own
//!   coordinate system (SVG y points down); the content layer converts them to
//!   its own frame;
//! * the parser recognizes only the SVG drawing subset that the generic drawing
//!   IR can express. It rejects drawing syntax outside that subset - such as
//!   transforms, `viewBox`, ellipses, curves and arcs - with the failing
//!   attribute or element position, purely because the IR cannot express the
//!   feature;
//! * elements and attributes that are not drawing syntax are retained verbatim
//!   and never interpreted. In particular the parser knows nothing about model
//!   parameters, ports, merge groups, labels, markers, `data-*` attributes,
//!   `<tspan>` or namespace-prefixed metadata elements. Their meaning and
//!   validation belong to the content layer.
//!
//! Supported drawing elements are `<svg>` (root), `<g>`, `<path>`, `<line>`,
//! `<polyline>`, `<polygon>`, unrounded `<rect>`, `<circle>` and `<text>`.
//! Supported presentation attributes are the solid paints and their opacities,
//! stroke width, font size, text anchor and `fill-rule="nonzero"`. Anything
//! else that the SVG drawing specification defines but the IR cannot express is
//! rejected. Unsupported drawing features inside a descriptive or metadata
//! subtree are not drawing instructions at all and are preserved as syntax.

use std::ops::Range;

use ccineud_util::math::{Rgba, Vec2};

use crate::error::ParseError;
use crate::shape::{DrawInst, StrokeStyle, SymbolShape, TextAlign};

/// One raw XML attribute with its position in the source file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SvgAttribute {
    /// Raw attribute name, including a namespace prefix when present.
    pub name: Box<str>,
    /// Decoded attribute value.
    pub value: Box<str>,
    /// Zero-based byte offset of the attribute name in the file.
    pub offset: usize,
}

/// One ordered item of an element's direct content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SvgContent {
    /// Direct character data, decoded and untrimmed.
    Text(Box<str>),
    /// Index of a child element in [`Svg::elements`].
    Child(usize),
}

/// One XML element of the parsed SVG file.
#[derive(Clone, Debug, PartialEq)]
pub struct SvgElement {
    /// Raw element name, including a namespace prefix when present.
    pub name: Box<str>,
    /// Complete attribute list in document order.
    pub attributes: Vec<SvgAttribute>,
    /// Index of the parent element; `None` only for the root.
    pub parent: Option<usize>,
    /// Ordered direct character data and child elements.
    pub content: Vec<SvgContent>,
    /// Zero-based byte offset of the start tag in the file.
    pub offset: usize,
    /// Range of drawing instructions produced by this element.
    ///
    /// For drawing containers (`<svg>` and `<g>`) the range covers all
    /// instructions of their drawing descendants; for a drawing element it
    /// covers the instructions the element itself emits; other elements have
    /// an empty range.
    pub drawing: Range<usize>,
}

/// Complete syntax and source-coordinate drawing IR of one SVG file.
#[derive(Clone, Debug, PartialEq)]
pub struct Svg {
    /// All elements in document order; `elements[0]` is the root `<svg>`.
    pub elements: Vec<SvgElement>,
    /// Generic drawing instructions in the file's coordinate system.
    pub shape: SymbolShape,
}

/// Parses one SVG file from its bytes.
///
/// Errors carry only a zero-based byte offset inside `bytes`; archive paths and
/// line/column numbers are attached by the caller that owns the file.
pub fn parse(bytes: &[u8]) -> Result<Svg, ParseError> {
    let source = std::str::from_utf8(bytes).map_err(|error| ParseError {
        offset: error.valid_up_to().min(bytes.len()),
        message: Box::from("SVG file is not valid UTF-8"),
    })?;
    SvgParser::new(source).parse()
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

#[derive(Copy, Clone, PartialEq, Eq)]
enum ShapeKind {
    Path,
    Line,
    Polyline,
    Polygon,
    Rect,
    Circle,
    Text,
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum ElementRole {
    Container,
    Shape(ShapeKind),
    Metadata,
}

#[derive(Copy, Clone)]
enum PathSeg {
    Move(f32, f32),
    Line(f32, f32),
}

struct Frame {
    name: Box<str>,
    kind: FrameKind,
    element: usize,
}

enum FrameKind {
    /// Root `<svg>` or a `<g>` group; carries the inherited style.
    Container { style: Style, drawing_start: usize },
    /// A `<text>` element collecting its text content.
    Text {
        drawing_start: usize,
        pos: Vec2<f32>,
        size: f32,
        align: TextAlign,
        color: Rgba,
        id: Option<Box<str>>,
    },
    /// A shape or non-drawing element; its children are not drawing syntax.
    Raw,
}

struct Attr {
    name: Box<str>,
    value: Box<str>,
    offset: usize,
}

struct SvgParser<'a> {
    source: &'a str,
    pos: usize,
    stack: Vec<Frame>,
    elements: Vec<SvgElement>,
    draw_insts: Vec<DrawInst>,
    root_closed: bool,
}

impl<'a> SvgParser<'a> {
    fn new(source: &'a str) -> SvgParser<'a> {
        SvgParser {
            source,
            pos: 0,
            stack: Vec::new(),
            elements: Vec::new(),
            draw_insts: Vec::new(),
            root_closed: false,
        }
    }

    fn error_at(&self, offset: usize, message: impl Into<Box<str>>) -> ParseError {
        ParseError {
            offset,
            message: message.into(),
        }
    }

    fn parse(mut self) -> Result<Svg, ParseError> {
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
        Ok(Svg {
            elements: self.elements,
            shape: SymbolShape {
                draw_insts: self.draw_insts,
            },
        })
    }

    fn handle_text(&mut self, start: usize, end: usize) -> Result<(), ParseError> {
        let chunk = &self.source[start..end];
        if let Some(frame) = self.stack.last() {
            let element = frame.element;
            let decoded = match decode_entities(chunk) {
                Ok(decoded) => decoded,
                Err((offset, message)) => {
                    return Err(self.error_at(start + offset, message));
                }
            };
            self.elements[element]
                .content
                .push(SvgContent::Text(decoded.into_boxed_str()));
            return Ok(());
        }
        if chunk
            .chars()
            .all(|character| matches!(character, ' ' | '\t' | '\r' | '\n'))
        {
            return Ok(());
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

    fn parse_markup(&mut self) -> Result<(), ParseError> {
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

    fn parse_start_tag(&mut self) -> Result<(), ParseError> {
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
                            return Err(self.error_at(value_start + offset, message));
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

    fn parse_end_tag(&mut self) -> Result<(), ParseError> {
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
        match frame.kind {
            FrameKind::Container { drawing_start, .. } => {
                self.elements[frame.element].drawing = drawing_start..self.draw_insts.len();
                if self.stack.is_empty() {
                    self.root_closed = true;
                }
            }
            FrameKind::Text {
                drawing_start,
                pos,
                size,
                align,
                color,
                id,
            } => {
                let text = element_text(&self.elements, frame.element);
                self.draw_insts.push(DrawInst::Text {
                    pos,
                    size,
                    align,
                    id,
                    text,
                    color,
                });
                self.elements[frame.element].drawing = drawing_start..self.draw_insts.len();
            }
            FrameKind::Raw => {}
        }
    }

    fn length_attr(&self, attr: &Attr, value: &str) -> Result<f32, ParseError> {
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
    ) -> Result<(), ParseError> {
        let is_root = self.stack.is_empty();
        if is_root {
            if self.root_closed {
                return Err(self.error_at(
                    offset,
                    format!("unexpected element `<{raw_name}>` after the root `<svg>` element"),
                ));
            }
            if raw_name.as_ref() != "svg" {
                return Err(self.error_at(
                    offset,
                    format!("expected root element `<svg>`, found `<{raw_name}>`"),
                ));
            }
        }
        let parent_kind = self.stack.last().map(|frame| &frame.kind);
        let role = if is_root {
            ElementRole::Container
        } else if matches!(parent_kind, Some(FrameKind::Container { .. })) {
            match raw_name.as_ref() {
                "g" => ElementRole::Container,
                "path" => ElementRole::Shape(ShapeKind::Path),
                "line" => ElementRole::Shape(ShapeKind::Line),
                "polyline" => ElementRole::Shape(ShapeKind::Polyline),
                "polygon" => ElementRole::Shape(ShapeKind::Polygon),
                "rect" => ElementRole::Shape(ShapeKind::Rect),
                "circle" => ElementRole::Shape(ShapeKind::Circle),
                "text" => ElementRole::Shape(ShapeKind::Text),
                other if is_unsupported_svg_element(other) => {
                    return Err(self.error_at(
                        offset,
                        format!("unsupported SVG drawing element `<{other}>`"),
                    ));
                }
                _ => ElementRole::Metadata,
            }
        } else {
            ElementRole::Metadata
        };
        let parent_style = match parent_kind {
            Some(FrameKind::Container { style, .. }) => *style,
            _ => Style::default(),
        };
        let raw_attributes: Vec<SvgAttribute> = attrs
            .iter()
            .map(|attr| SvgAttribute {
                name: attr.name.clone(),
                value: attr.value.clone(),
                offset: attr.offset,
            })
            .collect();
        let parent_element = self.stack.last().map(|frame| frame.element);
        let element_index = self.elements.len();
        let drawing_start = self.draw_insts.len();
        self.elements.push(SvgElement {
            name: raw_name.clone(),
            attributes: raw_attributes,
            parent: parent_element,
            content: Vec::new(),
            offset,
            drawing: drawing_start..drawing_start,
        });
        if let Some(parent) = parent_element {
            self.elements[parent]
                .content
                .push(SvgContent::Child(element_index));
        }
        if role == ElementRole::Metadata {
            self.stack.push(Frame {
                name: raw_name,
                kind: FrameKind::Raw,
                element: element_index,
            });
            if self_closing {
                self.close_top();
            }
            return Ok(());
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

        for attr in &attrs {
            let attr_name = attr.name.as_ref();
            let attr_value = attr.value.as_ref();
            if attr_name == "xmlns" || attr_name.starts_with("xmlns:") {
                continue;
            }
            if attr_name.starts_with("data-") {
                continue;
            }
            if let Some(handled) = apply_presentation(attr_name, attr_value, &mut style) {
                handled.map_err(|message| self.error_at(attr.offset, message))?;
                continue;
            }
            if attr_name == "id" {
                if role == ElementRole::Shape(ShapeKind::Text) {
                    text_id = Some(Box::from(attr_value));
                }
                continue;
            }
            if attr_name == "class" {
                continue;
            }
            let handled = match (role, attr_name) {
                (ElementRole::Container, "width" | "height" | "version") if is_root => true,
                (ElementRole::Shape(ShapeKind::Path), "d") => {
                    path_segs = parse_path_data(attr_value).map_err(|message| {
                        self.error_at(attr.offset, format!("invalid path data: {message}"))
                    })?;
                    true
                }
                (ElementRole::Shape(ShapeKind::Line), "x1") => {
                    x1 = self.length_attr(attr, attr_value)?;
                    true
                }
                (ElementRole::Shape(ShapeKind::Line), "y1") => {
                    y1 = self.length_attr(attr, attr_value)?;
                    true
                }
                (ElementRole::Shape(ShapeKind::Line), "x2") => {
                    x2 = self.length_attr(attr, attr_value)?;
                    true
                }
                (ElementRole::Shape(ShapeKind::Line), "y2") => {
                    y2 = self.length_attr(attr, attr_value)?;
                    true
                }
                (ElementRole::Shape(ShapeKind::Polyline | ShapeKind::Polygon), "points") => {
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
                    true
                }
                (ElementRole::Shape(ShapeKind::Rect), "x") => {
                    x = self.length_attr(attr, attr_value)?;
                    true
                }
                (ElementRole::Shape(ShapeKind::Rect), "y") => {
                    y = self.length_attr(attr, attr_value)?;
                    true
                }
                (ElementRole::Shape(ShapeKind::Rect), "width") => {
                    let value = self.length_attr(attr, attr_value)?;
                    if value < 0.0 {
                        return Err(self.error_at(attr.offset, "rect width must not be negative"));
                    }
                    width = value;
                    true
                }
                (ElementRole::Shape(ShapeKind::Rect), "height") => {
                    let value = self.length_attr(attr, attr_value)?;
                    if value < 0.0 {
                        return Err(self.error_at(attr.offset, "rect height must not be negative"));
                    }
                    height = value;
                    true
                }
                (ElementRole::Shape(ShapeKind::Rect), "rx" | "ry") => {
                    let value = self.length_attr(attr, attr_value)?;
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
                    true
                }
                (ElementRole::Shape(ShapeKind::Circle), "cx") => {
                    cx = self.length_attr(attr, attr_value)?;
                    true
                }
                (ElementRole::Shape(ShapeKind::Circle), "cy") => {
                    cy = self.length_attr(attr, attr_value)?;
                    true
                }
                (ElementRole::Shape(ShapeKind::Circle), "r") => {
                    let value = self.length_attr(attr, attr_value)?;
                    if value < 0.0 {
                        return Err(
                            self.error_at(attr.offset, "circle radius must not be negative")
                        );
                    }
                    radius = value;
                    true
                }
                (ElementRole::Shape(ShapeKind::Text), "x") => {
                    x = self.length_attr(attr, attr_value)?;
                    true
                }
                (ElementRole::Shape(ShapeKind::Text), "y") => {
                    y = self.length_attr(attr, attr_value)?;
                    true
                }
                _ => false,
            };
            if handled {
                continue;
            }
            if is_unsupported_svg_attribute(attr_name) {
                return Err(self.error_at(
                    attr.offset,
                    format!("unsupported SVG drawing attribute `{attr_name}`"),
                ));
            }
            // Other unscoped attributes are not drawing syntax and are retained
            // verbatim in the element's attribute table.
        }

        if role == ElementRole::Container {
            self.stack.push(Frame {
                name: raw_name,
                kind: FrameKind::Container {
                    style,
                    drawing_start,
                },
                element: element_index,
            });
            if self_closing {
                self.close_top();
            }
            return Ok(());
        }

        let shape_kind = match role {
            ElementRole::Shape(shape_kind) => shape_kind,
            _ => unreachable!("only drawing shapes reach this branch"),
        };
        if shape_kind == ShapeKind::Text {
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
            self.stack.push(Frame {
                name: raw_name,
                kind: FrameKind::Text {
                    drawing_start,
                    pos: Vec2::new(x, y),
                    size: style.font_size,
                    align: style.text_anchor,
                    color,
                    id: text_id,
                },
                element: element_index,
            });
            if self_closing {
                self.close_top();
            }
            return Ok(());
        }

        match shape_kind {
            ShapeKind::Path => {
                self.draw_insts.push(DrawInst::BeginPath {
                    stroke: style.stroke_paint(),
                    fill: style.fill_paint(),
                });
                for seg in path_segs {
                    match seg {
                        PathSeg::Move(to_x, to_y) => {
                            self.draw_insts
                                .push(DrawInst::MoveTo(Vec2::new(to_x, to_y)));
                        }
                        PathSeg::Line(to_x, to_y) => {
                            self.draw_insts
                                .push(DrawInst::LineTo(Vec2::new(to_x, to_y)));
                        }
                    }
                }
                self.draw_insts.push(DrawInst::EndPath);
            }
            ShapeKind::Line => {
                self.draw_insts.push(DrawInst::BeginPath {
                    stroke: style.stroke_paint(),
                    fill: None,
                });
                self.draw_insts.push(DrawInst::MoveTo(Vec2::new(x1, y1)));
                self.draw_insts.push(DrawInst::LineTo(Vec2::new(x2, y2)));
                self.draw_insts.push(DrawInst::EndPath);
            }
            ShapeKind::Polyline | ShapeKind::Polygon => {
                if !points.is_empty() {
                    let close = shape_kind == ShapeKind::Polygon;
                    let first = points[0];
                    self.draw_insts.push(DrawInst::BeginPath {
                        stroke: style.stroke_paint(),
                        fill: style.fill_paint(),
                    });
                    self.draw_insts
                        .push(DrawInst::MoveTo(Vec2::new(first.0, first.1)));
                    for &(px, py) in &points[1..] {
                        self.draw_insts.push(DrawInst::LineTo(Vec2::new(px, py)));
                    }
                    if close {
                        self.draw_insts
                            .push(DrawInst::LineTo(Vec2::new(first.0, first.1)));
                    }
                    self.draw_insts.push(DrawInst::EndPath);
                }
            }
            ShapeKind::Rect => {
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
                    self.draw_insts.push(DrawInst::MoveTo(Vec2::new(x, y)));
                    self.draw_insts.push(DrawInst::LineTo(Vec2::new(right, y)));
                    self.draw_insts
                        .push(DrawInst::LineTo(Vec2::new(right, bottom)));
                    self.draw_insts.push(DrawInst::LineTo(Vec2::new(x, bottom)));
                    self.draw_insts.push(DrawInst::LineTo(Vec2::new(x, y)));
                    self.draw_insts.push(DrawInst::EndPath);
                }
            }
            ShapeKind::Circle => {
                if radius > 0.0 {
                    self.draw_insts.push(DrawInst::Circle {
                        centre: Vec2::new(cx, cy),
                        radius,
                        stroke: style.stroke_paint(),
                        fill: style.fill_paint(),
                    });
                }
            }
            ShapeKind::Text => unreachable!("text elements are handled above"),
        }
        self.elements[element_index].drawing = drawing_start..self.draw_insts.len();
        self.stack.push(Frame {
            name: raw_name,
            kind: FrameKind::Raw,
            element: element_index,
        });
        if self_closing {
            self.close_top();
        }
        Ok(())
    }
}

fn element_text(elements: &[SvgElement], root: usize) -> Box<str> {
    let mut text = String::new();
    let mut stack: Vec<(usize, usize)> = vec![(root, 0)];
    loop {
        let Some(&(index, position)) = stack.last() else {
            break;
        };
        let Some(content) = elements[index].content.get(position) else {
            stack.pop();
            continue;
        };
        let child = match content {
            SvgContent::Text(value) => {
                text.push_str(value);
                None
            }
            SvgContent::Child(child) => Some(*child),
        };
        if let Some(last) = stack.last_mut() {
            last.1 += 1;
        }
        if let Some(child) = child {
            stack.push((child, 0));
        }
    }
    text.into_boxed_str()
}

fn is_unsupported_svg_element(name: &str) -> bool {
    matches!(
        name,
        "svg"
            | "ellipse"
            | "image"
            | "use"
            | "defs"
            | "symbol"
            | "marker"
            | "pattern"
            | "mask"
            | "clipPath"
            | "linearGradient"
            | "radialGradient"
            | "filter"
            | "style"
            | "script"
            | "switch"
            | "foreignObject"
            | "view"
            | "animate"
            | "animateMotion"
            | "animateTransform"
            | "set"
            | "discard"
            | "mpath"
            | "textPath"
            | "tref"
            | "altGlyph"
            | "a"
            | "stop"
            | "solidColor"
            | "cursor"
            | "font"
            | "font-face"
            | "glyph"
            | "missing-glyph"
    )
}

fn is_unsupported_svg_attribute(name: &str) -> bool {
    matches!(
        name,
        "transform"
            | "transform-origin"
            | "transform-box"
            | "viewBox"
            | "preserveAspectRatio"
            | "style"
            | "opacity"
            | "stroke-dasharray"
            | "stroke-dashoffset"
            | "stroke-linecap"
            | "stroke-linejoin"
            | "stroke-miterlimit"
            | "clip"
            | "clip-path"
            | "clip-rule"
            | "mask"
            | "filter"
            | "marker"
            | "marker-start"
            | "marker-mid"
            | "marker-end"
            | "paint-order"
            | "vector-effect"
            | "shape-rendering"
            | "color-interpolation"
            | "color-interpolation-filters"
            | "color-rendering"
            | "image-rendering"
            | "text-rendering"
            | "text-decoration"
            | "letter-spacing"
            | "word-spacing"
            | "font"
            | "font-family"
            | "font-style"
            | "font-weight"
            | "font-stretch"
            | "font-variant"
            | "font-size-adjust"
            | "dominant-baseline"
            | "alignment-baseline"
            | "baseline-shift"
            | "writing-mode"
            | "direction"
            | "unicode-bidi"
            | "visibility"
            | "display"
            | "overflow"
            | "color"
            | "stop-color"
            | "stop-opacity"
            | "flood-color"
            | "flood-opacity"
            | "lighting-color"
            | "cursor"
            | "pointer-events"
            | "enable-background"
            | "isolation"
            | "mix-blend-mode"
            | "dx"
            | "dy"
            | "rotate"
            | "textLength"
            | "lengthAdjust"
            | "pathLength"
            | "href"
    )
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

#[cfg(test)]
mod tests {
    use super::{parse, Svg, SvgContent};
    use crate::error::ParseError;
    use crate::shape::{DrawInst, StrokeStyle, TextAlign};
    use ccineud_util::math::{Rgba, Vec2};

    fn parse_ok(source: &str) -> Svg {
        parse(source.as_bytes()).expect("SVG should parse")
    }

    fn parse_error(source: &str) -> ParseError {
        parse(source.as_bytes()).expect_err("SVG should be rejected")
    }

    fn parse_shape(source: &str) -> crate::shape::SymbolShape {
        parse_ok(source).shape
    }

    fn black_fill() -> Option<Rgba> {
        Some(Rgba::rgb(0, 0, 0))
    }

    #[test]
    fn path_commands_keep_source_coordinates() {
        let shape = parse_shape(
            "<svg xmlns=\"http://www.w3.org/2000/svg\"><path d=\"M 0 1 L 2 3 H 4 V 5 Z\"/></svg>",
        );
        assert_eq!(
            shape.draw_insts,
            vec![
                DrawInst::BeginPath {
                    stroke: None,
                    fill: black_fill(),
                },
                DrawInst::MoveTo(Vec2::new(0.0, 1.0)),
                DrawInst::LineTo(Vec2::new(2.0, 3.0)),
                DrawInst::LineTo(Vec2::new(4.0, 3.0)),
                DrawInst::LineTo(Vec2::new(4.0, 5.0)),
                DrawInst::LineTo(Vec2::new(0.0, 1.0)),
                DrawInst::EndPath,
            ]
        );
    }

    #[test]
    fn relative_path_commands_implicit_repeats_and_new_subpath_after_close() {
        let shape = parse_shape("<svg><path d=\"m1 2 3 4 l1 1 h2 v-1 z l1 1\"/></svg>");
        assert_eq!(
            shape.draw_insts,
            vec![
                DrawInst::BeginPath {
                    stroke: None,
                    fill: black_fill(),
                },
                DrawInst::MoveTo(Vec2::new(1.0, 2.0)),
                DrawInst::LineTo(Vec2::new(4.0, 6.0)),
                DrawInst::LineTo(Vec2::new(5.0, 7.0)),
                DrawInst::LineTo(Vec2::new(7.0, 7.0)),
                DrawInst::LineTo(Vec2::new(7.0, 6.0)),
                DrawInst::LineTo(Vec2::new(1.0, 2.0)),
                DrawInst::MoveTo(Vec2::new(1.0, 2.0)),
                DrawInst::LineTo(Vec2::new(2.0, 3.0)),
                DrawInst::EndPath,
            ]
        );
    }

    #[test]
    fn empty_path_is_accepted_as_empty_geometry() {
        let shape = parse_shape("<svg><path d=\"\"/></svg>");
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
        let shape = parse_shape(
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
        let shape = parse_shape(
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
                DrawInst::LineTo(Vec2::new(2.0, 3.0)),
                DrawInst::EndPath,
            ]
        );
    }

    #[test]
    fn polyline_and_polygon_close_only_the_polygon() {
        let polyline = parse_shape(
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
                DrawInst::LineTo(Vec2::new(1.0, 1.0)),
                DrawInst::EndPath,
            ]
        );

        let polygon = parse_shape("<svg><polygon points=\"0 0 1 0 1 1\" fill=\"#0f0\"/></svg>");
        assert_eq!(
            polygon.draw_insts,
            vec![
                DrawInst::BeginPath {
                    stroke: None,
                    fill: Some(Rgba::rgb(0, 255, 0)),
                },
                DrawInst::MoveTo(Vec2::new(0.0, 0.0)),
                DrawInst::LineTo(Vec2::new(1.0, 0.0)),
                DrawInst::LineTo(Vec2::new(1.0, 1.0)),
                DrawInst::LineTo(Vec2::new(0.0, 0.0)),
                DrawInst::EndPath,
            ]
        );
    }

    #[test]
    fn rect_expands_to_four_edges_and_circle_maps_to_one_instruction() {
        let rect = parse_shape(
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
                DrawInst::MoveTo(Vec2::new(1.0, 2.0)),
                DrawInst::LineTo(Vec2::new(4.0, 2.0)),
                DrawInst::LineTo(Vec2::new(4.0, 6.0)),
                DrawInst::LineTo(Vec2::new(1.0, 6.0)),
                DrawInst::LineTo(Vec2::new(1.0, 2.0)),
                DrawInst::EndPath,
            ]
        );

        let circle = parse_shape("<svg><circle cx=\"1\" cy=\"2\" r=\"3\" fill=\"#00ff00\"/></svg>");
        assert_eq!(
            circle.draw_insts,
            vec![DrawInst::Circle {
                centre: Vec2::new(1.0, 2.0),
                radius: 3.0,
                stroke: None,
                fill: Some(Rgba::rgb(0, 255, 0)),
            }]
        );
        assert!(parse_shape("<svg><circle r=\"0\"/></svg>")
            .draw_insts
            .is_empty());
    }

    #[test]
    fn text_style_entities_and_identity() {
        let shape = parse_shape(
            "<svg><g font-size=\"20\" text-anchor=\"middle\" fill=\"#ff0000\">\
             <text x=\"1\" y=\"2\" id=\"label\" fill-opacity=\"0.5\">\
             A &amp; B &#65; &#x42;</text></g></svg>",
        );
        assert_eq!(
            shape.draw_insts,
            vec![DrawInst::Text {
                pos: Vec2::new(1.0, 2.0),
                size: 20.0,
                align: TextAlign::Center,
                id: Some(Box::from("label")),
                text: Box::from("A & B A B"),
                color: Rgba::with_alpha(255, 0, 0, 128),
            }]
        );

        let default = parse_shape("<svg><text>plain</text></svg>");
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
    fn complete_syntax_retains_names_attributes_positions_content_and_ranges() {
        let source = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:ccineud="urn:ccineud" data-model="x">
  <ccineud:param name="closed" type="bool"/>
  <path data-port="0" data-port-group="0" data-merge-group="0" d="M 0 0 L 2 3 L 2 -3" fill="none" stroke="#000"/>
  <text id="t" x="0" y="0">A<tspan data-l10n="key">B</tspan>C</text>
</svg>"##;
        let svg = parse_ok(source);
        let names: Vec<&str> = svg.elements.iter().map(|e| e.name.as_ref()).collect();
        assert_eq!(names, vec!["svg", "ccineud:param", "path", "text", "tspan"]);
        assert_eq!(svg.elements[0].parent, None);
        assert_eq!(svg.elements[1].parent, Some(0));
        assert_eq!(svg.elements[2].parent, Some(0));
        assert_eq!(svg.elements[3].parent, Some(0));
        assert_eq!(svg.elements[4].parent, Some(3));
        assert_eq!(
            svg.elements[1].offset,
            source.find("<ccineud:param").expect("param tag")
        );
        assert_eq!(
            svg.elements[2].offset,
            source.find("<path").expect("path tag")
        );
        assert_eq!(
            svg.elements[3].offset,
            source.find("<text").expect("text tag")
        );
        assert_eq!(
            svg.elements[4].offset,
            source.find("<tspan").expect("tspan tag")
        );

        let param = &svg.elements[1];
        assert_eq!(param.attributes.len(), 2);
        assert_eq!(param.attributes[0].name.as_ref(), "name");
        assert_eq!(param.attributes[0].value.as_ref(), "closed");
        assert_eq!(
            param.attributes[0].offset,
            source.find("name=\"closed\"").expect("name attribute")
        );
        assert_eq!(
            param.attributes[1].offset,
            source.find("type=\"bool\"").expect("type attribute")
        );

        let path = &svg.elements[2];
        assert_eq!(path.attributes.len(), 6);
        assert_eq!(
            path.attributes[0].offset,
            source.find("data-port=").expect("port attribute")
        );
        assert!(path
            .attributes
            .iter()
            .any(|attr| attr.name.as_ref() == "data-port"));
        assert_eq!(path.drawing, std::ops::Range { start: 0, end: 5 });
        assert_eq!(svg.elements[0].drawing.start, 0);
        assert_eq!(svg.elements[0].drawing.end, 6);
        assert_eq!(param.drawing.start, param.drawing.end);

        let text = &svg.elements[3];
        assert_eq!(text.drawing.start, 5);
        assert_eq!(text.drawing.end, 6);
        assert_eq!(svg.elements[4].drawing.start, 5);
        assert_eq!(svg.elements[4].drawing.end, 5);
        assert!(matches!(&text.content[0], SvgContent::Text(value) if value.as_ref() == "A"));
        assert!(matches!(&text.content[1], SvgContent::Child(4)));
        assert!(matches!(&text.content[2], SvgContent::Text(value) if value.as_ref() == "C"));
        assert_eq!(svg.elements[4].attributes[0].name.as_ref(), "data-l10n");

        let text_inst = svg
            .shape
            .draw_insts
            .iter()
            .find_map(|inst| match inst {
                DrawInst::Text { text, .. } => Some(text.as_ref()),
                _ => None,
            })
            .expect("text instruction");
        assert_eq!(text_inst, "ABC");
        assert_eq!(svg.elements[0].attributes.len(), 3);
        assert_eq!(
            svg.elements[0].attributes[2].value.as_ref(),
            "x",
            "non-drawing attributes are preserved"
        );
    }

    #[test]
    fn non_drawing_metadata_is_preserved_and_never_drawn() {
        let source = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:m="urn:m">
  <metadata m:kind="x"><m:info data-role="port" text="ignored"/></metadata>
  <title>name</title>
  <g data-note="n"><path d="M0 0" fill="none" class="k" m:flag="1"><title>t</title></path></g>
  <circle data-port="0" r="1"/>
</svg>"##;
        let svg = parse_ok(source);
        let metadata = svg
            .elements
            .iter()
            .find(|element| element.name.as_ref() == "metadata")
            .expect("metadata element");
        assert!(metadata
            .attributes
            .iter()
            .any(|attr| attr.name.as_ref() == "m:kind" && attr.value.as_ref() == "x"));
        assert_eq!(metadata.drawing.start, metadata.drawing.end);
        let info = svg
            .elements
            .iter()
            .find(|element| element.name.as_ref() == "m:info")
            .expect("prefixed metadata element");
        assert!(info
            .attributes
            .iter()
            .any(|attr| attr.name.as_ref() == "data-role" && attr.value.as_ref() == "port"));
        assert!(svg
            .elements
            .iter()
            .any(|element| element.name.as_ref() == "title"));
        let path = svg
            .elements
            .iter()
            .find(|element| element.name.as_ref() == "path")
            .expect("path element");
        assert!(path
            .attributes
            .iter()
            .any(|attr| attr.name.as_ref() == "class" && attr.value.as_ref() == "k"));
        assert!(path
            .attributes
            .iter()
            .any(|attr| attr.name.as_ref() == "m:flag" && attr.value.as_ref() == "1"));
        let path_index = svg
            .elements
            .iter()
            .position(|element| element.name.as_ref() == "path")
            .expect("path index");
        assert!(svg.elements.iter().any(|element| {
            element.name.as_ref() == "title" && element.parent == Some(path_index)
        }));
        let circle = svg
            .elements
            .iter()
            .find(|element| element.name.as_ref() == "circle")
            .expect("circle element");
        assert!(circle
            .attributes
            .iter()
            .any(|attr| attr.name.as_ref() == "data-port"));
        assert_eq!(
            svg.shape
                .draw_insts
                .iter()
                .filter(|inst| matches!(inst, DrawInst::Circle { .. }))
                .count(),
            1
        );
        assert!(svg
            .shape
            .draw_insts
            .iter()
            .all(|inst| !matches!(inst, DrawInst::BrIf { .. })));
    }

    #[test]
    fn unsupported_drawing_features_are_rejected_at_their_file_position() {
        let cases: &[(&str, &str, &str)] = &[
            (
                "<svg><path d=\"M0 0\" transform=\"translate(1)\"/></svg>",
                "transform",
                "transform",
            ),
            (
                "<svg viewBox=\"0 0 1 1\"><path d=\"M0 0\"/></svg>",
                "viewBox",
                "viewbox",
            ),
            (
                "<svg><ellipse rx=\"1\" ry=\"1\"/></svg>",
                "<ellipse",
                "ellipse",
            ),
            (
                "<svg><path d=\"M0 0 C1 1 2 2 3 3\"/></svg>",
                "d=\"",
                "curve",
            ),
            (
                "<svg><path d=\"M0 0 A1 1 0 0 0 1 1\"/></svg>",
                "d=\"",
                "arc",
            ),
            (
                "<svg><rect width=\"1\" height=\"1\" rx=\"0.5\"/></svg>",
                "rx=",
                "rounded",
            ),
            (
                "<svg><path d=\"M0 0\" style=\"fill:red\"/></svg>",
                "style",
                "style",
            ),
            (
                "<svg><path d=\"M0 0\" opacity=\"0.5\"/></svg>",
                "opacity",
                "opacity",
            ),
            (
                "<svg><path d=\"M0 0\" stroke-dasharray=\"1 2\"/></svg>",
                "stroke-dasharray",
                "stroke-dasharray",
            ),
            (
                "<svg><path d=\"M0 0\" fill-rule=\"evenodd\"/></svg>",
                "fill-rule",
                "evenodd",
            ),
            ("<svg><g><svg/></g></svg>", "<svg/", "svg"),
            ("<svg><use href=\"#x\"/></svg>", "<use", "use"),
            (
                "<svg><defs><path d=\"M0 0\"/></defs></svg>",
                "<defs",
                "defs",
            ),
        ];
        for (source, token, message) in cases {
            let error = parse_error(source);
            assert_eq!(
                error.offset,
                source.find(token).expect("failure token exists"),
                "position of {source}"
            );
            assert!(
                error.message.to_lowercase().contains(message),
                "message `{}` for {source}",
                error.message
            );
        }
    }

    #[test]
    fn unsupported_drawing_rejection_carries_no_game_semantics() {
        for source in [
            "<svg><path d=\"M0 0\" transform=\"translate(1)\"/></svg>",
            "<svg viewBox=\"0 0 1 1\"/>",
            "<svg><ellipse rx=\"1\" ry=\"1\"/></svg>",
            "<svg><path d=\"M0 0 C1 1 2 2 3 3\"/></svg>",
        ] {
            let message = parse_error(source).message.to_lowercase();
            for word in [
                "data-port",
                "port-group",
                "merge",
                "param",
                "label",
                "marker",
                "model",
            ] {
                assert!(
                    !message.contains(word),
                    "unexpected game word `{word}` in `{message}`"
                );
            }
        }
    }

    #[test]
    fn malformed_path_data_is_rejected() {
        for data in [
            "L 0 0",
            "M 0",
            "M0 0 L1",
            "M0 0 Z Z",
            "M0 0 X",
            "M0,,0",
            "M0 0, ",
            "M 1e999 0",
        ] {
            let source = format!("<svg><path d=\"{data}\"/></svg>");
            assert!(
                parse(&source.into_bytes()).is_err(),
                "expected rejection of path data `{data}`"
            );
        }
    }

    #[test]
    fn malformed_xml_is_rejected_with_file_offsets() {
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
                parse(source.as_bytes()).is_err(),
                "expected rejection of {source}"
            );
        }

        let unclosed = parse_error("<svg>\n  <path d=\"M0 0\">\n");
        assert_eq!(unclosed.offset, "<svg>\n  <path d=\"M0 0\">\n".len());
        let duplicate = parse_error("<svg><path d=\"M0 0\" fill=\"#fff\" fill=\"#000\"/></svg>");
        assert_eq!(
            duplicate.offset,
            "<svg><path d=\"M0 0\" fill=\"#fff\" ".len()
        );
        assert!(duplicate.message.contains("duplicate attribute"));
    }

    #[test]
    fn invalid_utf8_is_rejected_with_the_first_invalid_byte() {
        let error = parse(&[0xff, 0xfe]).expect_err("invalid UTF-8 is rejected");
        assert_eq!(error.offset, 0);
        assert!(error.message.contains("UTF-8"));
    }

    #[test]
    fn self_closing_root_and_whitespace_outside_the_root() {
        let svg = parse_ok("  <?xml version=\"1.0\"?>\n<!-- c --><svg/>\n");
        assert_eq!(svg.elements.len(), 1);
        assert_eq!(svg.elements[0].name.as_ref(), "svg");
        assert!(svg.shape.draw_insts.is_empty());
        assert_eq!(svg.elements[0].drawing.start, 0);
        assert_eq!(svg.elements[0].drawing.end, 0);
    }
}
