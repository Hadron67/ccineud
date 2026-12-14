//! The single-line diagram view.
//!
//! Every object is drawn in schematic-plane metres through the shared view
//! matrix, so geometry, stroke widths and text scale with the camera. The
//! renderer draws line routes and the connector segments between element ports
//! and route ends, terminal nodes, element symbols (variant selection and
//! `DrawInst` replay), port markers, the draft wire, the selection/hover
//! overlay and the labels. A missing symbol becomes a placeholder rectangle
//! labelled with the stable element key; a missing text part falls back to its
//! key or to nothing, never to a panic.

use ccineud_common::expression::{EvalScope, FormalArg, ParamSource, Value};
use ccineud_common::math::{SchematicPlacement, Vec3};
use ccineud_common::registry::element::{ElementDef, ElementPort};
use ccineud_common::registry::symbol::{
    DrawInst, StrokeStyle, TextAlign as SymbolTextAlign, TextLabel, TextPart,
};
use ccineud_common::registry::RegistryId;
use ccineud_common::registry::{L10nKey, RegistryKey};
use ccineud_common::world::{Element, ElementPortRef, Line, World};
use ccineud_util::id::Id;
use ccineud_util::math::{Rect, Rgba, Vec2};

use crate::gfx::{screen_transform, Mat4, RenderApi, TextAlign, TextRun, Vec4, Vertex};
use crate::resources::Resources;
use crate::view::{
    draw_triangles, element_symbol, grow_rect, push_rect, push_rect_outline, push_segment,
    push_stroke, schematic_port_anchor, schematic_port_anchor_at, transform_schematic, valid_pane,
    view_projection, Draft, Hit, Selection, ViewDocument, ViewKind, ViewState,
};

/// Number of segments of a replayed circle and of the fan filling it.
const CIRCLE_SEGMENTS: usize = 24;

/// Half side of one line terminal node, in schematic metres.
const NODE_HALF_SIZE: f32 = 0.06;

/// Half side of one port marker, in schematic metres.
const PORT_HALF_SIZE: f32 = 0.08;

/// Stroke width of overlays, outlines and draft geometry, in schematic metres.
const OVERLAY_WIDTH: f32 = 0.06;

/// Stroke width of line routes and their terminal connectors, in schematic
/// metres; equal to the built-in symbol ink so the two meet seamlessly.
const ROUTE_WIDTH: f32 = 0.06;

/// Zoom in logical pixels per metre below which only selected or hovered
/// objects show their labels.
const LABEL_ZOOM: f32 = 12.0;

/// Text height of an element label, in schematic metres.
const ELEMENT_LABEL_SIZE: f32 = 0.6;

/// Text height of a line label, in schematic metres.
const LINE_LABEL_SIZE: f32 = 0.5;

/// Distance between a symbol bounds and its label, in schematic metres.
const LABEL_GAP: f32 = 0.4;

/// Half side of the placeholder rectangle of an element without a symbol, in
/// schematic metres.
const PLACEHOLDER_HALF_SIZE: f32 = 1.0;

/// Ink of line routes, terminal nodes and labels.
const INK: Rgba = Rgba::rgb(32, 32, 32);

/// Ink of an unconnected port marker.
const OPEN_PORT_INK: Rgba = Rgba::rgb(120, 120, 120);

/// Ink of the placeholder symbol and its stable-key label.
const PLACEHOLDER_INK: Rgba = Rgba::rgb(150, 80, 80);

/// Paper colour of the single-line diagram behind its dark ink.
const PAPER: Rgba = Rgba::rgb(230, 234, 240);

/// Overlay colour of the selection: bright blue.
const SELECTION_INK: Rgba = Rgba::rgb(48, 120, 240);

/// Overlay colour of the hover: amber.
const HOVER_INK: Rgba = Rgba::rgb(240, 170, 40);

/// Colour of the uncommitted draft segment: teal, distinct from both overlays.
const PREVIEW_INK: Rgba = Rgba::rgb(20, 150, 140);

/// Fixed view basis of the single-line diagram: top-down.
///
/// Screen right is world `+x`, screen up is world `+y` and the camera looks
/// down the `-z` axis, so schematic `Vec2` positions are plan metres read
/// directly. The projection is orthographic.
pub(crate) fn basis() -> Mat4 {
    Mat4::basis(
        Vec3::new(1.0, 0.0, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(0.0, 0.0, -1.0),
    )
}

/// Formal arguments of one expression with instance parameters as their
/// source.
///
/// This is the renderer's copy of the private parameter scope of the view
/// module; it only reads instance parameters, because line length and output
/// columns are not part of the first version of the frame.
struct InstanceScope<'a> {
    /// Parameter values of the instance, in definition order.
    params: &'a [Value],
    /// Declared arguments of the expression being evaluated.
    formals: &'a [FormalArg],
}

impl EvalScope for InstanceScope<'_> {
    /// Reads one instance parameter; line length and outputs yield no value.
    fn param(&self, index: u32) -> Option<Value> {
        let formal = self.formals.get(index as usize)?;
        match formal.source {
            ParamSource::Param(slot) => self.params.get(slot as usize).cloned(),
            ParamSource::LineLength | ParamSource::Output(_) => None,
        }
    }
}

/// Element whose single-line placement is being previewed by a drag.
#[derive(Copy, Clone, Debug, PartialEq)]
struct DraggedElement {
    /// Element being moved.
    element: Id<Element>,
    /// Candidate placement under the pointer.
    placement: SchematicPlacement,
}

/// Placement override of the element being dragged, if any.
fn dragged_element(view: &ViewState) -> Option<DraggedElement> {
    match &view.draft {
        Some(Draft::MoveElement {
            element, placement, ..
        }) => Some(DraggedElement {
            element: *element,
            placement: *placement,
        }),
        _ => None,
    }
}

