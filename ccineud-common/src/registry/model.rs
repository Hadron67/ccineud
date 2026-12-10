//! 3D map models and their terminal anchors.
//!
//! A model is a list of vector/extrusion primitives in metres, model-local. It is
//! part of the client's [`crate::registry::ResourcePack`], keyed by the stable key
//! of the element definition it belongs to. The client extrudes the polygons,
//! draws the main 3D view and uses the terminal and waypoint anchors to route
//! conductors to the exact positions instead of guessing. The server never sees
//! this table.
//!
//! Anchor contract: `external_ports[i]` is the model port of external port `i`,
//! and there is exactly one entry per external port of the owning definition. Each
//! waypoint of the definition has one input and one output model port in
//! `waypoint_ports`; a line entering the waypoint uses the input port and leaves
//! through the output port. Position, normal and direction are model-local; the
//! world transform of the object maps them into the world.

use crate::expression::Function;
use crate::math::{Aabb, Rgba, Vec2, Vec3};

use super::L10nKey;
use super::RegistryKey;

/// One model primitive.
#[derive(Clone, Debug, PartialEq)]
pub enum ModelShape {
    /// Vertical extrusion of a closed 2D outline between `base` and
    /// `base + height`.
    Extrude {
        /// Outline in model-local metres, counter-clockwise.
        outline: Vec<Vec2<f32>>,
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
        center: Vec3<f32>,
        /// Full size along each axis.
        size: Vec3<f32>,
        /// Flat colour.
        color: Rgba,
    },
    /// Upright cylinder.
    Cylinder {
        /// Bottom centre.
        base: Vec3<f32>,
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
        from: Vec3<f32>,
        /// End.
        to: Vec3<f32>,
        /// Stroke width.
        width: f32,
        /// Stroke colour.
        color: Rgba,
    },
}

/// The attachment point of one external port or waypoint side on a model.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelPort {
    /// Position in model-local metres.
    pub position: Vec3<f32>,
    /// Unit outward normal, i.e. the direction a conductor leaves the terminal.
    pub normal: Vec3<f32>,
    /// Unit direction along which the terminal is laid out (conductor run
    /// direction); `ZERO` means unconstrained.
    pub direction: Vec3<f32>,
}

/// Index of one [`ModelPort`] inside [`Model3DDef::port_defs`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModelPortId(u16);

impl ModelPortId {
    /// Builds an index.
    pub const fn new(index: u16) -> ModelPortId {
        ModelPortId(index)
    }

    /// Raw index.
    pub const fn index(self) -> u16 {
        self.0
    }
}

/// One 3D model.
#[derive(Clone, Debug, PartialEq)]
pub struct Model3DDef {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Primitives.
    pub primitives: Vec<ModelShape>,
    /// Attachment points referenced by `external_ports` and `waypoint_ports`.
    pub port_defs: Vec<ModelPort>,
    /// Model port of each external port, in terminal order.
    pub external_ports: Vec<ModelPortId>,
    /// Input and output model ports of each waypoint, indexed by waypoint.
    pub waypoint_ports: Vec<(ModelPortId, ModelPortId)>,
    /// Bounding box of the primitives, used for culling and camera fitting.
    pub bounds: Aabb,
}

impl Model3DDef {
    /// Attachment point of one external port, by external port index.
    pub fn external_port(&self, index: usize) -> Option<&ModelPort> {
        let id = self.external_ports.get(index)?;
        self.port_defs.get(id.index() as usize)
    }

    /// Input and output attachment points of one waypoint, by waypoint index.
    pub fn waypoint_ports(&self, index: usize) -> Option<(&ModelPort, &ModelPort)> {
        let (input, output) = self.waypoint_ports.get(index)?;
        let input = self.port_defs.get(input.index() as usize)?;
        let output = self.port_defs.get(output.index() as usize)?;
        Some((input, output))
    }
}

/// A predicate-programmed choice: the first selector whose predicate is true
/// decides the data used, typically a drawing variant or an alternative port set.
///
/// `predicate` is evaluated against the object's parameters and declared output
/// values; the last selector of a list must have a predicate that is true for
/// every object, so a choice is always defined.
#[derive(Clone, Debug, PartialEq)]
pub struct Selector<T> {
    /// The predicate program; true selects `data`.
    pub predicate: Function,
    /// Selected data.
    pub data: T,
}
