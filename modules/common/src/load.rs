//! Legacy resource-pack loading context and the shared geometry helpers used by
//! the resource model loader. Behavior packs are loaded through their own
//! handwritten loaders in the registry modules.

use ccineud_codec::{Decoder, Error as CodecError};
use ccineud_resources::asset::load_directory_assets;
use ccineud_resources::error::PackError;
use ccineud_resources::geometry::{geometry_is_finite, ModelGeometry};
use ccineud_resources::loader::{Loader, NodeId};
use ccineud_resources::registry::{
    collect_registry_entries, load_registry_checked, Registry, RegistryBuilder, RegistryCodec,
    RegistryId, RegistryResolveError, RegistryTableIds, RegistryType,
};
use ccineud_resources::shape::{DrawInst, SymbolShape};
use ccineud_util::math::{Rect, Vec2};

use crate::math::{BoundingBox, Vec3};
use crate::registry::element::ElementMeta;
use crate::registry::model::{Model3DDef, ModelGeometrySlot, ModelPort};
use crate::registry::symbol::{OneLineModelDef, SymbolPort, SymbolShapeEntry};
use crate::registry::{L10nKey, ResourcePack};

/// Loading context for resource packs. Resource loading is independent of any
/// behavior pack; the context carries only the resource pack's own cross-table
/// handles and temporary symbol/mesh tables.
#[derive(Default)]
pub struct ResourceContext {
    ids: ResourceTables,
    symbol_shapes: Option<Registry<SymbolShapeEntry>>,
    model_geometry: Option<Registry<ModelGeometry>>,
}

#[derive(Default)]
struct ResourceTables {
    l10n: Option<RegistryTableIds>,
    element_meta: Option<RegistryTableIds>,
    symbol_shape: Option<RegistryTableIds>,
    model_geometry: Option<RegistryTableIds>,
    model: Option<RegistryTableIds>,
    one_line_model: Option<RegistryTableIds>,
}

impl ResourceContext {
    /// Builds an empty resource loading context.
    pub fn new() -> ResourceContext {
        ResourceContext::default()
    }

    fn set_ids(&mut self, ids: ResourceTables) {
        self.ids = ids;
    }
}

fn resolve_registry_id<T: RegistryType, D: Decoder>(
    table: Option<&RegistryTableIds>,
    decoder: &mut D,
) -> Result<RegistryId<T>, CodecError<D::Source>> {
    let key = read_legacy_key(decoder)?;
    let Some(table) = table else {
        return Err(CodecError::invalid(format!(
            "cannot resolve `@key:{key}`: no registry of type `{}` is available in this container",
            T::TYPE_NAME
        )));
    };
    match table.resolve::<T>(&key) {
        Ok(id) => Ok(id),
        Err(RegistryResolveError::MissingKey { table, key }) => Err(CodecError::invalid(format!(
            "`@key:{key}` does not name an entry of registry `{table}`"
        ))),
    }
}

fn read_legacy_key<D: Decoder>(decoder: &mut D) -> Result<Box<str>, CodecError<D::Source>> {
    let text = decoder.str()?;
    let Some(key) = text.strip_prefix("@key:") else {
        return Err(CodecError::invalid(format!(
            "expected a `@key:<key>` registry reference, found `{text}`"
        )));
    };
    if key.is_empty() {
        return Err(CodecError::invalid("registry reference key is empty"));
    }
    Ok(Box::from(key))
}

impl RegistryCodec<L10nKey> for ResourceContext {
    fn decode_registry_key<D: Decoder>(
        &self,
        decoder: &mut D,
    ) -> Result<Box<str>, CodecError<D::Source>> {
        read_legacy_key(decoder)
    }

    fn decode_registry_id<D: Decoder>(
        &self,
        decoder: &mut D,
    ) -> Result<RegistryId<L10nKey>, CodecError<D::Source>> {
        resolve_registry_id(self.ids.l10n.as_ref(), decoder)
    }
}

impl RegistryCodec<ElementMeta> for ResourceContext {
    fn decode_registry_key<D: Decoder>(
        &self,
        decoder: &mut D,
    ) -> Result<Box<str>, CodecError<D::Source>> {
        read_legacy_key(decoder)
    }

    fn decode_registry_id<D: Decoder>(
        &self,
        decoder: &mut D,
    ) -> Result<RegistryId<ElementMeta>, CodecError<D::Source>> {
        resolve_registry_id(self.ids.element_meta.as_ref(), decoder)
    }
}

impl RegistryCodec<SymbolShapeEntry> for ResourceContext {
    fn decode_registry_key<D: Decoder>(
        &self,
        decoder: &mut D,
    ) -> Result<Box<str>, CodecError<D::Source>> {
        read_legacy_key(decoder)
    }