/// Placement one element has in this drawing: the drag preview for the moved
/// element and the stored placement for every other element.
fn placement_of(
    world: &World,
    element: Id<Element>,
    dragged: Option<DraggedElement>,
) -> Option<SchematicPlacement> {
    let instance = world.data.elements.get(element.index())?;
    Some(match dragged {
        Some(dragged) if dragged.element == element => dragged.placement,
        _ => instance.schematic,
    })
}

/// Port anchor of one element under the drag preview.
fn port_anchor(
    world: &World,
    resources: &Resources,
    port: ElementPortRef,
    dragged: Option<DraggedElement>,
) -> Option<Vec2<f32>> {
    let placement = placement_of(world, port.element, dragged)?;
    schematic_port_anchor_at(world, resources, port, placement)
}

/// Draws the whole single-line view in `viewport`.
pub(crate) fn render(
    host: &mut dyn RenderApi,
    viewport: Rect,
    view: &ViewState,
    document: ViewDocument<'_>,
    resources: &Resources,
) {
    if !valid_pane(viewport) {
        return;
    }
    host.set_depth_test(false);
    host.set_transform(&screen_transform(viewport));
    let mut background = Vec::new();
    push_rect(&mut background, viewport, PAPER);
    draw_triangles(host, &background);
    let projection = view_projection(view, viewport, document, resources);
    host.set_transform(&projection);
    let world = document.world;
    let dragged = dragged_element(view);

    draw_lines(host, world, resources, dragged);
    draw_elements(host, &projection, world, resources, dragged);
    draw_draft(host, view, world, resources);
    draw_overlay(host, view, world, resources, dragged);
    draw_labels(host, &projection, view, world, resources, dragged);
}

/// Draws the routes, the element-to-line connectors and the terminal nodes.
///
/// The visible ink of a line is [`line_ink`]: the stored route clipped to the
/// outside of the endpoint symbols, extended by the connector to each resolved
/// port anchor. An unresolved endpoint skips only its own connector; the
/// stored route is still drawn.
fn draw_lines(
    host: &mut dyn RenderApi,
    world: &World,
    resources: &Resources,
    dragged: Option<DraggedElement>,
) {
    let mut ink = Vec::new();
    let mut nodes = Vec::new();
    for (_, line) in world.data.lines.iter() {
        let path = line_ink(world, resources, line, dragged);
        if !path.is_empty() {
            push_stroke(&mut ink, &path, ROUTE_WIDTH, false, INK);
        }
        let from_anchor = port_anchor(world, resources, line.from_port, dragged);
        let to_anchor = port_anchor(world, resources, line.to_port, dragged);
        if let Some(pos) = from_anchor.or_else(|| line.schematic.first().copied()) {
            push_rect(&mut nodes, square(pos, NODE_HALF_SIZE), INK);
        }
        if let Some(pos) = to_anchor.or_else(|| line.schematic.last().copied()) {
            push_rect(&mut nodes, square(pos, NODE_HALF_SIZE), INK);
        }
    }
    draw_triangles(host, &ink);
    draw_triangles(host, &nodes);
}

/// Visible ink path of one line in schematic metres.
///
/// The stored route is clipped to the outside of the endpoint symbols, so a
/// route derived from element centres does not cross the symbol art. The
/// connector from each resolved port anchor to the clipped route end makes the
/// wire reach its terminal. Missing symbols skip their clipping and missing
/// anchors skip their connector.
fn line_ink(
    world: &World,
    resources: &Resources,
    line: &Line,
    dragged: Option<DraggedElement>,
) -> Vec<Vec2<f32>> {
    if line.schematic.is_empty() {
        return Vec::new();
    }
    let mut route = line.schematic.clone();
    if let Some(bounds) = endpoint_bounds(world, resources, line.from_port, dragged) {
        trim_route_start(&mut route, bounds);
    }
    if let Some(bounds) = endpoint_bounds(world, resources, line.to_port, dragged) {
        route.reverse();
        trim_route_start(&mut route, bounds);
        route.reverse();
    }
    let mut path = Vec::with_capacity(route.len() + 2);
    if let Some(anchor) = port_anchor(world, resources, line.from_port, dragged) {
        path.push(anchor);
    }
    path.extend_from_slice(&route);
    if let Some(anchor) = port_anchor(world, resources, line.to_port, dragged) {
        path.push(anchor);
    }
    path
}

/// Axis-aligned schematic rectangle around the symbol of one endpoint.
fn endpoint_bounds(
    world: &World,
    resources: &Resources,
    port: ElementPortRef,
    dragged: Option<DraggedElement>,
) -> Option<Rect> {
    let bounds = element_symbol(world, resources, port.element)?.bounds;
    let placement = placement_of(world, port.element, dragged)?;
    let mut rect = Rect::EMPTY;
    for corner in [
        bounds.min,
        Vec2::new(bounds.min.x, bounds.max.y),
        Vec2::new(bounds.max.x, bounds.min.y),
        bounds.max,
    ] {
        grow_rect(&mut rect, transform_schematic(placement, corner));
    }
    Some(rect)
}

/// Removes the leading part of a route that lies inside `bounds`, leaving the
/// point where the route leaves it.
fn trim_route_start(points: &mut Vec<Vec2<f32>>, bounds: Rect) {
    loop {
        let Some(&first) = points.first() else {
            return;
        };
        if !bounds.contains(first) {
            return;
        }
        let Some(&second) = points.get(1) else {
            points.clear();
            return;
        };
        if bounds.contains(second) {
            points.remove(0);
            continue;
        }
        points[0] = rect_exit_point(first, second, bounds);
        return;
    }
}

