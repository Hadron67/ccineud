//! Derived single-line routing of one document.
//!
//! The cache maps local line and net handles to their current orthogonal
//! polylines. The authoritative world never stores schematic geometry: routes
//! are recomputed from the world, the client resource pack and an optional drag
//! candidate. Invalidation registration and geometry refresh are separate
//! entry points; registration needs no resources, while refresh compares the
//! resource generation, applies the registered invalidations and updates the
//! drag overlay.

pub(crate) mod geometry;
pub(crate) mod route;

use std::collections::{BTreeMap, BTreeSet};

use ccineud_common::math::SchematicPlacement;
use ccineud_common::world::{Element, Line, Net, World};
use ccineud_util::id::Id;
use ccineud_util::math::{Rect, Vec2};

use crate::resources::Resources;
use geometry::ElementGeometry;
use route::{AvoidRoute, RouteOwner};

/// One routed polyline with its bounding box.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RouteEntry {
    points: Vec<Vec2<f32>>,
    bounds: Rect,
}

impl RouteEntry {
    /// Builds an entry from a polyline.
    fn new(points: Vec<Vec2<f32>>) -> RouteEntry {
        let mut bounds = Rect::EMPTY;
        for point in &points {
            bounds.min.x = bounds.min.x.min(point.x);
            bounds.min.y = bounds.min.y.min(point.y);
            bounds.max.x = bounds.max.x.max(point.x);
            bounds.max.y = bounds.max.y.max(point.y);
        }
        RouteEntry { points, bounds }
    }

    /// Points of this polyline.
    pub(crate) fn points(&self) -> &[Vec2<f32>] {
        &self.points
    }

    /// Whether this polyline intersects a rectangle, boundary included.
    fn intersects_rect(&self, rect: Rect) -> bool {
        if self.points.is_empty() {
            return false;
        }
        let bounds = self.bounds;
        if bounds.max.x < rect.min.x - 1e-5
            || bounds.min.x > rect.max.x + 1e-5
            || bounds.max.y < rect.min.y - 1e-5
            || bounds.min.y > rect.max.y + 1e-5
        {
            return false;
        }
        route::polyline_intersects_rect(&self.points, rect)
    }
}

/// Drag preview of one document: only affected entries are stored; all other
/// queries fall through to the base layout.
#[derive(Default)]
struct Overlay {
    candidate: Option<(Id<Element>, SchematicPlacement)>,
    obstacle: Option<Rect>,
    lines: BTreeMap<Id<Line>, RouteEntry>,
    nets: BTreeMap<Id<Net>, Vec<RouteEntry>>,
    overridden_lines: BTreeSet<Id<Line>>,
    overridden_nets: BTreeSet<Id<Net>>,
}

/// Document-level derived route cache.
pub(crate) struct SchematicRoutes {
    lines: BTreeMap<Id<Line>, RouteEntry>,
    nets: BTreeMap<Id<Net>, Vec<RouteEntry>>,
    geometries: BTreeMap<Id<Element>, ElementGeometry>,
    dirty_lines: BTreeSet<Id<Line>>,
    dirty_nets: BTreeSet<Id<Net>>,
    dirty_elements: BTreeSet<Id<Element>>,
    resource_generation: u64,
    initialized: bool,
    overlay: Overlay,
    #[cfg(test)]
    routed: Vec<RouteOwner>,
}

impl Default for SchematicRoutes {
    fn default() -> SchematicRoutes {
        SchematicRoutes::new()
    }
}

impl SchematicRoutes {
    /// Creates an empty cache; the first refresh performs a full build.
    pub(crate) fn new() -> SchematicRoutes {
        SchematicRoutes {
            lines: BTreeMap::new(),
            nets: BTreeMap::new(),
            geometries: BTreeMap::new(),
            dirty_lines: BTreeSet::new(),
            dirty_nets: BTreeSet::new(),
            dirty_elements: BTreeSet::new(),
            resource_generation: u64::MAX,
            initialized: false,
            overlay: Overlay::default(),
            #[cfg(test)]
            routed: Vec::new(),
        }
    }

    /// Current route of one line, including the drag overlay.
    pub(crate) fn line_route(&self, line: Id<Line>) -> Option<&[Vec2<f32>]> {
        if self.overlay.overridden_lines.contains(&line) {
            return self.overlay.lines.get(&line).map(RouteEntry::points);
        }
        self.lines.get(&line).map(RouteEntry::points)
    }

    /// Current polylines of one net, including the drag overlay.
    pub(crate) fn net_routes(&self, net: Id<Net>) -> &[RouteEntry] {
        if self.overlay.overridden_nets.contains(&net) {
            self.overlay
                .nets
                .get(&net)
                .map(Vec::as_slice)
                .unwrap_or(&[])
        } else {
            self.nets.get(&net).map(Vec::as_slice).unwrap_or(&[])
        }
    }

    /// Bounding rectangle of all currently effective routes.
    pub(crate) fn bounds(&self) -> Option<Rect> {
        let mut self_bounds = Rect::EMPTY;
        let mut union = |rect: Rect| {
            if !rect.min.x.is_finite() || !rect.min.y.is_finite() {
                return;
            }
            bounds_union(&mut self_bounds, rect);
        };
        for entry in self.overlay.lines.values() {
            union(entry.bounds);
        }
        for entries in self.overlay.nets.values() {
            for entry in entries {
                union(entry.bounds);
            }
        }
        for (id, entry) in &self.lines {
            if !self.overlay.overridden_lines.contains(id) {
                union(entry.bounds);
            }
        }
        for (id, entries) in &self.nets {
            if self.overlay.overridden_nets.contains(id) {
                continue;
            }
            for entry in entries {
                union(entry.bounds);
            }
        }
        if self_bounds.min.x.is_finite()
            && self_bounds.min.y.is_finite()
            && self_bounds.max.x.is_finite()
            && self_bounds.max.y.is_finite()
        {
            Some(self_bounds)
        } else {
            None
        }
    }

    /// Registers that one line's constraint changed or it was added.
    pub(crate) fn line_changed(&mut self, line: Id<Line>) {
        self.dirty_lines.insert(line);
    }

    /// Registers that one line was removed; its route disappears immediately.
    pub(crate) fn line_removed(&mut self, line: Id<Line>) {
        self.lines.remove(&line);
        self.dirty_lines.remove(&line);
        self.overlay.lines.remove(&line);
        self.overlay.overridden_lines.remove(&line);
    }

    /// Registers that one net's terminal set changed or it was added.
    pub(crate) fn net_changed(&mut self, net: Id<Net>) {
        self.dirty_nets.insert(net);
    }

