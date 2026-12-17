//! Pure single-constraint routing on a compressed orthogonal grid.
//!
//! The router takes the authoritative world, the client resource pack, the
//! already routed other objects as avoidance input and an optional candidate
//! placement of one dragged element. It never mutates the world or any cache:
//! [`route_line`] returns one non-degenerate polyline for a line and
//! [`route_net`] returns the branches of a net tree. All searches are iterative.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use ccineud_common::math::SchematicPlacement;
use ccineud_common::registry::bindings::ResourceBindings;
use ccineud_common::world::{Element, ElementPortRef, Net, WaypointPortRef, World};
use ccineud_util::id::Id;
use ccineud_util::math::{Rect, Vec2};

use super::geometry::{
    self, boundary_point_towards, clip_to_rect_edge, ElementGeometry, PortGeometry,
};
use super::merge::{MergeView, SegmentKey};
use crate::resources::Resources;

/// Minimum visible extent of a line route, in schematic metres.
pub(crate) const MIN_LINE_EXTENT: f32 = 0.25;

/// Tolerance of coordinate and length comparisons, in schematic metres.
const EPS: f32 = 1e-5;

/// Spacing of the parallel routing tracks around every input coordinate.
const TRACK_SPACING: f32 = 0.35;

/// Margin outside the outermost input coordinate, guaranteeing a detour path.
const OUTER_MARGIN: f32 = 2.0;

/// Cost of one turn, in metres.
const TURN_COST: f32 = 0.8;

/// Cost of one crossing with another object's route, in metres.
const CROSS_COST: f32 = 4.0;

/// Cost per metre of a collinear overlap allowed between same-port routes.
const OVERLAP_COST: f32 = 4.0;

/// Cost of running parallel and closer than [`NEAR_DISTANCE`] to another route.
const NEAR_COST: f32 = 1.0;

/// Distance below which parallel routes count as too close, in schematic metres.
const NEAR_DISTANCE: f32 = 0.2;

/// Cost per metre of routed length.
const LENGTH_COST: f32 = 1.0;

/// Turn cost exposed to the routing tests to pin its magnitude.
#[cfg(test)]
pub(crate) const TURN_COST_MAGNITUDE_FOR_TESTS: f32 = TURN_COST;

/// Crossing cost exposed to the routing tests to pin its magnitude.
#[cfg(test)]
pub(crate) const CROSS_COST_MAGNITUDE_FOR_TESTS: f32 = CROSS_COST;

/// Step used to test whether a direction really leaves a symbol's bounds.
const LEAVE_STEP: f32 = 0.01;

/// A cardinal direction.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Dir {
    PosX,
    NegX,
    PosY,
    NegY,
}

impl Dir {
    /// All directions in their fixed tie-break order.
    const ALL: [Dir; 4] = [Dir::PosX, Dir::NegX, Dir::PosY, Dir::NegY];

    /// Unit vector of the direction.
    fn vec(self) -> Vec2<f32> {
        match self {
            Dir::PosX => Vec2::new(1.0, 0.0),
            Dir::NegX => Vec2::new(-1.0, 0.0),
            Dir::PosY => Vec2::new(0.0, 1.0),
            Dir::NegY => Vec2::new(0.0, -1.0),
        }
    }

    /// Opposite direction.
    fn opposite(self) -> Dir {
        match self {
            Dir::PosX => Dir::NegX,
            Dir::NegX => Dir::PosX,
            Dir::PosY => Dir::NegY,
            Dir::NegY => Dir::PosY,
        }
    }

    /// Index in the state array.
    fn index(self) -> usize {
        match self {
            Dir::PosX => 0,
            Dir::NegX => 1,
            Dir::PosY => 2,
            Dir::NegY => 3,
        }
    }

    /// Cardinal direction closest to a free vector; zero picks `+x`.
    fn towards(from: Vec2<f32>, to: Vec2<f32>) -> Dir {
        let delta = to - from;
        if delta.x.abs() >= delta.y.abs() {
            if delta.x < -EPS {
                Dir::NegX
            } else {
                Dir::PosX
            }
        } else if delta.y < 0.0 {
            Dir::NegY
        } else {
            Dir::PosY
        }
    }

    /// Cardinal direction of a preferred free vector, if it is not zero.
    fn from_vector(direction: Vec2<f32>) -> Option<Dir> {
        if !direction.x.is_finite() || !direction.y.is_finite() {
            return None;
        }
        if direction.x.abs() <= EPS && direction.y.abs() <= EPS {
            return None;
        }
        if direction.x.abs() >= direction.y.abs() {
            Some(if direction.x < 0.0 {
                Dir::NegX
            } else {
                Dir::PosX
            })
        } else {
            Some(if direction.y < 0.0 {
                Dir::NegY
            } else {
                Dir::PosY
            })
        }
    }
}

/// Owner table of one cached route.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum RouteOwner {
    /// Route of one displayed line segment.
    Segment(SegmentKey),
    /// One polyline of a net tree.
    Net(Id<Net>),
}

/// One already routed object offered to the router as avoidance input.
#[derive(Copy, Clone, Debug)]
pub(crate) struct AvoidRoute<'a> {
    /// Object that owns the polyline.
    pub(crate) owner: RouteOwner,
    /// Orthogonal polyline in schematic metres.
    pub(crate) points: &'a [Vec2<f32>],
}

/// Resolved avoidance polyline with the anchors of its owner.
#[derive(Clone, Debug)]
struct ResolvedAvoid {
    points: Vec<Vec2<f32>>,
    anchors: Vec<Vec2<f32>>,
}

/// A terminal of one routed segment: actual endpoint, preferred outward
/// direction and the point where the fixed lead leaves all obstacles.
#[derive(Clone, Copy, Debug)]
struct Terminal {
    anchor: Vec2<f32>,
    dir: Dir,
    exit: Vec2<f32>,
}

/// Routing context shared by the searches of one constraint.
struct RouteContext<'a> {
    world: &'a World,
    resources: &'a Resources,
    bindings: &'a ResourceBindings,
    merge_view: &'a MergeView,
    candidate: Option<(Id<Element>, SchematicPlacement)>,
    obstacles: Vec<(Id<Element>, Rect)>,
    avoid: Vec<ResolvedAvoid>,
}

