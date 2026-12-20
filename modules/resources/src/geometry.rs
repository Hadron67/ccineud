//! Resource-layer three-dimensional geometry expanded from model files.
//!
//! Geometry is stored in model-local metres with +Z up and flat per-element
//! colours, so the client renderer needs no glTF objects or scene graph.

use ccineud_codec_macros::{Decode as DeriveDecode, Encode as DeriveEncode};
use ccineud_util::math::Rgba;

use crate::registry::RegistryType;

/// One flat-coloured triangle in model-local space.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub struct Triangle {
    /// Three corners in model-local metres.
    pub corners: [[f32; 3]; 3],
    /// Flat colour.
    pub color: Rgba,
}

/// One flat-coloured line segment in model-local space.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub struct LineSegment {
    /// Start in model-local metres.
    pub from: [f32; 3],
    /// End in model-local metres.
    pub to: [f32; 3],
    /// Flat colour.
    pub color: Rgba,
}

/// The expanded geometry of one three-dimensional model file.
#[derive(Clone, Debug, Default, PartialEq, DeriveEncode, DeriveDecode)]
pub struct ModelGeometry {
    /// Triangle batches, in source order.
    pub triangles: Vec<Triangle>,
    /// Line segments, in source order.
    pub lines: Vec<LineSegment>,
}

impl RegistryType for ModelGeometry {
    const TYPE_NAME: &'static str = "ModelGeometry";
}

/// Validates that every coordinate of `geometry` is finite.
pub fn geometry_is_finite(geometry: &ModelGeometry) -> bool {
    geometry.triangles.iter().all(|triangle| {
        triangle
            .corners
            .iter()
            .all(|corner| corner.iter().all(|value| value.is_finite()))
    }) && geometry.lines.iter().all(|line| {
        line.from.iter().all(|value| value.is_finite())
            && line.to.iter().all(|value| value.is_finite())
    })
}

impl ModelGeometry {
    /// Number of triangles plus line segments.
    pub fn primitive_count(&self) -> usize {
        self.triangles.len() + self.lines.len()
    }
}
