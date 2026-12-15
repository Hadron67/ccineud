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

use ccineud_pack_macros::Load as DeriveLoad;
use ccineud_util::io::Error as CodecError;
use ccineud_util::math::{Rgba, Vec2};

use crate::expression::Function;
use crate::math::{BoundingBox, Vec3};

use super::L10nKey;
use super::RegistryKey;

/// One model primitive.
#[derive(Clone, Debug, PartialEq, DeriveLoad)]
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
#[derive(Clone, Debug, PartialEq, DeriveLoad)]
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
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, DeriveLoad)]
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
#[derive(Clone, Debug, PartialEq, DeriveLoad)]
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
    pub bounds: BoundingBox,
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

/// Variants are numbered in declaration order: `Extrude = 0`, `Box = 1`,
/// `Cylinder = 2`, `Line = 3`.
impl ccineud_util::io::Encode for ModelShape {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        match self {
            ModelShape::Extrude {
                outline,
                base,
                height,
                color,
            } => {
                0u8.encode(sink)?;
                outline.encode(sink)?;
                base.encode(sink)?;
                height.encode(sink)?;
                color.encode(sink)
            }
            ModelShape::Box {
                center,
                size,
                color,
            } => {
                1u8.encode(sink)?;
                center.encode(sink)?;
                size.encode(sink)?;
                color.encode(sink)
            }
            ModelShape::Cylinder {
                base,
                radius,
                height,
                color,
            } => {
                2u8.encode(sink)?;
                base.encode(sink)?;
                radius.encode(sink)?;
                height.encode(sink)?;
                color.encode(sink)
            }
            ModelShape::Line {
                from,
                to,
                width,
                color,
            } => {
                3u8.encode(sink)?;
                from.encode(sink)?;
                to.encode(sink)?;
                width.encode(sink)?;
                color.encode(sink)
            }
        }
    }
}

impl ccineud_util::io::Decode for ModelShape {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(ModelShape::Extrude {
                outline: Vec::<Vec2<f32>>::decode(source)?,
                base: f32::decode(source)?,
                height: f32::decode(source)?,
                color: Rgba::decode(source)?,
            }),
            1 => Ok(ModelShape::Box {
                center: Vec3::decode(source)?,
                size: Vec3::decode(source)?,
                color: Rgba::decode(source)?,
            }),
            2 => Ok(ModelShape::Cylinder {
                base: Vec3::decode(source)?,
                radius: f32::decode(source)?,
                height: f32::decode(source)?,
                color: Rgba::decode(source)?,
            }),
            3 => Ok(ModelShape::Line {
                from: Vec3::decode(source)?,
                to: Vec3::decode(source)?,
                width: f32::decode(source)?,
                color: Rgba::decode(source)?,
            }),
            _ => Err(CodecError::Malformed),
        }
    }
}

impl ccineud_util::io::Encode for ModelPortId {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.0.encode(sink)
    }
}

impl ccineud_util::io::Decode for ModelPortId {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(ModelPortId(u16::decode(source)?))
    }
}

/// Encoded in declaration order: `position`, `normal`, `direction`.
impl ccineud_util::io::Encode for ModelPort {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.position.encode(sink)?;
        self.normal.encode(sink)?;
        self.direction.encode(sink)
    }
}

impl ccineud_util::io::Decode for ModelPort {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(ModelPort {
            position: Vec3::decode(source)?,
            normal: Vec3::decode(source)?,
            direction: Vec3::decode(source)?,
        })
    }
}

/// Encoded in declaration order: `name`, `primitives`, `port_defs`,
/// `external_ports`, `waypoint_ports`, `bounds`.
impl ccineud_util::io::Encode for Model3DDef {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.name.encode(sink)?;
        self.primitives.encode(sink)?;
        self.port_defs.encode(sink)?;
        self.external_ports.encode(sink)?;
        let waypoint_count =
            u32::try_from(self.waypoint_ports.len()).map_err(|_| CodecError::Unsupported)?;
        waypoint_count.encode(sink)?;
        for (input, output) in &self.waypoint_ports {
            input.encode(sink)?;
            output.encode(sink)?;
        }
        self.bounds.encode(sink)
    }
}

impl ccineud_util::io::Decode for Model3DDef {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let name = RegistryKey::<L10nKey>::decode(source)?;
        let primitives = Vec::<ModelShape>::decode(source)?;
        let port_defs = Vec::<ModelPort>::decode(source)?;
        let external_ports = Vec::<ModelPortId>::decode(source)?;
        let waypoint_count = u32::decode(source)? as usize;
        let mut waypoint_ports = Vec::with_capacity(waypoint_count.min(4096));
        for _ in 0..waypoint_count {
            waypoint_ports.push((ModelPortId::decode(source)?, ModelPortId::decode(source)?));
        }
        let bounds = BoundingBox::decode(source)?;

        let port_count = port_defs.len();
        let valid = |id: &ModelPortId| (id.index() as usize) < port_count;
        if !external_ports.iter().all(valid)
            || !waypoint_ports
                .iter()
                .all(|(input, output)| valid(input) && valid(output))
        {
            return Err(CodecError::Malformed);
        }

        Ok(Model3DDef {
            name,
            primitives,
            port_defs,
            external_ports,
            waypoint_ports,
            bounds,
        })
    }
}

/// Encoded in declaration order: `predicate`, `data`.
impl<T: ccineud_util::io::Encode> ccineud_util::io::Encode for Selector<T> {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.predicate.encode(sink)?;
        self.data.encode(sink)
    }
}

impl<T: ccineud_util::io::Decode> ccineud_util::io::Decode for Selector<T> {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(Selector {
            predicate: Function::decode(source)?,
            data: T::decode(source)?,
        })
    }
}