impl<'a> RouteContext<'a> {
    /// Collects every element obstacle and resolves the avoidance routes.
    fn new(
        world: &'a World,
        resources: &'a Resources,
        bindings: &'a ResourceBindings,
        merge_view: &'a MergeView,
        candidate: Option<(Id<Element>, SchematicPlacement)>,
        avoidance: &[AvoidRoute<'_>],
    ) -> RouteContext<'a> {
        let mut obstacles = Vec::new();
        for (index, _) in world.data.elements.iter() {
            let element = Id::new(index);
            if let Some(geometry) = geometry::element_geometry(
                world, resources, bindings, merge_view, element, candidate,
            ) {
                obstacles.push((element, geometry.obstacle));
            }
        }
        let avoid = avoidance
            .iter()
            .map(|route| ResolvedAvoid {
                points: route.points.to_vec(),
                anchors: owner_anchors(
                    world,
                    resources,
                    bindings,
                    merge_view,
                    route.owner,
                    candidate,
                ),
            })
            .collect();
        RouteContext {
            world,
            resources,
            bindings,
            merge_view,
            candidate,
            obstacles,
            avoid,
        }
    }

    /// Whether `point` lies strictly inside an obstacle of another element.
    fn inside_other_obstacle(&self, element: Id<Element>, point: Vec2<f32>) -> Option<Rect> {
        self.obstacles
            .iter()
            .find(|(owner, rect)| {
                *owner != element
                    && point.x > rect.min.x + EPS
                    && point.x < rect.max.x - EPS
                    && point.y > rect.min.y + EPS
                    && point.y < rect.max.y - EPS
            })
            .map(|(_, rect)| *rect)
    }
}

/// Resolves one element's geometry at the candidate placement.
fn geometry_of(context: &RouteContext<'_>, element: Id<Element>) -> Option<ElementGeometry> {
    geometry::element_geometry(
        context.world,
        context.resources,
        context.bindings,
        context.merge_view,
        element,
        context.candidate,
    )
}

/// Actual port anchors of one owner, used for the shared-port overlap rule.
fn owner_anchors(
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    merge_view: &MergeView,
    owner: RouteOwner,
    candidate: Option<(Id<Element>, SchematicPlacement)>,
) -> Vec<Vec2<f32>> {
    let mut anchors = Vec::new();
    match owner {
        RouteOwner::Segment(key) => {
            let Some(id) = merge_view.representative(&key) else {
                return anchors;
            };
            let Some(line) = world.data.lines.get(id.index()) else {
                return anchors;
            };
            for port in [line.from_port, line.to_port] {
                if let Some(anchor) =
                    port_anchor(world, resources, bindings, merge_view, port, candidate)
                {
                    anchors.push(anchor);
                }
            }
        }
        RouteOwner::Net(id) => {
            let Some(net) = world.data.nets.get(id.index()) else {
                return anchors;
            };
            for terminal in &net.terminals {
                if let Some(anchor) =
                    port_anchor(world, resources, bindings, merge_view, *terminal, candidate)
                {
                    anchors.push(anchor);
                }
            }
        }
    }
    anchors
}

/// Actual anchor of one port under the candidate placement.
fn port_anchor(
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    merge_view: &MergeView,
    port: ElementPortRef,
    candidate: Option<(Id<Element>, SchematicPlacement)>,
) -> Option<Vec2<f32>> {
    let placement = geometry::element_placement(world, port.element, candidate)?;
    geometry::schematic_port_anchor_at(world, resources, bindings, merge_view, port, placement)
}

/// Cardinal direction that leaves an obstacle in its shortest direction.
fn shortest_escape(anchor: Vec2<f32>, rect: Rect) -> Dir {
    let distances = [
        (Dir::PosX, rect.max.x - anchor.x),
        (Dir::NegX, anchor.x - rect.min.x),
        (Dir::PosY, rect.max.y - anchor.y),
        (Dir::NegY, anchor.y - rect.min.y),
    ];
    let mut best = Dir::PosX;
    let mut best_distance = f32::INFINITY;
    for (dir, distance) in distances {
        if distance.is_finite() && distance < best_distance {
            best = dir;
            best_distance = distance;
        }
    }
    best
}

/// Picks the outgoing direction of a port: the preferred cardinal direction
/// when it really leaves the symbol, otherwise the first alternative in fixed
/// order that does.
fn choose_dir(
    context: &RouteContext<'_>,
    element: Id<Element>,
    anchor: Vec2<f32>,
    preferred: Option<Dir>,
    bounds: Rect,
) -> Dir {
    let inside_bounds = anchor.x > bounds.min.x + EPS
        && anchor.x < bounds.max.x - EPS
        && anchor.y > bounds.min.y + EPS
        && anchor.y < bounds.max.y - EPS;
    let preferred = preferred.unwrap_or(Dir::PosX);
    let mut order = Vec::with_capacity(4);
    order.push(preferred);
    for dir in Dir::ALL {
        if dir != preferred {
            order.push(dir);
        }
    }
    if inside_bounds {
        return preferred;
    }
    for dir in order {
        let step = anchor + dir.vec().scale(LEAVE_STEP);
        let inside_symbol = step.x > bounds.min.x + EPS
            && step.x < bounds.max.x - EPS
            && step.y > bounds.min.y + EPS
            && step.y < bounds.max.y - EPS;
        if inside_symbol {
            continue;
        }
        if context.inside_other_obstacle(element, step).is_some() {
            continue;
        }
        return dir;
    }
    preferred
}

/// Exit point of the fixed port lead along `dir`.
fn lead_exit(anchor: Vec2<f32>, dir: Dir, own_obstacle: Rect) -> Vec2<f32> {
    let distance = match dir {
        Dir::PosX => own_obstacle.max.x - anchor.x,
        Dir::NegX => anchor.x - own_obstacle.min.x,
        Dir::PosY => own_obstacle.max.y - anchor.y,
        Dir::NegY => anchor.y - own_obstacle.min.y,
    };
    let exit = anchor + dir.vec().scale(distance.max(0.0));
    if exit.x.is_finite() && exit.y.is_finite() {
        exit
    } else {
        anchor
    }
}

