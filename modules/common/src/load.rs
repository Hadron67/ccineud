//! `Load` implementations for behavior and resource content types.

use std::collections::HashSet;

use ccineud_resources::asset::load_directory_assets;
use ccineud_resources::error::PackError;
use ccineud_resources::geometry::{geometry_is_finite, ModelGeometry};
use ccineud_resources::loader::{Load, Loader, NodeId};
use ccineud_resources::registry::{
    collect_registry_entries, load_registry_checked, Registry, RegistryId, RegistryIdMap,
    RegistryResolveError, RegistryResolver,
};
use ccineud_resources::shape::{DrawInst, SymbolShape};
use ccineud_util::math::{Rect, Vec2};
use ccineud_util::str::Str;

use crate::expression::compile::{self, Expected, Variable};
use crate::expression::{Function, ParamSource, Type, Value};
use crate::math::{BoundingBox, Vec3};
use crate::registry::element::{
    ElementDef, ElementPrimitive, GeneratorArgs, LccArgs, PortDef, VscArgs,
};
use crate::registry::line::{Characteristics, LineDef};
use crate::registry::model::{Model3DDef, ModelPort};
use crate::registry::output::OutputDef;
use crate::registry::param::ParamDef;
use crate::registry::symbol::{OneLineModelDef, SymbolPort};
use crate::registry::tag::{TagDef, TagSet};
use crate::registry::tile::{MapPreset, TileDef, TileRegistry, TileRegistryBuilder, TileSource};
use crate::registry::{element::ElementMeta, L10nKey, RegistryKey, ResourcePack, SCHEMA_VERSION};

#[derive(Clone, Default)]
struct ScopeState {
    variables: Vec<Variable>,
    line_length: bool,
    merged: bool,
    expected: Option<Expected>,
}

/// Loading context for behavior packs.
#[derive(Default)]
pub struct BehaviorContext {
    tiles: Option<TileRegistry>,
    ids: RegistryIdMap,
    scope: ScopeState,
}

impl BehaviorContext {
    /// An empty context.
    pub fn new() -> BehaviorContext {
        BehaviorContext::default()
    }

    fn set_ids(&mut self, ids: RegistryIdMap) {
        self.ids = ids;
    }

    fn tiles(&self) -> Option<&TileRegistry> {
        self.tiles.as_ref()
    }

    fn set_tiles(&mut self, tiles: TileRegistry) {
        self.tiles = Some(tiles);
    }

    fn take_tiles(&mut self) -> Option<TileRegistry> {
        self.tiles.take()
    }

    fn replace_scope(
        &mut self,
        variables: Vec<Variable>,
        line_length: bool,
        merged: bool,
    ) -> ScopeState {
        std::mem::replace(
            &mut self.scope,
            ScopeState {
                variables,
                line_length,
                merged,
                expected: None,
            },
        )
    }

    fn restore_scope(&mut self, previous: ScopeState) {
        self.scope = previous;
    }

    fn scope(&self) -> &ScopeState {
        &self.scope
    }

    fn scope_mut(&mut self) -> &mut ScopeState {
        &mut self.scope
    }
}

impl RegistryResolver for BehaviorContext {
    fn resolve_registry<T: 'static>(
        &self,
        key: &str,
    ) -> Result<RegistryId<T>, RegistryResolveError> {
        self.ids.resolve(key)
    }
}

/// Loading context for resource packs. Resource loading is independent of any
/// behavior pack; the context carries only the resource pack's own cross-table
/// handles and temporary symbol/mesh tables.
#[derive(Default)]
pub struct ResourceContext {
    ids: RegistryIdMap,
    symbol_shapes: Option<Registry<SymbolShape>>,
    model_geometry: Option<Registry<ModelGeometry>>,
    scope: ScopeState,
}

impl ResourceContext {
    /// Builds an empty resource loading context.
    pub fn new() -> ResourceContext {
        ResourceContext::default()
    }

    fn set_ids(&mut self, ids: RegistryIdMap) {
        self.ids = ids;
    }

    fn scope(&self) -> &ScopeState {
        &self.scope
    }
}

impl RegistryResolver for ResourceContext {
    fn resolve_registry<T: 'static>(
        &self,
        key: &str,
    ) -> Result<RegistryId<T>, RegistryResolveError> {
        self.ids.resolve(key)
    }
}

fn load_behavior_function(
    loader: &mut Loader,
    ctx: &mut BehaviorContext,
    node: NodeId,
    expected: Expected,
    merged: bool,
) -> Result<Function, PackError> {
    let previous = {
        let scope = ctx.scope_mut();
        let previous = (scope.expected, scope.merged);
        scope.expected = Some(expected);
        scope.merged = merged;
        previous
    };
    let result = loader.load::<Function, BehaviorContext>(node, ctx);
    {
        let scope = ctx.scope_mut();
        scope.expected = previous.0;
        scope.merged = previous.1;
    }
    result
}

fn compile_function(
    node: NodeId,
    loader: &mut Loader,
    scope: ScopeState,
) -> Result<Function, PackError> {
    let source = loader.string(node)?;
    let Some(expected) = scope.expected else {
        return Err(loader.error(node, "expression has no expected result type"));
    };
    let compile_scope = compile::Scope {
        variables: &scope.variables,
        line_length: scope.line_length,
        merged: scope.merged,
    };
    let _ = scope;
    compile::compile(&source, compile_scope, expected)
        .map_err(|error| loader.error_in_text(node, error.offset, error.message))
}

impl Load<BehaviorContext> for Function {
    fn load(
        node: NodeId,
        loader: &mut Loader,
        ctx: &mut BehaviorContext,
    ) -> Result<Self, PackError> {
        let scope = ctx.scope().clone();
        compile_function(node, loader, scope)
    }
}

impl<'a> Load<ResourceContext> for Function {
    fn load(
        node: NodeId,
        loader: &mut Loader,
        ctx: &mut ResourceContext,
    ) -> Result<Self, PackError> {
        let scope = ctx.scope().clone();
        compile_function(node, loader, scope)
    }
}

fn mapping_fields(
    loader: &mut Loader,
    node: NodeId,
    known: &[&str],
) -> Result<Vec<(Box<str>, NodeId)>, PackError> {
    let fields = loader.mapping(node)?;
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

impl<C: ?Sized> Load<C> for Type {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        let text = loader.string(node)?;
        parse_type(&text).map_err(|message| loader.error(node, message))
    }
}

