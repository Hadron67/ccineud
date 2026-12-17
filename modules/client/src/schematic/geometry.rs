//! Shared single-line symbol geometry.
//!
//! Render, hit testing and the router all resolve an element's symbol variant,
//! placement transform, port anchors, bounds and placeholder rectangle through
//! this module, so the picture, the pointer and the obstacle set agree.

use ccineud_common::math::SchematicPlacement;
use ccineud_common::registry::bindings::ResourceBindings;
use ccineud_common::registry::element::ElementDef;
use ccineud_common::registry::symbol::OneLineModelDef;
use ccineud_common::world::{Element, ElementPortRef, WaypointPortRef, World};
use ccineud_resources::registry::RegistryId;
use ccineud_util::id::Id;
use ccineud_util::math::{Rect, Vec2};

use crate::resources::Resources;

use super::merge::MergeView;

/// Half side of the placeholder rectangle of an element without a symbol, in
/// schematic metres.
pub(crate) const PLACEHOLDER_HALF_SIZE: f32 = 1.0;

/// Safety gap between a symbol's bounds and a routed line, in schematic metres.
pub(crate) const ROUTE_CLEARANCE: f32 = 0.2;

/// Maps one symbol-local point through a single-line placement.
pub(crate) fn transform_schematic(placement: SchematicPlacement, point: Vec2<f32>) -> Vec2<f32> {
    let (sin, cos) = placement.yaw.sin_cos();
    Vec2::new(
        placement.pos.x + point.x * cos - point.y * sin,
        placement.pos.y + point.x * sin + point.y * cos,
    )
}

/// Single-line model of one element instance through the document bindings.
///
/// `None` means the element's model binding failed or the resource pack has no
/// model for the element's `element_meta` entry.
pub(crate) fn element_symbol<'a>(
    world: &World,
    resources: &'a Resources,
    bindings: &ResourceBindings,
    element: Id<Element>,
) -> Option<&'a OneLineModelDef> {
    let instance = world.data.elements.get(element.index())?;
    let binding = bindings.element(instance.proto)?;
    if binding.one_line_error.is_some() {
        return None;
    }
    resources.one_line_model_at(binding.one_line_model?)
}

/// Single-line model of a placement preview, where no world instance exists.
///
/// The preview uses the same document bindings as placed elements; every
/// `merged(group)` query is false. `None` means the element has no usable model.
pub(crate) fn preview_symbol<'a>(
    resources: &'a Resources,
    bindings: &ResourceBindings,
    proto: RegistryId<ElementDef>,
) -> Option<&'a OneLineModelDef> {
    let binding = bindings.element(proto)?;
    if binding.one_line_error.is_some() {
        return None;
    }
    resources.one_line_model_at(binding.one_line_model?)
}

/// Effective model port index of one external port under the current merge
/// state. Merged port groups resolve every member to the group's main port.
pub(crate) fn resolved_port_index(
    model: &OneLineModelDef,
    merge_view: &MergeView,
    element: Id<Element>,
    port_index: u16,
) -> Option<u16> {
    let group = *model.port_group.get(usize::from(port_index))?;
    if merge_view.port_group_merged(element, group) {
        let definition = model.port_group_def.get(usize::from(group))?;
        let main = definition.main_port;
        (usize::from(main) < model.ports.len()).then_some(main)
    } else {
        (usize::from(port_index) < model.ports.len()).then_some(port_index)
    }
}

/// Effective port index when the port marker is visible: merged non-main ports
/// are hidden and resolved only through :meth:`resolved_port_index` for
/// routing and anchors.
pub(crate) fn visible_port_index(
    model: &OneLineModelDef,
    merge_view: &MergeView,
    element: Id<Element>,
    port_index: u16,
) -> Option<u16> {
    let group = *model.port_group.get(usize::from(port_index))?;
    if merge_view.port_group_merged(element, group) {
        let main = model.port_group_def.get(usize::from(group))?.main_port;
        (main == port_index).then_some(main)
    } else {
        (usize::from(port_index) < model.ports.len()).then_some(port_index)
    }
}

/// Placement of one element in one drawing: the drag candidate for the moved
/// element, the stored placement for every other element.
pub(crate) fn element_placement(
    world: &World,
    element: Id<Element>,
    candidate: Option<(Id<Element>, SchematicPlacement)>,
) -> Option<SchematicPlacement> {
    let instance = world.data.elements.get(element.index())?;
    Some(match candidate {
        Some((moved, placement)) if moved == element => placement,
        _ => instance.schematic,
    })
}

/// Single-line position of one element port anchor under an explicit placement.
///
/// The anchor is resolved through the model binding and the current merge
/// state; a merged port group resolves to its main port anchor.
pub(crate) fn schematic_port_anchor_at(
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    merge_view: &MergeView,
    port: ElementPortRef,
    placement: SchematicPlacement,
) -> Option<Vec2<f32>> {
    let model = element_symbol(world, resources, bindings, port.element)?;
    let resolved = resolved_port_index(model, merge_view, port.element, port.port.index())?;
    let anchor = model.ports.get(usize::from(resolved))?;
    Some(transform_schematic(placement, anchor.pos))
}

