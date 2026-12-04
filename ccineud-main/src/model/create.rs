//! Object construction: elements, props and lines.
//!
//! These primitives are shared by the startup scene (new file) and, from the
//! next milestone on, by the edit commands. They validate the structural rules
//! the model owns (roles, schemas, rotation, footprint, line ends, route
//! anchors) and then create the object, its pins and its layout. Placement
//! gates over terrain and the definition predicates are applied by the edit
//! layer, which owns the terrain cache.

use ccineud_common::registry::{
    ConductorType, Dims, ElementDef, GroupId, ParamSet, Registry, Role, StateSet, TileRect,
};
use ccineud_util::Id;

use crate::error::ErrorCode;
use crate::model::params;
use crate::model::{
    layout, line_groups, Element, Line, Pin, Placement, Prop, RouteNode, WorldModel,
};

/// Everything needed to place one element.
#[derive(Clone, Debug, PartialEq)]
pub struct ElementSpec {
    /// Definition.
    pub def: Id<ElementDef>,
    /// Preset index.
    pub preset: u16,
    /// Player-given name (empty = preset name).
    pub name: String,
    /// Dimensions.
    pub dims: Dims,
    /// Build parameters.
    pub params: ParamSet,
    /// Runtime states.
    pub states: StateSet,
    /// Both placements.
    pub placement: Placement,
    /// Single-line grouping box.
    pub group: Option<GroupId>,
}

/// Everything needed to place one map prop.
#[derive(Clone, Debug, PartialEq)]
pub struct PropSpec {
    /// Definition.
    pub def: Id<ElementDef>,
    /// Player-given name (empty = preset name).
    pub name: String,
    /// Map placement.
    pub placement: (TileRect, u8),
    /// Build parameters.
    pub params: ParamSet,
}

/// Everything needed to draw one line.
#[derive(Clone, Debug, PartialEq)]
pub struct LineSpec {
    /// Line definition.
    pub def: Id<ElementDef>,
    /// Player-given name.
    pub name: String,
    /// First pin.
    pub a: Id<Pin>,
    /// Second pin.
    pub b: Id<Pin>,
    /// Conductor type.
    pub conductor: ConductorType,
    /// Route from `a` to `b`.
    pub route: Vec<RouteNode>,
    /// Advanced parameter overrides.
    pub params: ParamSet,
}

fn footprint_of(def: &ElementDef, rotation: u8) -> TileRect {
    let (w, h) = def.place.footprint;
    let (w, h) = (i32::from(w), i32::from(h));
    if rotation % 2 == 1 {
        TileRect::new(0, 0, h, w)
    } else {
        TileRect::new(0, 0, w, h)
    }
}

fn check_common(def: &ElementDef, spec_rotation: u8, name: &str) -> Result<(), ErrorCode> {
    params::validate_name(name)?;
    params::validate_rotation(spec_rotation, def.place.rotate)?;
    let footprint = footprint_of(def, spec_rotation);
    if footprint.w <= 0 || footprint.h <= 0 {
        return Err(ErrorCode::FOOTPRINT_INVALID);
    }
    Ok(())
}

/// Places an element and creates its pins and layout.
pub fn place_element(
    model: &mut WorldModel,
    registry: &Registry,
    spec: ElementSpec,
) -> Result<Id<Element>, ErrorCode> {
    let def = registry
        .element_def(spec.def)
        .ok_or(ErrorCode::UNKNOWN_ELEMENT_DEF)?;
    if def.role != Role::Element {
        return Err(ErrorCode::ROLE_MISMATCH);
    }
    if spec.preset as usize >= def.presets.len() {
        return Err(ErrorCode::UNKNOWN_PRESET);
    }
    params::validate_dims(def, &spec.dims)?;
    params::validate_params(def, &spec.params)?;
    params::validate_states(def, &spec.states)?;
    let diagonal_rotation = spec.placement.diagram.map(|(_, rot)| rot).unwrap_or(0);
    check_common(def, spec.placement.map.1, &spec.name)?;
    params::validate_rotation(diagonal_rotation, def.place.rotate)?;
    let map = spec.placement.map.0;
    if map.w <= 0 || map.h <= 0 {
        return Err(ErrorCode::FOOTPRINT_INVALID);
    }
    if model.footprint_overlaps(map, None) {
        return Err(ErrorCode::FOOTPRINT_OVERLAP);
    }
    let obj = model.alloc_obj()?;
    let handle = model.insert_element(
        obj,
        Element {
            def: spec.def,
            preset: spec.preset,
            name: spec.name,
            dims: spec.dims,
            placement: spec.placement,
            params: spec.params,
            states: spec.states,
            ports: Vec::new(),
            taps: Vec::new(),
            route_ports: Vec::new(),
            group: spec.group,
            bundle: None,
        },
    );
    layout::create_pins(model, handle, def)?;
    if let Err(code) = layout::refresh_element(model, registry, handle) {
        model.remove_element(handle);
        return Err(code);
    }
    Ok(handle)
}

