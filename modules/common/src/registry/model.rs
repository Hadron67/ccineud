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

use ccineud_codec::{Decode, Decoder, Error as CodecError};
use ccineud_codec_macros::{
    Computed as DeriveComputed, Decode as DeriveDecode, Encode as DeriveEncode,
};
use ccineud_resources::archive::NodeCursor;
use ccineud_resources::error::{PackError, SourceSpan};
use ccineud_resources::geometry::{geometry_is_finite, LineSegment, ModelGeometry, Triangle};
use ccineud_resources::node::NodeKind;
use ccineud_resources::registry::RegistryType;
use ccineud_util::str::Str;

use crate::expression::Type;
use crate::math::{load_rgba, load_vec3_f32, BoundingBox, Vec3};
use crate::read_at;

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
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveComputed)]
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

impl<C: ?Sized> Decode<C> for Model3DDef {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        Decoder::begin_struct(decoder, "Model3DDef")?;
        if !Decoder::field(decoder, "geometry")? {
            return Err(CodecError::invalid("missing field `geometry`"));
        }
        let geometry = decoder.decode::<ModelGeometry, C>(ctx)?;
        if !Decoder::field(decoder, "port_defs")? {
            return Err(CodecError::invalid("missing field `port_defs`"));
        }
        let port_defs = decoder.decode::<Vec<ModelPort>, C>(ctx)?;
        if !Decoder::field(decoder, "external_ports")? {
            return Err(CodecError::invalid("missing field `external_ports`"));
        }
        let external_ports = decoder.decode::<Vec<ModelPortId>, C>(ctx)?;
        if !Decoder::field(decoder, "waypoint_ports")? {
            return Err(CodecError::invalid("missing field `waypoint_ports`"));
        }
        let waypoint_ports = decoder.decode::<Vec<(ModelPortId, ModelPortId)>, C>(ctx)?;
        if !Decoder::field(decoder, "params")? {
            return Err(CodecError::invalid("missing field `params`"));
        }
        let params = decoder.decode::<Vec<ModelParam>, C>(ctx)?;
        Decoder::end_struct(decoder)?;
        Model3DDef::finish(geometry, port_defs, external_ports, waypoint_ports, params)
            .map_err(CodecError::invalid)
    }
}

impl Model3DDef {
    /// Loads one 3D model from a `Glb` node or a record node.
    ///
    /// File nodes run the independent GLB conversion; record nodes load their
    /// fields with handwritten field loading. Both inputs go through
    /// [`Model3DDef::finish`], and conversion results are never cached.
    pub fn load(node: &NodeCursor<'_>, path: &str) -> Result<Model3DDef, PackError> {
        match node.kind() {
            NodeKind::Glb => {
                let glb = node.glb()?;
                crate::resource_models::model3d_from_glb(glb).map_err(|error| {
                    node.error_at(
                        SourceSpan {
                            start: error.offset,
                            length: 0,
                        },
                        format!("{path}: {}", error.message),
                    )
                })
            }
            NodeKind::Records => {
                let (geometry, port_defs, external_ports, waypoint_ports, params) = record_fields!(
                    node,
                    path,
                    required [geometry, port_defs, external_ports, waypoint_ports, params],
                    optional []
                )?;
                let geometry = load_model_geometry(&geometry, &format!("{path}.geometry"))?;
                let port_defs = super::load_sequence(
                    &port_defs,
                    &format!("{path}.port_defs"),
                    load_model_port,
                )?;
                let external_ports = super::load_sequence(
                    &external_ports,
                    &format!("{path}.external_ports"),
                    load_model_port_id,
                )?;
                let waypoint_ports = super::load_sequence(
                    &waypoint_ports,
                    &format!("{path}.waypoint_ports"),
                    |item, item_path| {
                        let pair = read_at(item, item_path, item.sequence())?;
                        if pair.len() != 2 {
                            return Err(item.error(format!(
                                "{item_path}: expected a two-element sequence for a waypoint port pair, found {} elements",
                                pair.len()
                            )));
                        }
                        Ok((
                            load_model_port_id(&pair[0], &format!("{item_path}[0]"))?,
                            load_model_port_id(&pair[1], &format!("{item_path}[1]"))?,
                        ))
                    },
                )?;
                let params =
                    super::load_sequence(&params, &format!("{path}.params"), ModelParam::load)?;
                Model3DDef::finish(geometry, port_defs, external_ports, waypoint_ports, params)
                    .map_err(|message| node.error(format!("{path}: {message}")))
            }
            other => Err(node.error(format!(
                "{path}: expected a GLB node or a record for `Model3DDef`, found {other}"
            ))),
        }
    }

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

