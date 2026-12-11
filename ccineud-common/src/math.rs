//! Geometric value types shared by the registry, the world, the terrain storage
//! and the protocol.
//!
//! Frame: right-handed, Z-up, metres. `x` points east, `y` north and `z` up.
//! Angles are radians and denote a yaw around `+z`. World and symbol coordinates
//! are `f32` because they end up in the per-frame snapshot and in the renderer;
//! terrain coordinates are integers and use the same [`Vec2`] type with an
//! integer scalar. Physical scalars (resistances, voltages) stay `f64` and live
//! in [`crate::expression::Value`].
//!
//! The vector types are plain data: no allocation, no interior mutability, no
//! trigonometry hidden behind operators. The metric helpers are available for
//! every [`Scalar`] (currently `f32` and `f64`); component-wise operators are
//! available for any type that supports them, so `Vec2<i32>` works in the
//! terrain code.

use std::fmt;
use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub, SubAssign};

use ccineud_util::io::{Decode, Encode, Error as CodecError, Read, Write};

/// Scalar type the metric helpers ([`Vec2::length`], [`Vec2::lerp`], …) are
/// generic over.
///
/// Implemented for `f32` and `f64`. The other vector operations (addition,
/// subtraction, negation, scalar multiplication) are generic over the plain
/// operator traits and therefore also work for integer coordinates.
pub trait Scalar:
    Copy
    + PartialEq
    + PartialOrd
    + Add<Output = Self>
    + Sub<Output = Self>
    + Mul<Output = Self>
    + Div<Output = Self>
    + Neg<Output = Self>
{
    /// Additive identity.
    const ZERO: Self;

    /// Square root; negative inputs yield `NaN` as in IEEE arithmetic.
    fn sqrt(self) -> Self;
}

impl Scalar for f32 {
    const ZERO: f32 = 0.0;

    /// IEEE square root; negative inputs yield `NaN`.
    fn sqrt(self) -> f32 {
        f32::sqrt(self)
    }
}

impl Scalar for f64 {
    const ZERO: f64 = 0.0;

    /// IEEE square root; negative inputs yield `NaN`.
    fn sqrt(self) -> f64 {
        f64::sqrt(self)
    }
}

/// A point or direction in the symbol/tile plane.
///
/// The scalar is `f32` for world and symbol coordinates and `i32` for tile and
/// terrain region coordinates; the operations that need a metric are only
/// implemented for [`Scalar`] types.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Vec2<T> {
    /// East component.
    pub x: T,
    /// North component.
    pub y: T,
}

impl<T> Vec2<T> {
    /// Builds a vector from its components.
    pub const fn new(x: T, y: T) -> Vec2<T> {
        Vec2 { x, y }
    }
}

impl<T: Scalar> Vec2<T> {
    /// The origin.
    pub const ZERO: Vec2<T> = Vec2::new(T::ZERO, T::ZERO);

    /// Dot product.
    pub fn dot(self, other: Vec2<T>) -> T {
        self.x * other.x + self.y * other.y
    }

    /// Euclidean length.
    pub fn length(self) -> T {
        self.dot(self).sqrt()
    }

    /// Multiplication by a scalar.
    pub fn scale(self, factor: T) -> Vec2<T> {
        Vec2::new(self.x * factor, self.y * factor)
    }

    /// Left-hand normal, i.e. `self` rotated by `+90°`; length is preserved.
    pub fn perpendicular(self) -> Vec2<T> {
        Vec2::new(-self.y, self.x)
    }

    /// Linear interpolation `self + (other - self) * t`.
    pub fn lerp(self, other: Vec2<T>, t: T) -> Vec2<T> {
        self + (other - self).scale(t)
    }

    /// Unit vector, or [`Vec2::ZERO`] for a zero-length vector.
    ///
    /// The zero case is not an error: degenerate geometry (two coincident
    /// points) is legal while an object is being dragged.
    pub fn normalize_or_zero(self) -> Vec2<T> {
        let length = self.length();
        // `length * 0` is zero only for a finite length; infinity and NaN yield NaN.
        if length > T::ZERO && length * T::ZERO == T::ZERO {
            Vec2::new(self.x / length, self.y / length)
        } else {
            Vec2::ZERO
        }
    }
}

/// A point or direction in the world frame, in metres.
///
/// The z component is the elevation above the reference plane; this type is only
/// used by objects and models.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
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

