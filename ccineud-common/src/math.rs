//! SCAFFOLDING ITEM
//!
//! Geometric value types shared by the registry, the world, the map generator,
//! the line geometry and the protocol.
//!
//! Frame: right-handed, Z-up, metres. `x` points east, `y` north and `z` up.
//! Angles are radians and denote a yaw around `+z`. Coordinates are `f32`
//! because they end up in the per-frame snapshot and in the renderer; physical
//! scalars (resistances, voltages) stay `f64` and live in
//! [`crate::registry::param::Value`].
//!
//! The types are plain data: no allocation, no interior mutability, no
//! trigonometry hidden behind operators.

use std::fmt;

/// SCAFFOLDING ITEM
///
/// A point or direction in the symbol/tile plane, in metres.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Vec2 {
    /// East component.
    pub x: f32,
    /// North component.
    pub y: f32,
}

impl Vec2 {
    /// SCAFFOLDING ITEM
    ///
    /// The origin.
    pub const ZERO: Vec2 = Vec2 { x: 0.0, y: 0.0 };

    /// SCAFFOLDING ITEM
    ///
    /// Builds a vector from its components.
    pub const fn new(x: f32, y: f32) -> Vec2 {
        Vec2 { x, y }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Dot product.
    pub fn dot(self, other: Vec2) -> f32 {
        self.x * other.x + self.y * other.y
    }

    /// SCAFFOLDING ITEM
    ///
    /// Euclidean length.
    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Multiplication by a scalar.
    pub fn scale(self, factor: f32) -> Vec2 {
        Vec2::new(self.x * factor, self.y * factor)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Left-hand normal, i.e. `self` rotated by `+90°`; length is preserved.
    pub fn perpendicular(self) -> Vec2 {
        Vec2::new(-self.y, self.x)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Linear interpolation `self + (other - self) * t`.
    pub fn lerp(self, other: Vec2, t: f32) -> Vec2 {
        Vec2::new(
            self.x + (other.x - self.x) * t,
            self.y + (other.y - self.y) * t,
        )
    }
}

/// SCAFFOLDING ITEM
///
/// A point or direction in the world frame, in metres.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Vec3 {
    /// East component.
    pub x: f32,
    /// North component.
    pub y: f32,
    /// Up component (elevation).
    pub z: f32,
}

impl Vec3 {
    /// SCAFFOLDING ITEM
    ///
    /// The origin.
    pub const ZERO: Vec3 = Vec3 {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };

    /// SCAFFOLDING ITEM
    ///
    /// Value with an explicit elevation and zero ground components.
    pub const fn up(z: f32) -> Vec3 {
        Vec3 { x: 0.0, y: 0.0, z }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Builds a point from its components.
    pub const fn new(x: f32, y: f32, z: f32) -> Vec3 {
        Vec3 { x, y, z }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Dot product.
    pub fn dot(self, other: Vec3) -> f32 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }

    /// SCAFFOLDING ITEM
    ///
    /// Cross product.
    pub fn cross(self, other: Vec3) -> Vec3 {
        Vec3::new(
            self.y * other.z - self.z * other.y,
            self.z * other.x - self.x * other.z,
            self.x * other.y - self.y * other.x,
        )
    }

    /// SCAFFOLDING ITEM
    ///
    /// Euclidean length.
    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Multiplication by a scalar.
    pub fn scale(self, factor: f32) -> Vec3 {
        Vec3::new(self.x * factor, self.y * factor, self.z * factor)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Unit vector, or [`Vec3::ZERO`] for a zero-length vector.
    ///
    /// The zero case is not an error: degenerate geometry (two coincident
    /// points) is legal while an object is being dragged.
    pub fn normalize_or_zero(self) -> Vec3 {
        let length = self.length();
        if length > 0.0 {
            self.scale(1.0 / length)
        } else {
            Vec3::ZERO
        }
    }
}

/// SCAFFOLDING ITEM
///
/// An axis-aligned bounding box; `min` is component-wise smaller than `max`.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Aabb {
    /// Lower corner.
    pub min: Vec3,
    /// Upper corner.
    pub max: Vec3,
}

impl Aabb {
    /// SCAFFOLDING ITEM
    ///
    /// An empty box (inverted bounds) that can be grown by [`Aabb::union_point`].
    pub const EMPTY: Aabb = Aabb {
        min: Vec3 {
            x: f32::INFINITY,
            y: f32::INFINITY,
            z: f32::INFINITY,
        },
        max: Vec3 {
            x: f32::NEG_INFINITY,
            y: f32::NEG_INFINITY,
            z: f32::NEG_INFINITY,
        },
    };

    /// SCAFFOLDING ITEM
    ///
    /// Grows the box to contain `point`.
    pub fn union_point(&mut self, point: Vec3) {
        self.min.x = self.min.x.min(point.x);
        self.min.y = self.min.y.min(point.y);
        self.min.z = self.min.z.min(point.z);
        self.max.x = self.max.x.max(point.x);
        self.max.y = self.max.y.max(point.y);
        self.max.z = self.max.z.max(point.z);
    }

    /// SCAFFOLDING ITEM
    ///
    /// Whether `point` lies inside or on the box.
    pub fn contains(&self, point: Vec3) -> bool {
        point.x >= self.min.x
            && point.x <= self.max.x
            && point.y >= self.min.y
            && point.y <= self.max.y
            && point.z >= self.min.z
            && point.z <= self.max.z
    }

    /// SCAFFOLDING ITEM
    ///
    /// Box centre; meaningless for the empty box.
    pub fn center(&self) -> Vec3 {
        (self.min + self.max).scale(0.5)
    }
}

/// SCAFFOLDING ITEM
///
/// An axis-aligned rectangle in the symbol plane, used as the hit box of one
/// single-line symbol variant.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Rect {
    /// Lower-left corner.
    pub min: Vec2,
    /// Upper-right corner.
    pub max: Vec2,
}

impl Rect {
    /// SCAFFOLDING ITEM
    ///
    /// The empty rectangle (inverted bounds).
    pub const EMPTY: Rect = Rect {
        min: Vec2 {
            x: f32::INFINITY,
            y: f32::INFINITY,
        },
        max: Vec2 {
            x: f32::NEG_INFINITY,
            y: f32::NEG_INFINITY,
        },
    };

    /// SCAFFOLDING ITEM
    ///
    /// Rectangle covering the two corners.
    pub fn from_corners(a: Vec2, b: Vec2) -> Rect {
        Rect {
            min: Vec2::new(a.x.min(b.x), a.y.min(b.y)),
            max: Vec2::new(a.x.max(b.x), a.y.max(b.y)),
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Whether `point` lies inside or on the rectangle.
    pub fn contains(&self, point: Vec2) -> bool {
        point.x >= self.min.x
            && point.x <= self.max.x
            && point.y >= self.min.y
            && point.y <= self.max.y
    }
}

/// SCAFFOLDING ITEM
///
/// Placement of one object in the world: `pos` is the world position of the
/// object origin, `yaw` rotates around `+z`, and `scale` is uniform.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Transform {
    /// World position of the object origin.
    pub pos: Vec3,
    /// Yaw around `+z`, in radians.
    pub yaw: f32,
    /// Uniform scale; must be positive and finite.
    pub scale: f32,
}

impl Default for Transform {
    /// SCAFFOLDING ITEM
    ///
    /// Origin, no rotation, unit scale.
    fn default() -> Transform {
        Transform::IDENTITY
    }
}

impl Transform {
    /// SCAFFOLDING ITEM
    ///
    /// The identity transform.
    pub const IDENTITY: Transform = Transform {
        pos: Vec3::ZERO,
        yaw: 0.0,
        scale: 1.0,
    };

    /// SCAFFOLDING ITEM
    ///
    /// Transform at `pos` without rotation or scaling.
    pub const fn at(pos: Vec3) -> Transform {
        Transform {
            pos,
            yaw: 0.0,
            scale: 1.0,
        }
    }
}

impl std::ops::Add for Vec2 {
    /// SCAFFOLDING ITEM
    ///
    /// Component-wise sum.
    type Output = Vec2;

    /// SCAFFOLDING ITEM
    ///
    /// Component-wise sum.
    fn add(self, rhs: Vec2) -> Vec2 {
        Vec2::new(self.x + rhs.x, self.y + rhs.y)
    }
}

impl std::ops::Sub for Vec2 {
    /// SCAFFOLDING ITEM
    ///
    /// Component-wise difference.
    type Output = Vec2;

    /// SCAFFOLDING ITEM
    ///
    /// Component-wise difference.
    fn sub(self, rhs: Vec2) -> Vec2 {
        Vec2::new(self.x - rhs.x, self.y - rhs.y)
    }
}

impl std::ops::Add for Vec3 {
    /// SCAFFOLDING ITEM
    ///
    /// Component-wise sum.
    type Output = Vec3;

    /// SCAFFOLDING ITEM
    ///
    /// Component-wise sum.
    fn add(self, rhs: Vec3) -> Vec3 {
        Vec3::new(self.x + rhs.x, self.y + rhs.y, self.z + rhs.z)
    }
}

impl std::ops::Sub for Vec3 {
    /// SCAFFOLDING ITEM
    ///
    /// Component-wise difference.
    type Output = Vec3;

    /// SCAFFOLDING ITEM
    ///
    /// Component-wise difference.
    fn sub(self, rhs: Vec3) -> Vec3 {
        Vec3::new(self.x - rhs.x, self.y - rhs.y, self.z - rhs.z)
    }
}

/// SCAFFOLDING ITEM
///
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
    /// SCAFFOLDING ITEM
    ///
    /// Opaque white.
    pub const WHITE: Rgba = Rgba {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };

    /// SCAFFOLDING ITEM
    ///
    /// Fully transparent.
    pub const TRANSPARENT: Rgba = Rgba {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };

    /// SCAFFOLDING ITEM
    ///
    /// Opaque colour from its three channels.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Rgba {
        Rgba { r, g, b, a: 255 }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Colour from its four channels.
    pub const fn with_alpha(r: u8, g: u8, b: u8, a: u8) -> Rgba {
        Rgba { r, g, b, a }
    }
}

impl fmt::Display for Rgba {
    /// SCAFFOLDING ITEM
    ///
    /// `#rrggbbaa`, the form used by content diagnostics.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "#{:02x}{:02x}{:02x}{:02x}",
            self.r, self.g, self.b, self.a
        )
    }
}