/// Single-line position of one element port anchor at its stored placement.
pub(crate) fn schematic_port_anchor(
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    merge_view: &MergeView,
    port: ElementPortRef,
) -> Option<Vec2<f32>> {
    let placement = element_placement(world, port.element, None)?;
    schematic_port_anchor_at(world, resources, bindings, merge_view, port, placement)
}

/// Axis-aligned rectangle of a symbol-local rectangle after a placement.
///
/// A rotated symbol is covered by its transformed bounding rectangle. Returns
/// `None` when any corner is not finite.
pub(crate) fn transform_rect(placement: SchematicPlacement, rect: Rect) -> Option<Rect> {
    if !rect.min.x.is_finite()
        || !rect.min.y.is_finite()
        || !rect.max.x.is_finite()
        || !rect.max.y.is_finite()
        || !placement.pos.x.is_finite()
        || !placement.pos.y.is_finite()
        || !placement.yaw.is_finite()
    {
        return None;
    }
    let mut bounds = Rect::EMPTY;
    for corner in [
        Vec2::new(rect.min.x, rect.min.y),
        Vec2::new(rect.max.x, rect.min.y),
        Vec2::new(rect.max.x, rect.max.y),
        Vec2::new(rect.min.x, rect.max.y),
    ] {
        let point = transform_schematic(placement, corner);
        bounds.min.x = bounds.min.x.min(point.x);
        bounds.min.y = bounds.min.y.min(point.y);
        bounds.max.x = bounds.max.x.max(point.x);
        bounds.max.y = bounds.max.y.max(point.y);
    }
    bounds.min.x.is_finite().then_some(bounds).filter(|bounds| {
        bounds.min.y.is_finite() && bounds.max.x.is_finite() && bounds.max.y.is_finite()
    })
}

/// Placeholder rectangle of an element without a symbol.
pub(crate) fn placeholder_rect(center: Vec2<f32>) -> Rect {
    Rect::from_corners(
        Vec2::new(
            center.x - PLACEHOLDER_HALF_SIZE,
            center.y - PLACEHOLDER_HALF_SIZE,
        ),
        Vec2::new(
            center.x + PLACEHOLDER_HALF_SIZE,
            center.y + PLACEHOLDER_HALF_SIZE,
        ),
    )
}

/// Axis-aligned symbol bounds of one element at an explicit placement, or the
/// placeholder rectangle when the resource pack has no symbol.
pub(crate) fn element_bounds_at(
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    merge_view: &MergeView,
    element: Id<Element>,
    placement: SchematicPlacement,
) -> Option<Rect> {
    let _ = merge_view;
    match element_symbol(world, resources, bindings, element) {
        Some(model) => transform_rect(placement, model.bounds),
        None => {
            if placement.pos.x.is_finite() && placement.pos.y.is_finite() {
                Some(placeholder_rect(placement.pos))
            } else {
                None
            }
        }
    }
}

/// Obstacle rectangle of one element: its bounds expanded by the safety gap.
///
/// `None` means the element has no usable geometry (missing object or
/// non-finite coordinates); it then contributes no obstacle.
pub(crate) fn element_obstacle(
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    merge_view: &MergeView,
    element: Id<Element>,
    placement: SchematicPlacement,
) -> Option<Rect> {
    let bounds = element_bounds_at(world, resources, bindings, merge_view, element, placement)?;
    let mut rect = bounds;
    rect.min.x -= ROUTE_CLEARANCE;
    rect.min.y -= ROUTE_CLEARANCE;
    rect.max.x += ROUTE_CLEARANCE;
    rect.max.y += ROUTE_CLEARANCE;
    (rect.min.x.is_finite()
        && rect.min.y.is_finite()
        && rect.max.x.is_finite()
        && rect.max.y.is_finite())
    .then_some(rect)
}

/// Resolved geometry of one external port under an explicit placement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PortGeometry {
    /// Anchor position in schematic metres.
    pub(crate) anchor: Vec2<f32>,
    /// Preferred outgoing direction after placement rotation; zero means any
    /// direction.
    pub(crate) direction: Vec2<f32>,
}

/// Last usable geometry of one element, for change comparison and obstacle
/// queries.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ElementGeometry {
    /// Expanded obstacle rectangle.
    pub(crate) obstacle: Rect,
    /// Bounds before expansion (symbol bounds or placeholder).
    pub(crate) bounds: Rect,
    /// Port anchors of the selected symbol variant; empty without a symbol.
    pub(crate) ports: Vec<PortGeometry>,
    /// Passing point of a waypoint hosted by this element.
    pub(crate) waypoint: Vec2<f32>,
}

