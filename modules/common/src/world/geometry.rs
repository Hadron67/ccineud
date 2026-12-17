//! Geometry resolution: client-side anchors and routes, and the server-side
//! line length.
//!
//! Model art and its port anchors live in the client's global resource pack, not
//! in the world. Render resolves an element's route through the model reference
//! and compatibility result stored in the owning document's
//! [`ResourceBindings`]. The server derives the electrical length from the
//! element transforms instead; [`line_length_m`] is that
//! server-side path and reads the behavior pack only to validate the line's
//! endpoint and waypoint contract.

use crate::math::{Transform, Vec3};
use crate::registry::bindings::ResourceBindings;
use crate::registry::model::{Model3DDef, ModelPort};
use crate::registry::{BehaviorPack, ResourcePack};
use crate::world::terrain::{Terrain, TilePos};
use crate::world::{Element, ElementPortRef, Line, WaypointPortRef, World};
use ccineud_util::id::Id;
use ccineud_util::math::Vec2;

/// One resolved attachment point in world space.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PortAnchor {
    /// World position in metres.
    pub pos: Vec3<f32>,
    /// Unit outward normal.
    pub normal: Vec3<f32>,
    /// Preferred conductor direction; zero means unconstrained.
    pub direction: Vec3<f32>,
}

/// Which side of an element waypoint a line uses.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum WaypointSide {
    /// Line entering the waypoint.
    In,
    /// Line leaving the waypoint.
    Out,
}

/// Resolves one external port of an element into world space using the model
/// reference and compatibility result of the document's [`ResourceBindings`].
pub fn element_port_anchor(
    world: &World,
    bindings: &ResourceBindings,
    resources: &ResourcePack,
    terminal: ElementPortRef,
) -> Option<PortAnchor> {
    let element = world.data.elements.get(terminal.element.index())?;
    let definition = world.behavior_pack().element_def.get(element.proto)?;
    if usize::from(terminal.port.index()) >= definition.ports.len() {
        return None;
    }
    let (transform, model) = element_model(world, bindings, resources, terminal.element)?;
    let port = model.external_port(usize::from(terminal.port.index()))?;
    Some(transform_anchor(transform, port))
}

/// Resolves one side of an element waypoint into world space using the model
/// reference and compatibility result of the document's [`ResourceBindings`].
pub fn element_waypoint_anchor(
    world: &World,
    bindings: &ResourceBindings,
    resources: &ResourcePack,
    waypoint: WaypointPortRef,
    side: WaypointSide,
) -> Option<PortAnchor> {
    let element = world.data.elements.get(waypoint.element.index())?;
    let definition = world.behavior_pack().element_def.get(element.proto)?;
    if waypoint.waypoint >= definition.waypoint_count {
        return None;
    }
    let (transform, model) = element_model(world, bindings, resources, waypoint.element)?;
    let (input, output) = model.waypoint_ports(waypoint.waypoint as usize)?;
    let port = match side {
        WaypointSide::In => input,
        WaypointSide::Out => output,
    };
    Some(transform_anchor(transform, port))
}

/// Builds the world-space polyline of one line.
///
/// The route runs from the first endpoint through every waypoint's input/output
/// anchor to the second endpoint. A line without waypoints is a straight segment.
pub fn line_route(
    world: &World,
    bindings: &ResourceBindings,
    resources: &ResourcePack,
    line: Id<Line>,
) -> Option<Vec<Vec3<f32>>> {
    let instance = world.data.lines.get(line.index())?;
    let mut route = Vec::with_capacity(instance.waypoints.len() * 2 + 2);
    route.push(element_port_anchor(world, bindings, resources, instance.from_port)?.pos);
    for waypoint in &instance.waypoints {
        route.push(
            element_waypoint_anchor(world, bindings, resources, *waypoint, WaypointSide::In)?.pos,
        );
        route.push(
            element_waypoint_anchor(world, bindings, resources, *waypoint, WaypointSide::Out)?.pos,
        );
    }
    route.push(element_port_anchor(world, bindings, resources, instance.to_port)?.pos);
    Some(route)
}