    fn decode_registry_id<D: Decoder>(
        &self,
        decoder: &mut D,
    ) -> Result<RegistryId<SymbolShapeEntry>, CodecError<D::Source>> {
        resolve_registry_id(self.ids.symbol_shape.as_ref(), decoder)
    }
}

impl RegistryCodec<ModelGeometrySlot> for ResourceContext {
    fn decode_registry_key<D: Decoder>(
        &self,
        decoder: &mut D,
    ) -> Result<Box<str>, CodecError<D::Source>> {
        read_legacy_key(decoder)
    }

    fn decode_registry_id<D: Decoder>(
        &self,
        decoder: &mut D,
    ) -> Result<RegistryId<ModelGeometrySlot>, CodecError<D::Source>> {
        resolve_registry_id(self.ids.model_geometry.as_ref(), decoder)
    }
}

impl RegistryCodec<Model3DDef> for ResourceContext {
    fn decode_registry_key<D: Decoder>(
        &self,
        decoder: &mut D,
    ) -> Result<Box<str>, CodecError<D::Source>> {
        read_legacy_key(decoder)
    }

    fn decode_registry_id<D: Decoder>(
        &self,
        decoder: &mut D,
    ) -> Result<RegistryId<Model3DDef>, CodecError<D::Source>> {
        resolve_registry_id(self.ids.model.as_ref(), decoder)
    }
}

impl RegistryCodec<OneLineModelDef> for ResourceContext {
    fn decode_registry_key<D: Decoder>(
        &self,
        decoder: &mut D,
    ) -> Result<Box<str>, CodecError<D::Source>> {
        read_legacy_key(decoder)
    }

    fn decode_registry_id<D: Decoder>(
        &self,
        decoder: &mut D,
    ) -> Result<RegistryId<OneLineModelDef>, CodecError<D::Source>> {
        resolve_registry_id(self.ids.one_line_model.as_ref(), decoder)
    }
}

fn mapping_fields(
    loader: &mut Loader,
    node: NodeId,
    known: &[&str],
) -> Result<Vec<(Box<str>, NodeId)>, PackError> {
    let fields = loader.mapping(node)?;
    for (index, (key, value)) in fields.iter().enumerate() {
        if fields[..index].iter().any(|(previous, _)| previous == key) {
            return Err(loader.error(*value, format!("duplicate field `{key}`")));
        }
    }
    for (key, value) in &fields {
        if !known.contains(&key.as_ref()) {
            return Err(loader.error(*value, format!("unknown field `{key}`")));
        }
    }
    Ok(fields)
}

fn find_field(fields: &[(Box<str>, NodeId)], name: &str) -> Option<NodeId> {
    fields
        .iter()
        .find(|(key, _)| key.as_ref() == name)
        .map(|(_, value)| *value)
}

fn required_field(
    loader: &Loader,
    node: NodeId,
    fields: &[(Box<str>, NodeId)],
    name: &str,
) -> Result<NodeId, PackError> {
    find_field(fields, name).ok_or_else(|| loader.error(node, format!("missing field `{name}`")))
}

fn keys_from_entries(entries: &[(Box<str>, NodeId)]) -> Vec<Box<str>> {
    entries.iter().map(|(key, _)| key.clone()).collect()
}

