//! Line geometry shared by `ccineud-main` and `ccineud-render`.
//!
//! A route is a sequence of anchors from end `a` to end `b`. Each anchor is
//! either a waypoint or an overhead-line anchor on a structure element. This
//! module only does geometry: rotation of local anchors, polyline length and
//! the 3D points the renderer draws sagging curves between. Grouping keys are
//! built by the model from these primitives.

use crate::registry::geometry::{GeoPos, GeoPos3, TileRect};
use crate::registry::TILE_METERS;

/// A point on a route with the height above ground it sits at.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RoutePoint {
    /// Planar position in meters.
    pub pos: GeoPos,
    /// Height above ground in meters.
    pub height: f32,
}

impl RoutePoint {
    /// Builds a route point.
    pub const fn new(x: f64, y: f64, height: f32) -> RoutePoint {
        RoutePoint {
            pos: GeoPos::new(x, y),
            height,
        }
    }
}

/// Rotates a local, unrotated offset by a quarter-turn count (`0..=3`).
///
/// Rotation is stored as `u8` on the wire and in the model; the first version
/// encodes 0/90/180/270 degrees as the quarter-turn index 0/1/2/3 because the
/// degree values do not fit `u8`.
pub fn rotate_offset(offset: GeoPos, rotation: u8) -> GeoPos {
    match rotation % 4 {
        1 => GeoPos::new(-offset.y, offset.x),
        2 => GeoPos::new(-offset.x, -offset.y),
        3 => GeoPos::new(offset.y, -offset.x),
        _ => offset,
    }
}

/// Resolves a route anchor: element footprint center, rotated local offset and
/// the anchor's own height.
pub fn route_point(center: GeoPos, offset: GeoPos, height: f32, rotation: u8) -> RoutePoint {
    let rotated = rotate_offset(offset, rotation);
    RoutePoint::new(center.x + rotated.x, center.y + rotated.y, height)
}

/// Resolves a map port anchor: footprint center plus the rotated local x/y,
/// with the local z as height above ground (terrain elevation is added by the
/// renderer, never here).
pub fn resolve_anchor(rect: TileRect, rotation: u8, local: GeoPos3) -> GeoPos3 {
    let center = rect.center_meters();
    let rotated = rotate_offset(GeoPos::new(local.x, local.y), rotation);
    GeoPos3::new(center.x + rotated.x, center.y + rotated.y, local.z)
}

/// Center of an element footprint in meters.
pub fn footprint_center(rect: TileRect) -> GeoPos {
    rect.center_meters()
}

/// The planar distance between two points in kilometers.
pub fn distance_km(a: GeoPos, b: GeoPos) -> f64 {
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    (dx * dx + dy * dy).sqrt() / 1000.0
}

/// The planar length of a polyline in kilometers. Heights do not contribute to
/// the electrical length.
pub fn polyline_km(points: &[RoutePoint]) -> f64 {
    let mut total = 0.0;
    for pair in points.windows(2) {
        total += distance_km(pair[0].pos, pair[1].pos);
    }
    total
}

/// The planar length of a polyline in tiles (used for rendering LOD).
pub fn polyline_tiles(points: &[RoutePoint]) -> f64 {
    let mut total = 0.0;
    for pair in points.windows(2) {
        let dx = pair[0].pos.x - pair[1].pos.x;
        let dy = pair[0].pos.y - pair[1].pos.y;
        total += (dx * dx + dy * dy).sqrt() / TILE_METERS;
    }
    total
}

/// Builds the full route polyline from the two pin anchors and the interior
/// route anchors.
pub fn route_polyline(start: RoutePoint, interior: &[RoutePoint], end: RoutePoint) -> Vec<RoutePoint> {
    let mut points = Vec::with_capacity(interior.len() + 2);
    points.push(start);
    points.extend_from_slice(interior);
    points.push(end);
    points
}

/// Endpoint of a pin: its map anchor when it has one, otherwise the center of
/// its owning element at ground level (taps have no map anchor).
pub fn pin_endpoint(map: Option<GeoPos3>, owner_center: GeoPos) -> RoutePoint {
    match map {
        Some(pos) => RoutePoint::new(pos.x, pos.y, pos.z as f32),
        None => RoutePoint::new(owner_center.x, owner_center.y, 0.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_is_quarter_turns() {
        let p = GeoPos::new(4.0, 0.0);
        assert_eq!(rotate_offset(p, 0), GeoPos::new(4.0, 0.0));
        assert_eq!(rotate_offset(p, 1), GeoPos::new(0.0, 4.0));
        assert_eq!(rotate_offset(p, 2), GeoPos::new(-4.0, 0.0));
        assert_eq!(rotate_offset(p, 3), GeoPos::new(0.0, -4.0));
    }

    #[test]
    fn length_ignores_height() {
        let a = RoutePoint::new(0.0, 0.0, 30.0);
        let b = RoutePoint::new(1000.0, 0.0, 30.0);
        assert!((polyline_km(&[a, b]) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn anchors_resolve_from_the_footprint_center() {
        let rect = TileRect::new(10, 10, 2, 2);
        // 2×2 tiles = 32 m wide, center at (10*16+16, 10*16+16) = (176, 176).
        let anchor = resolve_anchor(rect, 1, GeoPos3::new(8.0, 0.0, 5.0));
        assert!((anchor.x - 176.0).abs() < 1e-9);
        assert!((anchor.y - 184.0).abs() < 1e-9);
        assert!((anchor.z - 5.0).abs() < 1e-9);
    }
}
