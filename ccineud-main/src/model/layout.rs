//! Layout resolution: route anchors, pin frames, map anchors and line lengths.
//!
//! The registry anchors carry expressions over the element's parameters and
//! states, so creating, moving, rotating or re-parameterising an element
//! re-resolves its pins (`Pin.frame` and `Pin.map`), its overhead anchors and
//! the lengths of the lines attached to it. Layout is independent of electrical
//! assembly: a rejected commit still leaves the pins where the model put them.

use ccineud_common::registry::{
    line_geometry, DiagramPos, GeoPos, GeoPos3, Registry,
};
use ccineud_util::Id;

use crate::error::ErrorCode;
use crate::model::{Element, Pin, RoutePort, WorldModel};
use crate::prim::program::{eval_expr, EvalEnv, Val};

fn rotate_diagram(offset: (i16, i16), rotation: u8) -> (i16, i16) {
    match rotation % 4 {
        1 => (-offset.1, offset.0),
        2 => (-offset.0, -offset.1),
        3 => (offset.1, -offset.0),
        _ => offset,
    }
}

/// Resolves every layout-derived field of one element and its lines.
pub fn refresh_element(
    model: &mut WorldModel,
    registry: &Registry,
    handle: Id<Element>,
) -> Result<(), ErrorCode> {
    let element = model.element(handle).ok_or(ErrorCode::UNKNOWN_OBJECT)?;
    let def = registry
        .element_def(element.def)
        .ok_or(ErrorCode::UNKNOWN_ELEMENT_DEF)?;
    let params = element.params.clone();
    let states = element.states.clone();
    let dims = element.dims.clone();
    let diagram = element.placement.diagram;
    let map = element.placement.map;
    let port_count = element.ports.len();
    let tap_count = element.taps.len();
    let _ = (tap_count,);

    let thresholds = &registry.rules.thresholds;
    let mut env = EvalEnv::plan(&params, &states, &dims, 1.0, &registry.tables, thresholds);
    env.load_level = 1.0;
    let mut stack = Vec::new();

    // Route anchors.
    let mut route_ports = Vec::with_capacity(def.route_ports.len());
    for port in &def.route_ports {
        let x = eval_expr(Some(def), &port.pos_x, &env, &mut stack).to_real();
        let y = eval_expr(Some(def), &port.pos_y, &env, &mut stack).to_real();
        let height = eval_expr(Some(def), &port.height, &env, &mut stack).to_real() as f32;
        route_ports.push(RoutePort {
            pos: GeoPos::new(x, y),
            height,
        });
    }

    // Pin frames and map anchors.
    let mut frames = Vec::with_capacity(port_count);
    let mut anchors = Vec::with_capacity(port_count);
    for index in 0..port_count {
        let mark = def.visuals.ports.get(index).copied().unwrap_or(ccineud_common::registry::PortMark { x: 0, y: 0 });
        let frame = match diagram {
            Some((pos, rotation)) => {
                let (dx, dy) = rotate_diagram((mark.x, mark.y), rotation);
                DiagramPos::new(pos.x + i32::from(dx), pos.y + i32::from(dy))
            }
            None => DiagramPos::new(0, 0),
        };
        frames.push(frame);
        let anchor = match def.visuals.map_ports.get(index) {
            Some(anchor) => {
                let x = eval_expr(Some(def), &anchor.x, &env, &mut stack).to_real();
                let y = eval_expr(Some(def), &anchor.y, &env, &mut stack).to_real();
                let z = eval_expr(Some(def), &anchor.z, &env, &mut stack).to_real();
                Some(line_geometry::resolve_anchor(
                    map.0,
                    map.1,
                    GeoPos3::new(x, y, z),
                ))
            }
            None => None,
        };
        anchors.push(anchor);
    }

    // Apply to the element and its pins.
    let (ports, pins) = {
        let element = model.element_mut(handle).ok_or(ErrorCode::UNKNOWN_OBJECT)?;
        element.route_ports = route_ports;
        let ports = element.ports.clone();
        (ports, frames)
    };
    for (pin_index, frame) in pins.iter().enumerate() {
        let pin_handle = match ports.get(pin_index) {
            Some(handle) => *handle,
            None => break,
        };
        if let Some(pin) = model.pin_mut(pin_handle) {
            pin.frame = *frame;
            pin.map = anchors.get(pin_index).copied().flatten();
            pin.label = pin_label(registry, def, pin_index);
        }
    }

    refresh_lines_on_element(model, registry, handle);
    refresh_lines_routed_through(model, registry, handle);
    Ok(())
}