impl<T: Add<Output = T>> Add for Vec2<T> {
    /// Component-wise sum.
    type Output = Vec2<T>;

    /// Component-wise sum.
    fn add(self, rhs: Vec2<T>) -> Vec2<T> {
        Vec2::new(self.x + rhs.x, self.y + rhs.y)
    }
}

impl<T: Sub<Output = T>> Sub for Vec2<T> {
    /// Component-wise difference.
    type Output = Vec2<T>;

    /// Component-wise difference.
    fn sub(self, rhs: Vec2<T>) -> Vec2<T> {
        Vec2::new(self.x - rhs.x, self.y - rhs.y)
    }
}

impl<T: Neg<Output = T>> Neg for Vec2<T> {
    /// Component-wise negation.
    type Output = Vec2<T>;

    /// Component-wise negation.
    fn neg(self) -> Vec2<T> {
        Vec2::new(-self.x, -self.y)
    }
}

impl<T: Copy + Mul<Output = T>> Mul<T> for Vec2<T> {
    /// Component-wise multiplication by a scalar.
    type Output = Vec2<T>;

    /// Component-wise multiplication by a scalar.
    fn mul(self, rhs: T) -> Vec2<T> {
        Vec2::new(self.x * rhs, self.y * rhs)
    }
}

impl<T: Copy + Div<Output = T>> Div<T> for Vec2<T> {
    /// Component-wise division by a scalar.
    type Output = Vec2<T>;

    /// Component-wise division by a scalar.
    fn div(self, rhs: T) -> Vec2<T> {
        Vec2::new(self.x / rhs, self.y / rhs)
    }
}

impl<T: Copy + Add<Output = T>> AddAssign for Vec2<T> {
    /// Component-wise sum in place.
    fn add_assign(&mut self, rhs: Vec2<T>) {
        *self = Vec2::new(self.x + rhs.x, self.y + rhs.y);
    }
}

impl<T: Copy + Sub<Output = T>> SubAssign for Vec2<T> {
    /// Component-wise difference in place.
    fn sub_assign(&mut self, rhs: Vec2<T>) {
        *self = Vec2::new(self.x - rhs.x, self.y - rhs.y);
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

/// An axis-aligned bounding box; `min` is component-wise smaller than `max`.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Aabb {
    /// Lower corner.
    pub min: Vec3<f32>,
    /// Upper corner.
    pub max: Vec3<f32>,
}

impl Aabb {
    /// An empty box (inverted bounds) that can be grown by [`Aabb::union_point`].
    pub const EMPTY: Aabb = Aabb {
        min: Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY),
        max: Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY),
    };

    /// Whether the box contains no point, i.e. it is still [`Aabb::EMPTY`].
    pub fn is_empty(&self) -> bool {
        self.min.x > self.max.x || self.min.y > self.max.y || self.min.z > self.max.z
    }

    /// Grows the box to contain `point`.
    pub fn union_point(&mut self, point: Vec3<f32>) {
        self.min = Vec3::new(
            self.min.x.min(point.x),
            self.min.y.min(point.y),
            self.min.z.min(point.z),
        );
        self.max = Vec3::new(
            self.max.x.max(point.x),
            self.max.y.max(point.y),
            self.max.z.max(point.z),
        );
    }

    /// Grows the box to contain another box.
    pub fn union(&mut self, other: Aabb) {
        self.union_point(other.min);
        self.union_point(other.max);
    }

    /// Whether `point` lies inside or on the box.
    pub fn contains(&self, point: Vec3<f32>) -> bool {
        point.x >= self.min.x
            && point.x <= self.max.x
            && point.y >= self.min.y
            && point.y <= self.max.y
            && point.z >= self.min.z
            && point.z <= self.max.z
    }

    /// Box centre; meaningless for the empty box.
    pub fn center(&self) -> Vec3<f32> {
        (self.min + self.max).scale(0.5)
    }
}

/// An axis-aligned rectangle in the symbol plane, used as the hit box of one
/// single-line symbol variant.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Rect {
    /// Lower-left corner.
    pub min: Vec2<f32>,
    /// Upper-right corner.
    pub max: Vec2<f32>,
}

impl Rect {
    /// The empty rectangle (inverted bounds).
    pub const EMPTY: Rect = Rect {
        min: Vec2::new(f32::INFINITY, f32::INFINITY),
        max: Vec2::new(f32::NEG_INFINITY, f32::NEG_INFINITY),
    };