/// Resolves one external port into a routing terminal.
///
/// `allow_fallback` turns missing symbol data into the fallback boundary anchor
/// of a line; a net skips such a port instead.
fn resolve_port_terminal(
    context: &RouteContext<'_>,
    port: ElementPortRef,
    towards: Vec2<f32>,
    allow_fallback: bool,
) -> Option<Terminal> {
    let geometry = geometry_of(context, port.element);
    let Some(geometry) = geometry else {
        if !allow_fallback {
            return None;
        }
        let placement =
            geometry::element_placement(context.world, port.element, context.candidate)?;
        let anchor = if placement.pos.x.is_finite() && placement.pos.y.is_finite() {
            placement.pos
        } else {
            Vec2::ZERO
        };
        let dir = Dir::towards(anchor, towards);
        return Some(Terminal {
            anchor,
            dir,
            exit: anchor,
        });
    };
    let port_index = usize::from(port.port.index());
    let port_geometry: Option<PortGeometry> = geometry.ports.get(port_index).copied();
    let (mut anchor, preferred) = match port_geometry {
        Some(port_geometry) => {
            let preferred = Dir::from_vector(port_geometry.direction);
            (port_geometry.anchor, preferred)
        }
        None if allow_fallback => {
            let center = geometry.bounds.center();
            let anchor = boundary_point_towards(geometry.bounds, center, towards);
            let preferred = Some(Dir::towards(center, anchor));
            (anchor, preferred)
        }
        None => return None,
    };
    if let Some(rect) = context.inside_other_obstacle(port.element, anchor) {
        anchor = clip_to_rect_edge(anchor, rect);
    }
    if !anchor.x.is_finite() || !anchor.y.is_finite() {
        return None;
    }
    let preferred = match preferred {
        Some(dir) => Some(dir),
        None => Some(shortest_escape(anchor, geometry.obstacle)),
    };
    let dir = choose_dir(context, port.element, anchor, preferred, geometry.bounds);
    let exit = lead_exit(anchor, dir, geometry.obstacle);
    Some(Terminal { anchor, dir, exit })
}

/// Resolves one waypoint passing point into a routing terminal.
///
/// The point is the element's schematic placement, as required by the first
/// version; the line may enter the waypoint's own symbol to reach it.
fn resolve_waypoint_terminal(
    context: &RouteContext<'_>,
    waypoint: WaypointPortRef,
    towards: Vec2<f32>,
) -> Option<Terminal> {
    let geometry = geometry_of(context, waypoint.element);
    let placement =
        geometry::element_placement(context.world, waypoint.element, context.candidate)?;
    let mut anchor = if placement.pos.x.is_finite() && placement.pos.y.is_finite() {
        placement.pos
    } else {
        Vec2::ZERO
    };
    if let Some(rect) = context.inside_other_obstacle(waypoint.element, anchor) {
        anchor = clip_to_rect_edge(anchor, rect);
    }
    if !anchor.x.is_finite() || !anchor.y.is_finite() {
        return None;
    }
    let Some(geometry) = geometry else {
        let dir = Dir::towards(anchor, towards);
        return Some(Terminal {
            anchor,
            dir,
            exit: anchor,
        });
    };
    let preferred = Some(Dir::towards(geometry.bounds.center(), towards));
    let dir = choose_dir(
        context,
        waypoint.element,
        anchor,
        preferred,
        geometry.bounds,
    );
    let exit = lead_exit(anchor, dir, geometry.obstacle);
    Some(Terminal { anchor, dir, exit })
}

/// Geometry check: whether a segment enters the open interior of a rectangle.
fn segment_enters_rect(a: Vec2<f32>, b: Vec2<f32>, rect: Rect) -> bool {
    let (min_x, max_x) = if a.x <= b.x { (a.x, b.x) } else { (b.x, a.x) };
    let (min_y, max_y) = if a.y <= b.y { (a.y, b.y) } else { (b.y, a.y) };
    if (a.x - b.x).abs() <= EPS {
        // Vertical.
        a.x > rect.min.x + EPS
            && a.x < rect.max.x - EPS
            && max_y > rect.min.y + EPS
            && min_y < rect.max.y - EPS
    } else if (a.y - b.y).abs() <= EPS {
        // Horizontal.
        a.y > rect.min.y + EPS
            && a.y < rect.max.y - EPS
            && max_x > rect.min.x + EPS
            && min_x < rect.max.x - EPS
    } else {
        // Non-orthogonal segments should not be produced; use a conservative box.
        max_x > rect.min.x + EPS
            && min_x < rect.max.x - EPS
            && max_y > rect.min.y + EPS
            && min_y < rect.max.y - EPS
    }
}

/// Relationship of two axis-aligned segments.
enum SegmentRelation {
    Disjoint,
    Point(Vec2<f32>),
    Overlap { length: f32 },
}

fn segment_relation(a: Vec2<f32>, b: Vec2<f32>, c: Vec2<f32>, d: Vec2<f32>) -> SegmentRelation {
    let horizontal = |p: Vec2<f32>, q: Vec2<f32>| (p.y - q.y).abs() <= EPS;
    let vertical = |p: Vec2<f32>, q: Vec2<f32>| (p.x - q.x).abs() <= EPS;
    if horizontal(a, b) && horizontal(c, d) {
        if (a.y - c.y).abs() > EPS {
            return SegmentRelation::Disjoint;
        }
        let (a0, a1) = if a.x <= b.x { (a.x, b.x) } else { (b.x, a.x) };
        let (c0, c1) = if c.x <= d.x { (c.x, d.x) } else { (d.x, c.x) };
        let start = a0.max(c0);
        let end = a1.min(c1);
        if end < start - EPS {
            SegmentRelation::Disjoint
        } else if end - start > EPS {
            SegmentRelation::Overlap {
                length: end - start,
            }
        } else {
            SegmentRelation::Point(Vec2::new((start + end) * 0.5, a.y))
        }
    } else if vertical(a, b) && vertical(c, d) {
        if (a.x - c.x).abs() > EPS {
            return SegmentRelation::Disjoint;
        }
        let (a0, a1) = if a.y <= b.y { (a.y, b.y) } else { (b.y, a.y) };
        let (c0, c1) = if c.y <= d.y { (c.y, d.y) } else { (d.y, c.y) };
        let start = a0.max(c0);
        let end = a1.min(c1);
        if end < start - EPS {
            SegmentRelation::Disjoint
        } else if end - start > EPS {
            SegmentRelation::Overlap {
                length: end - start,
            }
        } else {
            SegmentRelation::Point(Vec2::new(a.x, (start + end) * 0.5))
        }
    } else if horizontal(a, b) && vertical(c, d) {
        if c.x >= a.x.min(b.x) - EPS
            && c.x <= a.x.max(b.x) + EPS
            && a.y >= c.y.min(d.y) - EPS
            && a.y <= c.y.max(d.y) + EPS
        {
            SegmentRelation::Point(Vec2::new(c.x, a.y))
        } else {
            SegmentRelation::Disjoint
        }
    } else if vertical(a, b) && horizontal(c, d) {
        if a.x >= c.x.min(d.x) - EPS
            && a.x <= c.x.max(d.x) + EPS
            && c.y >= a.y.min(b.y) - EPS
            && c.y <= a.y.max(b.y) + EPS
        {
            SegmentRelation::Point(Vec2::new(a.x, c.y))
        } else {
            SegmentRelation::Disjoint
        }
    } else {
        SegmentRelation::Disjoint
    }
}