pub(crate) fn parse_type(text: &str) -> Result<Type, Box<str>> {
    match text {
        "f64" => Ok(Type::F64),
        "i32" => Ok(Type::I32),
        "u32" => Ok(Type::U32),
        "bool" => Ok(Type::Bool),
        "text" => Ok(Type::Text),
        _ => {
            let Some(inner) = text
                .strip_prefix("matrix(")
                .and_then(|rest| rest.strip_suffix(')'))
            else {
                return Err(format!("unknown type `{text}`").into_boxed_str());
            };
            let Some((rows, cols)) = inner.split_once(',') else {
                return Err(format!("invalid matrix type `{text}`").into_boxed_str());
            };
            let rows: u16 = rows
                .trim()
                .parse()
                .map_err(|_| format!("invalid matrix rows in `{text}`").into_boxed_str())?;
            let cols: u16 = cols
                .trim()
                .parse()
                .map_err(|_| format!("invalid matrix columns in `{text}`").into_boxed_str())?;
            if rows == 0 || cols == 0 {
                return Err(format!("matrix type `{text}` has a zero dimension").into_boxed_str());
            }
            Ok(Type::Matrix { rows, cols })
        }
    }
}

impl<C: ?Sized> Load<C> for L10nKey {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        Ok(L10nKey::new(Str::Dynamic(
            loader.string(node)?.into_boxed_str(),
        )))
    }
}

impl<C: ?Sized, T> Load<C> for RegistryKey<T> {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        let key = loader.key_reference(node)?;
        Ok(RegistryKey::new(Str::Dynamic(key.into_boxed_str())))
    }
}

impl<C: ?Sized, T: Load<C>> Load<C> for Vec3<T> {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        let items = loader.sequence(node)?;
        if items.len() != 3 {
            return Err(loader.error(
                node,
                format!(
                    "expected a three-element vector, found {} elements",
                    items.len()
                ),
            ));
        }
        Ok(Vec3::new(
            loader.load::<T, _>(items[0], ctx)?,
            loader.load::<T, _>(items[1], ctx)?,
            loader.load::<T, _>(items[2], ctx)?,
        ))
    }
}

impl<C: ?Sized> Load<C> for BoundingBox {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        let fields = mapping_fields(loader, node, &["lower", "upper"])?;
        let lower_node = required_field(loader, node, &fields, "lower")?;
        let upper_node = required_field(loader, node, &fields, "upper")?;
        Ok(BoundingBox {
            lower: loader.load::<Vec3<f32>, _>(lower_node, ctx)?,
            upper: loader.load::<Vec3<f32>, _>(upper_node, ctx)?,
        })
    }
}

impl<C: RegistryResolver + ?Sized> Load<C> for TagSet {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let items = loader.sequence(node)?;
        let mut set = TagSet::new();
        for item in items {
            let id = loader.load::<RegistryId<TagDef>, C>(item, ctx)?;
            set.insert(id);
        }
        Ok(set)
    }
}

impl Load<BehaviorContext> for TileRegistry {
    fn load(
        node: NodeId,
        loader: &mut Loader,
        ctx: &mut BehaviorContext,
    ) -> Result<Self, PackError> {
        let defs: Registry<TileDef> = loader.load(node, ctx)?;
        let mut builder = TileRegistryBuilder::new();
        for (id, def) in defs.iter() {
            let key = defs
                .key_of(id)
                .ok_or_else(|| loader.error(node, "tile table entry has no key"))?;
            builder.add(key, def.clone());
        }
        builder
            .finish()
            .map_err(|error| loader.error(node, error.to_string()))
    }
}

impl Load<BehaviorContext> for TileSource {
    fn load(
        node: NodeId,
        loader: &mut Loader,
        ctx: &mut BehaviorContext,
    ) -> Result<Self, PackError> {
        let fields = loader.mapping(node)?;
        if fields.len() != 1 {
            return Err(loader.error(
                node,
                "a terrain source is a single-key mapping (`fixed` or `procedural`)",
            ));
        }
        let (variant, payload) = &fields[0];
        match variant.as_ref() {
            "fixed" => {
                let payload_fields = mapping_fields(loader, *payload, &["key", "variant"])?;
                let key_node = required_field(loader, *payload, &payload_fields, "key")?;
                let variant_node = required_field(loader, *payload, &payload_fields, "variant")?;
                let key = loader.key_reference(key_node)?;
                let variant = loader.u32(variant_node)?;
                let Some(tiles) = ctx.tiles() else {
                    return Err(loader.error(node, "the tile table is not available yet"));
                };
                let tile_id = tiles
                    .find(&key)
                    .ok_or_else(|| loader.error(key_node, format!("unknown tile `{key}`")))?;
                let tile = tiles
                    .get(tile_id)
                    .ok_or_else(|| loader.error(key_node, "tile handle is invalid"))?;
                if variant >= tile.def.tile_states {
                    return Err(loader.error(
                        variant_node,
                        format!(
                            "tile `{key}` has {} states; variant {variant} is out of range",
                            tile.def.tile_states
                        ),
                    ));
                }
                let state = tile.first_state.index() + variant;
                Ok(TileSource::Fixed(crate::registry::tile::TileStateId::new(
                    state,
                )))
            }
            "procedural" => {
                let payload_fields = mapping_fields(loader, *payload, &["seed"])?;
                let seed_node = required_field(loader, *payload, &payload_fields, "seed")?;
                Ok(TileSource::Procedural {
                    seed: loader.u64(seed_node)?,
                })
            }
            other => Err(loader.error(*payload, format!("unknown terrain source `{other}`"))),
        }
    }
}

