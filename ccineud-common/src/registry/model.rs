//! SCAFFOLDING ITEM
//!
//! 3D map models and their terminal anchors.
//!
//! A model is a list of vector/extrusion primitives in metres, model-local. Two
//! consumers use the same data: render extrudes the polygons and draws lines for
//! the main 3D view, and main uses the terminal anchors to route conductors to
//! the exact terminal positions instead of guessing.
//!
//! Anchor contract: `anchors[i].port == i` and there is exactly one anchor per
//! external port of the owning definition. Position, normal and direction are in
//! model-local space; the world transform of the object maps them into the world.

use crate::math::{Aabb, Rgba, Vec2, Vec3};

use super::L10nKey;
use super::RegistryKey;

/// SCAFFOLDING ITEM
///
/// One model primitive.
#[derive(Clone, Debug, PartialEq)]
pub enum ModelShape {
    /// Vertical extrusion of a closed 2D outline between `base` and
    /// `base + height`.
    Extrude {
        /// Outline in model-local metres, counter-clockwise.
        outline: Vec<Vec2>,
        /// Bottom elevation.
        base: f32,
        /// Extrusion height; positive.
        height: f32,
        /// Flat colour.
        color: Rgba,
    },
    /// Axis-aligned box.
    Box {
        /// Centre.
        center: Vec3,
        /// Full size along each axis.
        size: Vec3,
        /// Flat colour.
        color: Rgba,
    },
    /// Upright cylinder.
    Cylinder {
        /// Bottom centre.
        base: Vec3,
        /// Radius.
        radius: f32,
        /// Height; positive.
        height: f32,
        /// Flat colour.
        color: Rgba,
    },
    /// Single segment, used for conductors, tower cross arms and cables.
    Line {
        /// Start.
        from: Vec3,
        /// End.
        to: Vec3,
        /// Stroke width.
        width: f32,
        /// Stroke colour.
        color: Rgba,
    },
}

/// SCAFFOLDING ITEM
///
/// The attachment point of one external port on a model.
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalAnchor {
    /// Port index; anchors are stored in ascending port order.
    pub port: u16,
    /// World position once the object transform is applied.
    pub position: Vec3,
    /// Unit outward normal, i.e. the direction a conductor leaves the terminal.
    pub normal: Vec3,
    /// Unit direction along which the terminal is laid out (conductor run
    /// direction); `ZERO` means unconstrained.
    pub direction: Vec3,
}

/// SCAFFOLDING ITEM
///
/// One 3D model.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelDef {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Primitives.
    pub primitives: Vec<ModelShape>,
    /// Terminal anchors, one per external port.
    pub anchors: Vec<TerminalAnchor>,
    /// Bounding box of the primitives, used for culling and camera fitting.
    pub bounds: Aabb,
}

impl ModelDef {
    /// SCAFFOLDING ITEM
    ///
    /// Anchor of one external port.
    pub fn anchor(&self, port: u16) -> Option<&TerminalAnchor> {
        self.anchors.iter().find(|anchor| anchor.port == port)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Number of anchors.
    pub fn anchor_count(&self) -> u32 {
        self.anchors.len() as u32
    }
}
