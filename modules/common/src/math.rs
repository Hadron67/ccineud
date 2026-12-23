//! World-frame geometric value types shared by the registry, the world, the
//! terrain storage and the protocol.
//!
//! Frame: right-handed, Z-up, metres. `x` points east, `y` north and `z` up.
//! Angles are radians and denote a yaw around `+z`. World and symbol coordinates
//! are `f32` because they end up in the per-frame snapshot and in the renderer.
//! Physical scalars (resistances, voltages) stay `f64` and live in
//! [`crate::expression::Value`].
//!
//! The 3D vector and the placement types are plain data: no allocation, no
//! interior mutability, no trigonometry hidden behind operators. The plane
//! vector, the rectangle, and the colour come from [`ccineud_util::math`] so
//! the renderer shares one definition with this crate.

use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub, SubAssign};

use ccineud_codec_macros::{
    Decode as DeriveDecode, Encode as DeriveEncode, SemanticHash as DeriveSemanticHash,
};
use ccineud_resources::archive::NodeCursor;
use ccineud_resources::error::PackError;

use crate::read_at;
use ccineud_util::math::{Rgba, Scalar, Vec2};

/// A point or direction in the world frame, in metres.
///
/// The z component is the elevation above the reference plane; this type is only
/// used by objects and models.
#[derive(
    Copy,
    Clone,
    Debug,
    Default,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    DeriveEncode,
    DeriveDecode,
    DeriveSemanticHash,
)]
pub struct Vec3<T> {
    /// East component.
    pub x: T,
    /// North component.
    pub y: T,
    /// Up component (elevation).
    pub z: T,
}

impl<T> Vec3<T> {
    /// Builds a point from its components.
    pub const fn new(x: T, y: T, z: T) -> Vec3<T> {
        Vec3 { x, y, z }
    }
}

impl<T: Scalar> Vec3<T> {
    /// The origin.
    pub const ZERO: Vec3<T> = Vec3::new(T::ZERO, T::ZERO, T::ZERO);

    /// Value with an explicit elevation and zero ground components.
    pub const fn up(z: T) -> Vec3<T> {
        Vec3::new(T::ZERO, T::ZERO, z)
    }

    /// Dot product.
    pub fn dot(self, other: Vec3<T>) -> T {
        self.x * other.x + self.y * other.y + self.z * other.z
    }

    /// Cross product; follows the right-hand rule of the Z-up frame.
    pub fn cross(self, other: Vec3<T>) -> Vec3<T> {
        Vec3::new(
            self.y * other.z - self.z * other.y,
            self.z * other.x - self.x * other.z,
            self.x * other.y - self.y * other.x,
        )
    }

    /// Euclidean length.
    pub fn length(self) -> T {
        self.dot(self).sqrt()
    }

    /// Multiplication by a scalar.
    pub fn scale(self, factor: T) -> Vec3<T> {
        Vec3::new(self.x * factor, self.y * factor, self.z * factor)
    }

    /// Unit vector, or [`Vec3::ZERO`] for a zero-length vector.
    ///
    /// The zero case is not an error: degenerate geometry (two coincident
    /// points) is legal while an object is being dragged.
    pub fn normalize_or_zero(self) -> Vec3<T> {
        let length = self.length();
        // `length * 0` is zero only for a finite length; infinity and NaN yield NaN.
        if length > T::ZERO && length * T::ZERO == T::ZERO {
            Vec3::new(self.x / length, self.y / length, self.z / length)
        } else {
            Vec3::ZERO
        }
    }
}

impl<T: Add<Output = T>> Add for Vec3<T> {
    /// Component-wise sum.
    type Output = Vec3<T>;

    /// Component-wise sum.
    fn add(self, rhs: Vec3<T>) -> Vec3<T> {
        Vec3::new(self.x + rhs.x, self.y + rhs.y, self.z + rhs.z)
    }
}

impl<T: Sub<Output = T>> Sub for Vec3<T> {
    /// Component-wise difference.
    type Output = Vec3<T>;

    /// Component-wise difference.
    fn sub(self, rhs: Vec3<T>) -> Vec3<T> {
        Vec3::new(self.x - rhs.x, self.y - rhs.y, self.z - rhs.z)
    }
}

