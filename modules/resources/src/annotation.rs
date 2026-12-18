//! Raw annotations retained while parsing SVG and GLB model files.
//!
//! The resource layer keeps only syntax-level annotations: element structure,
//! complete raw attribute lists with source locations, geometry summaries and
//! raw JSON parameter declarations. Game semantics (which `data-*` attributes
//! are known, parameter names and types, expressions and localization) belong
//! to `ccineud-common`. Annotations exist only for the duration of one resource
//! pack load and never enter [`crate::shape::SymbolShape`],
//! [`crate::geometry::ModelGeometry`] or the final resource pack.

use std::ops::Range;

use ccineud_util::math::Vec2;

use crate::error::Location;

/// One raw XML attribute with its source location.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawAttribute {
    /// Raw attribute name, including a namespace prefix when present.
    pub name: Box<str>,
    /// Decoded attribute value.
    pub value: Box<str>,
    /// Location of the attribute in its file.
    pub location: Location,
}

/// One ordered item of an element's content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RawContent {
    /// Direct character data, decoded and untrimmed.
    Text(Box<str>),
    /// Index of a child element in [`SvgAnnotation::elements`].
    Child(usize),
}

/// Kind of one SVG element retained in the raw annotation.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SvgElementKind {
    /// Root `<svg>` element.
    Root,
    /// An untransformed `<g>` group.
    Group,
    /// A `<path>`.
    Path,
    /// A `<line>`.
    Line,
    /// A `<polyline>`.
    Polyline,
    /// A `<polygon>`.
    Polygon,
    /// A `<rect>`.
    Rect,
    /// A `<circle>`.
    Circle,
    /// A `<text>`.
    Text,
    /// A `<tspan>` text part.
    Tspan,
    /// A `<ccineud:param>` parameter declaration.
    Param,
}

/// Last vertex and last nonzero segment direction of a path-like element.
///
/// Coordinates are already converted to the single-line model frame (SVG y is
/// negated); `direction` is normalized and is zero when the element has no
/// nonzero segment in its last subpath.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct LineEnd {
    /// Last vertex of the last subpath.
    pub position: Vec2<f32>,
    /// Normalized direction of the last nonzero segment.
    pub direction: Vec2<f32>,
}

/// One SVG element as seen by the resource parser.
#[derive(Clone, Debug, PartialEq)]
pub struct SvgElement {
    /// Kind of the element.
    pub kind: SvgElementKind,
    /// Complete raw attribute list in document order, including standard
    /// attributes, `data-*`, `xmlns` declarations and the attributes of
    /// `<ccineud:param>` and `<tspan>`.
    pub attributes: Vec<RawAttribute>,
    /// Location of the start tag.
    pub location: Location,
    /// Index of the parent element; `None` only for the root.
    pub parent: Option<usize>,
    /// Ordered direct character data and child elements.
    pub content: Vec<RawContent>,
    /// Geometry summary of a `<path>`, `<line>` or `<polyline>`.
    pub geometry: Option<LineEnd>,
    /// Range of drawing instructions emitted for this element.
    ///
    /// Shape elements whose instructions are emitted as the element is parsed
    /// have their range recorded; elements that emit none, and `<text>` whose
    /// instructions are emitted when the element closes, have `None`.
    pub drawing: Option<Range<usize>>,
}

/// Raw annotation of one SVG model file.
///
/// `elements[0]` is the `<svg>` root. Elements are stored in document order;
/// `parent` and `content` preserve nesting and the order of literal text and
/// `<tspan>` children.
#[derive(Clone, Debug, PartialEq)]
pub struct SvgAnnotation {
    /// All elements of the document in document order.
    pub elements: Vec<SvgElement>,
}

/// One role key of a GLB port marker node.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum GlbRole {
    /// External port index.
    Port,
    /// Waypoint input port index.
    WaypointIn,
    /// Waypoint output port index.
    WaypointOut,
}

/// One GLB marker node with its derived model-space attachment data.
#[derive(Clone, Debug, PartialEq)]
pub struct GlbMarker {
    /// JSON location of the marker node.
    pub location: Location,
    /// Position in the game model frame.
    pub position: [f32; 3],
    /// Normalized normal in the game model frame.
    pub normal: [f32; 3],
    /// Normalized direction in the game model frame, or zero.
    pub direction: [f32; 3],
    /// Role assignments in the node's `extras`; each role index is already
    /// validated as a non-negative integer.
    pub roles: Vec<(GlbRole, u32)>,
}

/// A raw JSON value with the source location of each node.
#[derive(Clone, Debug, PartialEq)]
pub struct RawJson {
    /// Location of this JSON value.
    pub location: Location,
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
    /// Location of the key token.
    pub location: Location,
    /// Field value.
    pub value: RawJson,
}

/// Raw annotation of one GLB model file.
#[derive(Clone, Debug, PartialEq)]
pub struct GlbAnnotation {
    /// Marker nodes reachable from the default scene in traversal order.
    pub markers: Vec<GlbMarker>,
    /// Raw default-scene `extras.params` value, when the field is present.
    pub params: Option<RawJson>,
}
