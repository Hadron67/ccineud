//! 3D map models and their terminal anchors.
//!
//! A model definition is assembled from one GLB file and carries the expanded
//! mesh slot, its parameter declarations, its port attachment points and the
//! mapping of external ports and waypoints to those ports. It is part of the
//! client's [`crate::registry::ResourcePack`], keyed by the GLB file stem; the
//! actual geometry lives in the `model_geometry` registry parsed from the same
//! GLB files. The file itself carries port markers as scene nodes and optional
//! default-scene `extras.params` declarations; resource-level validation and
//! conversion live in `ccineud-resources::glb`, and the game semantics of the
//! annotation live in `ccineud-common`'s resource pack loader.
//!
//! Anchor contract: `external_ports[i]` is the model port of external port `i`,
//! and there is exactly one entry per external port of the owning definition.
//! Each waypoint of the definition has one input and one output model port in
//! `waypoint_ports`; a line entering the waypoint uses the input port and
//! leaves through the output port. Position, normal and direction are
//! model-local; the world transform of the object maps them into the world.
//!
//! `params` declares the behavior parameters the model reads. Order is the
//! model's own layout: index `i` is the index used by `ParamSource::Param(i)` in
//! functions compiled for this model. A document's
//! [`crate::registry::bindings::ResourceBindings`] maps each model parameter to
//! the owning element definition's parameter by name and type.

use ccineud_resources::geometry::ModelGeometry;
use ccineud_resources::registry::RegistryId;
use ccineud_resources_macros::Load as DeriveLoad;
use ccineud_util::io::Error as CodecError;
use ccineud_util::str::Str;

use crate::expression::Type;
use crate::math::{BoundingBox, Vec3};

/// One parameter declared by a model.
///
/// `name` follows the expression parameter naming rules and `typ` is one of
/// the expression types. Model parameter order is the model's own layout; it is
/// matched against an element definition's parameters by name and type when a
/// document's bindings are built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelParam {
    /// Parameter name.
    pub name: Str,
    /// Static parameter type.
    pub typ: Type,
}

impl ccineud_util::io::Encode for ModelParam {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.name.encode(sink)?;
        self.typ.encode(sink)
    }
}

impl ccineud_util::io::Decode for ModelParam {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(ModelParam {
            name: Str::decode(source)?,
            typ: Type::decode(source)?,
        })
    }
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

/// One 3D model metadata entry.
#[derive(Clone, Debug, PartialEq)]
pub struct Model3DDef {
    /// Geometry table slot of this model's expanded mesh.
    pub geometry: RegistryId<ModelGeometry>,
    /// Attachment points referenced by `external_ports` and `waypoint_ports`.
    pub port_defs: Vec<ModelPort>,
    /// Model port of each external port, in terminal order.
    pub external_ports: Vec<ModelPortId>,
    /// Input and output model ports of each waypoint, indexed by waypoint.
    pub waypoint_ports: Vec<(ModelPortId, ModelPortId)>,
    /// Behavior parameters the model reads, in the model's own layout.
    pub params: Vec<ModelParam>,
    /// Bounding box computed from the referenced geometry and the port points.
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

/// Encoded in declaration order: `geometry`, `port_defs`, `external_ports`,
/// `waypoint_ports`, `params`, `bounds`.
impl ccineud_util::io::Encode for Model3DDef {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.geometry.encode(sink)?;
        self.port_defs.encode(sink)?;
        self.external_ports.encode(sink)?;
        let waypoint_count =
            u32::try_from(self.waypoint_ports.len()).map_err(|_| CodecError::Unsupported)?;
        waypoint_count.encode(sink)?;
        for (input, output) in &self.waypoint_ports {
            input.encode(sink)?;
            output.encode(sink)?;
        }
        self.params.encode(sink)?;
        self.bounds.encode(sink)
    }
}

impl ccineud_util::io::Decode for Model3DDef {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let geometry = RegistryId::<ModelGeometry>::decode(source)?;
        let port_defs = Vec::<ModelPort>::decode(source)?;
        let external_ports = Vec::<ModelPortId>::decode(source)?;
        let waypoint_count = u32::decode(source)? as usize;
        let mut waypoint_ports = Vec::with_capacity(waypoint_count.min(4096));
        for _ in 0..waypoint_count {
            waypoint_ports.push((ModelPortId::decode(source)?, ModelPortId::decode(source)?));
        }
        let params = Vec::<ModelParam>::decode(source)?;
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
        let mut names: Vec<&str> = Vec::with_capacity(params.len());
        for param in &params {
            if param.name.as_str().is_empty()
                || names.iter().any(|name| *name == param.name.as_str())
            {
                return Err(CodecError::Malformed);
            }
            names.push(param.name.as_str());
        }

        Ok(Model3DDef {
            geometry,
            port_defs,
            external_ports,
            waypoint_ports,
            params,
            bounds,
        })
    }
}