fn point_equals(a: Vec2<f32>, b: Vec2<f32>) -> bool {
    (a.x - b.x).abs() <= EPS && (a.y - b.y).abs() <= EPS
}

fn point_on_segment_interior(point: Vec2<f32>, a: Vec2<f32>, b: Vec2<f32>) -> bool {
    let horizontal = (a.y - b.y).abs() <= EPS;
    let vertical = (a.x - b.x).abs() <= EPS;
    if horizontal {
        (point.y - a.y).abs() <= EPS && point.x > a.x.min(b.x) + EPS && point.x < a.x.max(b.x) - EPS
    } else if vertical {
        (point.x - a.x).abs() <= EPS && point.y > a.y.min(b.y) + EPS && point.y < a.y.max(b.y) - EPS
    } else {
        false
    }
}

/// Whether two collinear segments lie on the same ray of a shared anchor.
fn shared_ray_allowed(
    own_anchors: &[Vec2<f32>],
    other_anchors: &[Vec2<f32>],
    a: Vec2<f32>,
    b: Vec2<f32>,
    c: Vec2<f32>,
    d: Vec2<f32>,
) -> bool {
    for own in own_anchors {
        for other in other_anchors {
            if !point_equals(*own, *other) {
                continue;
            }
            let anchor = *own;
            let horizontal = (a.y - b.y).abs() <= EPS && (c.y - d.y).abs() <= EPS;
            let vertical = (a.x - b.x).abs() <= EPS && (c.x - d.x).abs() <= EPS;
            if horizontal {
                if (a.y - anchor.y).abs() > EPS || (c.y - anchor.y).abs() > EPS {
                    continue;
                }
                let mid_a = (a.x + b.x) * 0.5 - anchor.x;
                let mid_c = (c.x + d.x) * 0.5 - anchor.x;
                if mid_a * mid_c > 0.0 {
                    return true;
                }
            } else if vertical {
                if (a.x - anchor.x).abs() > EPS || (c.x - anchor.x).abs() > EPS {
                    continue;
                }
                let mid_a = (a.y + b.y) * 0.5 - anchor.y;
                let mid_c = (c.y + d.y) * 0.5 - anchor.y;
                if mid_a * mid_c > 0.0 {
                    return true;
                }
            }
        }
    }
    false
}

/// Cost of one grid edge among existing routes, or `None` when a hard rule
/// forbids it.
fn edge_cost(
    context: &RouteContext<'_>,
    a: Vec2<f32>,
    b: Vec2<f32>,
    own_anchors: &[Vec2<f32>],
    terminal_points: &[Vec2<f32>],
) -> Option<f32> {
    for (_, rect) in &context.obstacles {
        if segment_enters_rect(a, b, *rect) {
            return None;
        }
    }
    let mut penalty = 0.0f32;
    for avoid in &context.avoid {
        for pair in avoid.points.windows(2) {
            let c = pair[0];
            let d = pair[1];
            if (c.x - d.x).abs() <= EPS && (c.y - d.y).abs() <= EPS {
                continue;
            }
            match segment_relation(a, b, c, d) {
                SegmentRelation::Disjoint => {}
                SegmentRelation::Overlap { length } => {
                    if shared_ray_allowed(own_anchors, &avoid.anchors, a, b, c, d) {
                        penalty += OVERLAP_COST * length;
                    } else {
                        return None;
                    }
                }
                SegmentRelation::Point(point) => {
                    let allowed_terminal = terminal_points
                        .iter()
                        .any(|terminal| point_equals(*terminal, point));
                    if allowed_terminal {
                        continue;
                    }
                    let candidate_interior = point_on_segment_interior(point, a, b);
                    let other_interior = point_on_segment_interior(point, c, d);
                    if candidate_interior && other_interior {
                        penalty += CROSS_COST;
                        continue;
                    }
                    // Every crossing between orthogonal grid routes lands on
                    // a grid node, so it is split across the edge arriving at
                    // and the edge leaving that node. Only the arriving edge
                    // pays; the search enforces a straight continuation
                    // through the node.
                    let candidate_horizontal = (a.y - b.y).abs() <= EPS;
                    let other_horizontal = (c.y - d.y).abs() <= EPS;
                    let enters_interior = point_equals(point, b) && other_interior;
                    let leaves_interior = point_equals(point, a) && other_interior;
                    if (enters_interior || leaves_interior)
                        && candidate_horizontal != other_horizontal
                    {
                        if enters_interior {
                            penalty += CROSS_COST;
                        }
                        continue;
                    }
                    return None;
                }
            }
        }
        // Parallel near distances.
        let a_horizontal = (a.y - b.y).abs() <= EPS;
        for pair in avoid.points.windows(2) {
            let c = pair[0];
            let d = pair[1];
            if a_horizontal && (c.y - d.y).abs() <= EPS {
                let distance = (a.y - c.y).abs();
                if distance > EPS && distance < NEAR_DISTANCE {
                    let start = a.x.min(b.x).max(c.x.min(d.x));
                    let end = a.x.max(b.x).min(c.x.max(d.x));
                    if end > start + EPS {
                        penalty += NEAR_COST;
                    }
                }
            } else if !a_horizontal && (a.x - b.x).abs() <= EPS && (c.x - d.x).abs() <= EPS {
                let distance = (a.x - c.x).abs();
                if distance > EPS && distance < NEAR_DISTANCE {
                    let start = a.y.min(b.y).max(c.y.min(d.y));
                    let end = a.y.max(b.y).min(c.y.max(d.y));
                    if end > start + EPS {
                        penalty += NEAR_COST;
                    }
                }
            }
        }
    }
    Some(penalty)
}

/// Compressed orthogonal coordinate grid.
struct Grid {
    xs: Vec<f32>,
    ys: Vec<f32>,
}