    /// Registers that one net was removed; its route disappears immediately.
    pub(crate) fn net_removed(&mut self, net: Id<Net>) {
        self.nets.remove(&net);
        self.dirty_nets.remove(&net);
        self.overlay.nets.remove(&net);
        self.overlay.overridden_nets.remove(&net);
    }

    /// Registers an added, removed or geometry-changing element.
    pub(crate) fn element_changed(&mut self, element: Id<Element>) {
        self.dirty_elements.insert(element);
    }

    /// Registers a removed element, keeping its old geometry until refresh so
    /// routes that detoured around it can be recomputed.
    pub(crate) fn element_removed(&mut self, element: Id<Element>) {
        self.dirty_elements.insert(element);
    }

    /// Refreshes the derived layout for the current world and resource pack.
    ///
    /// Does nothing when no invalidation, resource generation change or drag
    /// candidate change is pending. The base layout always uses the stored
    /// world placements; the optional candidate only affects the overlay.
    pub(crate) fn refresh(
        &mut self,
        world: &World,
        resources: &Resources,
        candidate: Option<(Id<Element>, SchematicPlacement)>,
    ) {
        #[cfg(test)]
        {
            self.routed.clear();
        }
        let generation = resources.generation();
        let resource_changed = generation != self.resource_generation;
        let dirty = !self.dirty_lines.is_empty()
            || !self.dirty_nets.is_empty()
            || !self.dirty_elements.is_empty();
        let candidate_changed = candidate != self.overlay.candidate;
        if self.initialized && !resource_changed && !dirty && !candidate_changed {
            return;
        }
        if !self.initialized || resource_changed {
            self.full_rebuild(world, resources);
            self.resource_generation = generation;
            self.initialized = true;
            self.clear_overlay();
            if let Some(candidate) = candidate {
                self.update_overlay(world, resources, candidate);
            }
            return;
        }
        if dirty {
            self.apply_dirty(world, resources);
            self.clear_overlay();
            if let Some(candidate) = candidate {
                self.update_overlay(world, resources, candidate);
            }
            return;
        }
        if candidate_changed {
            match candidate {
                Some(candidate) => self.update_overlay(world, resources, candidate),
                None => self.clear_overlay(),
            }
        }
    }

    fn record(&mut self, owner: RouteOwner) {
        #[cfg(test)]
        {
            self.routed.push(owner);
        }
        #[cfg(not(test))]
        {
            let _ = owner;
        }
    }

    fn clear_overlay(&mut self) {
        self.overlay = Overlay::default();
    }

    /// Full rebuild of the base layout and obstacle records.
    fn full_rebuild(&mut self, world: &World, resources: &Resources) {
        self.lines.clear();
        self.nets.clear();
        self.geometries.clear();
        self.dirty_lines.clear();
        self.dirty_nets.clear();
        self.dirty_elements.clear();
        self.clear_overlay();
        for (index, _) in world.data.elements.iter() {
            let element = Id::new(index);
            if let Some(geometry) = geometry::element_geometry(world, resources, element, None) {
                self.geometries.insert(element, geometry);
            }
        }
        let nets: BTreeSet<Id<Net>> = world
            .data
            .nets
            .iter()
            .map(|(index, _)| Id::new(index))
            .collect();
        let lines: BTreeSet<Id<Line>> = world
            .data
            .lines
            .iter()
            .map(|(index, _)| Id::new(index))
            .collect();
        self.recompute_base(&nets, &lines, world, resources);
    }

    /// Applies registered invalidations to the base layout.
    fn apply_dirty(&mut self, world: &World, resources: &Resources) {
        let dirty_elements = std::mem::take(&mut self.dirty_elements);
        let mut affected_lines = std::mem::take(&mut self.dirty_lines);
        let mut affected_nets = std::mem::take(&mut self.dirty_nets);
        for element in dirty_elements {
            let old = self.geometries.get(&element).cloned();
            let new = geometry::element_geometry(world, resources, element, None);
            match (&old, &new) {
                (Some(old), Some(new)) if old == new => {}
                (None, None) => {}
                _ => {
                    if let Some(old) = &old {
                        self.routes_intersecting_rect(
                            old.obstacle,
                            &mut affected_lines,
                            &mut affected_nets,
                        );
                    }
                    if let Some(new) = &new {
                        self.routes_intersecting_rect(
                            new.obstacle,
                            &mut affected_lines,
                            &mut affected_nets,
                        );
                    }
                    let (lines, nets) = incident_objects(world, element);
                    affected_lines.extend(lines);
                    affected_nets.extend(nets);
                }
            }
            match new {
                Some(new) => {
                    self.geometries.insert(element, new);
                }
                None => {
                    self.geometries.remove(&element);
                }
            }
        }
        for line in &affected_lines {
            self.lines.remove(line);
        }
        affected_lines.retain(|line| world.data.lines.get(line.index()).is_some());
        for net in &affected_nets {
            self.nets.remove(net);
        }
        affected_nets.retain(|net| world.data.nets.get(net.index()).is_some());
        self.recompute_base(&affected_nets, &affected_lines, world, resources);
    }

    /// Recomputes the given base entries in fixed order, nets before lines.
    fn recompute_base(
        &mut self,
        nets: &BTreeSet<Id<Net>>,
        lines: &BTreeSet<Id<Line>>,
        world: &World,
        resources: &Resources,
    ) {
        for &net in nets {
            if world.data.nets.get(net.index()).is_none() {
                self.nets.remove(&net);
                continue;
            }
            let polylines = {
                let avoidance = self.base_avoidances();
                route::route_net(world, resources, net, &avoidance, None)
            };
            self.record(RouteOwner::Net(net));
            let entries = polylines.into_iter().map(RouteEntry::new).collect();
            self.nets.insert(net, entries);
        }
        for &line in lines {
            if world.data.lines.get(line.index()).is_none() {
                self.lines.remove(&line);
                continue;
            }
            let points = {
                let avoidance = self.base_avoidances();
                route::route_line(world, resources, line, &avoidance, None)
            };
            self.record(RouteOwner::Line(line));
            self.lines.insert(line, RouteEntry::new(points));
        }
    }