/// Point where the segment from a point inside `rect` leaves it towards a
/// point outside.
fn rect_exit_point(inside: Vec2<f32>, outside: Vec2<f32>, rect: Rect) -> Vec2<f32> {
    let delta = outside - inside;
    let mut exit = 1.0f32;
    if delta.x > 0.0 {
        exit = exit.min((rect.max.x - inside.x) / delta.x);
    }
    if delta.x < 0.0 {
        exit = exit.min((rect.min.x - inside.x) / delta.x);
    }
    if delta.y > 0.0 {
        exit = exit.min((rect.max.y - inside.y) / delta.y);
    }
    if delta.y < 0.0 {
        exit = exit.min((rect.min.y - inside.y) / delta.y);
    }
    Vec2::new(inside.x + delta.x * exit, inside.y + delta.y * exit)
}

/// Draws every element symbol, port marker or placeholder.
fn draw_elements(
    host: &mut dyn RenderApi,
    projection: &Mat4,
    world: &World,
    resources: &Resources,
    dragged: Option<DraggedElement>,
) {
    let mut markers = Vec::new();
    for (index, element) in world.data.elements.iter() {
        let id = Id::new(index);
        let Some(placement) = placement_of(world, id, dragged) else {
            continue;
        };
        match element_symbol(world, resources, id) {
            Some(variant) => {
                for shape in &variant.shapes {
                    replay_shape(
                        host,
                        projection,
                        placement,
                        &shape.draw_insts,
                        &element.params,
                        resources,
                    );
                }
                for (slot, port) in variant.ports.iter().enumerate() {
                    let Ok(port_index) = u16::try_from(slot) else {
                        continue;
                    };
                    let reference = ElementPortRef {
                        element: id,
                        port: ElementPort::new(port_index),
                    };
                    let anchor = transform_schematic(placement, port.pos);
                    let rect = square(anchor, PORT_HALF_SIZE);
                    if port_is_connected(world, reference) {
                        push_rect(&mut markers, rect, INK);
                    } else {
                        push_rect_outline(&mut markers, rect, OVERLAY_WIDTH, OPEN_PORT_INK);
                    }
                }
            }
            None => {
                let rect = placeholder_rect(placement.pos);
                push_rect_outline(&mut markers, rect, OVERLAY_WIDTH, PLACEHOLDER_INK);
                let anchor =
                    Vec2::new(placement.pos.x, rect.min.y - LABEL_GAP - ELEMENT_LABEL_SIZE);
                draw_label(
                    host,
                    projection,
                    anchor,
                    element_key(world, element.proto),
                    ELEMENT_LABEL_SIZE,
                    TextAlign::Center,
                    PLACEHOLDER_INK,
                );
            }
        }
    }
    draw_triangles(host, &markers);
}

/// Replays one display list in order.
///
/// A path is accumulated between `BeginPath` and `EndPath`: `MoveTo` starts a
/// new subpath, the subpaths are filled with a fan and stroked segment by
/// segment, and a path left open by malformed content is dropped. `Circle` and
/// `Text` are self-contained and are drawn where they appear.
fn replay_shape(
    host: &mut dyn RenderApi,
    projection: &Mat4,
    placement: SchematicPlacement,
    draw_insts: &[DrawInst],
    params: &[Value],
    resources: &Resources,
) {
    let mut vertices = Vec::new();
    let mut stroke: Option<StrokeStyle> = None;
    let mut fill: Option<Rgba> = None;
    let mut current: Vec<Vec2<f32>> = Vec::new();
    let mut subpaths: Vec<Vec<Vec2<f32>>> = Vec::new();
    let mut open = false;
    for inst in draw_insts {
        match inst {
            DrawInst::BeginPath {
                stroke: path_stroke,
                fill: path_fill,
            } => {
                stroke = *path_stroke;
                fill = *path_fill;
                open = true;
                current.clear();
                subpaths.clear();
            }
            DrawInst::MoveTo(point) => {
                if !open {
                    continue;
                }
                if !current.is_empty() {
                    subpaths.push(std::mem::take(&mut current));
                }
                current.push(transform_schematic(placement, *point));
            }
            DrawInst::LineTo(point) => {
                if open {
                    current.push(transform_schematic(placement, *point));
                }
            }
            DrawInst::EndPath => {
                if !open {
                    continue;
                }
                if !current.is_empty() {
                    subpaths.push(std::mem::take(&mut current));
                }
                for subpath in &subpaths {
                    if let Some(color) = fill {
                        push_polygon_fill(&mut vertices, subpath, color);
                    }
                }
                draw_triangles(host, &vertices);
                vertices.clear();
                for subpath in &subpaths {
                    if let Some(style) = stroke {
                        push_stroke(&mut vertices, subpath, style.width, false, style.color);
                    }
                }
                draw_triangles(host, &vertices);
                vertices.clear();
                subpaths.clear();
                stroke = None;
                fill = None;
                open = false;
            }
            DrawInst::Circle {
                centre,
                radius,
                stroke: circle_stroke,
                fill: circle_fill,
            } => {
                push_circle(
                    &mut vertices,
                    placement,
                    *centre,
                    *radius,
                    *circle_stroke,
                    *circle_fill,
                );
                draw_triangles(host, &vertices);
                vertices.clear();
            }
            DrawInst::Text {
                pos,
                size,
                align,
                label,
                color,
            } => {
                let text = build_label(label, params, resources);
                draw_label(
                    host,
                    projection,
                    transform_schematic(placement, *pos),
                    &text,
                    *size,
                    text_align(*align),
                    *color,
                );
            }
        }
    }
}

