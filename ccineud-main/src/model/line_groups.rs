//! Multi-phase line-group identification.
//!
//! Groups are derived from the model and the registry: no object, no `ObjId`, no
//! save data. Two lines group when their canonical endpoint elements and their
//! identification skeleton (waypoints and tower identities, not tower positions
//! or anchor indices) are equal. Members are ordered by `Id<Line>`, which is the
//! phase order.
// Row/value tables are nested maps by nature; splitting them would not
// make the accessors clearer.
#![allow(clippy::type_complexity)]

use std::collections::BTreeMap;

use ccineud_common::registry::{
    ConductorType, ElementDef, GeoPos, Registry, Role, TILE_METERS,
};
use ccineud_util::Id;

use crate::model::{Element, Line, RouteNode, WorldModel};

/// A conductor/cable type row.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Conductor {
    /// Series resistance per km (ohm).
    pub r0: f64,
    /// Series reactance per km (ohm).
    pub x0: f64,
    /// Shunt capacitance per km (farad).
    pub c0: f64,
    /// Mutual coupling of the reactance, `0..1`.
    pub kx: f64,
    /// Mutual coupling of the capacitance, `0..1`.
    pub kc: f64,
    /// Ampacity (A).
    pub ampacity: f64,
    /// Sag ratio used by the renderer.
    pub sag_ratio: f64,
    /// Below this length the group is resistive (km).
    pub mutual_min_km: f64,
}

/// Reads the conductor row of a line definition.
pub fn conductor(
    registry: &Registry,
    def: &ElementDef,
    conductor: ConductorType,
) -> Option<Conductor> {
    if def.role != Role::Line {
        return None;
    }
    let table = registry.table(def.conductor_table?)?;
    let row = table.rows.get(conductor.0 as usize)?;
    if row.len() < 8 {
        return None;
    }
    Some(Conductor {
        r0: row[0],
        x0: row[1],
        c0: row[2],
        kx: row[3],
        kc: row[4],
        ampacity: row[5],
        sag_ratio: row[6],
        mutual_min_km: row[7],
    })
}

/// Identification skeleton item.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RouteShape {
    /// A waypoint (stored as raw bits for deterministic ordering).
    Waypoint(u64, u64),
    /// A tower identity.
    Tower(u32),
}

/// How a group is assembled.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LineMode {
    /// One resistor per member.
    Resistive,
    /// One mutual network plus two capacitor networks.
    Mutual,
}

/// A derived multi-phase line group.
#[derive(Clone, Debug, PartialEq)]
pub struct LineGroup {
    /// Group key: the smallest member id.
    pub lead: Id<Line>,
    /// Members in ascending id order; the index is the phase number.
    pub members: Vec<Id<Line>>,
    /// Canonical endpoint elements.
    pub anchors: [Id<Element>; 2],
    /// Identification skeleton.
    pub route_key: Vec<RouteShape>,
    /// Electrical length in kilometers.
    pub length_km: f64,
    /// Assembly mode.
    pub mode: LineMode,
    /// Canonical endpoint pins per member, `(phase0, phase1)`.
    pub ends: Vec<(Id<crate::model::Pin>, Id<crate::model::Pin>)>,
    /// Conductor rows per member.
    pub conductors: Vec<Conductor>,
}

fn element_of_pin(model: &WorldModel, pin: Id<crate::model::Pin>) -> Option<Id<Element>> {
    model.pin(pin).map(|pin| pin.owner)
}

fn canonical(line: &Line, model: &WorldModel) -> Option<([Id<Element>; 2], (Id<crate::model::Pin>, Id<crate::model::Pin>), bool)> {
    let a = element_of_pin(model, line.a)?;
    let b = element_of_pin(model, line.b)?;
    if a == b {
        return None;
    }
    if a.index() <= b.index() {
        Some(([a, b], (line.a, line.b), false))
    } else {
        Some(([b, a], (line.b, line.a), true))
    }
}

fn route_shape(line: &Line, reversed: bool) -> Vec<RouteShape> {
    let mut nodes: Vec<&RouteNode> = line.route.iter().collect();
    if reversed {
        nodes.reverse();
    }
    nodes
        .into_iter()
        .map(|node| match node {
            RouteNode::Waypoint(pos) => RouteShape::Waypoint(pos.x.to_bits(), pos.y.to_bits()),
            RouteNode::Tower { tower, .. } => RouteShape::Tower(tower.index()),
        })
        .collect()
}

fn canonical_route(line: &Line, reversed: bool) -> Vec<RouteNode> {
    let mut nodes = line.route.clone();
    if reversed {
        nodes.reverse();
    }
    nodes
}

fn center(model: &WorldModel, element: Id<Element>) -> GeoPos {
    match model.element(element) {
        Some(element) => element.placement.map.0.center_meters(),
        None => GeoPos::new(0.0, 0.0),
    }
}