    /// Adds or updates the drag preview for `candidate`.
    fn update_overlay(
        &mut self,
        world: &World,
        resources: &Resources,
        candidate: (Id<Element>, SchematicPlacement),
    ) {
        let element = candidate.0;
        if self
            .overlay
            .candidate
            .is_some_and(|(previous, _)| previous != element)
        {
            self.clear_overlay();
        }
        let old_obstacle = match self.overlay.candidate {
            Some(_) => self.overlay.obstacle,
            None => self
                .geometries
                .get(&element)
                .map(|geometry| geometry.obstacle),
        };
        let new_geometry = geometry::element_geometry(world, resources, element, Some(candidate));
        let new_obstacle = new_geometry.map(|geometry| geometry.obstacle);
        let (mut affected_lines, mut affected_nets) = incident_objects(world, element);
        for rect in [old_obstacle, new_obstacle].into_iter().flatten() {
            self.effective_routes_intersecting_rect(rect, &mut affected_lines, &mut affected_nets);
        }
        for line in &affected_lines {
            self.overlay.overridden_lines.insert(*line);
            self.overlay.lines.remove(line);
        }
        for net in &affected_nets {
            self.overlay.overridden_nets.insert(*net);
            self.overlay.nets.remove(net);
        }
        self.recompute_overlay(&affected_nets, &affected_lines, world, resources, candidate);
        self.overlay.candidate = Some(candidate);
        self.overlay.obstacle = new_obstacle;
    }

    /// Recomputes affected overlay entries in fixed order.
    fn recompute_overlay(
        &mut self,
        nets: &BTreeSet<Id<Net>>,
        lines: &BTreeSet<Id<Line>>,
        world: &World,
        resources: &Resources,
        candidate: (Id<Element>, SchematicPlacement),
    ) {
        for &net in nets {
            if world.data.nets.get(net.index()).is_none() {
                self.overlay.nets.remove(&net);
                self.overlay.overridden_nets.remove(&net);
                continue;
            }
            let polylines = {
                let avoidance = self.overlay_avoidances();
                route::route_net(world, resources, net, &avoidance, Some(candidate))
            };
            self.record(RouteOwner::Net(net));
            let entries = polylines.into_iter().map(RouteEntry::new).collect();
            self.overlay.nets.insert(net, entries);
        }
        for &line in lines {
            if world.data.lines.get(line.index()).is_none() {
                self.overlay.lines.remove(&line);
                self.overlay.overridden_lines.remove(&line);
                continue;
            }
            let points = {
                let avoidance = self.overlay_avoidances();
                route::route_line(world, resources, line, &avoidance, Some(candidate))
            };
            self.record(RouteOwner::Line(line));
            self.overlay.lines.insert(line, RouteEntry::new(points));
        }
    }