/// Appends one filled or stroked circle in the current space.
fn push_circle(
    vertices: &mut Vec<Vertex>,
    placement: SchematicPlacement,
    centre: Vec2<f32>,
    radius: f32,
    stroke: Option<StrokeStyle>,
    fill: Option<Rgba>,
) {
    if !radius.is_finite() || radius <= 0.0 {
        return;
    }
    let ring = |ring_radius: f32| -> Vec<Vec2<f32>> {
        (0..CIRCLE_SEGMENTS)
            .map(|index| {
                let angle = std::f32::consts::TAU * index as f32 / CIRCLE_SEGMENTS as f32;
                let point = Vec2::new(
                    centre.x + ring_radius * angle.cos(),
                    centre.y + ring_radius * angle.sin(),
                );
                transform_schematic(placement, point)
            })
            .collect()
    };
    let centre = transform_schematic(placement, centre);
    if let Some(color) = fill {
        let ring = ring(radius);
        for index in 0..CIRCLE_SEGMENTS {
            let next = (index + 1) % CIRCLE_SEGMENTS;
            vertices.extend_from_slice(&[
                vertex(centre, color),
                vertex(ring[index], color),
                vertex(ring[next], color),
            ]);
        }
    }
    if let Some(style) = stroke {
        let outer = ring(radius + style.width * 0.5);
        let inner = ring((radius - style.width * 0.5).max(0.0));
        for index in 0..CIRCLE_SEGMENTS {
            let next = (index + 1) % CIRCLE_SEGMENTS;
            vertices.extend_from_slice(&[
                vertex(outer[index], style.color),
                vertex(outer[next], style.color),
                vertex(inner[next], style.color),
                vertex(outer[index], style.color),
                vertex(inner[next], style.color),
                vertex(inner[index], style.color),
            ]);
        }
    }
}

/// Builds the text of one label from its localized literals and expression
/// parts.
///
/// A missing localization entry falls back to its key and a failing or
/// mistyped expression contributes nothing; the renderer never fails on
/// content.
fn build_label(label: &TextLabel, params: &[Value], resources: &Resources) -> String {
    let mut text = String::new();
    for part in &label.parts {
        match part {
            TextPart::Literal(value) => text.push_str(value.as_str()),
            TextPart::L10n(key) => {
                let key = RegistryKey::<L10nKey>::from_str(key.as_str());
                text.push_str(resources.text(&key).unwrap_or(key.as_str()));
            }
            TextPart::Number { expr, decimals } => {
                let scope = InstanceScope {
                    params,
                    formals: &expr.typ().formal_args,
                };
                if let Ok(value) = expr.eval_f64(&scope) {
                    let decimals = usize::from(*decimals);
                    text.push_str(&format!("{value:.decimals$}"));
                }
            }
            TextPart::Text { expr } => {
                let scope = InstanceScope {
                    params,
                    formals: &expr.typ().formal_args,
                };
                if let Ok(Value::Text(value)) = expr.eval(&scope) {
                    text.push_str(&value);
                }
            }
        }
    }
    text
}

/// Maps a symbol text alignment onto the host text alignment.
fn text_align(align: SymbolTextAlign) -> TextAlign {
    match align {
        SymbolTextAlign::Left => TextAlign::Left,
        SymbolTextAlign::Center => TextAlign::Center,
        SymbolTextAlign::Right => TextAlign::Right,
    }
}

/// Stable key of an element definition, or `?` when the handle does not
/// resolve.
fn element_key(world: &World, proto: RegistryId<ElementDef>) -> &str {
    world
        .behavior_pack()
        .element_def
        .key_of(proto)
        .unwrap_or("?")
}

/// Displayed name of one element: the instance override, then the localized
/// metadata name, then the stable key.
fn element_name<'a>(world: &'a World, resources: &'a Resources, element: &'a Element) -> &'a str {
    if !element.display_name.is_empty() {
        return element.display_name.as_ref();
    }
    let key = element_key(world, element.proto);
    resources
        .element_meta(key)
        .and_then(|meta| resources.text(&meta.name))
        .unwrap_or(key)
}

/// Displayed name of one line: the instance override, then the localized
/// definition name, then the stable key.
fn line_name<'a>(world: &'a World, resources: &'a Resources, line: &'a Line) -> &'a str {
    if !line.display_name.is_empty() {
        return line.display_name.as_ref();
    }
    let pack = world.behavior_pack();
    let key = pack.line_def.key_of(line.proto).unwrap_or("?");
    match pack.line_def.get(line.proto) {
        Some(definition) => resources.text(&definition.name).unwrap_or(key),
        None => key,
    }
}

/// Whether an element needs its label even below the label zoom threshold.
fn element_focused(view: &ViewState, id: Id<Element>) -> bool {
    view.selection.contains(&Selection::Element(id))
        || matches!(view.hover, Some(Hit::Element(hovered)) if hovered == id)
        || matches!(view.hover, Some(Hit::ElementPort(port)) if port.element == id)
}

/// Whether a line needs its label even below the label zoom threshold.
fn line_focused(view: &ViewState, id: Id<Line>) -> bool {
    view.selection.contains(&Selection::Line(id))
        || matches!(view.hover, Some(Hit::Line(hovered)) if hovered == id)
}

/// Point at half the arc length of a polyline, or `None` for no point.
fn polyline_midpoint(points: &[Vec2<f32>]) -> Option<Vec2<f32>> {
    let first = *points.first()?;
    let mut total = 0.0;
    for pair in points.windows(2) {
        total += (pair[1] - pair[0]).length();
    }
    if !total.is_finite() || total <= 0.0 {
        return Some(first);
    }
    let mut remaining = total * 0.5;
    for pair in points.windows(2) {
        let delta = pair[1] - pair[0];
        let length = delta.length();
        if length >= remaining {
            let t = if length > 0.0 {
                remaining / length
            } else {
                0.0
            };
            return Some(Vec2::new(pair[0].x + delta.x * t, pair[0].y + delta.y * t));
        }
        remaining -= length;
    }
    points.last().copied()
}