impl Load<BehaviorContext> for ParamDef {
    fn load(
        node: NodeId,
        loader: &mut Loader,
        ctx: &mut BehaviorContext,
    ) -> Result<Self, PackError> {
        let fields = mapping_fields(
            loader,
            node,
            &[
                "name",
                "display_name",
                "typ",
                "default",
                "min",
                "max",
                "unit",
            ],
        )?;
        let name_node = required_field(loader, node, &fields, "name")?;
        let name = loader.string(name_node)?;
        validate_identifier(&name, true).map_err(|message| loader.error(name_node, message))?;
        let display_name = loader.load::<RegistryKey<L10nKey>, _>(
            required_field(loader, node, &fields, "display_name")?,
            ctx,
        )?;
        let typ = loader.load::<Type, _>(required_field(loader, node, &fields, "typ")?, ctx)?;
        let default = load_typed_value(
            loader,
            required_field(loader, node, &fields, "default")?,
            typ,
        )?;
        let min = match find_field(&fields, "min") {
            Some(value) if !loader.is_null(value)? => Some(load_typed_value(loader, value, typ)?),
            _ => None,
        };
        let max = match find_field(&fields, "max") {
            Some(value) if !loader.is_null(value)? => Some(load_typed_value(loader, value, typ)?),
            _ => None,
        };
        let unit = match find_field(&fields, "unit") {
            Some(value) => loader.load::<Option<Str>, _>(value, ctx)?,
            None => None,
        };
        Ok(ParamDef {
            name: Str::Dynamic(name.into_boxed_str()),
            display_name,
            typ,
            default,
            min,
            max,
            unit,
        })
    }
}

pub(crate) fn validate_identifier(name: &str, allow_length: bool) -> Result<(), Box<str>> {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return Err(Box::from("parameter name is empty"));
    };
    if !(first.is_ascii_alphabetic() || first == '_')
        || !chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return Err(format!("`{name}` is not an ASCII identifier").into_boxed_str());
    }
    let reserved = matches!(
        name,
        "true"
            | "false"
            | "merged"
            | "abs"
            | "sqrt"
            | "min"
            | "max"
            | "pow"
            | "sin"
            | "cos"
            | "atan2"
            | "floor"
            | "ceil"
            | "clamp"
            | "sign"
            | "f64"
            | "i32"
            | "u32"
            | "bool"
    ) || (!allow_length && name == "length");
    if reserved {
        return Err(format!("`{name}` is reserved in this position").into_boxed_str());
    }
    Ok(())
}

fn load_typed_value(loader: &mut Loader, node: NodeId, typ: Type) -> Result<Value, PackError> {
    match typ {
        Type::F64 => Ok(Value::F64(loader.f64(node)?)),
        Type::I32 => Ok(Value::I32(loader.i32(node)?)),
        Type::U32 => Ok(Value::U32(loader.u32(node)?)),
        Type::Bool => Ok(Value::Bool(loader.bool(node)?)),
        Type::Text => Ok(Value::Text(loader.string(node)?.into_boxed_str())),
        Type::Matrix { rows, cols } => {
            let row_nodes = loader.sequence(node)?;
            if row_nodes.len() != usize::from(rows) {
                return Err(loader.error(
                    node,
                    format!(
                        "expected a {rows}x{cols} matrix, found {} rows",
                        row_nodes.len()
                    ),
                ));
            }
            let mut data = Vec::with_capacity(usize::from(rows) * usize::from(cols));
            for row_node in row_nodes {
                let cells = loader.sequence(row_node)?;
                if cells.len() != usize::from(cols) {
                    return Err(loader.error(
                        row_node,
                        format!("expected a row of {cols} elements, found {}", cells.len()),
                    ));
                }
                for cell in cells {
                    data.push(loader.f64(cell)?);
                }
            }
            Ok(Value::Matrix { rows, cols, data })
        }
    }
}

impl Load<BehaviorContext> for OutputDef {
    fn load(
        node: NodeId,
        loader: &mut Loader,
        ctx: &mut BehaviorContext,
    ) -> Result<Self, PackError> {
        let fields = mapping_fields(loader, node, &["name", "unit", "typ", "expr"])?;
        let name = loader
            .load::<RegistryKey<L10nKey>, _>(required_field(loader, node, &fields, "name")?, ctx)?;
        let unit = match find_field(&fields, "unit") {
            Some(value) => loader.load::<Option<Str>, _>(value, ctx)?,
            None => None,
        };
        let typ = loader.load::<Type, _>(required_field(loader, node, &fields, "typ")?, ctx)?;
        let expr_node = required_field(loader, node, &fields, "expr")?;
        let expr = load_behavior_function(loader, ctx, expr_node, Expected::Value(typ), false)?;
        Ok(OutputDef {
            name,
            unit,
            typ,
            expr,
        })
    }
}

impl Load<BehaviorContext> for Characteristics {
    fn load(
        node: NodeId,
        loader: &mut Loader,
        ctx: &mut BehaviorContext,
    ) -> Result<Self, PackError> {
        let fields = mapping_fields(
            loader,
            node,
            &[
                "resistance",
                "l",
                "shunt_capacitance",
                "grounding_resistance",
            ],
        )?;
        Ok(Characteristics {
            resistance: load_behavior_function(
                loader,
                ctx,
                required_field(loader, node, &fields, "resistance")?,
                Expected::Value(Type::F64),
                false,
            )?,
            l: load_behavior_function(
                loader,
                ctx,
                required_field(loader, node, &fields, "l")?,
                Expected::Value(Type::F64),
                false,
            )?,
            shunt_capacitance: load_behavior_function(
                loader,
                ctx,
                required_field(loader, node, &fields, "shunt_capacitance")?,
                Expected::Value(Type::F64),
                false,
            )?,
            grounding_resistance: load_behavior_function(
                loader,
                ctx,
                required_field(loader, node, &fields, "grounding_resistance")?,
                Expected::Value(Type::F64),
                false,
            )?,
        })
    }
}

impl Load<BehaviorContext> for ElementDef {
    fn load(
        node: NodeId,
        loader: &mut Loader,
        ctx: &mut BehaviorContext,
    ) -> Result<Self, PackError> {
        let fields = mapping_fields(
            loader,
            node,
            &[
                "bounding_box",
                "tags",
                "ports",
                "waypoint_count",
                "primitives",
                "params",
                "outputs",
            ],
        )?;
        let params_node = required_field(loader, node, &fields, "params")?;
        let params = load_params(loader, ctx, params_node, true)?;
        let previous = ctx.replace_scope(param_variables(&params), false, false);
        let result = (|| -> Result<ElementDef, PackError> {
            let bounding_box = loader.load::<BoundingBox, _>(
                required_field(loader, node, &fields, "bounding_box")?,
                ctx,
            )?;
            let tags =
                loader.load::<TagSet, _>(required_field(loader, node, &fields, "tags")?, ctx)?;
            let ports = loader
                .load::<Vec<PortDef>, _>(required_field(loader, node, &fields, "ports")?, ctx)?;
            let waypoint_count =
                loader.u32(required_field(loader, node, &fields, "waypoint_count")?)?;
            let primitives = loader.load::<Vec<ElementPrimitive>, _>(
                required_field(loader, node, &fields, "primitives")?,
                ctx,
            )?;
            let outputs = loader.load::<Vec<OutputDef>, _>(
                required_field(loader, node, &fields, "outputs")?,
                ctx,
            )?;
            Ok(ElementDef {
                bounding_box,
                tags,
                ports,
                waypoint_count,
                primitives,
                params,
                outputs,
            })
        })();
        ctx.restore_scope(previous);
        result
    }
}