/// Length of one line in metres, computed from the element transforms.
///
/// This is the server-side path: it uses the behavior pack to check the line's
/// endpoints and waypoints, and the world transforms for the polyline. It never
/// reads a [`ResourcePack`].
///
/// The behavior pack carries no anchor offsets, so the first-version rule is
/// deliberately coarse: every endpoint and waypoint contributes the ground
/// projection of its element's [`Transform::pos`], and the length is the sum of
/// the 3D distances of that polyline. A line without waypoints is one segment;
/// a degenerate route yields `0.0`; an unresolved endpoint or waypoint yields
/// `None`. The client keeps [`line_route`] for rendering the resource-pack
/// anchors, so the visual route and the electrical length may differ until
/// anchor offsets are added to the behavior pack (which changes the content
/// hash).
pub fn line_length_m(world: &World, pack: &BehaviorPack, line: Id<Line>) -> Option<f64> {
    let instance = world.data.lines.get(line.index())?;
    if instance.from_port.element == instance.to_port.element {
        return None;
    }
    let mut points = Vec::with_capacity(instance.waypoints.len() + 2);
    points.push(port_ground_position(world, pack, instance.from_port)?);
    for waypoint in &instance.waypoints {
        points.push(waypoint_ground_position(world, pack, *waypoint)?);
    }
    points.push(port_ground_position(world, pack, instance.to_port)?);

    let mut length = 0.0f64;
    for pair in points.windows(2) {
        length += f64::from((pair[1] - pair[0]).length());
    }
    Some(length)
}

/// World position of the centre of one tile.
pub fn tile_center_world(terrain: &Terrain, pos: TilePos) -> Vec2<f32> {
    let tile_size = terrain.tile_size_m;
    let half = tile_size * 0.5;
    Vec2::new(
        pos.x as f32 * tile_size + half,
        pos.y as f32 * tile_size + half,
    )
}

/// Tile containing one world position.
pub fn world_to_tile(terrain: &Terrain, pos: Vec2<f32>) -> TilePos {
    Vec2::new(
        (pos.x / terrain.tile_size_m).floor() as i32,
        (pos.y / terrain.tile_size_m).floor() as i32,
    )
}

/// World transform and resource model of one element.
fn element_model<'a>(
    world: &World,
    bindings: &ResourceBindings,
    resources: &'a ResourcePack,
    element: Id<Element>,
) -> Option<(Transform, &'a Model3DDef)> {
    let instance = world.data.elements.get(element.index())?;
    let binding = bindings.element(instance.proto)?;
    if binding.model_error.is_some() {
        return None;
    }
    let model = resources.model.get(binding.model?)?;
    Some((instance.transform, model))
}

/// Maps a model-local attachment point through the element transform.
fn transform_anchor(transform: Transform, port: &ModelPort) -> PortAnchor {
    PortAnchor {
        pos: transform_point(transform, port.position),
        normal: transform_direction(transform, port.normal).normalize_or_zero(),
        direction: transform_direction(transform, port.direction).normalize_or_zero(),
    }
}

/// Scales, rotates around `+z` and translates one model-local point.
fn transform_point(transform: Transform, point: Vec3<f32>) -> Vec3<f32> {
    let (sin, cos) = transform.yaw.sin_cos();
    let scaled = point.scale(transform.scale);
    Vec3::new(
        transform.pos.x + scaled.x * cos - scaled.y * sin,
        transform.pos.y + scaled.x * sin + scaled.y * cos,
        transform.pos.z + scaled.z,
    )
}

/// Rotates one model-local direction around `+z` without scaling it.
fn transform_direction(transform: Transform, direction: Vec3<f32>) -> Vec3<f32> {
    let (sin, cos) = transform.yaw.sin_cos();
    Vec3::new(
        direction.x * cos - direction.y * sin,
        direction.x * sin + direction.y * cos,
        direction.z,
    )
}

/// Ground projection of one element's world position.
fn element_ground_position(world: &World, element: Id<Element>) -> Option<Vec3<f32>> {
    let instance = world.data.elements.get(element.index())?;
    let pos = instance.transform.pos;
    Some(Vec3::new(pos.x, pos.y, 0.0))
}

/// Ground projection of one element port's position, after checking the port
/// index against the definition.
fn port_ground_position(
    world: &World,
    pack: &BehaviorPack,
    terminal: ElementPortRef,
) -> Option<Vec3<f32>> {
    let instance = world.data.elements.get(terminal.element.index())?;
    let definition = pack.element_def.get(instance.proto)?;
    if usize::from(terminal.port.index()) >= definition.ports.len() {
        return None;
    }
    element_ground_position(world, terminal.element)
}

/// Ground projection of one element waypoint's position, after checking the
/// waypoint index against the definition.
fn waypoint_ground_position(
    world: &World,
    pack: &BehaviorPack,
    waypoint: WaypointPortRef,
) -> Option<Vec3<f32>> {
    let instance = world.data.elements.get(waypoint.element.index())?;
    let definition = pack.element_def.get(instance.proto)?;
    if waypoint.waypoint >= definition.waypoint_count {
        return None;
    }
    element_ground_position(world, waypoint.element)
}
