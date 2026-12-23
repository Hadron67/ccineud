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

use ccineud_codec_macros::{Decode as DeriveDecode, Encode as DeriveEncode};
use ccineud_resources::registry::{RegistryId, RegistryType};
use ccineud_util::str::Str;

use crate::expression::Type;
use crate::math::{BoundingBox, Vec3};
use crate::registry::RegistryContext;

/// One parameter declared by a model.
///
/// `name` follows the expression parameter naming rules and `typ` is one of
/// the expression types. Model parameter order is the model's own layout; it is
/// matched against an element definition's parameters by name and type when a
/// document's bindings are built.
#[derive(Clone, Debug, PartialEq, Eq, DeriveEncode, DeriveDecode)]
pub struct ModelParam {
    /// Parameter name.
    pub name: Str,
    /// Static parameter type.
    pub typ: Type,
}

/// The attachment point of one external port or waypoint side on a model.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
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
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, DeriveEncode, DeriveDecode)]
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

/// Registry identity of one expanded geometry table slot.
///
/// The geometry value type is not a content-table type; this temporary marker
/// keeps the legacy table handle encodable until models embed their geometry.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ModelGeometrySlot;

impl RegistryType for ModelGeometrySlot {
    const TYPE_NAME: &'static str = "ModelGeometry";
}

/// One 3D model metadata entry.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
#[codec(decode_where = C: RegistryContext)]
#[codec(check = self.check_decode())]
pub struct Model3DDef {
    /// Geometry table slot of this model's expanded mesh.
    pub geometry: RegistryId<ModelGeometrySlot>,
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

impl RegistryType for Model3DDef {
    const TYPE_NAME: &'static str = "Model3DDef";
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

impl Model3DDef {
    fn check_decode(&self) -> Result<(), &'static str> {
        let port_count = self.port_defs.len();
        let valid = |id: &ModelPortId| (id.index() as usize) < port_count;
        if !self.external_ports.iter().all(valid)
            || !self
                .waypoint_ports
                .iter()
                .all(|(input, output)| valid(input) && valid(output))
        {
            return Err("model port index is out of range");
        }
        let mut names: Vec<&str> = Vec::with_capacity(self.params.len());
        for param in &self.params {
            if param.name.as_str().is_empty()
                || names.iter().any(|name| *name == param.name.as_str())
            {
                return Err("model parameter name is empty or duplicated");
            }
            names.push(param.name.as_str());
        }
        Ok(())
    }
}
