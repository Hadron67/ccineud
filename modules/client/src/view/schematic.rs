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
use ccineud_common::registry::bindings::ResourceBindings;
use ccineud_common::registry::element::{ElementDef, ElementPort};
use ccineud_common::registry::symbol::{OneLineModelDef, TextLabel, TextPart};
use ccineud_common::world::{Element, ElementPortRef, Line, World};
use ccineud_resources::registry::RegistryId;
use ccineud_resources::shape::{DrawInst, StrokeStyle, TextAlign as SymbolTextAlign};
use ccineud_util::id::Id;
use ccineud_util::math::{Rect, Rgba, Vec2};

use crate::gfx::{screen_transform, Mat4, RenderApi, TextAlign, TextRun, Vec4, Vertex};
use crate::resources::Resources;
use crate::schematic::geometry::{
    element_placement, element_symbol, placeholder_rect, preview_symbol, schematic_port_anchor,
    schematic_port_anchor_at, transform_schematic, visible_port_index,
};
use crate::schematic::merge::MergeView;
use crate::view::{
    draw_triangles, push_rect, push_rect_outline, push_segment, push_stroke, valid_pane,
    view_projection, Draft, Hit, Selection, Translucent, ViewDocument, ViewKind, ViewState,
    PLACEMENT_PREVIEW_OPACITY,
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

/// Gap between a symbol bounds and its selection outline, in schematic metres.
const SELECTION_PADDING: f32 = 0.15;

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

/// Evaluation scope of one model expression: formal arguments are resolved
/// through the model-parameter-to-element-parameter map of the document's
/// bindings and the current port-group merge query.
///
struct ModelScope<'a> {
    /// Parameter values of the instance, in element definition order.
    params: &'a [Value],
    /// Model parameter index to element parameter index mapping.
    param_map: &'a [u32],
    /// Current port-group merge query of the owning instance.
    merged: &'a dyn Fn(u16) -> bool,
    /// Declared arguments of the expression being evaluated.
    formals: &'a [FormalArg],
}

impl EvalScope for ModelScope<'_> {
    fn param(&self, index: u32) -> Option<Value> {
        let formal = self.formals.get(index as usize)?;
        match formal.source {
            ParamSource::Param(model_index) => {
                let element_index = *self.param_map.get(model_index as usize)?;
                self.params.get(element_index as usize).cloned()
            }
            ParamSource::PortGroupMerged(group) => {
                let group = u16::try_from(group).ok()?;
                Some(Value::Bool((self.merged)(group)))
            }
            ParamSource::LineLength | ParamSource::Output(_) => None,
        }
    }
}

/// Candidate placement of the element being dragged, if any.
fn dragged_candidate(view: &ViewState) -> Option<(Id<Element>, SchematicPlacement)> {
    match &view.draft {
        Some(Draft::MoveElement {
            element, placement, ..
        }) => Some((*element, *placement)),
        _ => None,
    }
}

/// Placement one element has in this drawing, including the drag candidate.
fn placement_of(
    world: &World,
    element: Id<Element>,
    candidate: Option<(Id<Element>, SchematicPlacement)>,
) -> Option<SchematicPlacement> {
    element_placement(world, element, candidate)
}

/// Port anchor of one element under the drag preview.
fn port_anchor(
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    merge_view: &MergeView,
    port: ElementPortRef,
    candidate: Option<(Id<Element>, SchematicPlacement)>,
) -> Option<Vec2<f32>> {
    let placement = placement_of(world, port.element, candidate)?;
    schematic_port_anchor_at(world, resources, bindings, merge_view, port, placement)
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
    let candidate = dragged_candidate(view);

    draw_lines(host, document);
    draw_elements(
        host,
        &projection,
        world,
        resources,
        document.bindings,
        document.merge,
        candidate,
    );
    draw_placement_preview(
        host,
        viewport,
        view,
        world,
        &projection,
        resources,
        document.bindings,
    );
    draw_draft(
        host,
        view,
        world,
        resources,
        document.bindings,
        document.merge,
    );
    draw_overlay(host, view, document, resources, candidate);
    draw_labels(host, &projection, view, document, resources, candidate);
}

