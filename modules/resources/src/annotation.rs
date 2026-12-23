//! Raw annotations retained while parsing GLB model files.
//!
//! The resource layer keeps only syntax-level annotations: element structure,
//! source locations and raw JSON parameter declarations. Game semantics
//! (which `data-*` attributes are known, parameter names and types, expressions
//! and localization) belong to `ccineud-common`. Annotations exist only for the
//! duration of one resource pack load and never enter
//! [`crate::geometry::ModelGeometry`] or the final resource pack.

use crate::error::Location;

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