fn planar_km(a: GeoPos, b: GeoPos) -> f64 {
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    (dx * dx + dy * dy).sqrt() / 1000.0
}

fn group_length(model: &WorldModel, anchors: [Id<Element>; 2], route: &[RouteNode]) -> f64 {
    let mut points = Vec::new();
    points.push(center(model, anchors[0]));
    for node in route {
        match node {
            RouteNode::Waypoint(pos) => points.push(*pos),
            RouteNode::Tower { tower, .. } => points.push(center(model, *tower)),
        }
    }
    points.push(center(model, anchors[1]));
    let mut total = 0.0;
    for pair in points.windows(2) {
        total += planar_km(pair[0], pair[1]);
    }
    total
}

/// Identifies all groups, sorted by group key.
pub fn identify(model: &WorldModel, registry: &Registry) -> Vec<LineGroup> {
    let mut buckets: BTreeMap<(u32, u32, Vec<RouteShape>), Vec<Id<Line>>> = BTreeMap::new();
    for (handle, line) in model.lines() {
        let def = match registry.element_def(line.def) {
            Some(def) => def,
            None => continue,
        };
        if conductor(registry, def, line.conductor).is_none() {
            continue;
        }
        if let Some((anchors, _, reversed)) = canonical(line, model) {
            let key = (
                anchors[0].index(),
                anchors[1].index(),
                route_shape(line, reversed),
            );
            buckets.entry(key).or_default().push(handle);
        }
    }
    let mut groups = Vec::with_capacity(buckets.len());
    for ((a, b, shape), mut members) in buckets {
        members.sort();
        let lead = members[0];
        let line = match model.line(lead) {
            Some(line) => line,
            None => continue,
        };
        let (anchors, _, reversed) = match canonical(line, model) {
            Some(value) => value,
            None => continue,
        };
        let route = canonical_route(line, reversed);
        let length_km = group_length(model, anchors, &route);
        let mut ends = Vec::with_capacity(members.len());
        let mut conductors = Vec::with_capacity(members.len());
        let mut all_ok = true;
        for member in &members {
            let member_line = match model.line(*member) {
                Some(line) => line,
                None => {
                    all_ok = false;
                    break;
                }
            };
            let (_, end_pins, member_reversed) = match canonical(member_line, model) {
                Some(value) => value,
                None => {
                    all_ok = false;
                    break;
                }
            };
            ends.push(end_pins);
            let def = registry.element_def(member_line.def);
            match def.and_then(|def| conductor(registry, def, member_line.conductor)) {
                Some(row) => conductors.push(row),
                None => {
                    all_ok = false;
                    break;
                }
            }
            let _ = member_reversed;
        }
        if !all_ok || members.is_empty() {
            continue;
        }
        let threshold = conductors
            .iter()
            .map(|c| c.mutual_min_km)
            .fold(0.0f64, f64::max);
        let mode = if length_km < threshold {
            LineMode::Resistive
        } else {
            LineMode::Mutual
        };
        let _ = (a, b, TILE_METERS);
        groups.push(LineGroup {
            lead,
            members,
            anchors,
            route_key: shape,
            length_km,
            mode,
            ends,
            conductors,
        });
    }
    groups
}

/// Recomputes the derived length of a single line's own anchor polyline.
pub fn line_length(
    model: &WorldModel,
    line: &Line,
    registry: &Registry,
) -> Option<f64> {
    let def = registry.element_def(line.def)?;
    let _ = conductor(registry, def, line.conductor)?;
    let anchor_a = element_of_pin(model, line.a)?;
    let anchor_b = element_of_pin(model, line.b)?;
    let pin_a = model.pin(line.a)?;
    let pin_b = model.pin(line.b)?;
    let center_a = center(model, anchor_a);
    let center_b = center(model, anchor_b);
    let mut points = Vec::new();
    let start = match pin_a.map {
        Some(map) => GeoPos::new(map.x, map.y),
        None => center_a,
    };
    points.push(start);
    for node in &line.route {
        match node {
            RouteNode::Waypoint(pos) => points.push(*pos),
            RouteNode::Tower { tower, route_port } => {
                let element = model.element(*tower)?;
                let anchor = element.route_ports.get(*route_port as usize)?;
                let offset = ccineud_common::registry::line_geometry::rotate_offset(
                    anchor.pos,
                    element.placement.map.1,
                );
                let center_tower = element.placement.map.0.center_meters();
                points.push(GeoPos::new(center_tower.x + offset.x, center_tower.y + offset.y));
            }
        }
    }
    let end = match pin_b.map {
        Some(map) => GeoPos::new(map.x, map.y),
        None => center_b,
    };
    points.push(end);
    let mut total = 0.0;
    for pair in points.windows(2) {
        total += planar_km(pair[0], pair[1]);
    }
    Some(total)
}