/// Resolves one element's full routing geometry at the candidate placement.
///
/// The returned value is `None` when the element or its placement is not
/// usable; callers treat such an element as contributing no obstacle and no
/// anchored port.
pub(crate) fn element_geometry(
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    merge_view: &MergeView,
    element: Id<Element>,
    candidate: Option<(Id<Element>, SchematicPlacement)>,
) -> Option<ElementGeometry> {
    let instance = world.data.elements.get(element.index())?;
    let placement = match candidate {
        Some((moved, placement)) if moved == element => placement,
        _ => instance.schematic,
    };
    if !placement.pos.x.is_finite() || !placement.pos.y.is_finite() || !placement.yaw.is_finite() {
        return None;
    }
    let bounds = element_bounds_at(world, resources, bindings, merge_view, element, placement)?;
    let obstacle = element_obstacle(world, resources, bindings, merge_view, element, placement)?;
    let ports = match element_symbol(world, resources, bindings, element) {
        Some(model) => (0..model.ports.len())
            .map(|port_index| {
                let resolved = u16::try_from(port_index)
                    .ok()
                    .and_then(|port_index| {
                        resolved_port_index(model, merge_view, element, port_index)
                    })
                    .unwrap_or(0);
                let symbol_port = &model.ports[usize::from(resolved)];
                let anchor = transform_schematic(placement, symbol_port.pos);
                let (sin, cos) = placement.yaw.sin_cos();
                let direction = Vec2::new(
                    symbol_port.direction.x * cos - symbol_port.direction.y * sin,
                    symbol_port.direction.x * sin + symbol_port.direction.y * cos,
                );
                PortGeometry {
                    anchor,
                    direction: if anchor.x.is_finite()
                        && anchor.y.is_finite()
                        && direction.x.is_finite()
                        && direction.y.is_finite()
                    {
                        direction
                    } else {
                        Vec2::ZERO
                    },
                }
            })
            .collect(),
        None => Vec::new(),
    };
    Some(ElementGeometry {
        obstacle,
        bounds,
        ports,
        waypoint: placement.pos,
    })
}

/// Passing point of one element waypoint.
pub(crate) fn waypoint_position(
    world: &World,
    waypoint: WaypointPortRef,
    candidate: Option<(Id<Element>, SchematicPlacement)>,
) -> Option<Vec2<f32>> {
    let placement = element_placement(world, waypoint.element, candidate)?;
    (placement.pos.x.is_finite() && placement.pos.y.is_finite()).then_some(placement.pos)
}

/// Clips a point that lies inside `rect` to the nearest edge of the
/// rectangle.
pub(crate) fn clip_to_rect_edge(point: Vec2<f32>, rect: Rect) -> Vec2<f32> {
    if !rect.contains(point) {
        return point;
    }
    let distances = [
        (point.x - rect.min.x, Vec2::new(rect.min.x, point.y)),
        (rect.max.x - point.x, Vec2::new(rect.max.x, point.y)),
        (point.y - rect.min.y, Vec2::new(point.x, rect.min.y)),
        (rect.max.y - point.y, Vec2::new(point.x, rect.max.y)),
    ];
    let edge = distances
        .into_iter()
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, point)| point)
        .unwrap_or(point);
    if edge.x.is_finite() && edge.y.is_finite() {
        edge
    } else {
        point
    }
}

/// Boundary point of `rect` facing `towards`, when starting from `from`.
///
/// `from` is usually the element centre; a ray from it towards `towards` leaves
/// the rectangle at the returned point. A degenerate ray picks the right edge.
pub(crate) fn boundary_point_towards(rect: Rect, from: Vec2<f32>, towards: Vec2<f32>) -> Vec2<f32> {
    if !rect.contains(from) {
        return clip_to_rect_edge(from, rect);
    }
    let delta = towards - from;
    if delta.x.abs() <= 1e-6 && delta.y.abs() <= 1e-6 {
        return Vec2::new(rect.max.x, from.y);
    }
    let mut t = f32::INFINITY;
    if delta.x > 1e-6 {
        t = t.min((rect.max.x - from.x) / delta.x);
    } else if delta.x < -1e-6 {
        t = t.min((rect.min.x - from.x) / delta.x);
    }
    if delta.y > 1e-6 {
        t = t.min((rect.max.y - from.y) / delta.y);
    } else if delta.y < -1e-6 {
        t = t.min((rect.min.y - from.y) / delta.y);
    }
    if !t.is_finite() || t < 0.0 {
        return Vec2::new(rect.max.x, from.y);
    }
    let point = Vec2::new(from.x + delta.x * t, from.y + delta.y * t);
    if point.x.is_finite() && point.y.is_finite() {
        point
    } else {
        Vec2::new(rect.max.x, from.y)
    }
}
