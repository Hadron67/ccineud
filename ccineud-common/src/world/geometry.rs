//! Geometry resolution: client-side anchors and routes, and the server-side
//! line length.
//!
//! Model art and its port anchors live in the client's global resource pack, not
//! in the world. Render resolves an element's route through the model registered
//! under the element definition's stable key. The server derives the electrical
//! length from the element transforms instead; [`line_length_m`] is that
//! server-side path and reads the behavior pack only to validate the line's
//! endpoint and waypoint contract.

use crate::math::{Vec2, Vec3};
use crate::registry::{BehaviorPack, ResourcePack};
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
    let _ = (world, pack, line);
    todo!("build the transform polyline and validate the line's endpoint contract")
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