impl Grid {
    /// Builds the grid around the given points, obstacle boundaries and
    /// avoidance vertices.
    fn new(points: &[Vec2<f32>], context: &RouteContext<'_>) -> Grid {
        let mut base_x = Vec::new();
        let mut base_y = Vec::new();
        let mut push = |point: Vec2<f32>| {
            if point.x.is_finite() && point.y.is_finite() {
                base_x.push(point.x);
                base_y.push(point.y);
            }
        };
        for point in points {
            push(*point);
        }
        for (_, rect) in &context.obstacles {
            push(Vec2::new(rect.min.x, rect.min.y));
            push(Vec2::new(rect.max.x, rect.max.y));
        }
        for avoid in &context.avoid {
            for point in &avoid.points {
                push(*point);
            }
        }
        if base_x.is_empty() {
            base_x.push(0.0);
            base_y.push(0.0);
        }
        let mut xs = base_x.clone();
        let mut ys = base_y.clone();
        for value in &base_x {
            for offset in [-TRACK_SPACING, TRACK_SPACING] {
                if (value + offset).is_finite() {
                    xs.push(value + offset);
                }
            }
        }
        for value in &base_y {
            for offset in [-TRACK_SPACING, TRACK_SPACING] {
                if (value + offset).is_finite() {
                    ys.push(value + offset);
                }
            }
        }
        let min_x = base_x.iter().copied().fold(f32::INFINITY, f32::min);
        let max_x = base_x.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let min_y = base_y.iter().copied().fold(f32::INFINITY, f32::min);
        let max_y = base_y.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        if (min_x - OUTER_MARGIN).is_finite() {
            xs.push(min_x - OUTER_MARGIN);
        }
        if (max_x + OUTER_MARGIN).is_finite() {
            xs.push(max_x + OUTER_MARGIN);
        }
        if (min_y - OUTER_MARGIN).is_finite() {
            ys.push(min_y - OUTER_MARGIN);
        }
        if (max_y + OUTER_MARGIN).is_finite() {
            ys.push(max_y + OUTER_MARGIN);
        }
        sort_coords(&mut xs);
        sort_coords(&mut ys);
        Grid { xs, ys }
    }

    fn node_count(&self) -> usize {
        self.xs.len() * self.ys.len()
    }

    fn point(&self, node: usize) -> Vec2<f32> {
        let ix = node % self.xs.len();
        let iy = node / self.xs.len();
        Vec2::new(self.xs[ix], self.ys[iy])
    }

    fn node_of(&self, point: Vec2<f32>) -> Option<usize> {
        let ix = coord_index(&self.xs, point.x)?;
        let iy = coord_index(&self.ys, point.y)?;
        Some(iy * self.xs.len() + ix)
    }

    fn neighbor(&self, node: usize, dir: Dir) -> Option<usize> {
        let ix = node % self.xs.len();
        let iy = node / self.xs.len();
        match dir {
            Dir::PosX if ix + 1 < self.xs.len() => Some(node + 1),
            Dir::NegX if ix > 0 => Some(node - 1),
            Dir::PosY if iy + 1 < self.ys.len() => Some(node + self.xs.len()),
            Dir::NegY if iy > 0 => Some(node - self.xs.len()),
            _ => None,
        }
    }
}

fn sort_coords(coords: &mut Vec<f32>) {
    coords.sort_by(|a, b| a.total_cmp(b));
    coords.dedup_by(|a, b| (*a - *b).abs() <= 1e-7);
}

fn coord_index(coords: &[f32], value: f32) -> Option<usize> {
    coords
        .iter()
        .position(|coord| (*coord - value).abs() <= 1e-5)
}

/// One A* heap entry.
struct HeapEntry {
    f: f32,
    node: usize,
    dir: Dir,
}

impl PartialEq for HeapEntry {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for HeapEntry {}

impl PartialOrd for HeapEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for HeapEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .f
            .total_cmp(&self.f)
            .then_with(|| other.node.cmp(&self.node))
            .then_with(|| other.dir.index().cmp(&self.dir.index()))
    }
}

/// Searches one orthogonal path from `start` to any of `goals`.
///
/// The returned raw point list starts at `start` and ends at the goal node; it
/// contains every grid node of the path. `start_dir` is the incoming direction
/// of the lead into `start`; `end_dir` is the outward direction of the target
/// lead, so the final approach direction preferred is its opposite.
fn search(
    context: &RouteContext<'_>,
    start: Vec2<f32>,
    start_dir: Dir,
    goals: &[Vec2<f32>],
    end_dir: Option<Dir>,
    extra_points: &[Vec2<f32>],
    own_anchors: &[Vec2<f32>],
) -> Option<Vec<Vec2<f32>>> {
    if goals.is_empty() {
        return None;
    }
    let mut points = Vec::with_capacity(extra_points.len() + goals.len() + 1);
    points.push(start);
    points.extend_from_slice(goals);
    points.extend_from_slice(extra_points);
    let grid = Grid::new(&points, context);
    let start_node = grid.node_of(start)?;
    let mut goal_nodes = vec![false; grid.node_count()];
    let mut goal_list = Vec::new();
    for goal in goals {
        if let Some(node) = grid.node_of(*goal) {
            goal_nodes[node] = true;
            goal_list.push(*goal);
        }
    }
    if goal_list.is_empty() {
        return None;
    }
    let mut terminal_points = Vec::with_capacity(goal_list.len() + 1);
    terminal_points.push(start);
    terminal_points.extend_from_slice(&goal_list);

    let states = grid.node_count() * 4;
    let mut dist = vec![f32::INFINITY; states];
    let mut parent: Vec<Option<usize>> = vec![None; states];
    let start_state = start_node * 4 + start_dir.index();
    dist[start_state] = 0.0;
    let mut heap = BinaryHeap::new();
    let heuristic = |node: usize| -> f32 {
        let point = grid.point(node);
        goal_list
            .iter()
            .map(|goal| (point.x - goal.x).abs() + (point.y - goal.y).abs())
            .fold(f32::INFINITY, f32::min)
            * LENGTH_COST
    };
    heap.push(HeapEntry {
        f: heuristic(start_node),
        node: start_node,
        dir: start_dir,
    });
    let mut best_total = f32::INFINITY;
    let mut best_state: Option<usize> = None;
    while let Some(entry) = heap.pop() {
        if entry.f >= best_total {
            break;
        }
        let state = entry.node * 4 + entry.dir.index();
        let g = dist[state];
        if !g.is_finite() {
            continue;
        }
        if entry.f > g + heuristic(entry.node) + 1e-4 {
            continue;
        }
        if goal_nodes[entry.node] {
            let end_penalty = match end_dir {
                Some(dir) if entry.dir != dir.opposite() => TURN_COST,
                _ => 0.0,
            };
            let total = g + end_penalty;
            if total < best_total {
                best_total = total;
                best_state = Some(state);
            }
        }
        // A grid node inside another route is a crossing point. The arriving
        // edge has already paid for it; continuing straight is the only way
        // to complete the crossing. Turning or stopping here would look like
        // a connection.
        let point = grid.point(entry.node);
        let through_crossing = !terminal_points
            .iter()
            .any(|terminal| point_equals(*terminal, point))
            && context.avoid.iter().any(|avoid| {
                avoid
                    .points
                    .windows(2)
                    .any(|pair| point_on_segment_interior(point, pair[0], pair[1]))
            });
        for dir in Dir::ALL {
            if through_crossing && dir != entry.dir {
                continue;
            }
            let Some(next) = grid.neighbor(entry.node, dir) else {
                continue;
            };
            let from = grid.point(entry.node);
            let to = grid.point(next);
            let Some(soft) = edge_cost(context, from, to, own_anchors, &terminal_points) else {
                continue;
            };
            let length = (to.x - from.x).abs() + (to.y - from.y).abs();
            let turn = if dir == entry.dir {
                0.0
            } else if dir == entry.dir.opposite() {
                TURN_COST * 2.0
            } else {
                TURN_COST
            };
            let next_cost = g + length * LENGTH_COST + turn + soft;
            let next_state = next * 4 + dir.index();
            if next_cost + 1e-5 < dist[next_state] {
                dist[next_state] = next_cost;
                parent[next_state] = Some(state);
                heap.push(HeapEntry {
                    f: next_cost + heuristic(next),
                    node: next,
                    dir,
                });
            }
        }
    }
    let mut state = best_state?;
    let mut nodes = Vec::new();
    loop {
        nodes.push(state / 4);
        match parent[state] {
            Some(previous) => state = previous,
            None => break,
        }
    }
    nodes.reverse();
    let mut result: Vec<Vec2<f32>> = nodes.into_iter().map(|node| grid.point(node)).collect();
    if result.is_empty() {
        return None;
    }
    if result.len() == 1 {
        result[0] = start;
    }
    Some(result)
}