/// Draws every net route first and every line route afterwards, then the
/// terminal squares of the lines.
fn draw_lines(host: &mut dyn RenderApi, document: ViewDocument<'_>) {
    let mut ink = Vec::new();
    let mut nodes = Vec::new();
    let world = document.world;
    let routes = document.routes;
    for (index, _) in world.data.nets.iter() {
        let id = Id::new(index);
        for entry in routes.net_routes(id) {
            push_stroke(&mut ink, entry.points(), ROUTE_WIDTH, false, INK);
        }
    }
    for segment in document.merge.segments() {
        let Some(route) = routes.segment_route(segment.key) else {
            continue;
        };
        push_stroke(&mut ink, route, ROUTE_WIDTH, false, INK);
        if let (Some(first), Some(last)) = (route.first(), route.last()) {
            push_rect(&mut nodes, square(*first, NODE_HALF_SIZE), INK);
            push_rect(&mut nodes, square(*last, NODE_HALF_SIZE), INK);
        }
    }
    draw_triangles(host, &ink);
    draw_triangles(host, &nodes);
}

/// Draws every element symbol, port marker or placeholder.
fn draw_elements(
    host: &mut dyn RenderApi,
    projection: &Mat4,
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    merge_view: &MergeView,
    candidate: Option<(Id<Element>, SchematicPlacement)>,
) {
    let mut markers = Vec::new();
    for (index, element) in world.data.elements.iter() {
        let id = Id::new(index);
        let Some(placement) = placement_of(world, id, candidate) else {
            continue;
        };
        match element_symbol(world, resources, bindings, id) {
            Some(model) => {
                let Some(binding) = bindings.element(element.proto) else {
                    continue;
                };
                let merged = |group: u16| merge_view.port_group_merged(id, group);
                draw_symbol(
                    host,
                    projection,
                    placement,
                    model,
                    &element.params,
                    &binding.one_line_params,
                    &merged,
                    resources,
                );
                for (slot, _) in model.ports.iter().enumerate() {
                    let Ok(port_index) = u16::try_from(slot) else {
                        continue;
                    };
                    let reference = ElementPortRef {
                        element: id,
                        port: ElementPort::new(port_index),
                    };
                    let Some(resolved) = visible_port_index(model, merge_view, id, port_index)
                    else {
                        continue;
                    };
                    let group = merge_view.port_group_of(reference);
                    let is_merged = group.is_some_and(|group| {
                        merge_view.port_group_merged(reference.element, group)
                    });
                    let Some(symbol_port) = model.ports.get(usize::from(resolved)) else {
                        continue;
                    };
                    let anchor = transform_schematic(placement, symbol_port.pos);
                    let rect = square(anchor, PORT_HALF_SIZE);
                    let connected = if is_merged {
                        let group = group.expect("a merged port has a group");
                        let ports = world
                            .behavior_pack()
                            .element_def
                            .get(element.proto)
                            .map(|definition| definition.ports.len())
                            .unwrap_or(0);
                        (0..ports).any(|index| {
                            u16::try_from(index).ok().is_some_and(|index| {
                                let candidate = ElementPortRef {
                                    element: id,
                                    port: ElementPort::new(index),
                                };
                                merge_view.port_group_of(candidate) == Some(group)
                                    && port_is_connected(world, candidate)
                            })
                        })
                    } else {
                        port_is_connected(world, reference)
                    };
                    if connected {
                        push_rect(&mut markers, rect, INK);
                    } else {
                        push_rect_outline(&mut markers, rect, OVERLAY_WIDTH, OPEN_PORT_INK);
                    }
                }
            }
            None => {
                let rect = placeholder_rect(placement.pos);
                push_placeholder_symbol(&mut markers, placement);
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

/// Draws the shapes of one symbol variant, without port markers or labels.
fn draw_symbol(
    host: &mut dyn RenderApi,
    projection: &Mat4,
    placement: SchematicPlacement,
    model: &OneLineModelDef,
    params: &[Value],
    param_map: &[u32],
    merged: &dyn Fn(u16) -> bool,
    resources: &Resources,
) {
    let Some(shape) = resources.symbol_shape(model.drawing) else {
        return;
    };
    replay_shape(
        host,
        projection,
        placement,
        &shape.draw_insts,
        model,
        params,
        param_map,
        merged,
        resources,
    );
}

/// Appends the outline of an element without a symbol.
fn push_placeholder_symbol(vertices: &mut Vec<Vertex>, placement: SchematicPlacement) {
    push_rect_outline(
        vertices,
        placeholder_rect(placement.pos),
        OVERLAY_WIDTH,
        PLACEHOLDER_INK,
    );
}

/// Draws the element that would be placed at the current pointer, faded to
/// show that it is not part of the document yet.
fn draw_placement_preview(
    host: &mut dyn RenderApi,
    viewport: Rect,
    view: &ViewState,
    world: &World,
    projection: &Mat4,
    resources: &Resources,
    bindings: &ResourceBindings,
) {
    let Some((proto, _transform, schematic)) = view.placement_preview(viewport, projection, world)
    else {
        return;
    };
    let pack = world.behavior_pack();
    let Some(definition) = pack.element_def.get(proto) else {
        return;
    };
    let params: Vec<Value> = definition
        .params
        .iter()
        .map(|parameter| parameter.default.clone())
        .collect();
    let placement = schematic;

    host.set_transform(projection);
    let mut target = Translucent::new(host, PLACEMENT_PREVIEW_OPACITY);
    let merged = |_group: u16| false;
    match (
        preview_symbol(resources, bindings, proto),
        bindings.element(proto),
    ) {
        (Some(model), Some(binding)) => draw_symbol(
            &mut target,
            projection,
            placement,
            model,
            &params,
            &binding.one_line_params,
            &merged,
            resources,
        ),
        _ => {
            let mut vertices = Vec::new();
            push_placeholder_symbol(&mut vertices, placement);
            draw_triangles(&mut target, &vertices);
        }
    }
}

/// Replays one display list in order.
///
/// A path is accumulated between `BeginPath` and `EndPath`: `MoveTo` starts a
/// new subpath, the subpaths are filled with a fan and stroked segment by
/// segment, and a path left open by malformed content is dropped. `Circle` and
/// `Text` are self-contained and are drawn where they appear. Instructions
/// execute in order until `BrIf` jumps forward to a target outside an
/// open path while its port group is merged; the jump keeps the path, stroke
/// and fill state so conditional blocks always enclose complete elements.
fn replay_shape(
    host: &mut dyn RenderApi,
    projection: &Mat4,
    placement: SchematicPlacement,
    draw_insts: &[DrawInst],
    model: &OneLineModelDef,
    params: &[Value],
    param_map: &[u32],
    merged: &dyn Fn(u16) -> bool,
    resources: &Resources,
) {
    let mut vertices = Vec::new();
    let mut stroke: Option<StrokeStyle> = None;
    let mut fill: Option<Rgba> = None;
    let mut current: Vec<Vec2<f32>> = Vec::new();
    let mut subpaths: Vec<Vec<Vec2<f32>>> = Vec::new();
    let mut open = false;
    let mut pc = 0;
    while pc < draw_insts.len() {
        let inst = &draw_insts[pc];
        match inst {
            DrawInst::BrIf { condition, target } => {
                if merged(*condition) {
                    pc = usize::try_from(*target).unwrap_or(draw_insts.len());
                } else {
                    pc += 1;
                }
                continue;
            }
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
                if open {
                    if !current.is_empty() {
                        subpaths.push(std::mem::take(&mut current));
                    }
                    current.push(transform_schematic(placement, *point));
                }
            }
            DrawInst::LineTo(point) => {
                if open {
                    current.push(transform_schematic(placement, *point));
                }
            }
            DrawInst::EndPath => {
                if open {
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
                id,
                text,
                color,
            } => {
                let resolved = id
                    .as_ref()
                    .and_then(|id| {
                        model
                            .labels
                            .iter()
                            .find(|(label_id, _)| label_id.as_ref() == id.as_ref())
                    })
                    .map(|(_, label)| build_label(label, params, param_map, merged, resources))
                    .unwrap_or_else(|| text.to_string());
                draw_label(
                    host,
                    projection,
                    transform_schematic(placement, *pos),
                    &resolved,
                    *size,
                    text_align(*align),
                    *color,
                );
            }
        }
        pc += 1;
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
fn build_label(
    label: &TextLabel,
    params: &[Value],
    param_map: &[u32],
    merged: &dyn Fn(u16) -> bool,
    resources: &Resources,
) -> String {
    let mut text = String::new();
    for part in &label.parts {
        match part {
            TextPart::Literal(value) => text.push_str(value.as_str()),
            TextPart::L10n(id) => {
                if let Some(value) = resources.l10n_text(*id) {
                    text.push_str(value);
                }
            }
            TextPart::Number { expr, decimals } => {
                let scope = ModelScope {
                    params,
                    param_map,
                    merged,
                    formals: &expr.typ().formal_args,
                };
                if let Ok(value) = expr.eval_f64(&scope) {
                    let decimals = usize::from(*decimals);
                    text.push_str(&format!("{value:.decimals$}"));
                }
            }
            TextPart::Text { expr } => {
                let scope = ModelScope {
                    params,
                    param_map,
                    merged,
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
        .and_then(|meta| resources.l10n_text(meta.name))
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
fn draw_draft(
    host: &mut dyn RenderApi,
    view: &ViewState,
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    merge_view: &MergeView,
) {
    let Some(Draft::Wire { from }) = &view.draft else {
        return;
    };
    let Some(anchor) = schematic_port_anchor(world, resources, bindings, merge_view, *from) else {
        return;
    };
    let mut vertices = Vec::new();
    push_stroke(&mut vertices, &[anchor], OVERLAY_WIDTH, false, INK);
    push_rect(
        &mut vertices,
        square(anchor, PORT_HALF_SIZE * 1.5),
        SELECTION_INK,
    );
    if let Some(Hit::ElementPort(port)) = view.hover {
        if let Some(target) = schematic_port_anchor(world, resources, bindings, merge_view, port) {
            push_segment(&mut vertices, anchor, target, OVERLAY_WIDTH, PREVIEW_INK);
        }
    }
    draw_triangles(host, &vertices);
}

/// Draws the selection and hover overlay.
fn draw_overlay(
    host: &mut dyn RenderApi,
    view: &ViewState,
    document: ViewDocument<'_>,
    resources: &Resources,
    candidate: Option<(Id<Element>, SchematicPlacement)>,
) {
    let world = document.world;
    let routes = document.routes;
    let mut vertices = Vec::new();
    for selection in &view.selection {
        match selection {
            Selection::Element(id) => elements_overlay(
                &mut vertices,
                world,
                resources,
                document.bindings,
                *id,
                candidate,
            ),
            Selection::Line(id) => {
                if let Some(path) = routes.line_route(*id, document.merge) {
                    push_stroke(&mut vertices, path, OVERLAY_WIDTH, false, SELECTION_INK);
                }
            }
        }
    }
    if let Some(Hit::Line(id)) = view.hover {
        if !view.selection.contains(&Selection::Line(id)) {
            if let Some(path) = routes.line_route(id, document.merge) {
                push_stroke(&mut vertices, path, OVERLAY_WIDTH, false, HOVER_INK);
            }
        }
    }
    if let Some(Hit::ElementPort(port)) = view.hover {
        if let Some(anchor) = port_anchor(
            world,
            resources,
            document.bindings,
            document.merge,
            port,
            candidate,
        ) {
            push_rect(
                &mut vertices,
                square(anchor, PORT_HALF_SIZE * 1.5),
                HOVER_INK,
            );
        }
    }
    draw_triangles(host, &vertices);
}

/// Appends the selection outline of one element: its symbol bounds padded by
/// [`SELECTION_PADDING`], or the likewise padded placeholder rectangle when
/// the symbol is missing.
fn elements_overlay(
    vertices: &mut Vec<Vertex>,
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    id: Id<Element>,
    candidate: Option<(Id<Element>, SchematicPlacement)>,
) {
    let Some(placement) = placement_of(world, id, candidate) else {
        return;
    };
    let pad = |rect: Rect| {
        let padding = Vec2::new(SELECTION_PADDING, SELECTION_PADDING);
        Rect::from_corners(rect.min - padding, rect.max + padding)
    };
    match element_symbol(world, resources, bindings, id) {
        Some(model) => push_placement_rect(
            vertices,
            placement,
            pad(model.bounds),
            OVERLAY_WIDTH,
            SELECTION_INK,
        ),
        None => push_rect_outline(
            vertices,
            pad(placeholder_rect(placement.pos)),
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
    document: ViewDocument<'_>,
    resources: &Resources,
    candidate: Option<(Id<Element>, SchematicPlacement)>,
) {
    let world = document.world;
    let routes = document.routes;
    let show_all = view.camera(ViewKind::Schematic).zoom >= LABEL_ZOOM;
    for (index, element) in world.data.elements.iter() {
        let id = Id::new(index);
        if !show_all && !element_focused(view, id) {
            continue;
        }
        let Some(model) = element_symbol(world, resources, document.bindings, id) else {
            continue;
        };
        let Some(placement) = placement_of(world, id, candidate) else {
            continue;
        };
        let local = Vec2::new(
            model.bounds.center().x,
            model.bounds.min.y - LABEL_GAP - ELEMENT_LABEL_SIZE,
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
    for segment in document.merge.segments() {
        if !show_all && !segment.members.iter().any(|line| line_focused(view, *line)) {
            continue;
        }
        let Some(line) = world.data.lines.get(segment.representative.index()) else {
            continue;
        };
        let Some(midpoint) = routes
            .segment_route(segment.key)
            .and_then(polyline_midpoint)
        else {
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
    push_stroke(vertices, &corners, width, true, color);
}

/// Whether a line endpoint references `port` or the port is attached to a net.
fn port_is_connected(world: &World, port: ElementPortRef) -> bool {
    if let Some(element) = world.data.elements.get(port.element.index()) {
        if matches!(
            element.nets.get(usize::from(port.port.index())),
            Some(Some(_))
        ) {
            return true;
        }
    }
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

    use super::render;
    use crate::gfx::{Mat4, Primitive, RenderApi, TextRun, Vertex};
    use crate::resources::Resources;
    use crate::schematic::merge::MergeView;
    use crate::schematic::SchematicRoutes;
    use crate::view::{Draft, Tool, ViewDocument, ViewKind, ViewState};
    use ccineud_common::expression::{
        FormalArg, Function, FunctionType, Inst, ParamSource, Type, Value,
    };
    use ccineud_common::math::{SchematicPlacement, Transform, Vec3};
    use ccineud_common::proto::DocumentIds;
    use ccineud_common::registry::bindings::ResourceBindings;
    use ccineud_common::registry::element::{
        ElementDef, ElementMeta, ElementPort, InternalNet, PortDef,
    };
    use ccineud_common::registry::line::{Characteristics, LineDef};
    use ccineud_common::registry::model::ModelParam;
    use ccineud_common::registry::param::ParamDef;
    use ccineud_common::registry::symbol::{
        OneLineModelDef, PortGroupDef, SymbolPort, SymbolShapeEntry, TextLabel, TextPart,
    };
    use ccineud_common::registry::tag::TagSet;
    use ccineud_common::registry::tile::TileRegistry;
    use ccineud_common::registry::{
        BehaviorPack, ContentHash, L10nKey, RegistryKey, ResourcePack, SCHEMA_VERSION,
    };
    use ccineud_common::world::{ElementPortRef, World};
    use ccineud_resources::registry::{Registry, RegistryBuilder, RegistryId};
    use ccineud_resources::shape::{
        DrawInst, StrokeStyle, SymbolShape, TextAlign as SymbolTextAlign,
    };
    use ccineud_util::id::Id;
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
        /// Text colours in submission order.
        text_colors: Vec<Rgba>,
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

        fn set_depth_write(&mut self, _enabled: bool) {}

        fn set_scissor(&mut self, _rect: Option<Rect>) {}

        fn draw(&mut self, primitive: Primitive, vertices: &[Vertex]) {
            match primitive {
                Primitive::Triangles => self.triangles.push(vertices.to_vec()),
                Primitive::Lines => self.lines.push(vertices.to_vec()),
            }
        }

        fn draw_text(&mut self, text: &TextRun<'_>) {
            self.texts.push(text.text.to_string());
            self.text_colors.push(text.color);
        }
    }

    fn pane() -> Rect {
        Rect::from_corners(Vec2::ZERO, Vec2::new(400.0, 300.0))
    }

    struct TestMerge {
        view: MergeView,
        bindings: ResourceBindings,
    }

    impl std::ops::Deref for TestMerge {
        type Target = MergeView;

        fn deref(&self) -> &MergeView {
            &self.view
        }
    }

    fn test_merge(world: &World, resources: &Resources) -> TestMerge {
        let bindings = ResourceBindings::new(world.behavior_pack(), resources.pack());
        let mut merge = MergeView::new();
        merge.refresh(world, resources, &bindings);
        TestMerge {
            view: merge,
            bindings,
        }
    }

    fn document<'a>(
        world: &'a World,
        ids: &'a DocumentIds,
        merge: &'a TestMerge,
    ) -> ViewDocument<'a> {
        ViewDocument {
            world,
            ids,
            frame: None,
            diagnostics: &[],
            routes: crate::schematic::empty_test_routes(),
            merge: &merge.view,
            bindings: &merge.bindings,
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
            one_line_model: Registry::default(),
            model: Registry::default(),
            symbol_shape: Registry::default(),
            model_geometry: Registry::default(),
        })
    }

    fn resources_with_symbol(key: &str, symbol: OneLineModelDef) -> Resources {
        resources_with_symbol_and_shapes(key, symbol, Vec::new())
    }

    fn resources_with_symbol_and_shapes(
        key: &str,
        symbol: OneLineModelDef,
        shapes: Vec<SymbolShape>,
    ) -> Resources {
        let mut symbols = RegistryBuilder::new();
        symbols.add(key, symbol);
        let mut metas = RegistryBuilder::new();
        metas.add(
            key,
            ElementMeta {
                name: RegistryId::new(0),
                desc: RegistryId::new(0),
                one_line_model: Some(RegistryKey::from_str(key)),
                model: None,
            },
        );
        let mut shape_table = RegistryBuilder::new();
        for (index, shape) in shapes.into_iter().enumerate() {
            shape_table.add(&index.to_string(), SymbolShapeEntry(shape));
        }
        Resources::new(ResourcePack {
            l10n: Registry::default(),
            element_meta: metas.finish().expect("the test key is unique"),
            one_line_model: symbols.finish().expect("the test key is unique"),
            model: Registry::default(),
            symbol_shape: shape_table
                .finish()
                .expect("the test shape keys are unique"),
            model_geometry: Registry::default(),
        })
    }

    fn element_def(ports: usize) -> ElementDef {
        let ports = (0..ports)
            .map(|index| PortDef {
                nets: HashSet::from([InternalNet::new(index as u16)]),
            })
            .collect();
        ElementDef {
            bounding_box: ccineud_common::math::BoundingBox {
                lower: ccineud_common::math::Vec3::new(-0.05, -0.05, -0.05),
                upper: ccineud_common::math::Vec3::new(0.05, 0.05, 0.05),
            },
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
            default_preset: None,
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
        }
    }

    fn simple_symbol() -> OneLineModelDef {
        OneLineModelDef {
            drawing: RegistryId::new(0),
            labels: Vec::new(),
            ports: vec![
                symbol_port(-1.0, Vec2::new(-1.0, 0.0)),
                symbol_port(1.0, Vec2::new(1.0, 0.0)),
            ],
            bounds: Rect::from_corners(Vec2::new(-2.0, -2.0), Vec2::new(2.0, 2.0)),
            params: Vec::new(),
            port_group: vec![0, 1],
            port_group_def: vec![
                PortGroupDef {
                    merge_group: 0,
                    main_port: 0,
                },
                PortGroupDef {
                    merge_group: 1,
                    main_port: 1,
                },
            ],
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
            document(&world, &ids, &test_merge(&world, &resources)),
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
        let shape = SymbolShape {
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
                    id: None,
                    text: Box::from("T"),
                    color: Rgba::rgb(1, 2, 3),
                },
            ],
        };
        let resources =
            resources_with_symbol_and_shapes("element.test", simple_symbol(), vec![shape]);
        let ids = DocumentIds::new();
        let mut api = RecordingApi::default();
        render(
            &mut api,
            pane(),
            &view(),
            document(&world, &ids, &test_merge(&world, &resources)),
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
        let mut world = World::new(power_pack(element_def(2), None));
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
        render(
            &mut api,
            pane(),
            &view,
            document(&world, &ids, &test_merge(&world, &resources)),
            &resources,
        );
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
    fn a_line_draws_its_derived_route_from_port_anchor_to_port_anchor() {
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
            )
            .expect("the endpoints and the route are valid");

        let resources = resources_with_symbol("element.test", simple_symbol());
        let ids = DocumentIds::new();
        let mut routes = SchematicRoutes::new();
        let merge = test_merge(&world, &resources);
        routes.refresh(&world, &resources, &merge.bindings, &merge.view, None);
        let line = Id::new(0);
        let route = routes
            .line_route(line, &merge)
            .expect("every line has a derived route")
            .to_vec();
        assert!(route.len() >= 2);
        assert_eq!(route.first(), Some(&Vec2::new(-4.0, 0.0)));
        assert_eq!(route.last(), Some(&Vec2::new(4.0, 0.0)));
        for pair in route.windows(2) {
            assert!(
                (pair[0].x - pair[1].x).abs() < 1e-5 || (pair[0].y - pair[1].y).abs() < 1e-5,
                "every route segment is orthogonal"
            );
            assert!((pair[1] - pair[0]).length() > 1e-5);
        }
        let document = ViewDocument {
            world: &world,
            ids: &ids,
            frame: None,
            diagnostics: &[],
            routes: &routes,
            merge: &merge.view,
            bindings: &merge.bindings,
        };
        let mut api = RecordingApi::default();
        render(&mut api, pane(), &view(), document, &resources);
        assert!(api.lines.is_empty(), "the wire is drawn with triangles");
        let longest = route
            .windows(2)
            .max_by(|a, b| (a[1] - a[0]).length().total_cmp(&(b[1] - b[0]).length()))
            .expect("the route has segments");
        let midpoint = (longest[0] + longest[1]).scale(0.5);
        assert!(
            covered(&api, midpoint),
            "the derived route is drawn through its own segment"
        );
    }

    #[test]
    fn a_placement_preview_uses_default_parameters_and_stays_translucent() {
        let mut definition = element_def(1);
        definition.params.push(ParamDef {
            name: Str::Static("value"),
            display_name: RegistryKey::<L10nKey>::from_lit("test.value"),
            typ: Type::F64,
            default: Value::F64(7.0),
            min: None,
            max: None,
            unit: None,
        });
        let world = World::new(power_pack(definition, None));
        let shape = SymbolShape {
            draw_insts: vec![
                DrawInst::BeginPath {
                    stroke: None,
                    fill: Some(Rgba::rgb(40, 50, 60)),
                },
                DrawInst::MoveTo(Vec2::new(3.0, 0.0)),
                DrawInst::LineTo(Vec2::new(3.8, 0.0)),
                DrawInst::LineTo(Vec2::new(3.0, 0.8)),
                DrawInst::EndPath,
                DrawInst::Text {
                    pos: Vec2::ZERO,
                    size: 0.2,
                    align: SymbolTextAlign::Center,
                    id: Some(Box::from("text0")),
                    text: Box::from("T"),
                    color: Rgba::rgb(1, 2, 3),
                },
            ],
        };
        let label = TextLabel {
            parts: vec![TextPart::Number {
                expr: Function::new(
                    FunctionType {
                        formal_args: vec![FormalArg {
                            typ: Type::F64,
                            source: ParamSource::Param(0),
                        }],
                        outputs: vec![Type::F64],
                    },
                    vec![Inst::Param(0)],
                ),
                decimals: 0,
            }],
        };
        let symbol = OneLineModelDef {
            drawing: RegistryId::new(0),
            labels: vec![(Box::from("text0"), label)],
            ports: vec![symbol_port(5.0, Vec2::new(1.0, 0.0))],
            bounds: Rect::from_corners(Vec2::new(-2.0, -2.0), Vec2::new(2.0, 2.0)),
            params: vec![ModelParam {
                name: Str::Static("value"),
                typ: Type::F64,
            }],
            port_group: vec![0],
            port_group_def: vec![PortGroupDef {
                merge_group: 0,
                main_port: 0,
            }],
        };
        let resources = resources_with_symbol_and_shapes("element.test", symbol, vec![shape]);

        let mut view = view();
        view.tool = Tool::PlaceElement(RegistryId::new(0));
        view.set_preview_pointer(Some(Vec2::new(200.0, 150.0)));
        let mut api = RecordingApi::default();
        render(
            &mut api,
            pane(),
            &view,
            document(&world, &DocumentIds::new(), &test_merge(&world, &resources)),
            &resources,
        );

        assert!(
            covered(&api, Vec2::new(3.1, 0.1)),
            "the symbol selected by the default parameter is drawn"
        );
        assert!(
            api.triangles
                .iter()
                .skip(1)
                .flatten()
                .all(|vertex| { vertex.color.a == 102 }),
            "every symbol vertex is faded"
        );
        assert_eq!(api.texts, vec![String::from("7")]);
        assert_eq!(
            api.text_colors.first().map(|color| color.a),
            Some(102),
            "text inside the symbol is faded with its geometry"
        );
        assert!(
            api.triangles
                .iter()
                .skip(1)
                .flatten()
                .all(|vertex| { vertex.pos.x < 4.0 }),
            "the preview does not draw its port markers"
        );
    }

    #[test]
    fn merged_groups_skip_the_guarded_drawing_and_continue_at_the_target() {
        let shape = SymbolShape {
            draw_insts: vec![
                DrawInst::BrIf {
                    condition: 0,
                    target: 6,
                },
                DrawInst::BeginPath {
                    stroke: None,
                    fill: Some(Rgba::rgb(10, 20, 30)),
                },
                DrawInst::MoveTo(Vec2::new(-1.0, -1.0)),
                DrawInst::LineTo(Vec2::new(1.0, -1.0)),
                DrawInst::LineTo(Vec2::new(0.0, 1.0)),
                DrawInst::EndPath,
                DrawInst::Circle {
                    centre: Vec2::new(3.0, 0.0),
                    radius: 0.5,
                    stroke: None,
                    fill: Some(Rgba::rgb(40, 50, 60)),
                },
            ],
        };
        let resources = empty_resources();
        let triangles = |merged: bool| {
            let mut api = RecordingApi::default();
            let merged_group = |group: u16| merged && group == 0;
            super::replay_shape(
                &mut api,
                &Mat4::IDENTITY,
                SchematicPlacement::IDENTITY,
                &shape.draw_insts,
                &simple_symbol(),
                &[],
                &[],
                &merged_group,
                &resources,
            );
            api.triangles.iter().map(Vec::len).sum::<usize>()
        };
        assert!(triangles(false) > triangles(true));
        assert!(triangles(true) > 0, "the jump target is still drawn");
    }
}