impl<T: Neg<Output = T>> Neg for Vec3<T> {
    /// Component-wise negation.
    type Output = Vec3<T>;

    /// Component-wise negation.
    fn neg(self) -> Vec3<T> {
        Vec3::new(-self.x, -self.y, -self.z)
    }
}

impl<T: Copy + Mul<Output = T>> Mul<T> for Vec3<T> {
    /// Component-wise multiplication by a scalar.
    type Output = Vec3<T>;

    /// Component-wise multiplication by a scalar.
    fn mul(self, rhs: T) -> Vec3<T> {
        Vec3::new(self.x * rhs, self.y * rhs, self.z * rhs)
    }
}

impl<T: Copy + Div<Output = T>> Div<T> for Vec3<T> {
    /// Component-wise division by a scalar.
    type Output = Vec3<T>;

    /// Component-wise division by a scalar.
    fn div(self, rhs: T) -> Vec3<T> {
        Vec3::new(self.x / rhs, self.y / rhs, self.z / rhs)
    }
}

impl<T: Copy + Add<Output = T>> AddAssign for Vec3<T> {
    /// Component-wise sum in place.
    fn add_assign(&mut self, rhs: Vec3<T>) {
        *self = Vec3::new(self.x + rhs.x, self.y + rhs.y, self.z + rhs.z);
    }
}

impl<T: Copy + Sub<Output = T>> SubAssign for Vec3<T> {
    /// Component-wise difference in place.
    fn sub_assign(&mut self, rhs: Vec3<T>) {
        *self = Vec3::new(self.x - rhs.x, self.y - rhs.y, self.z - rhs.z);
    }
}

/// An axis-aligned bounding box.
///
/// The box spans from `lower` to `upper`; it need not be centred on the origin.
#[derive(
    Copy, Clone, Debug, Default, PartialEq, DeriveEncode, DeriveDecode, DeriveSemanticHash,
)]
pub struct BoundingBox {
    /// Lower corner.
    pub lower: Vec3<f32>,
    /// Upper corner.
    pub upper: Vec3<f32>,
}

impl BoundingBox {
    /// Loads a bounding box record with `lower` and `upper` corners.
    pub fn load(node: &NodeCursor<'_>, path: &str) -> Result<BoundingBox, PackError> {
        let (lower, upper) = record_fields!(
            node,
            path,
            required [lower, upper],
            optional []
        )?;
        Ok(BoundingBox {
            lower: load_vec3_f32(&lower, &format!("{path}.lower"))?,
            upper: load_vec3_f32(&upper, &format!("{path}.upper"))?,
        })
    }

    /// An empty box (inverted bounds) that can be grown by
    /// [`BoundingBox::union_point`].
    pub const EMPTY: BoundingBox = BoundingBox {
        lower: Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY),
        upper: Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY),
    };

    /// Grows the box to contain `point`.
    pub fn union_point(&mut self, point: Vec3<f32>) {
        self.lower = Vec3::new(
            self.lower.x.min(point.x),
            self.lower.y.min(point.y),
            self.lower.z.min(point.z),
        );
        self.upper = Vec3::new(
            self.upper.x.max(point.x),
            self.upper.y.max(point.y),
            self.upper.z.max(point.z),
        );
    }

    /// Whether `point` lies inside or on the box.
    pub fn contains(&self, point: Vec3<f32>) -> bool {
        point.x >= self.lower.x
            && point.x <= self.upper.x
            && point.y >= self.lower.y
            && point.y <= self.upper.y
            && point.z >= self.lower.z
            && point.z <= self.upper.z
    }

    /// Box centre; meaningless for the empty box.
    pub fn center(&self) -> Vec3<f32> {
        (self.lower + self.upper).scale(0.5)
    }

    /// Whether the box has finite corners and a positive extent on every axis.
    pub fn is_valid(&self) -> bool {
        let finite =
            |value: Vec3<f32>| value.x.is_finite() && value.y.is_finite() && value.z.is_finite();
        finite(self.lower)
            && finite(self.upper)
            && self.lower.x < self.upper.x
            && self.lower.y < self.upper.y
            && self.lower.z < self.upper.z
    }
}