fn pin_label(registry: &Registry, def: &ccineud_common::registry::ElementDef, index: usize) -> String {
    def.ports
        .get(index)
        .map(|port| port.name_key.0.clone())
        .unwrap_or_else(|| {
            let _ = registry;
            String::new()
        })
}

/// Recomputes the lengths of all lines attached to an element's pins.
pub fn refresh_lines_on_element(
    model: &mut WorldModel,
    registry: &Registry,
    element: Id<Element>,
) {
    let pins: Vec<Id<Pin>> = match model.element(element) {
        Some(element) => element.ports.iter().chain(element.taps.iter()).copied().collect(),
        None => return,
    };
    let mut lines: Vec<Id<crate::model::Line>> = Vec::new();
    for pin in pins {
        lines.extend(model.lines_on_pin(pin));
    }
    lines.sort();
    lines.dedup();
    for handle in lines {
        let line = match model.line(handle) {
            Some(line) => line.clone(),
            None => continue,
        };
        if let Some(length) = crate::model::line_groups::line_length(model, &line, registry) {
            if let Some(line) = model.line_mut(handle) {
                line.length_km = length;
            }
        }
    }
}

/// Recomputes the lengths of all lines that route through an element as a
/// tower. Moving, rotating or re-parameterising a tower changes every line that
/// hangs on it; the group length polyline changes with it, but group
/// identification (which only keeps the tower's id) does not.
pub fn refresh_lines_routed_through(
    model: &mut WorldModel,
    registry: &Registry,
    element: Id<Element>,
) {
    let mut routed: Vec<Id<crate::model::Line>> = Vec::new();
    for (handle, line) in model.lines() {
        let used = line.route.iter().any(|node| {
            matches!(node, crate::model::RouteNode::Tower { tower, .. } if *tower == element)
        });
        if used {
            routed.push(handle);
        }
    }
    for handle in routed {
        let line = match model.line(handle) {
            Some(line) => line.clone(),
            None => continue,
        };
        if let Some(length) = crate::model::line_groups::line_length(model, &line, registry) {
            if let Some(line) = model.line_mut(handle) {
                line.length_km = length;
            }
        }
    }
}

/// Creates the pin objects of a freshly placed element.
pub fn create_pins(
    model: &mut WorldModel,
    element: Id<crate::model::Element>,
    def: &ccineud_common::registry::ElementDef,
) -> Result<(), ErrorCode> {
    let diagram = model
        .element(element)
        .and_then(|e| e.placement.diagram)
        .map(|(pos, _)| pos)
        .unwrap_or_else(|| DiagramPos::new(0, 0));
    let mut port_pins = Vec::with_capacity(def.ports.len());
    for index in 0..def.ports.len() {
        let obj = model.alloc_obj()?;
        let pin = Pin {
            owner: element,
            at: crate::model::PortRef::Port(index as u16),
            frame: diagram,
            map: None,
            label: def
                .ports
                .get(index)
                .map(|p| p.name_key.0.clone())
                .unwrap_or_default(),
        };
        port_pins.push(model.insert_pin(obj, pin));
    }
    if let Some(element_mut) = model.element_mut(element) {
        element_mut.ports = port_pins;
    }
    Ok(())
}

/// Creates a tap pin on an element.
pub fn create_tap(
    model: &mut WorldModel,
    element: Id<Element>,
    net: u16,
    pos: DiagramPos,
) -> Result<Id<Pin>, ErrorCode> {
    let obj = model.alloc_obj()?;
    let pin = Pin {
        owner: element,
        at: crate::model::PortRef::TapNet(net),
        frame: pos,
        map: None,
        label: String::new(),
    };
    let handle = model.insert_pin(obj, pin);
    if let Some(element_mut) = model.element_mut(element) {
        element_mut.taps.push(handle);
    }
    Ok(handle)
}

/// Keeps `Val` referenced for callers that evaluate layout expressions.
#[allow(dead_code)]
fn _val(_: Val) {}
