//! Client-side geometry resolution: anchors, line routes and tile/world
//! conversion.
//!
//! Model art and its port anchors live in the client's global resource pack, not
//! in the world. Render resolves an element's route through the model registered
//! under the element definition's stable key; the server never touches this data
//! and cannot derive electrical length from it.

use crate::math::{Vec2, Vec3};
use crate::registry::ResourcePack;
use crate::world::terrain::{Terrain, TilePos};
use crate::world::{ElementPortRef, Line, WaypointPortRef, World};
use ccineud_util::id::Id;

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
/// registered under the element definition's stable key.
pub fn element_port_anchor(
    world: &World,
    resources: &ResourcePack,
    terminal: ElementPortRef,
) -> Option<PortAnchor> {
    let _ = (world, resources, terminal);
    todo!("resolve the element's model anchor through the element transform")
}

/// Resolves one side of an element waypoint into world space using the model
/// registered under the element definition's stable key.
pub fn element_waypoint_anchor(
    world: &World,
    resources: &ResourcePack,
    waypoint: WaypointPortRef,
    side: WaypointSide,
) -> Option<PortAnchor> {
    let _ = (world, resources, waypoint, side);
    todo!("resolve the element's waypoint anchor through the element transform")
}

/// Builds the world-space polyline of one line.
///
/// The route runs from the first endpoint through every waypoint's input/output
/// anchor to the second endpoint. A line without waypoints is a straight segment.
pub fn line_route(
    world: &World,
    resources: &ResourcePack,
    line: Id<Line>,
) -> Option<Vec<Vec3<f32>>> {
    let _ = (world, resources, line);
    todo!("build the line polyline from port and waypoint anchors")
}

/// Length of one line in metres, computed from its world-space route.
pub fn line_length_m(world: &World, resources: &ResourcePack, line: Id<Line>) -> Option<f64> {
    let route = line_route(world, resources, line)?;
    let mut length = 0.0f64;
    for pair in route.windows(2) {
        let dx = f64::from(pair[1].x - pair[0].x);
        let dy = f64::from(pair[1].y - pair[0].y);
        let dz = f64::from(pair[1].z - pair[0].z);
        length += (dx * dx + dy * dy + dz * dz).sqrt();
    }
    Some(length)
}

/// World position of the centre of one tile.
pub fn tile_center_world(terrain: &Terrain, pos: TilePos) -> Vec2<f32> {
    let _ = (terrain, pos);
    todo!("convert a tile coordinate to a world position")
}

/// Tile containing one world position.
pub fn world_to_tile(terrain: &Terrain, pos: Vec2<f32>) -> TilePos {
    let _ = (terrain, pos);
    todo!("convert a world position to a tile coordinate")
}