/// Placement of one object in the world: `pos` is the world position of the
/// object origin, `yaw` rotates around `+z`, and `scale` is uniform.
#[derive(Copy, Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub struct Transform {
    /// World position of the object origin.
    pub pos: Vec3<f32>,
    /// Yaw around `+z`, in radians.
    pub yaw: f32,
    /// Uniform scale; must be positive and finite.
    pub scale: f32,
}

impl Default for Transform {
    /// Origin, no rotation, unit scale.
    fn default() -> Transform {
        Transform::IDENTITY
    }
}

impl Transform {
    /// The identity transform.
    pub const IDENTITY: Transform = Transform {
        pos: Vec3::ZERO,
        yaw: 0.0,
        scale: 1.0,
    };

    /// Transform at `pos` without rotation or scaling.
    pub const fn at(pos: Vec3<f32>) -> Transform {
        Transform {
            pos,
            yaw: 0.0,
            scale: 1.0,
        }
    }
}

/// Placement of one object in the single-line diagram.
///
/// It is independent of the map [`Transform`]: moving an object on the map does
/// not move its schematic symbol and vice versa.
#[derive(Copy, Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub struct SchematicPlacement {
    /// Position in schematic plane metres.
    pub pos: Vec2<f32>,
    /// Counter-clockwise rotation in radians.
    pub yaw: f32,
}

impl Default for SchematicPlacement {
    /// Origin without rotation.
    fn default() -> SchematicPlacement {
        SchematicPlacement::IDENTITY
    }
}

impl SchematicPlacement {
    /// The identity placement.
    pub const IDENTITY: SchematicPlacement = SchematicPlacement {
        pos: Vec2::ZERO,
        yaw: 0.0,
    };
}

/// Loads a `Vec3<f32>` record with fields `x`, `y` and `z`.
pub(crate) fn load_vec3_f32(node: &NodeCursor<'_>, path: &str) -> Result<Vec3<f32>, PackError> {
    let (x, y, z) = record_fields!(node, path, required [x, y, z], optional [])?;
    Ok(Vec3::new(
        read_at(&x, &format!("{path}.x"), x.f32())?,
        read_at(&y, &format!("{path}.y"), y.f32())?,
        read_at(&z, &format!("{path}.z"), z.f32())?,
    ))
}

/// Loads a `Vec2<f32>` record with fields `x` and `y`.
pub(crate) fn load_vec2_f32(node: &NodeCursor<'_>, path: &str) -> Result<Vec2<f32>, PackError> {
    let (x, y) = record_fields!(node, path, required [x, y], optional [])?;
    Ok(Vec2::new(
        read_at(&x, &format!("{path}.x"), x.f32())?,
        read_at(&y, &format!("{path}.y"), y.f32())?,
    ))
}

/// Loads a `Vec2<i32>` record with fields `x` and `y`.
pub(crate) fn load_vec2_i32(node: &NodeCursor<'_>, path: &str) -> Result<Vec2<i32>, PackError> {
    let (x, y) = record_fields!(node, path, required [x, y], optional [])?;
    Ok(Vec2::new(
        read_at(&x, &format!("{path}.x"), x.i32())?,
        read_at(&y, &format!("{path}.y"), y.i32())?,
    ))
}

/// Loads a `Vec2<u32>` record with fields `x` and `y`.
pub(crate) fn load_vec2_u32(node: &NodeCursor<'_>, path: &str) -> Result<Vec2<u32>, PackError> {
    let (x, y) = record_fields!(node, path, required [x, y], optional [])?;
    Ok(Vec2::new(
        read_at(&x, &format!("{path}.x"), x.u32())?,
        read_at(&y, &format!("{path}.y"), y.u32())?,
    ))
}

/// Loads an `Rgba` record with `r`, `g`, `b` and `a` channels.
pub(crate) fn load_rgba(node: &NodeCursor<'_>, path: &str) -> Result<Rgba, PackError> {
    let (r, g, b, a) = record_fields!(node, path, required [r, g, b, a], optional [])?;
    Ok(Rgba {
        r: read_at(&r, &format!("{path}.r"), r.u8())?,
        g: read_at(&g, &format!("{path}.g"), g.u8())?,
        b: read_at(&b, &format!("{path}.b"), b.u8())?,
        a: read_at(&a, &format!("{path}.a"), a.u8())?,
    })
}