/// Draws the committed draft wire, its first port marker and the preview to
/// the hovered port.
///
/// The view stores no pointer position, so a preview exists only while the
/// hover names a port. A pan draft draws nothing.
fn draw_draft(host: &mut dyn RenderApi, view: &ViewState, world: &World, resources: &Resources) {
    let Some(Draft::Wire { from, points }) = &view.draft else {
        return;
    };
    let Some(anchor) = schematic_port_anchor(world, resources, *from) else {
        return;
    };
    let mut vertices = Vec::new();
    let mut path = vec![anchor];
    for point in points {
        path.push(*point);
    }
    push_stroke(&mut vertices, &path, OVERLAY_WIDTH, false, INK);
    let last = path.last().copied().unwrap_or(anchor);
    push_rect(
        &mut vertices,
        square(anchor, PORT_HALF_SIZE * 1.5),
        SELECTION_INK,
    );
    if let Some(Hit::ElementPort(port)) = view.hover {
        if let Some(target) = schematic_port_anchor(world, resources, port) {
            push_segment(&mut vertices, last, target, OVERLAY_WIDTH, PREVIEW_INK);
        }
    }
    draw_triangles(host, &vertices);
}

/// Draws the selection and hover overlay.
fn draw_overlay(
    host: &mut dyn RenderApi,
    view: &ViewState,
    world: &World,
    resources: &Resources,
    dragged: Option<DraggedElement>,
) {
    let mut vertices = Vec::new();
    for selection in &view.selection {
        match selection {
            Selection::Element(id) => {
                elements_overlay(&mut vertices, world, resources, *id, dragged)
            }
            Selection::Line(id) => {
                if let Some(line) = world.data.lines.get(id.index()) {
                    let path = line_ink(world, resources, line, dragged);
                    push_stroke(&mut vertices, &path, OVERLAY_WIDTH, false, SELECTION_INK);
                }
            }
        }
    }
    if let Some(Hit::Line(id)) = view.hover {
        if !view.selection.contains(&Selection::Line(id)) {
            if let Some(line) = world.data.lines.get(id.index()) {
                let path = line_ink(world, resources, line, dragged);
                push_stroke(&mut vertices, &path, OVERLAY_WIDTH, false, HOVER_INK);
            }
        }
    }
    if let Some(Hit::ElementPort(port)) = view.hover {
        if let Some(anchor) = port_anchor(world, resources, port, dragged) {
            push_rect(
                &mut vertices,
                square(anchor, PORT_HALF_SIZE * 1.5),
                HOVER_INK,
            );
        }
    }
    draw_triangles(host, &vertices);
}

/// Appends the selection outline of one element: its symbol bounds, or the
/// placeholder rectangle when the symbol is missing.
fn elements_overlay(
    vertices: &mut Vec<Vertex>,
    world: &World,
    resources: &Resources,
    id: Id<Element>,
    dragged: Option<DraggedElement>,
) {
    let Some(placement) = placement_of(world, id, dragged) else {
        return;
    };
    match element_symbol(world, resources, id) {
        Some(variant) => push_placement_rect(
            vertices,
            placement,
            variant.bounds,
            OVERLAY_WIDTH,
            SELECTION_INK,
        ),
        None => push_rect_outline(
            vertices,
            placeholder_rect(placement.pos),
            OVERLAY_WIDTH,
            SELECTION_INK,
        ),
    }
}

/// Draws element and line labels below or above their geometry.
///
/// Below [`LABEL_ZOOM`] only selected or hovered objects are labelled, so a
/// zoomed-out diagram stays readable.
fn draw_labels(
    host: &mut dyn RenderApi,
    projection: &Mat4,
    view: &ViewState,
    world: &World,
    resources: &Resources,
    dragged: Option<DraggedElement>,
) {
    let show_all = view.camera(ViewKind::Schematic).zoom >= LABEL_ZOOM;
    for (index, element) in world.data.elements.iter() {
        let id = Id::new(index);
        if !show_all && !element_focused(view, id) {
            continue;
        }
        let Some(variant) = element_symbol(world, resources, id) else {
            continue;
        };
        let Some(placement) = placement_of(world, id, dragged) else {
            continue;
        };
        let local = Vec2::new(
            variant.bounds.center().x,
            variant.bounds.min.y - LABEL_GAP - ELEMENT_LABEL_SIZE,
        );
        let anchor = transform_schematic(placement, local);
        draw_label(
            host,
            projection,
            anchor,
            element_name(world, resources, element),
            ELEMENT_LABEL_SIZE,
            TextAlign::Center,
            INK,
        );
    }
    for (index, line) in world.data.lines.iter() {
        let id = Id::new(index);
        if !show_all && !line_focused(view, id) {
            continue;
        }
        let Some(midpoint) = polyline_midpoint(&line.schematic) else {
            continue;
        };
        let anchor = Vec2::new(midpoint.x, midpoint.y + LABEL_GAP);
        draw_label(
            host,
            projection,
            anchor,
            line_name(world, resources, line),
            LINE_LABEL_SIZE,
            TextAlign::Center,
            INK,
        );
    }
}

/// Appends the fan triangles that fill a convex polygon.
fn push_polygon_fill(vertices: &mut Vec<Vertex>, points: &[Vec2<f32>], color: Rgba) {
    if points.len() < 3 {
        return;
    }
    for index in 1..points.len() - 1 {
        vertices.extend_from_slice(&[
            vertex(points[0], color),
            vertex(points[index], color),
            vertex(points[index + 1], color),
        ]);
    }
}

/// One vertex of a planar batch in the current space.
fn vertex(pos: Vec2<f32>, color: Rgba) -> Vertex {
    Vertex {
        pos: Vec4::point(pos.x, pos.y, 0.0),
        color,
    }
}

/// Axis-aligned square of the given half side around `center`.
fn square(center: Vec2<f32>, half: f32) -> Rect {
    Rect::from_corners(
        Vec2::new(center.x - half, center.y - half),
        Vec2::new(center.x + half, center.y + half),
    )
}

/// Placeholder rectangle of an element without a symbol.
fn placeholder_rect(center: Vec2<f32>) -> Rect {
    square(center, PLACEHOLDER_HALF_SIZE)
}