    pub(crate) fn check_decode(&self) -> Result<(), &'static str> {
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

impl ModelParam {
    pub(crate) fn load(node: &NodeCursor<'_>, path: &str) -> Result<ModelParam, PackError> {
        let (name, typ) = record_fields!(node, path, required [name, typ], optional [])?;
        Ok(ModelParam {
            name: super::load_str(&name, &format!("{path}.name"))?,
            typ: Type::load(&typ, &format!("{path}.typ"))?,
        })
    }
}

fn load_model_port_id(node: &NodeCursor<'_>, path: &str) -> Result<ModelPortId, PackError> {
    Ok(ModelPortId::new(read_at(node, path, node.u16())?))
}

fn load_f32_array<const N: usize>(
    node: &NodeCursor<'_>,
    path: &str,
    what: &str,
) -> Result<[f32; N], PackError> {
    let items = read_at(node, path, node.sequence())?;
    if items.len() != N {
        return Err(node.error(format!(
            "{path}: expected {N} `{what}` components, found {}",
            items.len()
        )));
    }
    let mut values = [0.0f32; N];
    for (index, slot) in values.iter_mut().enumerate() {
        *slot = read_at(
            &items[index],
            &format!("{path}[{index}]"),
            items[index].f32(),
        )?;
    }
    Ok(values)
}

fn load_model_geometry(node: &NodeCursor<'_>, path: &str) -> Result<ModelGeometry, PackError> {
    let (triangles, lines) = record_fields!(node, path, required [triangles, lines], optional [])?;
    Ok(ModelGeometry {
        triangles: super::load_sequence(&triangles, &format!("{path}.triangles"), load_triangle)?,
        lines: super::load_sequence(&lines, &format!("{path}.lines"), load_line_segment)?,
    })
}

fn load_triangle(node: &NodeCursor<'_>, path: &str) -> Result<Triangle, PackError> {
    let (corners, color) = record_fields!(node, path, required [corners, color], optional [])?;
    let corners_path = format!("{path}.corners");
    let items = read_at(&corners, &corners_path, corners.sequence())?;
    if items.len() != 3 {
        return Err(corners.error(format!(
            "{corners_path}: expected 3 triangle corners, found {}",
            items.len()
        )));
    }
    let color = load_rgba(&color, &format!("{path}.color"))?;
    Ok(Triangle {
        corners: [
            load_f32_array::<3>(&items[0], &format!("{corners_path}[0]"), "triangle corner")?,
            load_f32_array::<3>(&items[1], &format!("{corners_path}[1]"), "triangle corner")?,
            load_f32_array::<3>(&items[2], &format!("{corners_path}[2]"), "triangle corner")?,
        ],
        color,
    })
}

fn load_line_segment(node: &NodeCursor<'_>, path: &str) -> Result<LineSegment, PackError> {
    let (from, to, color) = record_fields!(node, path, required [from, to, color], optional [])?;
    Ok(LineSegment {
        from: load_f32_array::<3>(&from, &format!("{path}.from"), "line endpoint")?,
        to: load_f32_array::<3>(&to, &format!("{path}.to"), "line endpoint")?,
        color: load_rgba(&color, &format!("{path}.color"))?,
    })
}

fn load_model_port(node: &NodeCursor<'_>, path: &str) -> Result<ModelPort, PackError> {
    let (position, normal, direction) =
        record_fields!(node, path, required [position, normal, direction], optional [])?;
    Ok(ModelPort {
        position: load_vec3_f32(&position, &format!("{path}.position"))?,
        normal: load_vec3_f32(&normal, &format!("{path}.normal"))?,
        direction: load_vec3_f32(&direction, &format!("{path}.direction"))?,
    })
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