/// Removes duplicate and same-direction collinear points from a polyline while
/// keeping genuine folds and reversals.
fn normalize(points: Vec<Vec2<f32>>) -> Vec<Vec2<f32>> {
    let mut out: Vec<Vec2<f32>> = Vec::with_capacity(points.len());
    for point in points {
        if !point.x.is_finite() || !point.y.is_finite() {
            continue;
        }
        if let Some(last) = out.last() {
            if point_equals(*last, point) {
                continue;
            }
        }
        while out.len() >= 2 {
            let a = out[out.len() - 2];
            let b = out[out.len() - 1];
            let same_line = ((a.y - b.y).abs() <= EPS && (b.y - point.y).abs() <= EPS)
                || ((a.x - b.x).abs() <= EPS && (b.x - point.x).abs() <= EPS);
            let forward = (b.x - a.x) * (point.x - b.x) + (b.y - a.y) * (point.y - b.y) > 0.0;
            if same_line && forward {
                out.pop();
            } else {
                break;
            }
        }
        out.push(point);
    }
    out
}

fn total_length(points: &[Vec2<f32>]) -> f32 {
    points
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).length())
        .sum()
}

fn max_segment(points: &[Vec2<f32>]) -> f32 {
    points
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).length())
        .fold(0.0, f32::max)
}

fn point_in_any_obstacle(context: &RouteContext<'_>, point: Vec2<f32>) -> bool {
    context.obstacles.iter().any(|(_, rect)| {
        point.x > rect.min.x + EPS
            && point.x < rect.max.x - EPS
            && point.y > rect.min.y + EPS
            && point.y < rect.max.y - EPS
    })
}

/// Checks one segment of a fallback loop.
fn loop_segment_allowed(
    context: &RouteContext<'_>,
    a: Vec2<f32>,
    b: Vec2<f32>,
    q: Vec2<f32>,
    own_anchors: &[Vec2<f32>],
) -> bool {
    for (_, rect) in &context.obstacles {
        if segment_enters_rect(a, b, *rect) {
            return false;
        }
    }
    for avoid in &context.avoid {
        for pair in avoid.points.windows(2) {
            let c = pair[0];
            let d = pair[1];
            match segment_relation(a, b, c, d) {
                SegmentRelation::Disjoint => {}
                SegmentRelation::Overlap { .. } => {
                    if !shared_ray_allowed(own_anchors, &avoid.anchors, a, b, c, d) {
                        return false;
                    }
                }
                SegmentRelation::Point(point) => {
                    if point_equals(point, q) {
                        continue;
                    }
                    let candidate_endpoint = point_equals(point, a) || point_equals(point, b);
                    let other_endpoint = point_equals(point, c) || point_equals(point, d);
                    if candidate_endpoint || other_endpoint {
                        return false;
                    }
                }
            }
        }
    }
    true
}

/// Inserts one rectangle loop anchored at `points[index]`; returns the new
/// polyline when a legal candidate is found.
fn insert_loop(
    points: &[Vec2<f32>],
    index: usize,
    context: &RouteContext<'_>,
    own_anchors: &[Vec2<f32>],
    allow_cross_avoid: bool,
) -> Option<Vec<Vec2<f32>>> {
    let q = *points.get(index)?;
    let sizes = [
        MIN_LINE_EXTENT,
        MIN_LINE_EXTENT * 0.5,
        MIN_LINE_EXTENT * 0.25,
        MIN_LINE_EXTENT * 0.125,
        0.02,
        0.01,
    ];
    for size in sizes {
        if !size.is_finite() || size <= 0.0 {
            continue;
        }
        for (u, v) in [
            (Dir::PosX, Dir::PosY),
            (Dir::PosX, Dir::NegY),
            (Dir::NegX, Dir::PosY),
            (Dir::NegX, Dir::NegY),
        ] {
            let p1 = q + u.vec().scale(size);
            let p2 = q + u.vec().scale(size) + v.vec().scale(size);
            let p3 = q + v.vec().scale(size);
            let corners = [q, p1, p2, p3, q];
            let mut allowed = true;
            for pair in corners.windows(2) {
                let segment_ok = if allow_cross_avoid {
                    let mut ok = true;
                    for (_, rect) in &context.obstacles {
                        if segment_enters_rect(pair[0], pair[1], *rect) {
                            ok = false;
                            break;
                        }
                    }
                    ok
                } else {
                    loop_segment_allowed(context, pair[0], pair[1], q, own_anchors)
                };
                if !segment_ok {
                    allowed = false;
                    break;
                }
            }
            if !allowed {
                continue;
            }
            let mut result = Vec::with_capacity(points.len() + 4);
            result.extend_from_slice(&points[..=index]);
            result.extend_from_slice(&[p1, p2, p3, q]);
            result.extend_from_slice(&points[index + 1..]);
            return Some(result);
        }
    }
    None
}