fn load_params(
    loader: &mut Loader,
    ctx: &mut BehaviorContext,
    node: NodeId,
    allow_length: bool,
) -> Result<Vec<ParamDef>, PackError> {
    let items = loader.sequence(node)?;
    let mut params = Vec::with_capacity(items.len());
    let mut names: HashSet<Box<str>> = HashSet::new();
    for item in items {
        let param = loader.load::<ParamDef, _>(item, ctx)?;
        if !names.insert(Box::from(param.name.as_str())) {
            return Err(loader.error(
                item,
                format!("duplicate parameter name `{}`", param.name.as_str()),
            ));
        }
        if !allow_length && param.name.as_str() == "length" {
            return Err(loader.error(item, "`length` is reserved in line definitions"));
        }
        params.push(param);
    }
    Ok(params)
}

fn param_variables(params: &[ParamDef]) -> Vec<Variable> {
    params
        .iter()
        .enumerate()
        .map(|(index, param)| Variable {
            name: Box::from(param.name.as_str()),
            typ: param.typ,
            source: ParamSource::Param(index as u32),
        })
        .collect()
}

impl Load<BehaviorContext> for LineDef {
    fn load(
        node: NodeId,
        loader: &mut Loader,
        ctx: &mut BehaviorContext,
    ) -> Result<Self, PackError> {
        let fields = mapping_fields(
            loader,
            node,
            &[
                "name",
                "desc",
                "tags",
                "params",
                "outputs",
                "characteristics",
            ],
        )?;
        let params_node = required_field(loader, node, &fields, "params")?;
        let params = load_params(loader, ctx, params_node, false)?;
        let previous = ctx.replace_scope(param_variables(&params), true, false);
        let result = (|| -> Result<LineDef, PackError> {
            let name = loader.load::<RegistryKey<L10nKey>, BehaviorContext>(
                required_field(loader, node, &fields, "name")?,
                ctx,
            )?;
            let desc = loader.load::<RegistryKey<L10nKey>, BehaviorContext>(
                required_field(loader, node, &fields, "desc")?,
                ctx,
            )?;
            let tags =
                loader.load::<TagSet, _>(required_field(loader, node, &fields, "tags")?, ctx)?;
            let outputs = loader.load::<Vec<OutputDef>, _>(
                required_field(loader, node, &fields, "outputs")?,
                ctx,
            )?;
            let characteristics = loader.load::<Characteristics, _>(
                required_field(loader, node, &fields, "characteristics")?,
                ctx,
            )?;
            Ok(LineDef {
                name,
                desc,
                tags,
                params,
                outputs,
                characteristics,
            })
        })();
        ctx.restore_scope(previous);
        result
    }
}

impl Load<BehaviorContext> for ElementPrimitive {
    fn load(
        node: NodeId,
        loader: &mut Loader,
        ctx: &mut BehaviorContext,
    ) -> Result<Self, PackError> {
        let variants = loader.mapping(node)?;
        if variants.len() != 1 {
            return Err(loader.error(
                node,
                "a primitive is a single-key mapping naming its variant",
            ));
        }
        let (variant, payload) = &variants[0];
        match variant.as_ref() {
            "resistor" => {
                let fields = mapping_fields(loader, *payload, &["r", "in_port", "out_port"])?;
                Ok(ElementPrimitive::Resistor {
                    r: load_behavior_function(
                        loader,
                        ctx,
                        required_field(loader, *payload, &fields, "r")?,
                        Expected::Value(Type::F64),
                        false,
                    )?,
                    in_port: loader
                        .load(required_field(loader, *payload, &fields, "in_port")?, ctx)?,
                    out_port: loader
                        .load(required_field(loader, *payload, &fields, "out_port")?, ctx)?,
                })
            }
            "capacitor" => {
                let fields = mapping_fields(loader, *payload, &["c", "in_port", "out_port"])?;
                Ok(ElementPrimitive::Capacitor {
                    c: load_behavior_function(
                        loader,
                        ctx,
                        required_field(loader, *payload, &fields, "c")?,
                        Expected::Value(Type::F64),
                        false,
                    )?,
                    in_port: loader
                        .load(required_field(loader, *payload, &fields, "in_port")?, ctx)?,
                    out_port: loader
                        .load(required_field(loader, *payload, &fields, "out_port")?, ctx)?,
                })
            }
            "mutual_network" => {
                let fields = mapping_fields(loader, *payload, &["ports", "l0", "l0_mat"])?;
                Ok(ElementPrimitive::MutualNetwork {
                    ports: loader.load(required_field(loader, *payload, &fields, "ports")?, ctx)?,
                    l0: load_behavior_function(
                        loader,
                        ctx,
                        required_field(loader, *payload, &fields, "l0")?,
                        Expected::Value(Type::F64),
                        false,
                    )?,
                    l0_mat: load_behavior_function(
                        loader,
                        ctx,
                        required_field(loader, *payload, &fields, "l0_mat")?,
                        Expected::Matrix,
                        false,
                    )?,
                })
            }
            "resistor_network" => {
                let fields = mapping_fields(loader, *payload, &["ports", "r"])?;
                Ok(ElementPrimitive::ResistorNetwork {
                    ports: loader.load(required_field(loader, *payload, &fields, "ports")?, ctx)?,
                    r: load_behavior_function(
                        loader,
                        ctx,
                        required_field(loader, *payload, &fields, "r")?,
                        Expected::Matrix,
                        false,
                    )?,
                })
            }
            "source" => {
                let fields =
                    mapping_fields(loader, *payload, &["form", "dc", "in_port", "out_port"])?;
                let dc = match find_field(&fields, "dc") {
                    Some(dc) if !loader.is_null(dc)? => Some(load_behavior_function(
                        loader,
                        ctx,
                        dc,
                        Expected::Value(Type::F64),
                        false,
                    )?),
                    _ => None,
                };
                Ok(ElementPrimitive::Source {
                    form: loader.load(required_field(loader, *payload, &fields, "form")?, ctx)?,
                    dc,
                    in_port: loader
                        .load(required_field(loader, *payload, &fields, "in_port")?, ctx)?,
                    out_port: loader
                        .load(required_field(loader, *payload, &fields, "out_port")?, ctx)?,
                })
            }
            "generator" => {
                let fields = mapping_fields(loader, *payload, &["ports", "args"])?;
                Ok(ElementPrimitive::Generator {
                    ports: loader.load(required_field(loader, *payload, &fields, "ports")?, ctx)?,
                    args: loader.load(required_field(loader, *payload, &fields, "args")?, ctx)?,
                })
            }
            "vsc" => {
                let fields = mapping_fields(loader, *payload, &["ac_ports", "dc_port", "args"])?;
                Ok(ElementPrimitive::Vsc {
                    ac_ports: loader
                        .load(required_field(loader, *payload, &fields, "ac_ports")?, ctx)?,
                    dc_port: loader
                        .load(required_field(loader, *payload, &fields, "dc_port")?, ctx)?,
                    args: loader.load(required_field(loader, *payload, &fields, "args")?, ctx)?,
                })
            }
            "lcc" => {
                let fields = mapping_fields(loader, *payload, &["ac_ports", "dc_port", "args"])?;
                Ok(ElementPrimitive::Lcc {
                    ac_ports: loader
                        .load(required_field(loader, *payload, &fields, "ac_ports")?, ctx)?,
                    dc_port: loader
                        .load(required_field(loader, *payload, &fields, "dc_port")?, ctx)?,
                    args: loader.load(required_field(loader, *payload, &fields, "args")?, ctx)?,
                })
            }
            "ground" => {
                let fields = mapping_fields(loader, *payload, &["resistance", "net"])?;
                Ok(ElementPrimitive::Ground {
                    resistance: load_behavior_function(
                        loader,
                        ctx,
                        required_field(loader, *payload, &fields, "resistance")?,
                        Expected::Value(Type::F64),
                        false,
                    )?,
                    net: loader.load(required_field(loader, *payload, &fields, "net")?, ctx)?,
                })
            }
            other => Err(loader.error(*payload, format!("unknown element primitive `{other}`"))),
        }
    }
}