    /// Avoidance input of the base layout.
    fn base_avoidances(&self) -> Vec<AvoidRoute<'_>> {
        let mut avoidance = Vec::new();
        for (id, entries) in &self.nets {
            for entry in entries {
                if entry.points.len() >= 2 {
                    avoidance.push(AvoidRoute {
                        owner: RouteOwner::Net(*id),
                        points: &entry.points,
                    });
                }
            }
        }
        for (id, entry) in &self.lines {
            if entry.points.len() >= 2 {
                avoidance.push(AvoidRoute {
                    owner: RouteOwner::Line(*id),
                    points: &entry.points,
                });
            }
        }
        avoidance
    }

    /// Avoidance input of the merged base and overlay layout.
    fn overlay_avoidances(&self) -> Vec<AvoidRoute<'_>> {
        let mut avoidance = Vec::new();
        for (id, entries) in &self.nets {
            if self.overlay.overridden_nets.contains(id) {
                continue;
            }
            for entry in entries {
                if entry.points.len() >= 2 {
                    avoidance.push(AvoidRoute {
                        owner: RouteOwner::Net(*id),
                        points: &entry.points,
                    });
                }
            }
        }
        for (id, entries) in &self.overlay.nets {
            for entry in entries {
                if entry.points.len() >= 2 {
                    avoidance.push(AvoidRoute {
                        owner: RouteOwner::Net(*id),
                        points: &entry.points,
                    });
                }
            }
        }
        for (id, entry) in &self.lines {
            if self.overlay.overridden_lines.contains(id) {
                continue;
            }
            if entry.points.len() >= 2 {
                avoidance.push(AvoidRoute {
                    owner: RouteOwner::Line(*id),
                    points: &entry.points,
                });
            }
        }
        for (id, entry) in &self.overlay.lines {
            if entry.points.len() >= 2 {
                avoidance.push(AvoidRoute {
                    owner: RouteOwner::Line(*id),
                    points: &entry.points,
                });
            }
        }
        avoidance
    }

    /// Base routes intersecting `rect`.
    fn routes_intersecting_rect(
        &self,
        rect: Rect,
        lines: &mut BTreeSet<Id<Line>>,
        nets: &mut BTreeSet<Id<Net>>,
    ) {
        for (id, entry) in &self.lines {
            if entry.intersects_rect(rect) {
                lines.insert(*id);
            }
        }
        for (id, entries) in &self.nets {
            if entries.iter().any(|entry| entry.intersects_rect(rect)) {
                nets.insert(*id);
            }
        }
    }

    /// Merged base and overlay routes intersecting `rect`.
    fn effective_routes_intersecting_rect(
        &self,
        rect: Rect,
        lines: &mut BTreeSet<Id<Line>>,
        nets: &mut BTreeSet<Id<Net>>,
    ) {
        for (id, entry) in &self.lines {
            if self.overlay.overridden_lines.contains(id) {
                continue;
            }
            if entry.intersects_rect(rect) {
                lines.insert(*id);
            }
        }
        for (id, entry) in &self.overlay.lines {
            if entry.intersects_rect(rect) {
                lines.insert(*id);
            }
        }
        for (id, entries) in &self.nets {
            if self.overlay.overridden_nets.contains(id) {
                continue;
            }
            if entries.iter().any(|entry| entry.intersects_rect(rect)) {
                nets.insert(*id);
            }
        }
        for (id, entries) in &self.overlay.nets {
            if entries.iter().any(|entry| entry.intersects_rect(rect)) {
                nets.insert(*id);
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn empty_test_routes() -> &'static SchematicRoutes {
    static EMPTY: std::sync::OnceLock<SchematicRoutes> = std::sync::OnceLock::new();
    EMPTY.get_or_init(SchematicRoutes::new)
}

fn bounds_union(bounds: &mut Rect, other: Rect) {
    bounds.min.x = bounds.min.x.min(other.min.x);
    bounds.min.y = bounds.min.y.min(other.min.y);
    bounds.max.x = bounds.max.x.max(other.max.x);
    bounds.max.y = bounds.max.y.max(other.max.y);
}

/// Lines and nets connected to one element in the current world.
fn incident_objects(
    world: &World,
    element: Id<Element>,
) -> (BTreeSet<Id<Line>>, BTreeSet<Id<Net>>) {
    let mut lines = BTreeSet::new();
    let mut nets = BTreeSet::new();
    for (index, line) in world.data.lines.iter() {
        if line.from_port.element == element
            || line.to_port.element == element
            || line
                .waypoints
                .iter()
                .any(|waypoint| waypoint.element == element)
        {
            lines.insert(Id::new(index));
        }
    }
    for (index, net) in world.data.nets.iter() {
        if net
            .terminals
            .iter()
            .any(|terminal| terminal.element == element)
        {
            nets.insert(Id::new(index));
        }
    }
    (lines, nets)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use ccineud_common::expression::{Function, FunctionType, Inst, Type, Value};
    use ccineud_common::math::{SchematicPlacement, Transform, Vec3};
    use ccineud_common::registry::element::{ElementDef, InternalNet, PortDef};
    use ccineud_common::registry::line::{Characteristics, LineDef};
    use ccineud_common::registry::param::ParamDef;
    use ccineud_common::registry::symbol::{OneLineSymbolDef, SymbolPort, SymbolVariant};
    use ccineud_common::registry::tag::TagSet;
    use ccineud_common::registry::tile::TileRegistry;
    use ccineud_common::registry::{
        BehaviorPack, ContentHash, Registry, RegistryBuilder, RegistryId, ResourcePack,
        SCHEMA_VERSION,
    };
    use ccineud_common::world::{Element, ElementPortRef, Line, World};
    use ccineud_util::id::Id;
    use ccineud_util::math::{Rect, Vec2};
    use ccineud_util::str::Str;

    use super::geometry;
    use super::route::{self, RouteOwner, MIN_LINE_EXTENT};
    use super::SchematicRoutes;
    use crate::resources::Resources;

    fn constant(value: f64) -> Function {
        Function::new(
            FunctionType {
                formal_args: Vec::new(),
                outputs: vec![Type::F64],
            },
            vec![Inst::PushF64(value)],
        )
    }

    fn line_def() -> LineDef {
        LineDef {
            name: ccineud_common::registry::RegistryKey::from_lit("l10n.line.test"),
            desc: ccineud_common::registry::RegistryKey::from_lit("l10n.line.test.desc"),
            tags: TagSet::default(),
            params: Vec::new(),
            outputs: Vec::new(),
            characteristics: Characteristics {
                resistance: constant(0.0),
                l: constant(0.0),
                shunt_capacitance: constant(0.0),
                grounding_resistance: constant(0.0),
            },
        }
    }

    fn element_def(ports: usize, waypoints: u32, with_param: bool) -> ElementDef {
        let ports = (0..ports)
            .map(|index| PortDef {
                nets: HashSet::from([InternalNet::new(index as u16)]),
            })
            .collect();
        let params = if with_param {
            vec![ParamDef {
                name: Str::Static("p"),
                display_name: ccineud_common::registry::RegistryKey::from_lit("p"),
                typ: Type::F64,
                default: Value::F64(0.0),
                min: None,
                max: None,
                unit: None,
            }]
        } else {
            Vec::new()
        };
        ElementDef {
            bounding_box: ccineud_common::registry::element::BoundingBox {
                lower: ccineud_common::math::Vec3::new(-0.05, -0.05, -0.05),
                upper: ccineud_common::math::Vec3::new(0.05, 0.05, 0.05),
            },
            tags: TagSet::default(),
            ports,
            waypoint_count: waypoints,
            primitives: Vec::new(),
            params,
            outputs: Vec::new(),
        }
    }

    fn behavior_pack(element: ElementDef, line: Option<LineDef>) -> BehaviorPack {
        let mut elements = RegistryBuilder::new();
        elements.add("element.test", element);
        let mut lines = RegistryBuilder::new();
        if let Some(line) = line {
            lines.add("line.test", line);
        }
        BehaviorPack {
            schema: SCHEMA_VERSION,
            content_hash: ContentHash::ZERO,
            tag: Registry::default(),
            tiles: TileRegistry::default(),
            map_preset: Registry::default(),
            element_def: elements.finish().expect("the test key is unique"),
            line_def: lines.finish().expect("the test key is unique"),
        }
    }

    fn symbol_port(x: f32, y: f32, dx: f32, dy: f32) -> SymbolPort {
        SymbolPort {
            pos: Vec2::new(x, y),
            direction: Vec2::new(dx, dy),
            phase_group: 0,
            phase_group_port_priority: 0,
        }
    }

    fn simple_ports() -> Vec<SymbolPort> {
        vec![
            symbol_port(-1.0, 0.0, -1.0, 0.0),
            symbol_port(1.0, 0.0, 1.0, 0.0),
        ]
    }

    fn three_ports() -> Vec<SymbolPort> {
        vec![
            symbol_port(-1.0, 0.0, -1.0, 0.0),
            symbol_port(1.0, 0.0, 1.0, 0.0),
            symbol_port(0.0, 1.0, 0.0, 1.0),
        ]
    }

    fn symbol_pack(ports: Vec<SymbolPort>) -> ResourcePack {
        let mut symbols = RegistryBuilder::new();
        symbols.add(
            "element.test",
            OneLineSymbolDef {
                name: ccineud_common::registry::RegistryKey::from_lit("l10n.symbol.test"),
                variants: vec![SymbolVariant {
                    predicate: None,
                    shapes: Vec::new(),
                    ports,
                    bounds: Rect::from_corners(Vec2::new(-1.0, -1.0), Vec2::new(1.0, 1.0)),
                }],
            },
        );
        ResourcePack {
            l10n: Registry::default(),
            element_meta: Registry::default(),
            symbol: symbols.finish().expect("the test key is unique"),
            model: Registry::default(),
        }
    }

    fn resources_with(ports: Vec<SymbolPort>) -> Resources {
        Resources::new(symbol_pack(ports))
    }

    fn empty_resources() -> Resources {
        Resources::new(ResourcePack {
            l10n: Registry::default(),
            element_meta: Registry::default(),
            symbol: Registry::default(),
            model: Registry::default(),
        })
    }

    fn placement(x: f32, y: f32) -> SchematicPlacement {
        SchematicPlacement {
            pos: Vec2::new(x, y),
            yaw: 0.0,
        }
    }

    fn add_element(world: &mut World, at: SchematicPlacement) -> Id<Element> {
        world
            .add_element(RegistryId::new(0), Transform::at(Vec3::ZERO), at)
            .expect("the test element is valid")
    }

    fn port(element: Id<Element>, index: u16) -> ElementPortRef {
        ElementPortRef {
            element,
            port: ccineud_common::registry::element::ElementPort::new(index),
        }
    }

    fn add_line(
        world: &mut World,
        from: ElementPortRef,
        to: ElementPortRef,
        waypoints: Vec<ccineud_common::world::WaypointPortRef>,
    ) -> Id<Line> {
        world
            .add_line(RegistryId::new(0), from, to, waypoints, Vec::new())
            .expect("the test line is valid")
    }

    fn orthogonal(route: &[Vec2<f32>]) -> bool {
        route.len() >= 2
            && route.windows(2).all(|pair| {
                (pair[0].x - pair[1].x).abs() <= 1e-5 || (pair[0].y - pair[1].y).abs() <= 1e-5
            })
    }

    fn length(route: &[Vec2<f32>]) -> f32 {
        route
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).length())
            .sum()
    }

    fn nondegenerate(route: &[Vec2<f32>]) -> bool {
        route.len() >= 2
            && route
                .windows(2)
                .any(|pair| (pair[1] - pair[0]).length() > 1e-4)
            && length(route) > 1e-4
    }

    fn point_on_route(route: &[Vec2<f32>], point: Vec2<f32>) -> bool {
        route.iter().any(|candidate| {
            (candidate.x - point.x).abs() <= 1e-4 && (candidate.y - point.y).abs() <= 1e-4
        }) || route.windows(2).any(|pair| {
            let a = pair[0];
            let b = pair[1];
            let horizontal = (a.y - b.y).abs() <= 1e-5;
            let vertical = (a.x - b.x).abs() <= 1e-5;
            if horizontal {
                (point.y - a.y).abs() <= 1e-4
                    && point.x >= a.x.min(b.x) - 1e-4
                    && point.x <= a.x.max(b.x) + 1e-4
            } else if vertical {
                (point.x - a.x).abs() <= 1e-4
                    && point.y >= a.y.min(b.y) - 1e-4
                    && point.y <= a.y.max(b.y) + 1e-4
            } else {
                false
            }
        })
    }

    fn segment_enters_open_rect(a: Vec2<f32>, b: Vec2<f32>, rect: Rect) -> bool {
        let horizontal = (a.y - b.y).abs() <= 1e-5;
        let vertical = (a.x - b.x).abs() <= 1e-5;
        if horizontal {
            a.y > rect.min.y + 1e-5
                && a.y < rect.max.y - 1e-5
                && a.x.max(b.x) > rect.min.x + 1e-5
                && a.x.min(b.x) < rect.max.x - 1e-5
        } else if vertical {
            a.x > rect.min.x + 1e-5
                && a.x < rect.max.x - 1e-5
                && a.y.max(b.y) > rect.min.y + 1e-5
                && a.y.min(b.y) < rect.max.y - 1e-5
        } else {
            false
        }
    }

    #[test]
    fn routes_between_two_ports_are_orthogonal_and_avoid_another_symbol() {
        let mut world = World::new(behavior_pack(element_def(2, 0, false), Some(line_def())));
        let resources = resources_with(simple_ports());
        let left = add_element(&mut world, placement(-5.0, 0.0));
        let blocker = add_element(&mut world, placement(0.0, 0.0));
        let right = add_element(&mut world, placement(5.0, 0.0));
        let line = add_line(&mut world, port(left, 1), port(right, 0), Vec::new());
        let mut routes = SchematicRoutes::new();
        routes.refresh(&world, &resources, None);
        let route = routes.line_route(line).expect("the line has a route");
        assert!(orthogonal(route));
        assert!(nondegenerate(route));
        assert_eq!(route.first(), Some(&Vec2::new(-4.0, 0.0)));
        assert_eq!(route.last(), Some(&Vec2::new(4.0, 0.0)));
        let blocker_bounds =
            geometry::element_geometry(&world, &resources, blocker, None).expect("blocker");
        for pair in route.windows(2) {
            assert!(
                !segment_enters_open_rect(pair[0], pair[1], blocker_bounds.bounds),
                "a route segment enters the blocking symbol"
            );
        }
        assert!(
            route.iter().any(|point| point.y.abs() > 1e-4),
            "the line detours around the blocker instead of crossing it"
        );
    }

    #[test]
    fn rotated_and_zero_direction_ports_still_get_legal_exits() {
        let mut world = World::new(behavior_pack(element_def(2, 0, false), Some(line_def())));
        let resources = resources_with(vec![
            symbol_port(-1.0, 0.0, 0.0, 0.0),
            symbol_port(1.0, 0.0, 0.7, 0.7),
        ]);
        let left = add_element(
            &mut world,
            SchematicPlacement {
                pos: Vec2::new(-4.0, 0.0),
                yaw: std::f32::consts::FRAC_PI_2,
            },
        );
        let right = add_element(
            &mut world,
            SchematicPlacement {
                pos: Vec2::new(4.0, 0.0),
                yaw: 0.4,
            },
        );
        let line = add_line(&mut world, port(left, 1), port(right, 0), Vec::new());
        let mut routes = SchematicRoutes::new();
        routes.refresh(&world, &resources, None);
        let route = routes.line_route(line).expect("the line has a route");
        assert!(orthogonal(route));
        assert!(nondegenerate(route));
        let left_anchor = geometry::element_placement(&world, left, None)
            .and_then(|placement| {
                geometry::schematic_port_anchor_at(&world, &resources, port(left, 1), placement)
            })
            .expect("left anchor");
        let right_anchor = geometry::element_placement(&world, right, None)
            .and_then(|placement| {
                geometry::schematic_port_anchor_at(&world, &resources, port(right, 0), placement)
            })
            .expect("right anchor");
        assert!((route.first().unwrap().x - left_anchor.x).abs() < 1e-4);
        assert!((route.first().unwrap().y - left_anchor.y).abs() < 1e-4);
        assert!((route.last().unwrap().x - right_anchor.x).abs() < 1e-4);
        assert!((route.last().unwrap().y - right_anchor.y).abs() < 1e-4);
    }

    #[test]
    fn routing_is_deterministic_for_the_same_world() {
        let mut world = World::new(behavior_pack(element_def(2, 0, false), Some(line_def())));
        let resources = resources_with(simple_ports());
        let left = add_element(&mut world, placement(-5.0, 0.0));
        let blocker = add_element(&mut world, placement(0.0, 0.0));
        let right = add_element(&mut world, placement(5.0, 0.0));
        let _ = blocker;
        let line = add_line(&mut world, port(left, 1), port(right, 0), Vec::new());
        let mut first = SchematicRoutes::new();
        first.refresh(&world, &resources, None);
        let mut second = SchematicRoutes::new();
        second.refresh(&world, &resources, None);
        assert_eq!(first.line_route(line), second.line_route(line));
        let turn_cost = std::hint::black_box(route::TURN_COST_MAGNITUDE_FOR_TESTS);
        let cross_cost = std::hint::black_box(route::CROSS_COST_MAGNITUDE_FOR_TESTS);
        assert!(turn_cost > 0.0);
        assert!(cross_cost > 0.0);
    }

    #[test]
    fn a_three_port_net_builds_a_tree_of_branches_without_line_entries() {
        let mut world = World::new(behavior_pack(element_def(3, 0, false), Some(line_def())));
        let resources = resources_with(three_ports());
        let left = add_element(&mut world, placement(-5.0, 0.0));
        let right = add_element(&mut world, placement(5.0, 0.0));
        let top = add_element(&mut world, placement(0.0, 5.0));
        let a = port(left, 1);
        let b = port(right, 0);
        let c = port(top, 2);
        let net = world.connect(a, b).expect("first connection").net;
        world.attach_terminal(c, net).expect("third terminal");
        let mut routes = SchematicRoutes::new();
        routes.refresh(&world, &resources, None);
        assert!(routes.lines.is_empty());
        let entries = routes.net_routes(net);
        assert!(!entries.is_empty(), "the net tree has branches");
        for entry in entries {
            assert!(orthogonal(entry.points()));
            assert!(nondegenerate(entry.points()));
        }
        let anchors = [
            geometry::schematic_port_anchor_at(&world, &resources, a, placement(-5.0, 0.0))
                .unwrap(),
            geometry::schematic_port_anchor_at(&world, &resources, b, placement(5.0, 0.0)).unwrap(),
            geometry::schematic_port_anchor_at(&world, &resources, c, placement(0.0, 5.0)).unwrap(),
        ];
        let all: Vec<Vec2<f32>> = entries
            .iter()
            .flat_map(|entry| entry.points().iter().copied())
            .collect();
        for anchor in anchors {
            assert!(
                point_on_route(&all, anchor),
                "every resolvable port is connected into the tree"
            );
        }
    }

    #[test]
    fn a_line_passes_its_waypoint_and_other_lines_do_not_enter_that_symbol() {
        let mut world = World::new(behavior_pack(element_def(2, 1, false), Some(line_def())));
        let resources = resources_with(simple_ports());
        let left = add_element(&mut world, placement(-5.0, 0.0));
        let waypoint = add_element(&mut world, placement(0.0, 0.0));
        let right = add_element(&mut world, placement(5.0, 0.0));
        let via = ccineud_common::world::WaypointPortRef {
            element: waypoint,
            waypoint: 0,
        };
        let through = add_line(&mut world, port(left, 1), port(right, 0), vec![via]);
        let other = add_line(&mut world, port(left, 1), port(right, 0), Vec::new());
        let mut routes = SchematicRoutes::new();
        routes.refresh(&world, &resources, None);
        let through_route = routes.line_route(through).expect("waypoint line");
        assert!(orthogonal(through_route));
        assert!(point_on_route(through_route, Vec2::new(0.0, 0.0)));
        let other_route = routes.line_route(other).expect("other line");
        assert!(orthogonal(other_route));
        let waypoint_bounds =
            geometry::element_geometry(&world, &resources, waypoint, None).expect("waypoint");
        for pair in other_route.windows(2) {
            assert!(
                !segment_enters_open_rect(pair[0], pair[1], waypoint_bounds.bounds),
                "an unrelated line enters the waypoint symbol"
            );
        }
    }

    #[test]
    fn coincident_line_endpoints_each_get_their_own_non_degenerate_loop() {
        let mut world = World::new(behavior_pack(element_def(2, 0, false), Some(line_def())));
        let resources = resources_with(simple_ports());
        let first = add_element(&mut world, placement(0.0, 0.0));
        let second = add_element(&mut world, placement(0.0, 0.0));
        let one = add_line(&mut world, port(first, 0), port(second, 0), Vec::new());
        let two = add_line(&mut world, port(first, 0), port(second, 0), Vec::new());
        let mut routes = SchematicRoutes::new();
        routes.refresh(&world, &resources, None);
        for line in [one, two] {
            let route = routes.line_route(line).expect("every line keeps an entry");
            assert!(orthogonal(route));
            assert!(nondegenerate(route));
            assert_eq!(route.first(), route.last());
            assert!(
                route
                    .windows(2)
                    .map(|pair| (pair[1] - pair[0]).length())
                    .fold(0.0, f32::max)
                    >= MIN_LINE_EXTENT - 1e-4,
                "a coincident-endpoint loop reaches the minimum visible extent"
            );
        }
    }

    #[test]
    fn a_chord_shorter_than_the_visible_extent_is_detoured_or_looped() {
        let mut world = World::new(behavior_pack(element_def(2, 0, false), Some(line_def())));
        let resources = resources_with(simple_ports());
        let first = add_element(&mut world, placement(0.0, 0.0));
        let second = add_element(&mut world, placement(2.1, 0.0));
        let line = add_line(&mut world, port(first, 1), port(second, 0), Vec::new());
        let mut routes = SchematicRoutes::new();
        routes.refresh(&world, &resources, None);
        let route = routes.line_route(line).expect("every line keeps an entry");
        assert!(orthogonal(route));
        assert!(nondegenerate(route));
        assert!(
            route
                .windows(2)
                .map(|pair| (pair[1] - pair[0]).length())
                .fold(0.0, f32::max)
                >= MIN_LINE_EXTENT - 1e-4
        );
    }

    #[test]
    fn missing_symbols_still_give_lines_a_route_but_nets_skip_unresolvable_ports() {
        let mut world = World::new(behavior_pack(element_def(2, 0, false), Some(line_def())));
        let resources = empty_resources();
        let left = add_element(&mut world, placement(-3.0, 0.0));
        let right = add_element(&mut world, placement(3.0, 0.0));
        let line = add_line(&mut world, port(left, 1), port(right, 0), Vec::new());
        let net = world
            .connect(port(left, 0), port(right, 1))
            .expect("net connection")
            .net;
        let mut routes = SchematicRoutes::new();
        routes.refresh(&world, &resources, None);
        let route = routes.line_route(line).expect("fallback route");
        assert!(orthogonal(route));
        assert!(nondegenerate(route));
        assert!(routes.net_routes(net).is_empty());
    }

    #[test]
    fn an_unchanged_refresh_runs_no_pathfinding() {
        let mut world = World::new(behavior_pack(element_def(2, 0, false), Some(line_def())));
        let resources = resources_with(simple_ports());
        let left = add_element(&mut world, placement(-5.0, 0.0));
        let right = add_element(&mut world, placement(5.0, 0.0));
        let line = add_line(&mut world, port(left, 1), port(right, 0), Vec::new());
        let mut routes = SchematicRoutes::new();
        routes.refresh(&world, &resources, None);
        assert_eq!(routes.routed, vec![RouteOwner::Line(line)]);
        routes.routed.clear();
        routes.refresh(&world, &resources, None);
        assert!(routes.routed.is_empty());
    }

    #[test]
    fn moving_an_element_only_reroutes_its_lines_and_unrelated_routes_stay_identical() {
        let mut world = World::new(behavior_pack(element_def(2, 0, false), Some(line_def())));
        let resources = resources_with(simple_ports());
        let a = add_element(&mut world, placement(-8.0, 0.0));
        let b = add_element(&mut world, placement(-2.0, 0.0));
        let c = add_element(&mut world, placement(2.0, 0.0));
        let d = add_element(&mut world, placement(8.0, 0.0));
        let first = add_line(&mut world, port(a, 1), port(b, 0), Vec::new());
        let second = add_line(&mut world, port(c, 1), port(d, 0), Vec::new());
        let mut routes = SchematicRoutes::new();
        routes.refresh(&world, &resources, None);
        let second_before = routes.line_route(second).expect("second").to_vec();
        let first_before = routes.line_route(first).expect("first").to_vec();
        world
            .set_element_schematic(a, placement(-8.0, 2.0))
            .expect("move element");
        routes.element_changed(a);
        routes.refresh(&world, &resources, None);
        assert_eq!(routes.routed, vec![RouteOwner::Line(first)]);
        assert_eq!(routes.line_route(second), Some(second_before.as_slice()));
        assert_ne!(routes.line_route(first), Some(first_before.as_slice()));
    }

    #[test]
    fn a_net_port_change_only_reroutes_that_net() {
        let mut world = World::new(behavior_pack(element_def(2, 0, false), Some(line_def())));
        let resources = resources_with(simple_ports());
        let a = add_element(&mut world, placement(-8.0, 0.0));
        let b = add_element(&mut world, placement(-2.0, 0.0));
        let c = add_element(&mut world, placement(2.0, 6.0));
        let d = add_element(&mut world, placement(8.0, 6.0));
        let e = add_element(&mut world, placement(8.0, 10.0));
        let line = add_line(&mut world, port(a, 1), port(b, 0), Vec::new());
        let net = world
            .connect(port(c, 1), port(d, 0))
            .expect("net connection")
            .net;
        let mut routes = SchematicRoutes::new();
        routes.refresh(&world, &resources, None);
        let line_before = routes.line_route(line).expect("line").to_vec();
        world
            .attach_terminal(port(e, 0), net)
            .expect("attach third terminal");
        routes.net_changed(net);
        routes.refresh(&world, &resources, None);
        assert_eq!(routes.routed, vec![RouteOwner::Net(net)]);
        assert_eq!(routes.line_route(line), Some(line_before.as_slice()));
    }

    #[test]
    fn line_addition_and_endpoint_changes_only_reroute_that_line() {
        let mut world = World::new(behavior_pack(element_def(2, 0, false), Some(line_def())));
        let resources = resources_with(simple_ports());
        let a = add_element(&mut world, placement(-8.0, 0.0));
        let b = add_element(&mut world, placement(-2.0, 0.0));
        let c = add_element(&mut world, placement(2.0, 0.0));
        let d = add_element(&mut world, placement(8.0, 0.0));
        let existing = add_line(&mut world, port(a, 1), port(b, 0), Vec::new());
        let mut routes = SchematicRoutes::new();
        routes.refresh(&world, &resources, None);
        let existing_before = routes.line_route(existing).expect("existing").to_vec();
        let added = add_line(&mut world, port(c, 1), port(d, 0), Vec::new());
        routes.line_changed(added);
        routes.refresh(&world, &resources, None);
        assert_eq!(routes.routed, vec![RouteOwner::Line(added)]);
        assert_eq!(
            routes.line_route(existing),
            Some(existing_before.as_slice())
        );
        world
            .attach_line_start(added, port(c, 0))
            .expect("move endpoint");
        routes.line_changed(added);
        routes.refresh(&world, &resources, None);
        assert_eq!(routes.routed, vec![RouteOwner::Line(added)]);
        assert_eq!(
            routes.line_route(existing),
            Some(existing_before.as_slice())
        );
    }

    #[test]
    fn a_changed_parameter_with_identical_geometry_does_not_reroute() {
        let mut world = World::new(behavior_pack(element_def(2, 0, true), Some(line_def())));
        let resources = resources_with(simple_ports());
        let a = add_element(&mut world, placement(-5.0, 0.0));
        let b = add_element(&mut world, placement(5.0, 0.0));
        let line = add_line(&mut world, port(a, 1), port(b, 0), Vec::new());
        let mut routes = SchematicRoutes::new();
        routes.refresh(&world, &resources, None);
        let before = routes.line_route(line).expect("line").to_vec();
        world
            .set_element_param_at(a, 0, Value::F64(1.0))
            .expect("set param");
        routes.element_changed(a);
        routes.refresh(&world, &resources, None);
        assert!(routes.routed.is_empty());
        assert_eq!(routes.line_route(line), Some(before.as_slice()));
    }

    #[test]
    fn name_simulation_and_noop_updates_do_not_reroute() {
        let mut world = World::new(behavior_pack(element_def(2, 0, false), Some(line_def())));
        let resources = resources_with(simple_ports());
        let a = add_element(&mut world, placement(-5.0, 0.0));
        let b = add_element(&mut world, placement(5.0, 0.0));
        let line = add_line(&mut world, port(a, 1), port(b, 0), Vec::new());
        let mut routes = SchematicRoutes::new();
        routes.refresh(&world, &resources, None);
        routes.routed.clear();
        world
            .set_element_name(a, Str::Static("renamed"))
            .expect("rename");
        world.data.sim.time = 12.0;
        routes.refresh(&world, &resources, None);
        assert!(routes.routed.is_empty());
        assert!(routes.line_route(line).is_some());
    }

    #[test]
    fn deleting_a_line_removes_its_route_before_the_next_refresh_and_slots_do_not_reuse_it() {
        let mut world = World::new(behavior_pack(element_def(2, 0, false), Some(line_def())));
        let resources = resources_with(simple_ports());
        let a = add_element(&mut world, placement(-8.0, 0.0));
        let b = add_element(&mut world, placement(-2.0, 0.0));
        let c = add_element(&mut world, placement(2.0, 0.0));
        let d = add_element(&mut world, placement(8.0, 0.0));
        let old = add_line(&mut world, port(a, 1), port(b, 0), Vec::new());
        let mut routes = SchematicRoutes::new();
        routes.refresh(&world, &resources, None);
        routes.line_removed(old);
        assert!(routes.line_route(old).is_none());
        world.remove_line(old).expect("remove old line");
        let new = add_line(&mut world, port(c, 1), port(d, 0), Vec::new());
        assert_eq!(old, new, "the arena reuses the freed slot");
        routes.line_changed(new);
        routes.refresh(&world, &resources, None);
        let route = routes.line_route(new).expect("new route");
        assert!(nondegenerate(route));
        assert_eq!(route.first(), Some(&Vec2::new(3.0, 0.0)));
        assert_eq!(route.last(), Some(&Vec2::new(7.0, 0.0)));
    }

    #[test]
    fn replacing_the_resource_pack_rebuilds_every_entry() {
        let mut world = World::new(behavior_pack(element_def(2, 0, false), Some(line_def())));
        let pack = symbol_pack(simple_ports());
        let mut resources = Resources::new(pack.clone());
        let a = add_element(&mut world, placement(-5.0, 0.0));
        let b = add_element(&mut world, placement(5.0, 0.0));
        let line = add_line(&mut world, port(a, 1), port(b, 0), Vec::new());
        let mut routes = SchematicRoutes::new();
        routes.refresh(&world, &resources, None);
        routes.routed.clear();
        resources.replace(pack);
        routes.refresh(&world, &resources, None);
        assert_eq!(routes.routed, vec![RouteOwner::Line(line)]);
        assert!(nondegenerate(routes.line_route(line).expect("line")));
    }

    #[test]
    fn the_drag_overlay_only_holds_affected_entries_and_discarding_restores_the_base() {
        let mut world = World::new(behavior_pack(element_def(2, 0, false), Some(line_def())));
        let resources = resources_with(simple_ports());
        let a = add_element(&mut world, placement(-5.0, 0.0));
        let b = add_element(&mut world, placement(5.0, 0.0));
        let c = add_element(&mut world, placement(-5.0, 5.0));
        let d = add_element(&mut world, placement(5.0, 5.0));
        let moved = add_line(&mut world, port(a, 1), port(b, 0), Vec::new());
        let other = add_line(&mut world, port(c, 1), port(d, 0), Vec::new());
        let mut routes = SchematicRoutes::new();
        routes.refresh(&world, &resources, None);
        let moved_before = routes.line_route(moved).expect("moved").to_vec();
        let other_before = routes.line_route(other).expect("other").to_vec();
        routes.routed.clear();
        let candidate = (b, placement(5.0, 2.0));
        routes.refresh(&world, &resources, Some(candidate));
        assert_eq!(routes.routed, vec![RouteOwner::Line(moved)]);
        assert_ne!(
            routes.line_route(moved),
            Some(moved_before.as_slice()),
            "the connected line follows the preview placement"
        );
        assert_eq!(
            routes.line_route(other),
            Some(other_before.as_slice()),
            "an unrelated line is not rerouted"
        );
        assert_eq!(
            routes
                .overlay
                .lines
                .keys()
                .copied()
                .collect::<Vec<Id<Line>>>(),
            vec![moved]
        );
        assert_eq!(
            world.data.elements.get(b.index()).unwrap().schematic,
            placement(5.0, 0.0),
            "the preview does not edit the authoritative world"
        );
        routes.refresh(&world, &resources, None);
        assert!(routes.overlay.lines.is_empty());
        assert_eq!(routes.line_route(moved), Some(moved_before.as_slice()));
        assert_eq!(routes.line_route(other), Some(other_before.as_slice()));
    }

    #[test]
    fn a_move_that_makes_endpoints_coincide_keeps_both_lines_non_degenerate() {
        let mut world = World::new(behavior_pack(element_def(2, 0, false), Some(line_def())));
        let resources = resources_with(simple_ports());
        let a = add_element(&mut world, placement(0.0, 0.0));
        let b = add_element(&mut world, placement(5.0, 0.0));
        let c = add_element(&mut world, placement(10.0, 0.0));
        let first = add_line(&mut world, port(a, 1), port(b, 0), Vec::new());
        let second = add_line(&mut world, port(a, 1), port(c, 0), Vec::new());
        let mut routes = SchematicRoutes::new();
        routes.refresh(&world, &resources, None);
        world
            .set_element_schematic(c, placement(2.0, 0.0))
            .expect("move c");
        routes.element_changed(c);
        routes.refresh(&world, &resources, None);
        for line in [first, second] {
            let route = routes.line_route(line).expect("line keeps its entry");
            assert!(orthogonal(route));
            assert!(nondegenerate(route));
        }
    }

    #[test]
    fn non_finite_placements_still_leave_lines_non_degenerate() {
        let mut world = World::new(behavior_pack(element_def(2, 0, false), Some(line_def())));
        let resources = resources_with(simple_ports());
        let a = add_element(
            &mut world,
            SchematicPlacement {
                pos: Vec2::new(f32::NAN, 0.0),
                yaw: 0.0,
            },
        );
        let b = add_element(
            &mut world,
            SchematicPlacement {
                pos: Vec2::new(f32::INFINITY, 0.0),
                yaw: f32::NAN,
            },
        );
        let line = add_line(&mut world, port(a, 0), port(b, 0), Vec::new());
        let mut routes = SchematicRoutes::new();
        routes.refresh(&world, &resources, None);
        let route = routes.line_route(line).expect("every line keeps an entry");
        assert!(orthogonal(route));
        assert!(nondegenerate(route));
    }

    #[test]
    fn a_net_skips_ports_covered_by_another_symbol() {
        let mut world = World::new(behavior_pack(element_def(2, 0, false), Some(line_def())));
        let resources = resources_with(simple_ports());
        let a = add_element(&mut world, placement(0.0, 0.0));
        let b = add_element(&mut world, placement(0.0, 0.0));
        let net = world
            .connect(port(a, 0), port(b, 0))
            .expect("net connection")
            .net;
        let mut routes = SchematicRoutes::new();
        routes.refresh(&world, &resources, None);
        assert!(
            routes.net_routes(net).is_empty(),
            "ports buried in another symbol's obstacle are not put into the tree"
        );
    }
}