/// Ensures a line route is non-degenerate and visible.
///
/// A line whose two drawn endpoints coincide always receives a rectangle loop;
/// a line shorter than [`MIN_LINE_EXTENT`] receives a detour loop as well. The
/// attempt tries every legal route vertex in deterministic order.
fn ensure_visible(
    points: Vec<Vec2<f32>>,
    start_anchor: Vec2<f32>,
    end_anchor: Vec2<f32>,
    context: &RouteContext<'_>,
    own_anchors: &[Vec2<f32>],
) -> Vec<Vec2<f32>> {
    let points = normalize(points);
    let same_anchor = point_equals(start_anchor, end_anchor);
    let too_short = total_length(&points) < MIN_LINE_EXTENT
        || same_anchor
        || ((end_anchor - start_anchor).length() < MIN_LINE_EXTENT
            && max_segment(&points) < MIN_LINE_EXTENT);
    if !too_short {
        return points;
    }
    let mut order: Vec<usize> = Vec::new();
    if points.len() > 2 {
        for (index, point) in points.iter().enumerate().take(points.len() - 1).skip(1) {
            if !point_in_any_obstacle(context, *point) {
                order.push(index);
            }
        }
    }
    for (index, point) in points.iter().enumerate() {
        if !order.contains(&index) && !point_in_any_obstacle(context, *point) {
            order.push(index);
        }
    }
    let all_indices: Vec<usize> = (0..points.len()).collect();
    for index in &order {
        if let Some(result) = insert_loop(&points, *index, context, own_anchors, false) {
            return result;
        }
    }
    for index in &order {
        if let Some(result) = insert_loop(&points, *index, context, own_anchors, true) {
            return result;
        }
    }
    // An anchor inside another obstacle (for example a non-finite placement
    // mapped to the origin) has no legal loop vertex at all; still keep every
    // vertex available to the final positive loop below.
    for index in &all_indices {
        if !order.contains(index) {
            if let Some(result) = insert_loop(&points, *index, context, own_anchors, true) {
                return result;
            }
        }
    }
    // Last resort for an impossible crowded case: keep a tiny positive loop so
    // the line never collapses to a point.
    if let Some(index) = order
        .first()
        .copied()
        .or_else(|| (!points.is_empty()).then_some(0))
    {
        let q = points[index];
        let size = 0.01f32;
        let p1 = q + Vec2::new(size, 0.0);
        let p2 = q + Vec2::new(size, size);
        let p3 = q + Vec2::new(0.0, size);
        let mut result = Vec::with_capacity(points.len() + 4);
        result.extend_from_slice(&points[..=index]);
        result.extend_from_slice(&[p1, p2, p3, q]);
        result.extend_from_slice(&points[index + 1..]);
        return result;
    }
    points
}

/// Orthogonal fallback between two exits when A* cannot find a legal path.
fn orthogonal_fallback(a: Vec2<f32>, b: Vec2<f32>, context: &RouteContext<'_>) -> Vec<Vec2<f32>> {
    if (a.x - b.x).abs() <= EPS || (a.y - b.y).abs() <= EPS {
        return vec![a, b];
    }
    let first = vec![a, Vec2::new(b.x, a.y), b];
    let second = vec![a, Vec2::new(a.x, b.y), b];
    let legal = |points: &Vec<Vec2<f32>>| {
        points.windows(2).all(|pair| {
            context
                .obstacles
                .iter()
                .all(|(_, rect)| !segment_enters_rect(pair[0], pair[1], *rect))
        })
    };
    if legal(&first) {
        first
    } else if legal(&second) {
        second
    } else {
        first
    }
}