/// Appends the outline of a symbol-local rectangle transformed by a placement.
fn push_placement_rect(
    vertices: &mut Vec<Vertex>,
    placement: SchematicPlacement,
    rect: Rect,
    width: f32,
    color: Rgba,
) {
    let corners = [
        Vec2::new(rect.min.x, rect.min.y),
        Vec2::new(rect.max.x, rect.min.y),
        Vec2::new(rect.max.x, rect.max.y),
        Vec2::new(rect.min.x, rect.max.y),
    ]
    .map(|point| transform_schematic(placement, point));
    for index in 0..4 {
        push_segment(
            vertices,
            corners[index],
            corners[(index + 1) % 4],
            width,
            color,
        );
    }
}

/// Whether any line endpoint references `port`.
fn port_is_connected(world: &World, port: ElementPortRef) -> bool {
    world
        .data
        .lines
        .iter()
        .any(|(_, line)| line.from_port == port || line.to_port == port)
}

/// Submits one text run in the current space, skipping empty text.
fn draw_label(
    host: &mut dyn RenderApi,
    projection: &Mat4,
    pos: Vec2<f32>,
    text: &str,
    size: f32,
    align: TextAlign,
    color: Rgba,
) {
    if text.is_empty() {
        return;
    }
    let flip = Mat4::translation(pos.x, pos.y, 0.0)
        .mul(Mat4::scale(1.0, -1.0, 1.0))
        .mul(Mat4::translation(-pos.x, -pos.y, 0.0));
    host.set_transform(&projection.mul(flip));
    host.draw_text(&TextRun {
        pos: Vec4::point(pos.x, pos.y, 0.0),
        text,
        size,
        color,
        align,
    });
    host.set_transform(projection);
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{line_ink, render};
    use crate::gfx::{Mat4, Primitive, RenderApi, TextRun, Vertex};
    use crate::resources::Resources;
    use crate::view::{element_symbol, Draft, ViewDocument, ViewKind, ViewState};
    use ccineud_common::expression::{FormalArg, Function, FunctionType, Inst, ParamSource, Type};
    use ccineud_common::math::{SchematicPlacement, Transform, Vec3};
    use ccineud_common::proto::DocumentIds;
    use ccineud_common::registry::element::{ElementDef, ElementPort, InternalNet, PortDef};
    use ccineud_common::registry::line::{Characteristics, LineDef};
    use ccineud_common::registry::symbol::{
        DrawInst, OneLineSymbolDef, StrokeStyle, SymbolPort, SymbolShape, SymbolVariant,
        TextAlign as SymbolTextAlign, TextLabel, TextPart,
    };
    use ccineud_common::registry::tag::TagSet;
    use ccineud_common::registry::tile::TileRegistry;
    use ccineud_common::registry::{
        BehaviorPack, ContentHash, Registry, RegistryBuilder, RegistryId, ResourcePack,
        SCHEMA_VERSION,
    };
    use ccineud_common::world::{ElementPortRef, World};
    use ccineud_util::math::{Rect, Rgba, Vec2};
    use ccineud_util::str::Str;

    /// Host seam that records every submitted batch and text.
    #[derive(Default)]
    struct RecordingApi {
        /// Triangle batches in submission order.
        triangles: Vec<Vec<Vertex>>,
        /// Line batches in submission order.
        lines: Vec<Vec<Vertex>>,
        /// Text runs in submission order.
        texts: Vec<String>,
        /// Transform calls.
        transforms: usize,
        /// Depth-test calls in submission order.
        depth: Vec<bool>,
    }

    impl RenderApi for RecordingApi {
        fn clear(&mut self, _color: Rgba) {}

        fn set_transform(&mut self, _transform: &Mat4) {
            self.transforms += 1;
        }

        fn set_depth_test(&mut self, enabled: bool) {
            self.depth.push(enabled);
        }

        fn set_scissor(&mut self, _rect: Option<Rect>) {}

        fn draw(&mut self, primitive: Primitive, vertices: &[Vertex]) {
            match primitive {
                Primitive::Triangles => self.triangles.push(vertices.to_vec()),
                Primitive::Lines => self.lines.push(vertices.to_vec()),
            }
        }

        fn draw_text(&mut self, text: &TextRun<'_>) {
            self.texts.push(text.text.to_string());
        }
    }

    fn pane() -> Rect {
        Rect::from_corners(Vec2::ZERO, Vec2::new(400.0, 300.0))
    }

    fn document<'a>(world: &'a World, ids: &'a DocumentIds) -> ViewDocument<'a> {
        ViewDocument {
            world,
            ids,
            frame: None,
            diagnostics: &[],
        }
    }

    fn view() -> ViewState {
        let mut view = ViewState::new();
        view.kind = ViewKind::Schematic;
        view
    }

    fn empty_resources() -> Resources {
        Resources::new(ResourcePack {
            l10n: Registry::default(),
            element_meta: Registry::default(),
            symbol: Registry::default(),
            model: Registry::default(),
        })
    }

    fn resources_with_symbol(key: &str, symbol: OneLineSymbolDef) -> Resources {
        let mut symbols = RegistryBuilder::new();
        symbols.add(key, symbol);
        Resources::new(ResourcePack {
            l10n: Registry::default(),
            element_meta: Registry::default(),
            symbol: symbols.finish().expect("the test key is unique"),
            model: Registry::default(),
        })
    }

    fn element_def(ports: usize) -> ElementDef {
        let ports = (0..ports)
            .map(|index| PortDef {
                nets: HashSet::from([InternalNet::new(index as u16)]),
            })
            .collect();
        ElementDef {
            tags: TagSet::default(),
            ports,
            waypoint_count: 0,
            primitives: Vec::new(),
            params: Vec::new(),
            outputs: Vec::new(),
        }
    }

    fn power_pack(element: ElementDef, line: Option<LineDef>) -> BehaviorPack {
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

    fn symbol_port(x: f32, direction: Vec2<f32>) -> SymbolPort {
        SymbolPort {
            pos: Vec2::new(x, 0.0),
            direction,
            phase_group: 0,
            phase_group_port_priority: 0,
        }
    }

    fn variant(shapes: Vec<SymbolShape>, ports: Vec<SymbolPort>) -> SymbolVariant {
        SymbolVariant {
            predicate: None,
            shapes,
            ports,
            bounds: Rect::from_corners(Vec2::new(-2.0, -2.0), Vec2::new(2.0, 2.0)),
        }
    }

    fn simple_symbol() -> OneLineSymbolDef {
        OneLineSymbolDef {
            name: ccineud_common::registry::RegistryKey::from_lit("l10n.symbol.test"),
            variants: vec![variant(
                Vec::new(),
                vec![
                    symbol_port(-1.0, Vec2::new(-1.0, 0.0)),
                    symbol_port(1.0, Vec2::new(1.0, 0.0)),
                ],
            )],
        }
    }

    /// Whether the drawn view geometry covers `point`, ignoring the paper
    /// batch submitted before it.
    fn covered(api: &RecordingApi, point: Vec2<f32>) -> bool {
        api.triangles
            .iter()
            .skip(1)
            .flat_map(|batch| batch.chunks_exact(3))
            .any(|triangle| {
                let corner = |vertex: &Vertex| Vec2::new(vertex.pos.x, vertex.pos.y);
                in_triangle(
                    point,
                    corner(&triangle[0]),
                    corner(&triangle[1]),
                    corner(&triangle[2]),
                )
            })
    }

    fn in_triangle(point: Vec2<f32>, a: Vec2<f32>, b: Vec2<f32>, c: Vec2<f32>) -> bool {
        let edge = |from: Vec2<f32>, to: Vec2<f32>| {
            (to.x - from.x) * (point.y - from.y) - (to.y - from.y) * (point.x - from.x)
        };
        let ab = edge(a, b);
        let bc = edge(b, c);
        let ca = edge(c, a);
        let eps = 1e-6;
        (ab >= -eps && bc >= -eps && ca >= -eps) || (ab <= eps && bc <= eps && ca <= eps)
    }

    #[test]
    fn an_empty_document_draws_only_the_paper_and_does_not_panic() {
        let world = World::new(power_pack(element_def(0), None));
        let ids = DocumentIds::new();
        let resources = empty_resources();
        let mut api = RecordingApi::default();
        render(
            &mut api,
            pane(),
            &view(),
            document(&world, &ids),
            &resources,
        );
        assert_eq!(api.triangles.len(), 1, "the background covers the pane");
        assert_eq!(api.triangles[0].len(), 6);
        assert!(api.lines.is_empty());
        assert!(api.texts.is_empty());
        assert_eq!(api.depth, vec![false]);
        assert_eq!(api.transforms, 2);
    }

    #[test]
    fn a_synthetic_symbol_replays_its_path_circle_and_text() {
        let mut world = World::new(power_pack(element_def(2), None));
        world
            .add_element(
                RegistryId::new(0),
                Transform::at(Vec3::ZERO),
                SchematicPlacement {
                    pos: Vec2::ZERO,
                    yaw: 0.0,
                },
            )
            .expect("the element definition exists");
        let symbol = OneLineSymbolDef {
            name: ccineud_common::registry::RegistryKey::from_lit("l10n.symbol.test"),
            variants: vec![variant(
                vec![SymbolShape {
                    draw_insts: vec![
                        DrawInst::BeginPath {
                            stroke: Some(StrokeStyle {
                                color: Rgba::rgb(10, 20, 30),
                                width: 0.05,
                            }),
                            fill: Some(Rgba::rgb(40, 50, 60)),
                        },
                        DrawInst::MoveTo(Vec2::new(-0.5, 0.0)),
                        DrawInst::LineTo(Vec2::new(0.5, 0.0)),
                        DrawInst::LineTo(Vec2::new(0.0, 0.5)),
                        DrawInst::EndPath,
                        DrawInst::Circle {
                            centre: Vec2::ZERO,
                            radius: 0.25,
                            stroke: Some(StrokeStyle {
                                color: Rgba::rgb(70, 80, 90),
                                width: 0.04,
                            }),
                            fill: Some(Rgba::rgb(100, 110, 120)),
                        },
                        DrawInst::Text {
                            pos: Vec2::ZERO,
                            size: 0.2,
                            align: SymbolTextAlign::Center,
                            label: TextLabel {
                                parts: vec![TextPart::Literal(Str::Static("T"))],
                            },
                            color: Rgba::rgb(1, 2, 3),
                        },
                    ],
                }],
                vec![
                    symbol_port(-1.0, Vec2::new(-1.0, 0.0)),
                    symbol_port(1.0, Vec2::new(1.0, 0.0)),
                ],
            )],
        };
        let resources = resources_with_symbol("element.test", symbol);
        let ids = DocumentIds::new();
        let mut api = RecordingApi::default();
        render(
            &mut api,
            pane(),
            &view(),
            document(&world, &ids),
            &resources,
        );
        assert!(api.lines.is_empty(), "the view draws only triangles");
        assert!(
            covered(&api, Vec2::new(0.0, 0.1)),
            "the filled path covers its interior"
        );
        assert!(
            covered(&api, Vec2::new(-0.25, 0.25)),
            "the path stroke covers its edge"
        );
        assert!(
            covered(&api, Vec2::new(0.26, 0.0)),
            "the circle stroke reaches its outer radius"
        );
        assert_eq!(api.texts, vec![String::from("T")]);
    }

    #[test]
    fn a_drag_preview_draws_the_symbol_at_its_candidate_placement() {
        let mut world = World::new(power_pack(element_def(0), None));
        let element = world
            .add_element(
                RegistryId::new(0),
                Transform::at(Vec3::ZERO),
                SchematicPlacement::IDENTITY,
            )
            .expect("the element definition exists");
        let resources = resources_with_symbol("element.test", simple_symbol());
        let ids = DocumentIds::new();
        let mut view = view();
        let placement = SchematicPlacement {
            pos: Vec2::new(3.0, 0.0),
            yaw: 0.0,
        };
        view.draft = Some(Draft::MoveElement {
            element,
            original: SchematicPlacement::IDENTITY,
            grab: Vec2::ZERO,
            placement,
        });
        let mut api = RecordingApi::default();
        render(&mut api, pane(), &view, document(&world, &ids), &resources);
        assert!(
            covered(&api, Vec2::new(2.08, 0.0)),
            "the port marker follows the dragged symbol"
        );
        assert!(
            !covered(&api, Vec2::new(-1.08, 0.0)),
            "the symbol is not also drawn at its stored placement"
        );
    }

    #[test]
    fn a_symbol_predicate_selects_the_first_true_variant_then_the_fallback() {
        let mut world = World::new(power_pack(element_def(0), None));
        let element = world
            .add_element(
                RegistryId::new(0),
                Transform::at(Vec3::ZERO),
                SchematicPlacement {
                    pos: Vec2::ZERO,
                    yaw: 0.0,
                },
            )
            .expect("the element definition exists");

        let mut selected = variant(Vec::new(), Vec::new());
        selected.predicate = Some(Function::new(
            FunctionType {
                formal_args: Vec::new(),
                outputs: vec![Type::Bool],
            },
            vec![Inst::PushBool(true)],
        ));
        let symbol = OneLineSymbolDef {
            name: ccineud_common::registry::RegistryKey::from_lit("l10n.symbol.test"),
            variants: vec![selected, variant(Vec::new(), Vec::new())],
        };
        let resources = resources_with_symbol("element.test", symbol);
        let chosen =
            element_symbol(&world, &resources, element).expect("the fallback variant exists");
        let first = &resources
            .symbol("element.test")
            .expect("the symbol exists")
            .variants[0];
        assert!(std::ptr::eq(chosen, first));

        let mut failing = variant(Vec::new(), Vec::new());
        failing.predicate = Some(Function::new(
            FunctionType {
                formal_args: vec![FormalArg {
                    typ: Type::F64,
                    source: ParamSource::Param(0),
                }],
                outputs: vec![Type::Bool],
            },
            vec![Inst::Param(0)],
        ));
        let symbol = OneLineSymbolDef {
            name: ccineud_common::registry::RegistryKey::from_lit("l10n.symbol.test"),
            variants: vec![failing, variant(Vec::new(), Vec::new())],
        };
        let resources = resources_with_symbol("element.test", symbol);
        let chosen =
            element_symbol(&world, &resources, element).expect("the fallback variant exists");
        let last = &resources
            .symbol("element.test")
            .expect("the symbol exists")
            .variants[1];
        assert!(std::ptr::eq(chosen, last));
    }

    #[test]
    fn a_line_connects_the_port_anchor_to_the_stored_route() {
        let mut world = World::new(power_pack(element_def(2), Some(line_def())));
        let left = world
            .add_element(
                RegistryId::new(0),
                Transform::at(Vec3::ZERO),
                SchematicPlacement {
                    pos: Vec2::new(-5.0, 0.0),
                    yaw: 0.0,
                },
            )
            .expect("the element definition exists");
        let right = world
            .add_element(
                RegistryId::new(0),
                Transform::at(Vec3::ZERO),
                SchematicPlacement {
                    pos: Vec2::new(5.0, 0.0),
                    yaw: 0.0,
                },
            )
            .expect("the element definition exists");
        world
            .add_line(
                RegistryId::new(0),
                ElementPortRef {
                    element: left,
                    port: ElementPort::new(1),
                },
                ElementPortRef {
                    element: right,
                    port: ElementPort::new(0),
                },
                Vec::new(),
                Vec::new(),
                // The server derives routes from the element centres, which
                // lie inside the symbols.
                vec![Vec2::new(-5.0, 0.0), Vec2::new(5.0, 0.0)],
            )
            .expect("the endpoints and the route are valid");

        let resources = resources_with_symbol("element.test", simple_symbol());
        let ids = DocumentIds::new();
        let mut api = RecordingApi::default();
        render(
            &mut api,
            pane(),
            &view(),
            document(&world, &ids),
            &resources,
        );
        assert!(api.lines.is_empty(), "the wire is drawn with triangles");
        let line = world.data.lines.get(0).expect("the line exists");
        assert!(
            covered(&api, Vec2::new(-4.0, 0.0)),
            "the connector starts at the port anchor"
        );
        assert!(
            covered(&api, Vec2::new(0.0, 0.0)),
            "the route itself is drawn"
        );
        assert!(
            covered(&api, Vec2::new(4.0, 0.0)),
            "the connector ends at the port anchor"
        );
        assert!(
            !covered(&api, Vec2::new(-5.0, 0.0)),
            "the wire does not run into the symbol"
        );
        assert_eq!(
            line_ink(&world, &resources, line, None),
            vec![
                Vec2::new(-4.0, 0.0),
                Vec2::new(-3.0, 0.0),
                Vec2::new(3.0, 0.0),
                Vec2::new(4.0, 0.0),
            ],
            "the route is clipped to the symbol bounds and joined to the anchors"
        );
        let dragged = super::DraggedElement {
            element: left,
            placement: SchematicPlacement {
                pos: Vec2::new(-8.0, 0.0),
                yaw: 0.0,
            },
        };
        assert_eq!(
            line_ink(&world, &resources, line, Some(dragged)),
            vec![
                Vec2::new(-7.0, 0.0),
                Vec2::new(-5.0, 0.0),
                Vec2::new(3.0, 0.0),
                Vec2::new(4.0, 0.0),
            ],
            "the connector follows the moved port while the stored route stays put"
        );
    }
}