/// Places a map prop.
pub fn place_prop(
    model: &mut WorldModel,
    registry: &Registry,
    spec: PropSpec,
) -> Result<Id<Prop>, ErrorCode> {
    let def = registry
        .element_def(spec.def)
        .ok_or(ErrorCode::UNKNOWN_ELEMENT_DEF)?;
    if def.role != Role::Prop {
        return Err(ErrorCode::ROLE_MISMATCH);
    }
    params::validate_params(def, &spec.params)?;
    check_common(def, spec.placement.1, &spec.name)?;
    if spec.placement.0.w <= 0 || spec.placement.0.h <= 0 {
        return Err(ErrorCode::FOOTPRINT_INVALID);
    }
    if model.footprint_overlaps(spec.placement.0, None) {
        return Err(ErrorCode::FOOTPRINT_OVERLAP);
    }
    let obj = model.alloc_obj()?;
    Ok(model.insert_prop(
        obj,
        Prop {
            def: spec.def,
            name: spec.name,
            placement: spec.placement,
            params: spec.params,
        },
    ))
}

/// Draws a line between two pins of different elements and derives its length.
pub fn draw_line(
    model: &mut WorldModel,
    registry: &Registry,
    spec: LineSpec,
) -> Result<Id<Line>, ErrorCode> {
    let def = registry
        .element_def(spec.def)
        .ok_or(ErrorCode::UNKNOWN_ELEMENT_DEF)?;
    if def.role != Role::Line {
        return Err(ErrorCode::BAD_LINE_DEF);
    }
    let a = model.pin(spec.a).ok_or(ErrorCode::UNKNOWN_OBJECT)?;
    let b = model.pin(spec.b).ok_or(ErrorCode::UNKNOWN_OBJECT)?;
    if spec.a == spec.b {
        return Err(ErrorCode::LINE_SAME_PIN);
    }
    if a.owner == b.owner {
        return Err(ErrorCode::LINE_SAME_ELEMENT);
    }
    if line_groups::conductor(registry, def, spec.conductor).is_none() {
        return Err(ErrorCode::UNKNOWN_CONDUCTOR);
    }
    params::validate_params(def, &spec.params)?;
    params::validate_name(&spec.name)?;

    let mut towers = Vec::new();
    for node in &spec.route {
        if let RouteNode::Tower { tower, route_port } = node {
            let element = model.element(*tower).ok_or(ErrorCode::UNKNOWN_OBJECT)?;
            if *route_port as usize >= element.route_ports.len() {
                return Err(ErrorCode::BAD_ROUTE_PORT);
            }
            if towers.contains(tower) {
                return Err(ErrorCode::DUPLICATE_TOWER);
            }
            towers.push(*tower);
        }
    }

    let obj = model.alloc_obj()?;
    let handle = model.insert_line(
        obj,
        Line {
            def: spec.def,
            name: spec.name,
            a: spec.a,
            b: spec.b,
            conductor: spec.conductor,
            route: spec.route,
            params: spec.params,
            bundle: None,
            length_km: 0.0,
        },
    );
    let length = model
        .line(handle)
        .and_then(|line| line_groups::line_length(model, line, registry))
        .unwrap_or(0.0);
    if let Some(line) = model.line_mut(handle) {
        line.length_km = length;
    }
    Ok(handle)
}