/// Routes one display segment's complete polyline through its representative
/// line's waypoints.
///
/// The result always contains at least two distinct points and at least one
/// positive-length orthogonal segment. Missing symbol data and degenerate
/// geometry fall back to boundary anchors and loops instead of removing the
/// segment.
pub(crate) fn route_segment(
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    merge_view: &MergeView,
    key: SegmentKey,
    avoidance: &[AvoidRoute<'_>],
    candidate: Option<(Id<Element>, SchematicPlacement)>,
) -> Vec<Vec2<f32>> {
    let Some(segment) = merge_view.segment(&key) else {
        return Vec::new();
    };
    let line = segment.representative;
    let context = RouteContext::new(world, resources, bindings, merge_view, candidate, avoidance);
    let own_anchors = owner_anchors(
        world,
        resources,
        bindings,
        merge_view,
        RouteOwner::Segment(key),
        candidate,
    );
    let Some(instance) = world.data.lines.get(line.index()) else {
        return Vec::new();
    };
    let mut nodes: Vec<(Option<ElementPortRef>, Option<WaypointPortRef>, Vec2<f32>)> = Vec::new();
    let rough = |port: Option<ElementPortRef>,
                 waypoint: Option<WaypointPortRef>,
                 fallback_direction: Vec2<f32>|
     -> Vec2<f32> {
        if let Some(port) = port {
            let element = port.element;
            if let Some(geometry) = geometry_of(&context, element) {
                if let Some(port_geometry) = geometry.ports.get(usize::from(port.port.index())) {
                    return port_geometry.anchor;
                }
                return geometry.bounds.center();
            }
            if let Some(placement) = geometry::element_placement(world, element, candidate) {
                if placement.pos.x.is_finite() && placement.pos.y.is_finite() {
                    return placement.pos;
                }
            }
            return fallback_direction;
        }
        if let Some(waypoint) = waypoint {
            if let Some(point) = geometry::waypoint_position(world, waypoint, candidate) {
                return point;
            }
        }
        fallback_direction
    };
    let from = instance.from_port;
    let to = instance.to_port;
    let from_rough = rough(Some(from), None, Vec2::ZERO);
    let to_rough = rough(Some(to), None, from_rough);
    nodes.push((Some(from), None, from_rough));
    for waypoint in &instance.waypoints {
        // A missing waypoint element cannot be attached; the origin keeps the
        // line finite and the loop guarantee below still gives it a shape.
        let point = geometry::waypoint_position(world, *waypoint, candidate).unwrap_or(Vec2::ZERO);
        nodes.push((None, Some(*waypoint), point));
    }
    nodes.push((Some(to), None, to_rough));

    let mut route: Vec<Vec2<f32>> = Vec::new();
    let mut start_anchor = from_rough;
    let mut end_anchor = to_rough;
    for index in 0..nodes.len().saturating_sub(1) {
        let (start_port, start_waypoint, start_rough) = nodes[index];
        let (end_port, end_waypoint, end_rough) = nodes[index + 1];
        let start = match (start_port, start_waypoint) {
            (Some(port), _) => resolve_port_terminal(&context, port, end_rough, true),
            (None, Some(waypoint)) => resolve_waypoint_terminal(&context, waypoint, end_rough),
            _ => None,
        };
        let end = match (end_port, end_waypoint) {
            (Some(port), _) => resolve_port_terminal(&context, port, start_rough, true),
            (None, Some(waypoint)) => resolve_waypoint_terminal(&context, waypoint, start_rough),
            _ => None,
        };
        let (start, end) = match (start, end) {
            (Some(start), Some(end)) => (start, end),
            _ => {
                // Degrade to the rough points; the loop guarantee below still
                // gives this line a non-degenerate route.
                let start = Terminal {
                    anchor: start_rough,
                    dir: Dir::towards(start_rough, end_rough),
                    exit: start_rough,
                };
                let end = Terminal {
                    anchor: end_rough,
                    dir: Dir::towards(end_rough, start_rough),
                    exit: end_rough,
                };
                (start, end)
            }
        };
        if index == 0 {
            start_anchor = start.anchor;
        }
        end_anchor = end.anchor;
        let raw = search(
            &context,
            start.exit,
            start.dir,
            &[end.exit],
            Some(end.dir),
            &[],
            &own_anchors,
        )
        .unwrap_or_else(|| orthogonal_fallback(start.exit, end.exit, &context));
        if route.is_empty() {
            route.push(start.anchor);
        }
        route.extend_from_slice(&raw);
        route.push(end.anchor);
    }
    if route.is_empty() {
        route.push(from_rough);
    }
    ensure_visible(route, start_anchor, end_anchor, &context, &own_anchors)
}

/// Routes a net as an incremental orthogonal Steiner tree.
///
/// The first resolvable port is the initial tree; every following port is
/// connected by a shortest branch to the nearest tree point. Unresolvable or
/// covered ports are skipped; other ports still connect.
pub(crate) fn route_net(
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    merge_view: &MergeView,
    net: Id<Net>,
    avoidance: &[AvoidRoute<'_>],
    candidate: Option<(Id<Element>, SchematicPlacement)>,
) -> Vec<Vec<Vec2<f32>>> {
    let context = RouteContext::new(world, resources, bindings, merge_view, candidate, avoidance);
    let Some(instance) = world.data.nets.get(net.index()) else {
        return Vec::new();
    };
    let own_anchors = owner_anchors(
        world,
        resources,
        bindings,
        merge_view,
        RouteOwner::Net(net),
        candidate,
    );
    let mut terminals: Vec<Terminal> = Vec::new();
    for terminal in &instance.terminals {
        let Some(geometry) = geometry_of(&context, terminal.element) else {
            continue;
        };
        let Some(_) = geometry.ports.get(usize::from(terminal.port.index())) else {
            continue;
        };
        let placement = match geometry::element_placement(world, terminal.element, candidate) {
            Some(placement) => placement,
            None => continue,
        };
        let anchor = match geometry::schematic_port_anchor_at(
            world, resources, bindings, merge_view, *terminal, placement,
        ) {
            Some(anchor) => anchor,
            None => continue,
        };
        if context
            .inside_other_obstacle(terminal.element, anchor)
            .is_some()
        {
            continue;
        }
        let Some(resolved) = resolve_port_terminal(&context, *terminal, anchor, false) else {
            continue;
        };
        terminals.push(resolved);
    }
    if terminals.len() < 2 {
        return Vec::new();
    }
    let first = terminals[0];
    let mut tree_goals: Vec<Vec2<f32>> = vec![first.exit];
    let mut branches: Vec<Vec<Vec2<f32>>> = Vec::new();
    let mut lead_attached = false;
    for terminal in terminals.iter().skip(1) {
        let extra = tree_goals.clone();
        let Some(raw) = search(
            &context,
            terminal.exit,
            terminal.dir,
            &tree_goals,
            None,
            &extra,
            &own_anchors,
        ) else {
            continue;
        };
        let target = *raw.last().unwrap_or(&terminal.exit);
        let mut branch = Vec::with_capacity(raw.len() + 2);
        branch.push(terminal.anchor);
        branch.extend_from_slice(&raw);
        if !lead_attached && point_equals(target, first.exit) {
            branch.push(first.anchor);
            lead_attached = true;
        } else if !lead_attached {
            lead_attached = true;
        }
        let branch = normalize(branch);
        let branch = if branch.len() < 2 {
            let anchor = branch.first().copied().unwrap_or(terminal.anchor);
            ensure_visible(vec![anchor], anchor, anchor, &context, &own_anchors)
        } else {
            branch
        };
        branches.push(branch);
        for point in raw {
            if !tree_goals.iter().any(|goal| point_equals(*goal, point)) {
                tree_goals.push(point);
            }
        }
        if !tree_goals
            .iter()
            .any(|goal| point_equals(*goal, terminal.exit))
        {
            tree_goals.push(terminal.exit);
        }
    }
    branches
}

/// Whether an orthogonal polyline intersects a rectangle, boundary included.
pub(crate) fn polyline_intersects_rect(points: &[Vec2<f32>], rect: Rect) -> bool {
    points.windows(2).any(|pair| {
        let a = pair[0];
        let b = pair[1];
        if (a.x - b.x).abs() <= EPS {
            a.x >= rect.min.x - EPS
                && a.x <= rect.max.x + EPS
                && a.y.max(b.y) >= rect.min.y - EPS
                && a.y.min(b.y) <= rect.max.y + EPS
        } else if (a.y - b.y).abs() <= EPS {
            a.y >= rect.min.y - EPS
                && a.y <= rect.max.y + EPS
                && a.x.max(b.x) >= rect.min.x - EPS
                && a.x.min(b.x) <= rect.max.x + EPS
        } else {
            false
        }
    }) || points.iter().any(|point| {
        point.x >= rect.min.x - EPS
            && point.x <= rect.max.x + EPS
            && point.y >= rect.min.y - EPS
            && point.y <= rect.max.y + EPS
    })
}