impl Load<BehaviorContext> for GeneratorArgs {
    fn load(
        node: NodeId,
        loader: &mut Loader,
        ctx: &mut BehaviorContext,
    ) -> Result<Self, PackError> {
        let fields = mapping_fields(
            loader,
            node,
            &[
                "flux",
                "p",
                "j",
                "d",
                "k_g",
                "p_m",
                "t_max",
                "omega_ref",
                "freq_weight",
            ],
        )?;
        let mut function = |name: &str, expected: Type| {
            let value = required_field(loader, node, &fields, name)?;
            load_behavior_function(loader, ctx, value, Expected::Value(expected), false)
        };
        let flux = function("flux", Type::F64)?;
        let p = function("p", Type::U32)?;
        let j = function("j", Type::F64)?;
        let d = function("d", Type::F64)?;
        let k_g = function("k_g", Type::F64)?;
        let p_m = function("p_m", Type::F64)?;
        let t_max = function("t_max", Type::F64)?;
        let omega_ref = function("omega_ref", Type::F64)?;
        let freq_weight = function("freq_weight", Type::F64)?;
        Ok(GeneratorArgs {
            flux,
            p,
            j,
            d,
            k_g,
            p_m,
            t_max,
            omega_ref,
            freq_weight,
        })
    }
}

impl Load<BehaviorContext> for VscArgs {
    fn load(
        node: NodeId,
        loader: &mut Loader,
        ctx: &mut BehaviorContext,
    ) -> Result<Self, PackError> {
        let fields = mapping_fields(
            loader,
            node,
            &[
                "beta", "k_i", "tau_i", "p_max", "i_max", "p_loss", "u_dc_ref", "q_ref", "k_aw",
            ],
        )?;
        let mut function = |name: &str| {
            let value = required_field(loader, node, &fields, name)?;
            load_behavior_function(loader, ctx, value, Expected::Value(Type::F64), false)
        };
        Ok(VscArgs {
            beta: function("beta")?,
            k_i: function("k_i")?,
            tau_i: function("tau_i")?,
            p_max: function("p_max")?,
            i_max: function("i_max")?,
            p_loss: function("p_loss")?,
            u_dc_ref: function("u_dc_ref")?,
            q_ref: function("q_ref")?,
            k_aw: function("k_aw")?,
        })
    }
}

impl Load<BehaviorContext> for LccArgs {
    fn load(
        node: NodeId,
        loader: &mut Loader,
        ctx: &mut BehaviorContext,
    ) -> Result<Self, PackError> {
        let fields = mapping_fields(
            loader,
            node,
            &[
                "n_bridges",
                "alpha_min",
                "alpha_max",
                "i_max",
                "p_loss",
                "gamma_ref",
                "i_d_ref",
                "k_r",
                "beta_r",
                "k_aw",
                "inverter",
            ],
        )?;
        let n_bridges = load_behavior_function(
            loader,
            ctx,
            required_field(loader, node, &fields, "n_bridges")?,
            Expected::Value(Type::U32),
            false,
        )?;
        let mut function = |name: &str| {
            let value = required_field(loader, node, &fields, name)?;
            load_behavior_function(loader, ctx, value, Expected::Value(Type::F64), false)
        };
        let alpha_min = function("alpha_min")?;
        let alpha_max = function("alpha_max")?;
        let i_max = function("i_max")?;
        let p_loss = function("p_loss")?;
        let gamma_ref = function("gamma_ref")?;
        let i_d_ref = function("i_d_ref")?;
        let k_r = function("k_r")?;
        let beta_r = function("beta_r")?;
        let k_aw = function("k_aw")?;
        let inverter = load_behavior_function(
            loader,
            ctx,
            required_field(loader, node, &fields, "inverter")?,
            Expected::Value(Type::Bool),
            false,
        )?;
        Ok(LccArgs {
            n_bridges,
            alpha_min,
            alpha_max,
            i_max,
            p_loss,
            gamma_ref,
            i_d_ref,
            k_r,
            beta_r,
            k_aw,
            inverter,
        })
    }
}

fn keys_from_entries(entries: &[(Box<str>, NodeId)]) -> Vec<Box<str>> {
    entries.iter().map(|(key, _)| key.clone()).collect()
}