/// Loads one resource pack from a YAML node with resource-layer registry
/// collection, asset directory parsing and model assembly.
pub fn decode_resource_pack(
    loader: &mut Loader,
    node: NodeId,
    ctx: &mut ResourceContext,
) -> Result<ResourcePack, PackError> {
    let fields = mapping_fields(
        loader,
        node,
        &["l10n", "element_meta", "symbol_shape", "model_geometry"],
    )?;
    let l10n_node = required_field(loader, node, &fields, "l10n")?;
    let meta_node = required_field(loader, node, &fields, "element_meta")?;
    let shape_node = required_field(loader, node, &fields, "symbol_shape")?;
    let geometry_node = required_field(loader, node, &fields, "model_geometry")?;

    let l10n_entries = collect_registry_entries(loader, l10n_node)?;
    let meta_entries = collect_registry_entries(loader, meta_node)?;
    let l10n_keys = keys_from_entries(&l10n_entries);
    let meta_keys = keys_from_entries(&meta_entries);

    let shapes = load_directory_assets::<SymbolShapeEntry>(loader, shape_node)?;
    let models =
        load_directory_assets::<crate::resource_models::GlbModelFile>(loader, geometry_node)?;
    let shape_keys: Vec<Box<str>> = shapes.registry.keys().map(Box::from).collect();
    let mut geometry_builder = RegistryBuilder::with_capacity(models.registry.len());
    for (id, file) in models.registry.iter() {
        geometry_builder.add(
            models.registry.key_of(id).expect("registry id has a key"),
            file.geometry.clone(),
        );
    }
    let geometries = geometry_builder
        .finish()
        .map_err(|error| loader.error(geometry_node, error.to_string()))?;
    let geometry_keys: Vec<Box<str>> = geometries.keys().map(Box::from).collect();

    let ids = ResourceTables {
        l10n: Some(RegistryTableIds::new("l10n", &l10n_keys)),
        element_meta: Some(RegistryTableIds::new("element_meta", &meta_keys)),
        symbol_shape: Some(RegistryTableIds::new("symbol_shape", &shape_keys)),
        model_geometry: Some(RegistryTableIds::new("model_geometry", &geometry_keys)),
        model: Some(RegistryTableIds::new("model", &geometry_keys)),
        one_line_model: Some(RegistryTableIds::new("one_line_model", &shape_keys)),
    };
    ctx.set_ids(ids);
    ctx.model_geometry = Some(geometries.clone());

    let l10n =
        load_registry_checked::<ResourceContext, L10nKey>(loader, l10n_node, ctx, &l10n_keys)?;
    let model = crate::resource_models::build_models(&models.annotations, &geometries)?;
    let (one_line_model, symbol_shape) = crate::resource_models::build_one_line_models(
        &shapes.annotations,
        &shapes.registry,
        &l10n,
    )?;
    ctx.symbol_shapes = Some(symbol_shape);

    let mut metas: Vec<(Box<str>, ElementMeta)> = Vec::with_capacity(meta_entries.len());
    for (key, value) in meta_entries {
        let meta = loader.with_key(&key, |loader| {
            loader.decode::<ElementMeta, ResourceContext>(value, ctx)
        })?;
        if let Some(model_key) = &meta.one_line_model {
            if one_line_model.find(model_key.as_str()).is_none() {
                return Err(loader.error(
                    value,
                    format!(
                        "element `{key}` references missing single-line model `{}`",
                        model_key.as_str()
                    ),
                ));
            }
        }
        if let Some(model_key) = &meta.model {
            if model.find(model_key.as_str()).is_none() {
                return Err(loader.error(
                    value,
                    format!(
                        "element `{key}` references missing 3D model `{}`",
                        model_key.as_str()
                    ),
                ));
            }
        }
        metas.push((key, meta));
    }
    let mut builder = ccineud_resources::registry::RegistryBuilder::with_capacity(metas.len());
    for (key, meta) in metas {
        builder.add(&key, meta);
    }
    let element_meta = builder
        .finish()
        .map_err(|error| loader.error(meta_node, error.to_string()))?;
    let symbol_shape = ctx
        .symbol_shapes
        .take()
        .ok_or_else(|| loader.error(node, "symbol shape table was lost while loading"))?;
    let model_geometry = ctx
        .model_geometry
        .take()
        .ok_or_else(|| loader.error(node, "model geometry table was lost while loading"))?;
    Ok(ResourcePack {
        l10n,
        element_meta,
        one_line_model,
        model,
        symbol_shape,
        model_geometry,
    })
}

pub(crate) fn symbol_bounds(shape: &SymbolShape, ports: &[SymbolPort]) -> Result<Rect, Box<str>> {
    let mut min = Vec2::new(f32::INFINITY, f32::INFINITY);
    let mut max = Vec2::new(f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut any = false;
    let mut grow = |x: f32, y: f32| -> Result<(), Box<str>> {
        if !x.is_finite() || !y.is_finite() {
            return Err(Box::from("drawing contains a non-finite coordinate"));
        }
        any = true;
        min.x = min.x.min(x);
        min.y = min.y.min(y);
        max.x = max.x.max(x);
        max.y = max.y.max(y);
        Ok(())
    };
    for inst in &shape.draw_insts {
        match inst {
            DrawInst::BeginPath { .. } | DrawInst::EndPath => {}
            DrawInst::BrIf { .. } => {}
            DrawInst::MoveTo(point) | DrawInst::LineTo(point) => grow(point.x, point.y)?,
            DrawInst::Circle { centre, radius, .. } => {
                if !radius.is_finite() || *radius < 0.0 {
                    return Err(Box::from("circle radius must be finite and non-negative"));
                }
                grow(centre.x - radius, centre.y - radius)?;
                grow(centre.x + radius, centre.y + radius)?;
            }
            DrawInst::Text { pos, size, .. } => {
                if !size.is_finite() || *size < 0.0 {
                    return Err(Box::from("text size must be finite and non-negative"));
                }
                grow(pos.x - size, pos.y - size)?;
                grow(pos.x + size, pos.y + size)?;
            }
        }
    }
    for port in ports {
        grow(port.pos.x, port.pos.y)?;
        grow(port.direction.x, port.direction.y)?;
    }
    if !any || !min.x.is_finite() || !min.y.is_finite() || !max.x.is_finite() || !max.y.is_finite()
    {
        return Err(Box::from("drawing and ports produce no finite bounds"));
    }
    Ok(Rect { min, max })
}

pub(crate) fn model_bounds(
    geometry: &ModelGeometry,
    ports: &[ModelPort],
) -> Result<BoundingBox, Box<str>> {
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
