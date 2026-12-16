//! Resource-layer three-dimensional geometry expanded from model files.
//!
//! Geometry is stored in model-local metres with +Z up and flat per-element
//! colours, so the client renderer needs no glTF objects or scene graph.

use ccineud_util::io::{Decode, Encode};
use ccineud_util::math::Rgba;

/// One flat-coloured triangle in model-local space.
#[derive(Clone, Debug, PartialEq)]
pub struct Triangle {
    /// Three corners in model-local metres.
    pub corners: [[f32; 3]; 3],
    /// Flat colour.
    pub color: Rgba,
}

/// One flat-coloured line segment in model-local space.
#[derive(Clone, Debug, PartialEq)]
pub struct LineSegment {
    /// Start in model-local metres.
    pub from: [f32; 3],
    /// End in model-local metres.
    pub to: [f32; 3],
    /// Flat colour.
    pub color: Rgba,
}

/// The expanded geometry of one three-dimensional model file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelGeometry {
    /// Triangle batches, in source order.
    pub triangles: Vec<Triangle>,
    /// Line segments, in source order.
    pub lines: Vec<LineSegment>,
}

fn encode_vec3<W: ccineud_util::io::Write + ?Sized>(
    sink: &mut W,
    value: [f32; 3],
) -> Result<(), ccineud_util::io::Error<W::Err>> {
    value[0].encode(sink)?;
    value[1].encode(sink)?;
    value[2].encode(sink)
}

fn decode_vec3<R: ccineud_util::io::Read + ?Sized>(
    source: &mut R,
) -> Result<[f32; 3], ccineud_util::io::Error<R::Err>> {
    Ok([
        f32::decode(source)?,
        f32::decode(source)?,
        f32::decode(source)?,
    ])
}

impl Encode for Triangle {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        for corner in self.corners {
            encode_vec3(sink, corner)?;
        }
        self.color.encode(sink)
    }
}

impl Decode for Triangle {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(Triangle {
            corners: [
                decode_vec3(source)?,
                decode_vec3(source)?,
                decode_vec3(source)?,
            ],
            color: Rgba::decode(source)?,
        })
    }
}

impl Encode for LineSegment {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        encode_vec3(sink, self.from)?;
        encode_vec3(sink, self.to)?;
        self.color.encode(sink)
    }
}

impl Decode for LineSegment {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(LineSegment {
            from: decode_vec3(source)?,
            to: decode_vec3(source)?,
            color: Rgba::decode(source)?,
        })
    }
}

impl Encode for ModelGeometry {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.triangles.encode(sink)?;
        self.lines.encode(sink)
    }
}

impl Decode for ModelGeometry {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let triangles = Vec::decode(source)?;
        let lines = Vec::decode(source)?;
        Ok(ModelGeometry { triangles, lines })
    }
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
