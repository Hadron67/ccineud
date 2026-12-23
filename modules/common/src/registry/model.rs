//! 3D map models and their terminal anchors.
//!
//! A model definition is assembled from one GLB file and directly owns its
//! expanded mesh geometry, parameter declarations, port attachment points and
//! the mapping of external ports and waypoints to those ports. It is part of
//! the client's [`crate::registry::ResourcePack`], keyed by the GLB file stem.
//! The file itself carries port markers as scene nodes and optional
//! default-scene `extras.params` declarations; the resource layer only parses
//! the GLB syntax, while the game semantics of the file are converted into
//! this value by `crate::resource_models`.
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

use ccineud_codec_macros::{
    Computed as DeriveComputed, Decode as DeriveDecode, Encode as DeriveEncode,
};
use ccineud_resources::geometry::{geometry_is_finite, ModelGeometry};
use ccineud_resources::registry::RegistryType;
use ccineud_util::str::Str;

use crate::expression::Type;
use crate::math::{BoundingBox, Vec3};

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

/// One 3D model definition with its expanded geometry and terminal anchors.
///
/// Only the non-derived fields are stored and encoded; `bounds` is rebuilt
/// from the embedded geometry and ports after every decode by the shared model
/// boundary helper.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode, DeriveComputed)]
#[codec(check = self.check_decode())]
pub struct Model3DDef {
    /// Expanded mesh in model-local metres.
    pub geometry: ModelGeometry,
    /// Attachment points referenced by `external_ports` and `waypoint_ports`.
    pub port_defs: Vec<ModelPort>,
    /// Model port of each external port, in terminal order.
    pub external_ports: Vec<ModelPortId>,
    /// Input and output model ports of each waypoint, indexed by waypoint.
    pub waypoint_ports: Vec<(ModelPortId, ModelPortId)>,
    /// Behavior parameters the model reads, in the model's own layout.
    pub params: Vec<ModelParam>,
    /// Bounding box computed from the embedded geometry and the port points.
    #[codec(computed = model_bounds(&geometry, &port_defs))]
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
    /// Builds a model from its stored fields, recomputes the derived boundary
    /// and runs the semantic checks; handwritten loaders call this instead of
    /// reconstructing `bounds` themselves.
    pub(crate) fn finish(
        geometry: ModelGeometry,
        port_defs: Vec<ModelPort>,
        external_ports: Vec<ModelPortId>,
        waypoint_ports: Vec<(ModelPortId, ModelPortId)>,
        params: Vec<ModelParam>,
    ) -> Result<Model3DDef, Box<str>> {
        let value = Model3DDef::compute_fields(
            geometry,
            port_defs,
            external_ports,
            waypoint_ports,
            params,
        )?;
        value.check_decode().map_err(Box::from)?;
        Ok(value)
    }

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

/// Bounding box of the embedded geometry and its port attachment points.
fn model_bounds(geometry: &ModelGeometry, ports: &[ModelPort]) -> Result<BoundingBox, Box<str>> {
    if !geometry_is_finite(geometry) {
        return Err(Box::from("model geometry contains a non-finite coordinate"));
    }
    let mut lower = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
    let mut upper = Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut any = false;
    let mut grow = |point: Vec3<f32>| -> Result<(), Box<str>> {
        if !point.x.is_finite() || !point.y.is_finite() || !point.z.is_finite() {
            return Err(Box::from("model geometry contains a non-finite coordinate"));
        }
        any = true;
        lower.x = lower.x.min(point.x);
        lower.y = lower.y.min(point.y);
        lower.z = lower.z.min(point.z);
        upper.x = upper.x.max(point.x);
        upper.y = upper.y.max(point.y);
        upper.z = upper.z.max(point.z);
        Ok(())
    };
    for triangle in &geometry.triangles {
        for corner in triangle.corners {
            grow(Vec3::new(corner[0], corner[1], corner[2]))?;
        }
    }
    for line in &geometry.lines {
        grow(Vec3::new(line.from[0], line.from[1], line.from[2]))?;
        grow(Vec3::new(line.to[0], line.to[1], line.to[2]))?;
    }
    for port in ports {
        for point in [port.position, port.normal, port.direction] {
            if !point.x.is_finite() || !point.y.is_finite() || !point.z.is_finite() {
                return Err(Box::from("model port contains a non-finite coordinate"));
            }
        }
        grow(port.position)?;
    }
    if !any
        || !lower.x.is_finite()
        || !lower.y.is_finite()
        || !lower.z.is_finite()
        || !upper.x.is_finite()
        || !upper.y.is_finite()
        || !upper.z.is_finite()
    {
        return Err(Box::from(
            "model geometry and ports produce no finite bounds",
        ));
    }
    Ok(BoundingBox { lower, upper })
}