    /// Rectangle covering the two corners, in any order.
    pub fn from_corners(a: Vec2<f32>, b: Vec2<f32>) -> Rect {
        Rect {
            min: Vec2::new(a.x.min(b.x), a.y.min(b.y)),
            max: Vec2::new(a.x.max(b.x), a.y.max(b.y)),
        }
    }

    /// Whether `point` lies inside or on the rectangle.
    pub fn contains(&self, point: Vec2<f32>) -> bool {
        point.x >= self.min.x
            && point.x <= self.max.x
            && point.y >= self.min.y
            && point.y <= self.max.y
    }

    /// Rectangle centre; meaningless for the empty rectangle.
    pub fn center(&self) -> Vec2<f32> {
        (self.min + self.max).scale(0.5)
    }
}

/// Placement of one object in the world: `pos` is the world position of the
/// object origin, `yaw` rotates around `+z`, and `scale` is uniform.
#[derive(Copy, Clone, Debug, PartialEq)]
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
#[derive(Copy, Clone, Debug, PartialEq)]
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

/// Straight non-premultiplied RGBA colour; render-facing data only.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgba {
    /// Red channel.
    pub r: u8,
    /// Green channel.
    pub g: u8,
    /// Blue channel.
    pub b: u8,
    /// Alpha channel.
    pub a: u8,
}

impl Rgba {
    /// Opaque white.
    pub const WHITE: Rgba = Rgba {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };

    /// Fully transparent.
    pub const TRANSPARENT: Rgba = Rgba {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };

    /// Opaque colour from its three channels.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Rgba {
        Rgba { r, g, b, a: 255 }
    }

    /// Colour from its four channels.
    pub const fn with_alpha(r: u8, g: u8, b: u8, a: u8) -> Rgba {
        Rgba { r, g, b, a }
    }
}

impl fmt::Display for Rgba {
    /// `#rrggbbaa`, the form used by content diagnostics.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "#{:02x}{:02x}{:02x}{:02x}",
            self.r, self.g, self.b, self.a
        )
    }
}

impl<T> Encode for Vec2<T>
where
    T: Encode,
{
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.x.encode(sink)?;
        self.y.encode(sink)
    }
}

impl<T> Decode for Vec2<T>
where
    T: Decode,
{
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(Vec2::new(T::decode(source)?, T::decode(source)?))
    }
}

impl<T> Encode for Vec3<T>
where
    T: Encode,
{
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.x.encode(sink)?;
        self.y.encode(sink)?;
        self.z.encode(sink)
    }
}

impl<T> Decode for Vec3<T>
where
    T: Decode,
{
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(Vec3::new(
            T::decode(source)?,
            T::decode(source)?,
            T::decode(source)?,
        ))
    }
}

impl Encode for Rect {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.min.encode(sink)?;
        self.max.encode(sink)
    }
}

impl Decode for Rect {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(Rect {
            min: Vec2::decode(source)?,
            max: Vec2::decode(source)?,
        })
    }
}

impl Encode for Aabb {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.min.encode(sink)?;
        self.max.encode(sink)
    }
}

impl Decode for Aabb {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(Aabb {
            min: Vec3::decode(source)?,
            max: Vec3::decode(source)?,
        })
    }
}

impl Encode for Rgba {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.r.encode(sink)?;
        self.g.encode(sink)?;
        self.b.encode(sink)?;
        self.a.encode(sink)
    }
}

impl Decode for Rgba {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(Rgba {
            r: u8::decode(source)?,
            g: u8::decode(source)?,
            b: u8::decode(source)?,
            a: u8::decode(source)?,
        })
    }
}

impl Encode for Transform {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.pos.encode(sink)?;
        self.yaw.encode(sink)?;
        self.scale.encode(sink)
    }
}

impl Decode for Transform {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(Transform {
            pos: Vec3::decode(source)?,
            yaw: f32::decode(source)?,
            scale: f32::decode(source)?,
        })
    }
}

impl Encode for SchematicPlacement {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.pos.encode(sink)?;
        self.yaw.encode(sink)
    }
}

impl Decode for SchematicPlacement {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(SchematicPlacement {
            pos: Vec2::decode(source)?,
            yaw: f32::decode(source)?,
        })
    }
}