fn build_tile_registry(
    loader: &Loader,
    node: NodeId,
    defs: Registry<TileDef>,
) -> Result<TileRegistry, PackError> {
    let mut builder = TileRegistryBuilder::new();
    for (id, def) in defs.iter() {
        let key = defs
            .key_of(id)
            .ok_or_else(|| loader.error(node, "tile table entry has no key"))?;
        builder.add(key, def.clone());
    }
    builder
        .finish()
        .map_err(|error| loader.error(node, error.to_string()))
}

impl Load<BehaviorContext> for crate::registry::BehaviorPack {
    fn load(
        node: NodeId,
        loader: &mut Loader,
        ctx: &mut BehaviorContext,
    ) -> Result<Self, PackError> {
        let fields = mapping_fields(
            loader,
            node,
            &["tag", "tiles", "map_preset", "element_def", "line_def"],
        )?;
        let tag_node = required_field(loader, node, &fields, "tag")?;
        let tiles_node = required_field(loader, node, &fields, "tiles")?;
        let map_preset_node = required_field(loader, node, &fields, "map_preset")?;
        let element_def_node = required_field(loader, node, &fields, "element_def")?;
        let line_def_node = required_field(loader, node, &fields, "line_def")?;

        let tag_entries = collect_registry_entries(loader, tag_node)?;
        let tile_entries = collect_registry_entries(loader, tiles_node)?;
        let preset_entries = collect_registry_entries(loader, map_preset_node)?;
        let element_entries = collect_registry_entries(loader, element_def_node)?;
        let line_entries = collect_registry_entries(loader, line_def_node)?;
        let tag_keys = keys_from_entries(&tag_entries);
        let tile_keys = keys_from_entries(&tile_entries);
        let preset_keys = keys_from_entries(&preset_entries);
        let element_keys = keys_from_entries(&element_entries);
        let line_keys = keys_from_entries(&line_entries);

        let mut ids = RegistryIdMap::new();
        ids.insert::<TagDef>("tag", &tag_keys);
        ids.insert::<crate::registry::tile::TileDef>("tiles", &tile_keys);
        ids.insert::<MapPreset>("map_preset", &preset_keys);
        ids.insert::<ElementDef>("element_def", &element_keys);
        ids.insert::<LineDef>("line_def", &line_keys);
        ctx.set_ids(ids);

        let tag =
            load_registry_checked::<BehaviorContext, TagDef>(loader, tag_node, ctx, &tag_keys)?;
        let tile_defs =
            load_registry_checked::<BehaviorContext, TileDef>(loader, tiles_node, ctx, &tile_keys)?;
        let tiles = build_tile_registry(loader, tiles_node, tile_defs)?;
        ctx.set_tiles(tiles);
        let map_preset = load_registry_checked::<BehaviorContext, MapPreset>(
            loader,
            map_preset_node,
            ctx,
            &preset_keys,
        )?;
        let element_def = load_registry_checked::<BehaviorContext, ElementDef>(
            loader,
            element_def_node,
            ctx,
            &element_keys,
        )?;
        let line_def = load_registry_checked::<BehaviorContext, LineDef>(
            loader,
            line_def_node,
            ctx,
            &line_keys,
        )?;
        let tiles = ctx
            .take_tiles()
            .ok_or_else(|| loader.error(node, "tile table was lost while loading"))?;
        let mut pack = crate::registry::BehaviorPack {
            schema: SCHEMA_VERSION,
            content_hash: crate::registry::ContentHash::ZERO,
            tag,
            tiles,
            map_preset,
            element_def,
            line_def,
        };
        pack.content_hash = pack.recompute_hash();
        if let Err(issues) = pack.validate() {
            let mut message = String::from("behavior pack is invalid:");
            for issue in issues {
                message.push_str(" ");
                message.push_str(&issue.message);
            }
            return Err(loader.error(node, message));
        }
        Ok(pack)
    }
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
            DrawInst::BrIfMerged { .. } => {}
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

impl<'a> Load<ResourceContext> for ElementMeta {
    fn load(
        node: NodeId,
        loader: &mut Loader,
        ctx: &mut ResourceContext,
    ) -> Result<Self, PackError> {
        let fields = mapping_fields(loader, node, &["name", "desc", "one_line_model", "model"])?;
        let name = loader.load::<RegistryId<L10nKey>, ResourceContext>(
            required_field(loader, node, &fields, "name")?,
            ctx,
        )?;
        let desc = loader.load::<RegistryId<L10nKey>, ResourceContext>(
            required_field(loader, node, &fields, "desc")?,
            ctx,
        )?;
        let one_line_model = load_optional_model_reference::<OneLineModelDef>(
            loader,
            ctx,
            find_field(&fields, "one_line_model"),
        )?;
        let model =
            load_optional_model_reference::<Model3DDef>(loader, ctx, find_field(&fields, "model"))?;
        Ok(ElementMeta {
            name,
            desc,
            one_line_model,
            model,
        })
    }
}

fn load_optional_model_reference<T: 'static>(
    loader: &mut Loader,
    ctx: &mut ResourceContext,
    node: Option<NodeId>,
) -> Result<Option<RegistryKey<T>>, PackError> {
    let Some(node) = node else {
        return Ok(None);
    };
    if loader.is_null(node)? {
        return Ok(None);
    }
    Ok(Some(
        loader.load::<RegistryKey<T>, ResourceContext>(node, ctx)?,
    ))
}

impl<'a> Load<ResourceContext> for ResourcePack {
    fn load(
        node: NodeId,
        loader: &mut Loader,
        ctx: &mut ResourceContext,
    ) -> Result<Self, PackError> {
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

        let shapes = load_directory_assets::<SymbolShape>(loader, shape_node)?;
        let geometries = load_directory_assets::<ModelGeometry>(loader, geometry_node)?;
        let shape_keys: Vec<Box<str>> = shapes.registry.keys().map(Box::from).collect();
        let geometry_keys: Vec<Box<str>> = geometries.registry.keys().map(Box::from).collect();

        let mut ids = RegistryIdMap::new();
        ids.insert::<L10nKey>("l10n", &l10n_keys);
        ids.insert::<ElementMeta>("element_meta", &meta_keys);
        ids.insert::<SymbolShape>("symbol_shape", &shape_keys);
        ids.insert::<ModelGeometry>("model_geometry", &geometry_keys);
        ids.insert::<Model3DDef>("model", &geometry_keys);
        ids.insert::<OneLineModelDef>("one_line_model", &shape_keys);
        ctx.set_ids(ids);
        ctx.model_geometry = Some(geometries.registry.clone());

        let l10n =
            load_registry_checked::<ResourceContext, L10nKey>(loader, l10n_node, ctx, &l10n_keys)?;
        let model =
            crate::resource_models::build_models(&geometries.annotations, &geometries.registry)?;
        let (one_line_model, symbol_shape) = crate::resource_models::build_one_line_models(
            &shapes.annotations,
            &shapes.registry,
            &l10n,
        )?;
        ctx.symbol_shapes = Some(symbol_shape);

        let mut metas: Vec<(Box<str>, ElementMeta)> = Vec::with_capacity(meta_entries.len());
        for (key, value) in meta_entries {
            let meta = loader.with_key(&key, |loader| {
                loader.load::<ElementMeta, ResourceContext>(value, ctx)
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
}

#[cfg(test)]
mod tests {
    use ccineud_resources::error::PackError;
    use ccineud_resources::loader::{Load, Loader, NodeId};
    use ccineud_resources::registry::Registry;
    use ccineud_resources::zip::write_stored;
    use ccineud_resources_macros::Load as DeriveLoad;

    #[derive(Debug, DeriveLoad)]
    struct Thing {
        name: String,
        value: Option<u32>,
        kind: Kind,
    }

    #[derive(Debug, DeriveLoad)]
    enum Kind {
        Plain,
        Pair { left: u32, right: u32 },
        Single(Vec<u32>),
    }

    #[derive(Debug, DeriveLoad)]
    struct Root {
        registry: Registry<Thing>,
        text: Option<String>,
    }

    #[derive(Debug, DeriveLoad)]
    struct KeyRoot {
        registry: Registry<KeyEntry>,
    }

    #[derive(Debug)]
    struct KeyEntry {
        key: Box<str>,
        value: u32,
    }

    impl<C: ?Sized> Load<C> for KeyEntry {
        fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
            let _ = ctx;
            let fields = loader.mapping(node)?;
            let mut value = None;
            for (key, child) in fields {
                match key.as_ref() {
                    "value" => value = Some(loader.u32(child)?),
                    other => return Err(loader.error(child, format!("unknown field `{other}`"))),
                }
            }
            let key = loader
                .key()
                .ok_or_else(|| loader.error(node, "missing registry key"))
                .map(Box::from)?;
            let value = value.ok_or_else(|| loader.error(node, "missing field `value`"))?;
            Ok(KeyEntry { key, value })
        }
    }

    fn archive(files: &[(&str, &str)]) -> Vec<u8> {
        let borrowed: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(name, text)| (*name, text.as_bytes()))
            .collect();
        write_stored(&borrowed).expect("test archive")
    }

    #[test]
    fn registry_mapping_reads_entries_and_sorts_keys() {
        let bytes = archive(&[(
            "pack.yml",
            "registry:\n  b:\n    name: \"B\"\n    value: 2\n    kind: plain\n  a:\n    name: \"A\"\n    value: null\n    kind:\n      pair:\n        left: 1\n        right: 2\ntext: null\n",
        )]);
        let root: Root = ccineud_resources::load(&bytes, ()).expect("loads");
        let keys: Vec<&str> = root.registry.keys().collect();
        assert_eq!(keys, vec!["a", "b"]);
        let a = root.registry.resolve("a").expect("a exists");
        assert_eq!(a.value, None);
        assert!(matches!(a.kind, Kind::Pair { left: 1, right: 2 }));
        assert_eq!(root.text, None);
    }

    #[test]
    fn registry_array_uses_file_names_as_keys() {
        let bytes = archive(&[
            (
                "pack.yml",
                "registry:\n  - \"@file:entries/first.yml\"\n  - \"@file:entries/second\"\ntext: null\n",
            ),
            ("entries/first.yml", "name: \"First\"\nvalue: 1\nkind: plain\n"),
            ("entries/second.yml", "name: \"Second\"\nvalue: 2\nkind:\n  single: [3, 4]\n"),
        ]);
        let root: Root = ccineud_resources::load(&bytes, ()).expect("loads");
        let keys: Vec<&str> = root.registry.keys().collect();
        assert_eq!(keys, vec!["first", "second"]);
        assert!(matches!(
            root.registry.resolve("second").expect("second").kind,
            Kind::Single(ref values) if values == &[3, 4]
        ));
    }

    #[test]
    fn registry_scope_exposes_the_entry_key() {
        let bytes = archive(&[(
            "pack.yml",
            "registry:\n  direct:\n    value: 7\n  - \"@file:entries/from_file.yml\"\n",
        )]);
        // The manifest above mixes a mapping and a sequence, so load separately
        // with two valid manifests instead.
        let _ = bytes;
        let mapping = archive(&[(
            "pack.yml",
            "registry:\n  direct:\n    value: 7\n  other:\n    value: 8\n",
        )]);
        let root: KeyRoot = ccineud_resources::load(&mapping, ()).expect("mapping loads");
        let entries: Vec<&KeyEntry> = root.registry.iter().map(|(_, entry)| entry).collect();
        assert_eq!(entries[0].key.as_ref(), "direct");
        assert_eq!(entries[0].value, 7);
        assert_eq!(entries[1].key.as_ref(), "other");
        assert_eq!(entries[1].value, 8);

        let sequence = archive(&[
            ("pack.yml", "registry:\n  - \"@file:entries/from_file\"\n"),
            ("entries/from_file.yml", "value: 9\n"),
        ]);
        let root: KeyRoot = ccineud_resources::load(&sequence, ()).expect("sequence loads");
        let entry = root.registry.resolve("from_file").expect("entry exists");
        assert_eq!(entry.key.as_ref(), "from_file");
        assert_eq!(entry.value, 9);
    }

    #[test]
    fn registry_rejects_bad_array_entries_and_duplicate_keys() {
        let inline = archive(&[("pack.yml", "registry:\n  - value: 1\n")]);
        let error = ccineud_resources::load::<(), KeyRoot>(&inline, ())
            .expect_err("inline array entry is rejected");
        assert!(error.message.contains("file reference"));

        let duplicate = archive(&[
            (
                "pack.yml",
                "registry:\n  - \"@file:a/thing.yml\"\n  - \"@file:b/thing.yml\"\n",
            ),
            ("a/thing.yml", "value: 1\n"),
            ("b/thing.yml", "value: 2\n"),
        ]);
        let error = ccineud_resources::load::<(), KeyRoot>(&duplicate, ())
            .expect_err("duplicate keys are rejected");
        assert!(error.message.contains("duplicate"));
    }

    #[test]
    fn derive_reports_unknown_and_missing_fields_with_locations() {
        let bytes = archive(&[(
            "pack.yml",
            "registry:\n  a:\n    name: \"A\"\n    value: 1\n    kind: plain\n    extra: 1\ntext: null\n",
        )]);
        let error = ccineud_resources::load::<(), Root>(&bytes, ()).expect_err("unknown field");
        assert!(error.message.contains("unknown field `extra`"));
        assert!(error.location.is_some());

        let bytes = archive(&[(
            "pack.yml",
            "registry:\n  a:\n    name: \"A\"\n    value: 1\ntext: null\n",
        )]);
        let error = ccineud_resources::load::<(), Root>(&bytes, ()).expect_err("kind is required");
        assert!(error.message.contains("missing field `kind`"));
    }

    #[test]
    fn option_fields_may_be_missing_or_null_but_required_fields_may_not() {
        let bytes = archive(&[(
            "pack.yml",
            "registry:\n  a:\n    name: \"A\"\n    kind: plain\ntext: null\n",
        )]);
        let root: Root = ccineud_resources::load(&bytes, ()).expect("Option field omitted");
        assert_eq!(root.registry.resolve("a").expect("a").value, None);

        let bytes = archive(&[(
            "pack.yml",
            "registry:\n  a:\n    value: 1\n    kind: plain\ntext: null\n",
        )]);
        let error = ccineud_resources::load::<(), Root>(&bytes, ()).expect_err("name is required");
        assert!(error.message.contains("missing field `name`"));

        let bytes = archive(&[(
            "pack.yml",
            "registry:\n  a:\n    name: \"A\"\n    kind: bogus\ntext: null\n",
        )]);
        let error =
            ccineud_resources::load::<(), Root>(&bytes, ()).expect_err("unknown enum variant");
        assert!(error.message.contains("unknown variant"));
    }

    #[test]
    fn file_references_resolve_relative_paths_and_escapes() {
        let bytes = archive(&[
            (
                "pack.yml",
                "registry:\n  a: \"@file:nested/thing\"\ntext: \"@@file:literal\"\n",
            ),
            (
                "nested/thing.yml",
                "name: \"Nested\"\nvalue: 3\nkind: plain\n",
            ),
        ]);
        let root: Root = ccineud_resources::load(&bytes, ()).expect("loads");
        assert_eq!(root.registry.resolve("a").expect("a").name, "Nested");
        assert_eq!(root.text.as_deref(), Some("@file:literal"));

        let bytes = archive(&[("pack.yml", "registry: {}\ntext: \"@file:../outside\"\n")]);
        let error = ccineud_resources::load::<(), Root>(&bytes, ())
            .expect_err("path escaping the root is rejected");
        assert!(error.message.contains("escapes"));
    }

    #[test]
    fn reference_cycles_report_the_full_chain() {
        let bytes = archive(&[
            ("pack.yml", "registry:\n  a: \"@file:a.yml\"\ntext: null\n"),
            ("a.yml", "\"@file:b.yml\""),
            ("b.yml", "\"@file:a.yml\""),
        ]);
        let error = ccineud_resources::load::<(), Root>(&bytes, ()).expect_err("cycle is rejected");
        assert!(error.message.contains("cycle"));
        assert!(error.chain.iter().any(|path| path.as_ref() == "a.yml"));
        assert!(error.chain.iter().any(|path| path.as_ref() == "b.yml"));
    }

    #[derive(Debug, DeriveLoad)]
    struct RefRoot {
        target: ccineud_resources::registry::RegistryId<Thing>,
    }

    #[derive(Debug)]
    struct KeyMarker;

    #[derive(Debug, DeriveLoad)]
    struct KeyFieldRoot {
        target: crate::registry::RegistryKey<KeyMarker>,
    }

    #[test]
    fn registry_id_fields_require_key_syntax_and_resolve_in_the_parent_context() {
        use ccineud_resources::registry::RegistryIdMap;
        let mut map = RegistryIdMap::new();
        map.insert::<Thing>("things", &[Box::from("a"), Box::from("b")]);
        let bytes = archive(&[("pack.yml", "target: \"@key:b\"\n")]);
        let root: RefRoot = ccineud_resources::load(&bytes, map.clone()).expect("key resolves");
        assert_eq!(root.target.index(), 1);
        assert_eq!(map.resolve::<Thing>("b").expect("map resolves").index(), 1);

        let plain = archive(&[("pack.yml", "target: \"b\"\n")]);
        let error = ccineud_resources::load::<_, RefRoot>(&plain, map.clone())
            .expect_err("plain scalar is rejected");
        assert!(error.message.contains("@key:"));
        assert!(error.location.is_some());

        let missing = archive(&[("pack.yml", "target: \"@key:missing\"\n")]);
        let error = ccineud_resources::load::<_, RefRoot>(&missing, map)
            .expect_err("missing key is rejected");
        assert!(error.message.contains("things"));
        assert!(error.message.contains("missing"));
    }

    #[test]
    fn registry_key_fields_keep_the_key_without_a_target_table() {
        let bytes = archive(&[("pack.yml", "target: \"@key:l10n.some.key\"\n")]);
        let root: KeyFieldRoot = ccineud_resources::load(&bytes, ()).expect("key text is kept");
        assert_eq!(root.target.as_str(), "l10n.some.key");

        let plain = archive(&[("pack.yml", "target: \"l10n.some.key\"\n")]);
        let error = ccineud_resources::load::<_, KeyFieldRoot>(&plain, ())
            .expect_err("plain string is rejected");
        assert!(error.message.contains("@key:"));
    }

    #[test]
    fn missing_reference_targets_keep_the_reference_chain() {
        let bytes = archive(&[(
            "pack.yml",
            "registry:\n  a: \"@file:missing.yml\"\ntext: null\n",
        )]);
        let error = ccineud_resources::load::<(), Root>(&bytes, ()).expect_err("missing file");
        assert!(error.message.contains("not found"));
        assert!(error
            .chain
            .iter()
            .any(|path| path.as_ref() == "missing.yml"));
    }
}
