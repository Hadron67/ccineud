//! The orthographic 3D map view.
//!
//! The map draws terrain regions and tiles, element models (`Model3DDef`),
//! overhead lines as solid catenary tubes, ports, labels and the
//! selection/hover overlay. Geometry is drawn in world space with the fixed map
//! basis and the camera matrix. Element selection frames are part of that
//! geometry: opaque edge bars are drawn with the element models and the
//! translucent faces after them. The line outline, port markers and labels
//! are screen-space annotations drawn with `screen_transform`.
//!
//! Every pass tolerates missing resources: a tile state that does not resolve
//! is skipped, an element without a model is drawn as a placeholder box, a port
//! without an anchor falls back to the element origin, and a line whose route
//! does not resolve is skipped. The renderer never panics on a missing or
//! malformed resource.

use ccineud_common::math::{BoundingBox, Transform, Vec3};
use ccineud_common::registry::bindings::ResourceBindings;
use ccineud_common::registry::element::ElementPort;
use ccineud_common::registry::model::Model3DDef;
use ccineud_common::registry::tile::{TileRegistry, TileStateId};
use ccineud_common::world::geometry::{element_port_anchor, line_route};
use ccineud_common::world::{Element, ElementPortRef, Line, World};
use ccineud_resources::geometry::ModelGeometry;
use ccineud_util::id::Id;
use ccineud_util::math::{Rect, Rgba, Vec2};

use crate::gfx::{screen_transform, Mat4, Primitive, RenderApi, TextAlign, TextRun, Vec4, Vertex};
use crate::resources::Resources;
use crate::view::line_curve::overhead_curve;
use crate::view::{
    draw_triangles, project, push_rect, push_rect_outline, push_segment, transform_world_point,
    valid_pane, view_projection, Draft, Hit, Selection, Tool, Translucent, TransparentPass,
    ViewDocument, ViewKind, ViewState, PLACEMENT_PREVIEW_OPACITY,
};

/// Half edge length of the placeholder box of an element without a model, in
/// metres; the cube therefore stands on the ground under the element origin.
const PLACEHOLDER_HALF: f32 = 0.3;
/// Horizontal fallback offset of a port without a model anchor, in metres.
const PORT_FALLBACK_X: f32 = 0.4;
/// Vertical fallback offset of a port without a model anchor, in metres.
const PORT_FALLBACK_Z: f32 = 0.5;
/// Darkening factor of the vertical faces of a model primitive, giving the
/// unlit flat colours a basic block feel.
const SIDE_SHADE: f32 = 0.75;
/// Width of the line outline and the port hover outline, in logical pixels.
const OVERLAY_WIDTH: f32 = 2.0;
/// World thickness of a frame bar, in metres.
const BOX_BAR_THICKNESS: f32 = 0.05;
/// Opacity of the translucent faces of an element's bounding box.
const BOX_FILL_OPACITY: f32 = 0.15;
/// Margin around an element's model bounds for its bounding box, in metres, so
/// coincident faces do not z-fight with the model.
const BOX_MARGIN: f32 = 0.02;
/// The twelve edges of a box as pairs of corner indices, where bit 0, 1 and 2
/// of an index select the upper corner on the x, y and z axis.
const BOX_EDGES: [[usize; 2]; 12] = [
    [0, 1],
    [2, 3],
    [4, 5],
    [6, 7],
    [0, 2],
    [1, 3],
    [4, 6],
    [5, 7],
    [0, 4],
    [1, 5],
    [2, 6],
    [3, 7],
];
/// The six faces of a box as corner indices, in the order bottom, top,
/// front (`y-`), back (`y+`), left (`x-`) and right (`x+`).
const BOX_FACES: [[usize; 4]; 6] = [
    [0, 1, 3, 2],
    [4, 6, 7, 5],
    [0, 4, 5, 1],
    [2, 3, 7, 6],
    [0, 2, 6, 4],
    [1, 5, 7, 3],
];
/// Half edge length of the screen square around a hovered port, in logical
/// pixels (an eight-pixel square).
const PORT_OVERLAY_HALF: f32 = 4.0;
/// Half edge length of the screen square marking a port, in logical pixels.
const PORT_MARKER_HALF: f32 = 3.0;
/// Width of the hollow port marker outline, in logical pixels.
const PORT_MARKER_WIDTH: f32 = 1.5;
/// Port markers are hidden below this camera zoom, in logical pixels per metre,
/// so they only appear when the terminal itself is large enough to read.
const PORT_MARKER_ZOOM: f32 = 8.0;
/// Height of the map labels, in logical pixels.
const LABEL_SIZE: f32 = 12.0;
/// Element labels are hidden below this camera zoom, in logical pixels per
/// metre.
const ELEMENT_LABEL_ZOOM: f32 = 0.5;
/// Every label is hidden below this camera zoom, in logical pixels per metre.
const LINE_LABEL_ZOOM: f32 = 0.15;

/// Colour of a line route.
const LINE_COLOR: Rgba = Rgba::rgb(226, 230, 238);
/// Physical radius of an overhead conductor, in metres.
const CONDUCTOR_RADIUS: f32 = 0.02;
/// Smallest projected conductor width at any zoom, in logical pixels.
const MIN_CONDUCTOR_WIDTH: f32 = 2.0;
/// Number of faces around a conductor cross-section.
const CONDUCTOR_SIDES: usize = 6;
/// Colour of a wired port marker.
const PORT_CONNECTED_COLOR: Rgba = Rgba::rgb(170, 235, 150);
/// Colour of a free port marker.
const PORT_OPEN_COLOR: Rgba = Rgba::rgb(200, 205, 212);
/// Colour of the placeholder box of an element without a model.
const PLACEHOLDER_COLOR: Rgba = Rgba::rgb(154, 160, 172);
/// Colour of the wire draft preview.
const DRAFT_COLOR: Rgba = Rgba::rgb(110, 245, 225);
/// Colour of the selection overlay.
const SELECTION_COLOR: Rgba = Rgba::rgb(120, 200, 255);
/// Colour of the hover overlay.
const HOVER_COLOR: Rgba = Rgba::rgb(255, 220, 120);
/// Colour of the map labels.
const LABEL_COLOR: Rgba = Rgba::rgb(238, 240, 246);

/// Fixed view basis of the map: 45° azimuth and about 30° pitch.
///
/// The rows are the screen right and up directions and the camera forward
/// direction in the world frame. `forward` is the normal of the ground plane
/// directions, so the three rows are orthonormal and the projection is
/// orthographic; the camera never rotates.
pub(crate) fn basis() -> Mat4 {
    let (sin45, cos45) = std::f32::consts::FRAC_PI_4.sin_cos();
    let (sin30, cos30) = std::f32::consts::FRAC_PI_6.sin_cos();
    let right = Vec3::new(cos45, -sin45, 0.0);
    let up = Vec3::new(sin45 * sin30, cos45 * sin30, cos30);
    let forward = up.cross(right).normalize_or_zero();
    Mat4::basis(right, up, forward)
}

/// Draws the whole map view in `viewport`.
///
/// The pass order is fixed: terrain, line routes, element models, the opaque
/// edge bars of element selection frames, their translucent faces, the wire
/// draft, the element placement preview, then the screen-space port markers
/// and line outlines and finally the labels. Depth testing is enabled for the
/// world-space passes, and the translucent faces keep it enabled without
/// writing depth. The preview turns depth testing off locally, so it is never
/// hidden by the scene, and labels stay readable above it. The screen-space
/// annotations and labels are drawn without depth testing so they stay above
/// the models. Port markers are drawn only by the wire placement tool at close
/// zoom, on the projected terminal anchors.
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
    let world = document.world;
    let projection = view_projection(view, viewport, document, resources);

    host.set_depth_test(true);
    host.set_depth_write(true);
    host.set_transform(&projection);

    draw_terrain(host, world);
    let endpoints = connected_ports(world);
    draw_lines(
        host,
        world,
        resources,
        document.bindings,
        view.camera(ViewKind::Map).zoom,
    );
    draw_elements(host, world, resources, document.bindings);
    draw_element_frames(host, view, world, resources, document.bindings);
    draw_element_box_faces(host, &projection, view, world, resources, document.bindings);
    draw_draft(host, view, world, resources, document.bindings);
    draw_placement_preview(
        host,
        view,
        viewport,
        world,
        &projection,
        resources,
        document.bindings,
    );
    draw_overlay(
        host,
        viewport,
        view,
        &projection,
        document,
        &endpoints,
        resources,
    );
    draw_labels(host, viewport, view, &projection, document, resources);
}

/// Builds one world-space vertex.
fn vertex(x: f32, y: f32, z: f32, color: Rgba) -> Vertex {
    Vertex {
        pos: Vec4::point(x, y, z),
        color,
    }
}

/// Appends one world-space triangle.
fn push_triangle(
    vertices: &mut Vec<Vertex>,
    a: Vec3<f32>,
    b: Vec3<f32>,
    c: Vec3<f32>,
    color: Rgba,
) {
    vertices.push(vertex(a.x, a.y, a.z, color));
    vertices.push(vertex(b.x, b.y, b.z, color));
    vertices.push(vertex(c.x, c.y, c.z, color));
}

/// Appends one world-space quad as two triangles, in the order `a, b, c, d`.
fn push_quad(
    vertices: &mut Vec<Vertex>,
    a: Vec3<f32>,
    b: Vec3<f32>,
    c: Vec3<f32>,
    d: Vec3<f32>,
    color: Rgba,
) {
    vertices.extend_from_slice(&quad_vertices(a, b, c, d, color));
}

/// The two triangles of one quad, in the order `a, b, c, a, c, d`.
fn quad_vertices(
    a: Vec3<f32>,
    b: Vec3<f32>,
    c: Vec3<f32>,
    d: Vec3<f32>,
    color: Rgba,
) -> [Vertex; 6] {
    [
        vertex(a.x, a.y, a.z, color),
        vertex(b.x, b.y, b.z, color),
        vertex(c.x, c.y, c.z, color),
        vertex(a.x, a.y, a.z, color),
        vertex(c.x, c.y, c.z, color),
        vertex(d.x, d.y, d.z, color),
    ]
}

/// Appends one world-space line segment.
fn push_world_line(vertices: &mut Vec<Vertex>, from: Vec3<f32>, to: Vec3<f32>, color: Rgba) {
    vertices.push(vertex(from.x, from.y, from.z, color));
    vertices.push(vertex(to.x, to.y, to.z, color));
}

/// Multiplies the RGB channels of a flat colour by `factor`, keeping alpha.
fn shade(color: Rgba, factor: f32) -> Rgba {
    let channel = |value: u8| (f32::from(value) * factor).round().clamp(0.0, 255.0) as u8;
    Rgba::with_alpha(
        channel(color.r),
        channel(color.g),
        channel(color.b),
        color.a,
    )
}

/// Colour of one tile state, or `None` when the registry cannot resolve it.
fn tile_color(tiles: &TileRegistry, state: TileStateId) -> Option<Rgba> {
    let resolved = tiles.resolve(state)?;
    Some(tiles.get(resolved.tile)?.def.color)
}

/// Draws the top face of every terrain cell at `z = 0`.
///
/// Cells are visited in x-major order, matching [`TerrainRegion::index_of`].
/// One batch is submitted per region; a cell whose state does not resolve
/// against the document's tile registry is skipped.
///
/// [`TerrainRegion::index_of`]: ccineud_common::world::terrain::TerrainRegion::index_of
fn draw_terrain(host: &mut dyn RenderApi, world: &World) {
    let terrain = &world.data.terrain;
    let tiles = &world.behavior_pack().tiles;
    let tile_size = terrain.tile_size_m;
    if !(tile_size.is_finite() && tile_size > 0.0) {
        return;
    }
    for region in terrain.regions.values() {
        let mut vertices = Vec::with_capacity(region.tiles.len() as usize * 6);
        for local_x in 0..region.size.x {
            for local_y in 0..region.size.y {
                let x = i64::from(region.origin.x) + i64::from(local_x);
                let y = i64::from(region.origin.y) + i64::from(local_y);
                let (Ok(x), Ok(y)) = (i32::try_from(x), i32::try_from(y)) else {
                    continue;
                };
                let Some(index) = region.index_of(Vec2::new(x, y)) else {
                    continue;
                };
                let Some(color) = tile_color(tiles, region.tiles.get(index)) else {
                    continue;
                };
                let min_x = x as f32 * tile_size;
                let min_y = y as f32 * tile_size;
                let max_x = min_x + tile_size;
                let max_y = min_y + tile_size;
                push_quad(
                    &mut vertices,
                    Vec3::new(min_x, min_y, 0.0),
                    Vec3::new(min_x, max_y, 0.0),
                    Vec3::new(max_x, max_y, 0.0),
                    Vec3::new(max_x, min_y, 0.0),
                    color,
                );
            }
        }
        draw_triangles(host, &vertices);
    }
}

/// External ports connected by a line endpoint or attached to a net.
fn connected_ports(world: &World) -> Vec<ElementPortRef> {
    let mut endpoints = Vec::with_capacity(world.data.lines.len() as usize * 2 + 4);
    for (_, line) in world.data.lines.iter() {
        endpoints.push(line.from_port);
        endpoints.push(line.to_port);
    }
    for (_, net) in world.data.nets.iter() {
        for terminal in &net.terminals {
            if !endpoints.contains(terminal) {
                endpoints.push(*terminal);
            }
        }
    }
    endpoints
}

/// Draws every overhead line as a solid catenary.
///
/// The route is the resource-pack anchor polyline of the line. Its ends are the
/// terminal anchors themselves, so no extra endpoint marker is drawn. When a
/// resource-pack anchor is missing, the route degrades to the ground positions
/// of the endpoint and waypoint elements instead of dropping the whole line.
fn draw_lines(
    host: &mut dyn RenderApi,
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    zoom: f32,
) {
    for (index, _) in world.data.lines.iter() {
        let line = Id::new(index);
        let Some(route) = line_route(world, bindings, resources.pack(), line)
            .or_else(|| fallback_route(world, line))
        else {
            continue;
        };
        draw_overhead_line(host, &route, zoom);
    }
}

/// Draws one overhead line through its support points.
fn draw_overhead_line(host: &mut dyn RenderApi, supports: &[Vec3<f32>], zoom: f32) {
    let curve = overhead_curve(supports);
    let radius = conductor_radius(zoom);
    let mut triangles = Vec::new();
    push_conductor(&mut triangles, &curve, radius, LINE_COLOR);
    draw_triangles(host, &triangles);
}

/// Radius of a conductor as drawn at `zoom` logical pixels per metre.
///
/// The physical radius wins when it projects to at least the minimum width;
/// farther out the radius grows so a wire never collapses into a sub-pixel
/// hairline.
fn conductor_radius(zoom: f32) -> f32 {
    let minimum = if zoom.is_finite() && zoom > 0.0 {
        MIN_CONDUCTOR_WIDTH * 0.5 / zoom
    } else {
        0.0
    };
    CONDUCTOR_RADIUS.max(minimum)
}

/// Appends the triangles of a closed conductor tube around `curve`.
///
/// Each ring is built across the curve tangent; a vertical tangent falls back
/// to the x axis as its reference so the frame stays defined. Facets facing up
/// keep the full colour and downward facets are shaded, giving the tube a solid
/// round read without vertex normals.
fn push_conductor(vertices: &mut Vec<Vertex>, curve: &[Vec3<f32>], radius: f32, color: Rgba) {
    if curve.len() < 2 || !radius.is_finite() || radius <= 0.0 {
        return;
    }
    let mut rings = Vec::with_capacity(curve.len());
    for index in 0..curve.len() {
        let before = curve[index.saturating_sub(1)];
        let after = curve[(index + 1).min(curve.len() - 1)];
        let mut tangent = (after - before).normalize_or_zero();
        if tangent.length() == 0.0 {
            tangent = Vec3::up(1.0);
        }
        let reference = if tangent.z.abs() > 0.99 {
            Vec3::new(1.0, 0.0, 0.0)
        } else {
            Vec3::up(1.0)
        };
        let side = tangent.cross(reference).normalize_or_zero();
        let up = side.cross(tangent).normalize_or_zero();
        let mut ring = [Vec3::ZERO; CONDUCTOR_SIDES];
        for (face, slot) in ring.iter_mut().enumerate() {
            let angle = std::f32::consts::TAU * face as f32 / CONDUCTOR_SIDES as f32;
            let radial = side.scale(angle.cos()) + up.scale(angle.sin());
            *slot = curve[index] + radial.scale(radius);
        }
        rings.push(ring);
    }

    for index in 1..rings.len() {
        let previous = rings[index - 1];
        let current = rings[index];
        for face in 0..CONDUCTOR_SIDES {
            let next = (face + 1) % CONDUCTOR_SIDES;
            let normal = ((previous[face] - curve[index - 1])
                + (previous[next] - curve[index - 1]))
                .normalize_or_zero();
            let brightness = 0.78 + 0.22 * (normal.z * 0.5 + 0.5);
            push_quad(
                vertices,
                previous[face],
                previous[next],
                current[next],
                current[face],
                shade(color, brightness),
            );
        }
    }

    let cap = shade(color, 0.88);
    for face in 0..CONDUCTOR_SIDES {
        let next = (face + 1) % CONDUCTOR_SIDES;
        push_triangle(vertices, curve[0], rings[0][next], rings[0][face], cap);
        let last = rings.len() - 1;
        push_triangle(
            vertices,
            curve[last],
            rings[last][face],
            rings[last][next],
            cap,
        );
    }
}

/// Route used when resolving an anchor failed: the ground positions of the two
/// endpoint elements and of every waypoint element, in order.
fn fallback_route(world: &World, line: Id<Line>) -> Option<Vec<Vec3<f32>>> {
    let instance = world.data.lines.get(line.index())?;
    let mut route = Vec::with_capacity(instance.waypoints.len() + 2);
    route.push(element_ground(world, instance.from_port.element)?);
    for waypoint in &instance.waypoints {
        route.push(element_ground(world, waypoint.element)?);
    }
    route.push(element_ground(world, instance.to_port.element)?);
    Some(route)
}

/// Ground projection of one element's world position.
fn element_ground(world: &World, element: Id<Element>) -> Option<Vec3<f32>> {
    let position = world.data.elements.get(element.index())?.transform.pos;
    Some(Vec3::new(position.x, position.y, 0.0))
}

/// Draws every element model, or its placeholder box when the model is missing.
fn draw_elements(
    host: &mut dyn RenderApi,
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
) {
    for (_, element) in world.data.elements.iter() {
        let model = bindings
            .element(element.proto)
            .filter(|binding| binding.model_error.is_none())
            .and_then(|binding| binding.model)
            .and_then(|id| resources.model_at(id));
        let geometry = model.and_then(|model| resources.model_geometry(model.geometry));
        draw_element_model(host, element.transform, model, geometry);
    }
}

/// Draws one element's model, or its placeholder box when the model is
/// missing.
fn draw_element_model(
    host: &mut dyn RenderApi,
    transform: Transform,
    model: Option<&Model3DDef>,
    geometry: Option<&ModelGeometry>,
) {
    match (model, geometry) {
        (Some(_), Some(geometry)) => draw_model(host, transform, geometry),
        _ => {
            let mut vertices = Vec::new();
            push_placeholder(&mut vertices, transform);
            draw_triangles(host, &vertices);
        }
    }
}

/// Draws the element that would be placed at the current pointer, faded to
/// show that it is not part of the document yet.
fn draw_placement_preview(
    host: &mut dyn RenderApi,
    view: &ViewState,
    viewport: Rect,
    world: &World,
    projection: &Mat4,
    resources: &Resources,
    bindings: &ResourceBindings,
) {
    let Some((proto, transform, _schematic)) = view.placement_preview(viewport, projection, world)
    else {
        return;
    };
    let model = bindings
        .element(proto)
        .filter(|binding| binding.model_error.is_none())
        .and_then(|binding| binding.model)
        .and_then(|id| resources.model_at(id));
    let geometry = model.and_then(|model| resources.model_geometry(model.geometry));

    host.set_transform(projection);
    host.set_depth_test(false);
    {
        let mut target = Translucent::new(host, PLACEMENT_PREVIEW_OPACITY);
        draw_element_model(&mut target, transform, model, geometry);
    }
    host.set_depth_test(true);
}

/// Draws one expanded model geometry through the element transform.
///
/// Every triangle is batched into one triangle list and every line segment
/// into one line list; the flat colours stay per vertex.
fn draw_model(host: &mut dyn RenderApi, transform: Transform, geometry: &ModelGeometry) {
    let mut triangles = Vec::new();
    let mut lines = Vec::new();
    for triangle in &geometry.triangles {
        for corner in triangle.corners {
            let point =
                transform_world_point(transform, Vec3::new(corner[0], corner[1], corner[2]));
            triangles.push(vertex(point.x, point.y, point.z, triangle.color));
        }
    }
    for line in &geometry.lines {
        let from = transform_world_point(
            transform,
            Vec3::new(line.from[0], line.from[1], line.from[2]),
        );
        let to = transform_world_point(transform, Vec3::new(line.to[0], line.to[1], line.to[2]));
        push_world_line(&mut lines, from, to, line.color);
    }
    draw_triangles(host, &triangles);
    if !lines.is_empty() {
        host.draw(Primitive::Lines, &lines);
    }
}

/// The eight corners of one transformed box, in the bit order of its axes.
fn box_corners(transform: Transform, center: Vec3<f32>, size: Vec3<f32>) -> [Vec3<f32>; 8] {
    let half = size.scale(0.5);
    let mut corners = [Vec3::ZERO; 8];
    for (index, corner) in corners.iter_mut().enumerate() {
        let local = Vec3::new(
            center.x + if index & 1 == 0 { -half.x } else { half.x },
            center.y + if index & 2 == 0 { -half.y } else { half.y },
            center.z + if index & 4 == 0 { -half.z } else { half.z },
        );
        *corner = transform_world_point(transform, local);
    }
    corners
}

/// Appends the twelve triangles of one transformed axis-aligned box.
fn push_box(
    vertices: &mut Vec<Vertex>,
    transform: Transform,
    center: Vec3<f32>,
    size: Vec3<f32>,
    color: Rgba,
) {
    let corners = box_corners(transform, center, size);
    let side = shade(color, SIDE_SHADE);
    for (face, indices) in BOX_FACES.iter().enumerate() {
        let face_color = if face == 1 { color } else { side };
        push_quad(
            vertices,
            corners[indices[0]],
            corners[indices[1]],
            corners[indices[2]],
            corners[indices[3]],
            face_color,
        );
    }
}

/// Appends a placeholder box standing on the ground at the element origin.
fn push_placeholder(vertices: &mut Vec<Vertex>, transform: Transform) {
    let size = Vec3::new(
        PLACEHOLDER_HALF * 2.0,
        PLACEHOLDER_HALF * 2.0,
        PLACEHOLDER_HALF * 2.0,
    );
    push_box(
        vertices,
        transform,
        Vec3::up(PLACEHOLDER_HALF),
        size,
        PLACEHOLDER_COLOR,
    );
}

/// World position of one external port.
///
/// The resource-pack model anchor wins; when the element, the model or the
/// anchor is missing, the position falls back to the element origin plus a
/// small offset so the port still has a visible marker. `None` only means the
/// element handle itself does not resolve.
fn port_position(
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    port: ElementPortRef,
) -> Option<Vec3<f32>> {
    let element = world.data.elements.get(port.element.index())?;
    Some(
        element_port_anchor(world, bindings, resources.pack(), port)
            .map(|anchor| anchor.pos)
            .unwrap_or_else(|| port_fallback(element.transform)),
    )
}

/// Fallback world position of a port without a model anchor.
fn port_fallback(transform: Transform) -> Vec3<f32> {
    Vec3::new(
        transform.pos.x + PORT_FALLBACK_X,
        transform.pos.y,
        transform.pos.z + PORT_FALLBACK_Z,
    )
}

/// Draws a screen-space marker on the projected anchor of every external port.
///
/// The marker is filled when a line endpoint or a net references the port and
/// hollow otherwise. It marks the actual terminal position rather than a ground
/// projection, and the caller limits it to the wire placement tool at close
/// zoom.
fn draw_port_markers(
    host: &mut dyn RenderApi,
    viewport: Rect,
    projection: &Mat4,
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    endpoints: &[ElementPortRef],
) {
    let mut markers = Vec::new();
    for (index, element) in world.data.elements.iter() {
        let Some(definition) = world.behavior_pack().element_def.get(element.proto) else {
            continue;
        };
        let element_id = Id::new(index);
        for port_index in 0..definition.ports.len() {
            let Ok(port_index) = u16::try_from(port_index) else {
                continue;
            };
            let port = ElementPortRef {
                element: element_id,
                port: ElementPort::new(port_index),
            };
            let Some(anchor) = port_position(world, resources, bindings, port) else {
                continue;
            };
            let Some(screen) = project(projection, viewport, anchor) else {
                continue;
            };
            let half = Vec2::new(PORT_MARKER_HALF, PORT_MARKER_HALF);
            let rect = Rect::from_corners(screen - half, screen + half);
            if endpoints.contains(&port) {
                push_rect(&mut markers, rect, PORT_CONNECTED_COLOR);
            } else {
                push_rect_outline(&mut markers, rect, PORT_MARKER_WIDTH, PORT_OPEN_COLOR);
            }
        }
    }
    draw_triangles(host, &markers);
}

/// Draws the committed part of an in-progress wire.
///
/// The wire stores only its first port; while the pointer hovers another port,
/// the preview ends at that port anchor. A pan draft draws nothing.
fn draw_draft(
    host: &mut dyn RenderApi,
    view: &ViewState,
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
) {
    let Some(Draft::Wire { from }) = &view.draft else {
        return;
    };
    let Some(start) = port_position(world, resources, bindings, *from) else {
        return;
    };
    let mut route = Vec::with_capacity(2);
    route.push(start);
    if let Some(Hit::ElementPort(port)) = view.hover {
        if let Some(anchor) = port_position(world, resources, bindings, port) {
            route.push(anchor);
        }
    }
    let mut vertices = Vec::with_capacity(route.len().saturating_sub(1) * 2);
    for pair in route.windows(2) {
        push_world_line(&mut vertices, pair[0], pair[1], DRAFT_COLOR);
    }
    if !vertices.is_empty() {
        host.draw(Primitive::Lines, &vertices);
    }
}

/// Model bounds of one element, or the bounds of its placeholder box.
fn element_bounds(
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    element: &Element,
) -> BoundingBox {
    let _ = world;
    if let Some(model) = bindings
        .element(element.proto)
        .filter(|binding| binding.model_error.is_none())
        .and_then(|binding| binding.model)
        .and_then(|id| resources.model_at(id))
    {
        return model.bounds;
    }
    BoundingBox {
        lower: Vec3::new(-PLACEHOLDER_HALF, -PLACEHOLDER_HALF, 0.0),
        upper: Vec3::new(PLACEHOLDER_HALF, PLACEHOLDER_HALF, PLACEHOLDER_HALF * 2.0),
    }
}

/// The eight corners of an axis-aligned box.
fn bounds_corners(bounds: BoundingBox) -> [Vec3<f32>; 8] {
    let mut corners = [Vec3::ZERO; 8];
    for (index, corner) in corners.iter_mut().enumerate() {
        *corner = Vec3::new(
            if index & 1 == 0 {
                bounds.lower.x
            } else {
                bounds.upper.x
            },
            if index & 2 == 0 {
                bounds.lower.y
            } else {
                bounds.upper.y
            },
            if index & 4 == 0 {
                bounds.lower.z
            } else {
                bounds.upper.z
            },
        );
    }
    corners
}

/// Draws the opaque edge bars of every selected and hovered element frame.
fn draw_element_frames(
    host: &mut dyn RenderApi,
    view: &ViewState,
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
) {
    let thickness = BOX_BAR_THICKNESS;
    for entry in &view.selection {
        if let Selection::Element(element) = *entry {
            draw_element_box_bars(
                host,
                world,
                resources,
                bindings,
                element,
                thickness,
                SELECTION_COLOR,
            );
        }
    }
    if let Some(Hit::Element(element)) = view.hover {
        if !view.selection.contains(&Selection::Element(element)) {
            draw_element_box_bars(
                host,
                world,
                resources,
                bindings,
                element,
                thickness,
                HOVER_COLOR,
            );
        }
    }
}

/// Draws the twelve solid bars of one element's bounding frame.
fn draw_element_box_bars(
    host: &mut dyn RenderApi,
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    element: Id<Element>,
    thickness: f32,
    color: Rgba,
) {
    let Some(instance) = world.data.elements.get(element.index()) else {
        return;
    };
    let corners = bounds_corners(element_box_bounds(
        world, resources, bindings, instance, thickness,
    ));
    let mut vertices = Vec::new();
    for [from, to] in BOX_EDGES {
        let a = corners[from];
        let b = corners[to];
        let center = (a + b) * 0.5;
        let size = Vec3::new(
            (a.x - b.x).abs() + thickness,
            (a.y - b.y).abs() + thickness,
            (a.z - b.z).abs() + thickness,
        );
        push_box(&mut vertices, instance.transform, center, size, color);
    }
    draw_triangles(host, &vertices);
}

/// Draws the translucent faces of every selected and hovered element frame.
///
/// Faces of all frames share one back-to-front order, because translucent
/// surfaces must never be ordered by draw call alone. The pass keeps depth
/// testing so opaque geometry hides the faces behind it, but does not write
/// depth, so overlapping faces and later translucent geometry still show.
fn draw_element_box_faces(
    host: &mut dyn RenderApi,
    projection: &Mat4,
    view: &ViewState,
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
) {
    let thickness = BOX_BAR_THICKNESS;
    let mut faces: Vec<(f32, [Vertex; 6])> = Vec::new();
    for entry in &view.selection {
        if let Selection::Element(element) = *entry {
            collect_element_box_faces(
                &mut faces,
                projection,
                world,
                resources,
                bindings,
                element,
                thickness,
                SELECTION_COLOR,
            );
        }
    }
    if let Some(Hit::Element(element)) = view.hover {
        if !view.selection.contains(&Selection::Element(element)) {
            collect_element_box_faces(
                &mut faces,
                projection,
                world,
                resources,
                bindings,
                element,
                thickness,
                HOVER_COLOR,
            );
        }
    }
    if faces.is_empty() {
        return;
    }
    faces.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut pass = TransparentPass::new(host);
    for (_, vertices) in &faces {
        draw_triangles(pass.target(), vertices);
    }
}

/// Collects the six translucent faces of one element's bounding frame.
fn collect_element_box_faces(
    faces: &mut Vec<(f32, [Vertex; 6])>,
    projection: &Mat4,
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    element: Id<Element>,
    thickness: f32,
    color: Rgba,
) {
    let Some(instance) = world.data.elements.get(element.index()) else {
        return;
    };
    let corners = bounds_corners(element_box_bounds(
        world, resources, bindings, instance, thickness,
    ))
    .map(|corner| transform_world_point(instance.transform, corner));
    let alpha = (f32::from(color.a) * BOX_FILL_OPACITY)
        .round()
        .clamp(0.0, 255.0) as u8;
    for (face, indices) in BOX_FACES.iter().enumerate() {
        let a = corners[indices[0]];
        let b = corners[indices[1]];
        let c = corners[indices[2]];
        let d = corners[indices[3]];
        let center = (a + b + c + d) * 0.25;
        let clip = projection.transform(Vec4::point(center.x, center.y, center.z));
        if !clip.w.is_finite() || clip.w <= 0.0 {
            continue;
        }
        let depth = clip.z / clip.w;
        if !depth.is_finite() {
            continue;
        }
        let shaded = if face == 1 {
            color
        } else {
            shade(color, SIDE_SHADE)
        };
        let fill = Rgba::with_alpha(shaded.r, shaded.g, shaded.b, alpha);
        faces.push((depth, quad_vertices(a, b, c, d, fill)));
    }
}

/// Draws the port markers and the line selection and hover outlines.
///
/// Both are screen-space annotations on top of the model view, so depth testing
/// is disabled before they are drawn. Port markers and the port hover square
/// belong to the wire placement tool; markers are drawn first, only at or above
/// [`PORT_MARKER_ZOOM`], so the hover square stays visible on top of them.
/// Element frames are not here: they are scene geometry drawn with the models.
fn draw_overlay(
    host: &mut dyn RenderApi,
    viewport: Rect,
    view: &ViewState,
    projection: &Mat4,
    document: ViewDocument<'_>,
    endpoints: &[ElementPortRef],
    resources: &Resources,
) {
    host.set_transform(&screen_transform(viewport));
    host.set_depth_test(false);
    let wiring = matches!(view.tool, Tool::PlaceWire { .. });
    if wiring && view.camera(ViewKind::Map).zoom >= PORT_MARKER_ZOOM {
        draw_port_markers(
            host,
            viewport,
            projection,
            document.world,
            resources,
            document.bindings,
            endpoints,
        );
    }
    for entry in &view.selection {
        if let Selection::Line(line) = *entry {
            draw_line_outline(
                host,
                viewport,
                projection,
                document.world,
                resources,
                document.bindings,
                line,
                SELECTION_COLOR,
            );
        }
    }
    match view.hover {
        Some(Hit::ElementPort(port)) if wiring => {
            draw_port_overlay(
                host,
                viewport,
                projection,
                document.world,
                resources,
                document.bindings,
                port,
            );
        }
        Some(Hit::Line(line)) if !view.selection.contains(&Selection::Line(line)) => {
            draw_line_outline(
                host,
                viewport,
                projection,
                document.world,
                resources,
                document.bindings,
                line,
                HOVER_COLOR,
            );
        }
        _ => {}
    }
}

/// Bounds of the box around one element, with room for its frame bars.
fn element_box_bounds(
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    element: &Element,
    thickness: f32,
) -> BoundingBox {
    let bounds = element_bounds(world, resources, bindings, element);
    // The bars are centred on the bounds and reach half a bar thickness
    // inward, so keep that thickness plus a separate gap from the model.
    let margin = BOX_MARGIN + thickness * 0.5;
    let margin = Vec3::new(margin, margin, margin);
    BoundingBox {
        lower: bounds.lower - margin,
        upper: bounds.upper + margin,
    }
}

/// Outlines the projected catenary of one line.
fn draw_line_outline(
    host: &mut dyn RenderApi,
    viewport: Rect,
    projection: &Mat4,
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    line: Id<Line>,
    color: Rgba,
) {
    let Some(route) =
        line_route(world, bindings, resources.pack(), line).or_else(|| fallback_route(world, line))
    else {
        return;
    };
    let curve = overhead_curve(&route);
    let mut screen = Vec::with_capacity(curve.len());
    for point in &curve {
        if let Some(pos) = project(projection, viewport, *point) {
            screen.push(pos);
        }
    }
    let mut vertices = Vec::new();
    for pair in screen.windows(2) {
        push_segment(&mut vertices, pair[0], pair[1], OVERLAY_WIDTH, color);
    }
    draw_triangles(host, &vertices);
}

/// Draws the small screen square around one hovered port anchor.
fn draw_port_overlay(
    host: &mut dyn RenderApi,
    viewport: Rect,
    projection: &Mat4,
    world: &World,
    resources: &Resources,
    bindings: &ResourceBindings,
    port: ElementPortRef,
) {
    let Some(anchor) = port_position(world, resources, bindings, port) else {
        return;
    };
    let Some(screen) = project(projection, viewport, anchor) else {
        return;
    };
    let half = Vec2::new(PORT_OVERLAY_HALF, PORT_OVERLAY_HALF);
    let mut vertices = Vec::new();
    push_rect_outline(
        &mut vertices,
        Rect::from_corners(screen - half, screen + half),
        OVERLAY_WIDTH,
        HOVER_COLOR,
    );
    draw_triangles(host, &vertices);
}

/// Display name of one element instance.
///
/// An explicit instance name wins; otherwise the element metadata name is
/// resolved through the localization table, and the definition's stable key is
/// the last resort. `None` means the instance has neither a name nor a
/// resolvable definition key.
fn element_name<'a>(
    world: &'a World,
    resources: &'a Resources,
    element: &'a Element,
) -> Option<&'a str> {
    if !element.display_name.is_empty() {
        return Some(element.display_name.as_ref());
    }
    let key = world.behavior_pack().element_def.key_of(element.proto)?;
    if let Some(name) = resources
        .element_meta(key)
        .and_then(|meta| resources.l10n_text(meta.name))
    {
        return Some(name);
    }
    Some(key)
}

/// Display name of one line instance.
///
/// An explicit instance name wins; otherwise the line definition's localized
/// name is used, and the definition's stable key is the last resort. `None`
/// means the instance has neither a name nor a resolvable definition.
fn line_name<'a>(world: &'a World, resources: &'a Resources, line: &'a Line) -> Option<&'a str> {
    if !line.display_name.is_empty() {
        return Some(line.display_name.as_ref());
    }
    let definitions = &world.behavior_pack().line_def;
    if let Some(name) = definitions
        .get(line.proto)
        .and_then(|definition| resources.text(&definition.name))
    {
        return Some(name);
    }
    definitions.key_of(line.proto)
}

/// Draws one screen-space label.
fn draw_label(host: &mut dyn RenderApi, pos: Vec2<f32>, text: &str) {
    let run = TextRun {
        pos: Vec4::point(pos.x, pos.y, 0.0),
        text,
        size: LABEL_SIZE,
        color: LABEL_COLOR,
        align: TextAlign::Center,
    };
    host.draw_text(&run);
}

/// Draws the element and line labels in screen space.
///
/// Element labels use the projected centre of the model bounds and appear only
/// at or above [`ELEMENT_LABEL_ZOOM`]; line labels use the projected middle
/// route point and appear only at or above [`LINE_LABEL_ZOOM`], so a zoomed-out
/// map stays uncluttered. Depth testing is disabled for this pass.
fn draw_labels(
    host: &mut dyn RenderApi,
    viewport: Rect,
    view: &ViewState,
    projection: &Mat4,
    document: ViewDocument<'_>,
    resources: &Resources,
) {
    host.set_depth_test(false);
    host.set_transform(&screen_transform(viewport));
    let zoom = view.camera(ViewKind::Map).zoom;
    let world = document.world;

    if zoom >= ELEMENT_LABEL_ZOOM {
        for (_, element) in world.data.elements.iter() {
            let Some(name) = element_name(world, resources, element) else {
                continue;
            };
            let center = transform_world_point(
                element.transform,
                element_bounds(world, resources, document.bindings, element).center(),
            );
            if let Some(screen) = project(projection, viewport, center) {
                draw_label(host, screen, name);
            }
        }
    }
    if zoom >= LINE_LABEL_ZOOM {
        for (index, line) in world.data.lines.iter() {
            let Some(name) = line_name(world, resources, line) else {
                continue;
            };
            let id = Id::new(index);
            let Some(route) = line_route(world, document.bindings, resources.pack(), id)
                .or_else(|| fallback_route(world, id))
            else {
                continue;
            };
            let curve = overhead_curve(&route);
            let Some(middle) = curve.get(curve.len() / 2) else {
                continue;
            };
            if let Some(screen) = project(projection, viewport, *middle) {
                draw_label(host, screen, name);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{
        conductor_radius, draw_overhead_line, draw_port_markers, port_position, render,
        PORT_CONNECTED_COLOR, PORT_MARKER_ZOOM, PORT_OPEN_COLOR, SELECTION_COLOR,
    };
    use crate::gfx::{Mat4, Primitive, RenderApi, TextRun, Vec4, Vertex};
    use crate::resources::Resources;
    use crate::view::{
        project, view_projection, Selection, Tool, ViewDocument, ViewKind, ViewState,
    };
    use ccineud_common::math::{BoundingBox, SchematicPlacement, Transform, Vec3};
    use ccineud_common::proto::DocumentIds;
    use ccineud_common::registry::bindings::ResourceBindings;
    use ccineud_common::registry::element::{
        ElementDef, ElementMeta, ElementPort, InternalNet, PortDef,
    };
    use ccineud_common::registry::line::LineDef;
    use ccineud_common::registry::model::{Model3DDef, ModelPort, ModelPortId};
    use ccineud_common::registry::tag::TagSet;
    use ccineud_common::registry::tile::{TileDef, TileRegistry, TileRegistryBuilder, TileStateId};
    use ccineud_common::registry::{
        BehaviorPack, ContentHash, L10nKey, RegistryKey, ResourcePack, SCHEMA_VERSION,
    };
    use ccineud_common::world::terrain::TerrainRegion;
    use ccineud_common::world::{ElementPortRef, World};
    use ccineud_resources::registry::{Registry, RegistryBuilder, RegistryId};
    use ccineud_util::math::{Rect, Rgba, Vec2};
    use ccineud_util::palette::PalettedContainer;

    /// Render API that records the batches and text runs of one drawing.
    #[derive(Default)]
    struct RecordingApi {
        /// Submitted batches with their vertex count.
        draws: Vec<(Primitive, usize)>,
        /// Submitted batches with their vertices.
        vertices: Vec<Vec<Vertex>>,
        /// Submitted text, in order.
        texts: Vec<String>,
        /// Depth test state changes, in order.
        depth: Vec<bool>,
        /// Depth write state changes, in order.
        depth_writes: Vec<bool>,
        /// Depth test and depth write state of every submitted batch.
        draw_states: Vec<(bool, bool)>,
    }

    impl RenderApi for RecordingApi {
        fn clear(&mut self, _color: Rgba) {}

        fn set_transform(&mut self, _transform: &Mat4) {}

        fn set_depth_test(&mut self, enabled: bool) {
            self.depth.push(enabled);
        }

        fn set_depth_write(&mut self, enabled: bool) {
            self.depth_writes.push(enabled);
        }

        fn set_scissor(&mut self, _rect: Option<Rect>) {}

        fn draw(&mut self, primitive: Primitive, vertices: &[Vertex]) {
            self.draw_states.push((
                *self.depth.last().unwrap_or(&false),
                *self.depth_writes.last().unwrap_or(&true),
            ));
            self.draws.push((primitive, vertices.len()));
            self.vertices.push(vertices.to_vec());
        }

        fn draw_text(&mut self, text: &TextRun<'_>) {
            self.texts.push(text.text.to_owned());
        }
    }

    /// A behaviour pack with the given tile table and no objects.
    fn pack(tiles: TileRegistry, element_def: Registry<ElementDef>) -> BehaviorPack {
        BehaviorPack {
            schema: SCHEMA_VERSION,
            content_hash: ContentHash::ZERO,
            tag: Registry::default(),
            tiles,
            map_preset: Registry::default(),
            default_preset: None,
            element_def,
            line_def: Registry::default(),
        }
    }

    /// Two tile types with one state each, so states `0` and `1` resolve.
    fn two_state_tiles() -> TileRegistry {
        let mut builder = TileRegistryBuilder::new();
        builder.add(
            "tile.grass",
            TileDef {
                display_name: RegistryKey::<L10nKey>::from_lit("l10n.tile.grass.name"),
                color: Rgba::rgb(64, 160, 64),
                tile_states: 1,
                tags: TagSet::new(),
            },
        );
        builder.add(
            "tile.water",
            TileDef {
                display_name: RegistryKey::<L10nKey>::from_lit("l10n.tile.water.name"),
                color: Rgba::rgb(48, 96, 200),
                tile_states: 1,
                tags: TagSet::new(),
            },
        );
        builder.finish().expect("unique tile keys")
    }

    /// One element definition with no ports and no model resources.
    fn unit_definition() -> Registry<ElementDef> {
        let mut builder = RegistryBuilder::new();
        builder.add(
            "test.unit",
            ElementDef {
                bounding_box: ccineud_common::math::BoundingBox {
                    lower: ccineud_common::math::Vec3::new(-0.05, -0.05, -0.05),
                    upper: ccineud_common::math::Vec3::new(0.05, 0.05, 0.05),
                },
                tags: TagSet::new(),
                ports: Vec::new(),
                waypoint_count: 0,
                primitives: Vec::new(),
                params: Vec::new(),
                outputs: Vec::new(),
            },
        );
        builder.finish().expect("unique element keys")
    }

    /// The resource pack of a client without any art.
    fn empty_resources() -> Resources {
        Resources::new(ccineud_common::registry::ResourcePack {
            l10n: Registry::default(),
            element_meta: Registry::default(),
            one_line_model: Registry::default(),
            model: Registry::default(),
            symbol_shape: Registry::default(),
            model_geometry: Registry::default(),
        })
    }

    /// A world with one element whose single port has a model anchor well above
    /// the ground, so a ground-projected marker is visibly misplaced.
    fn terminal_fixture() -> (World, Resources, ElementPortRef) {
        let mut elements = RegistryBuilder::new();
        elements.add(
            "test.unit",
            ElementDef {
                bounding_box: ccineud_common::math::BoundingBox {
                    lower: Vec3::new(-0.5, -0.5, 0.0),
                    upper: Vec3::new(0.5, 0.5, 2.0),
                },
                tags: TagSet::new(),
                ports: vec![PortDef {
                    nets: HashSet::from([InternalNet::new(0)]),
                }],
                waypoint_count: 0,
                primitives: Vec::new(),
                params: Vec::new(),
                outputs: Vec::new(),
            },
        );
        let definitions = elements.finish().expect("unique element keys");
        let proto = definitions
            .find("test.unit")
            .expect("the definition exists");
        let mut world = World::new(pack(TileRegistry::default(), definitions));
        let element = world
            .add_element(
                proto,
                Transform::at(Vec3::ZERO),
                SchematicPlacement::IDENTITY,
            )
            .expect("the definition is valid");

        let mut models = RegistryBuilder::new();
        models.add(
            "test.unit",
            Model3DDef {
                geometry: RegistryId::new(0),
                port_defs: vec![ModelPort {
                    position: Vec3::new(0.3, 0.1, 1.5),
                    normal: Vec3::new(1.0, 0.0, 0.0),
                    direction: Vec3::new(1.0, 0.0, 0.0),
                }],
                external_ports: vec![ModelPortId::new(0)],
                waypoint_ports: Vec::new(),
                params: Vec::new(),
                bounds: BoundingBox {
                    lower: Vec3::new(-1.0, -1.0, 0.0),
                    upper: Vec3::new(1.0, 1.0, 2.0),
                },
            },
        );
        let mut metas = RegistryBuilder::new();
        metas.add(
            "test.unit",
            ElementMeta {
                name: RegistryId::new(0),
                desc: RegistryId::new(0),
                one_line_model: None,
                model: Some(RegistryKey::from_str("test.unit")),
            },
        );
        let resources = Resources::new(ResourcePack {
            l10n: Registry::default(),
            element_meta: metas.finish().expect("the test meta key is unique"),
            one_line_model: Registry::default(),
            model: models.finish().expect("the test model key is unique"),
            symbol_shape: Registry::default(),
            model_geometry: Registry::default(),
        });
        let port = ElementPortRef {
            element,
            port: ElementPort::new(0),
        };
        (world, resources, port)
    }

    /// Centre of the bounding box of a set of vertices.
    fn vertex_center<'a>(vertices: impl Iterator<Item = &'a Vertex>) -> Vec2<f32> {
        let mut min = Vec2::new(f32::INFINITY, f32::INFINITY);
        let mut max = Vec2::new(f32::NEG_INFINITY, f32::NEG_INFINITY);
        for vertex in vertices {
            min = Vec2::new(min.x.min(vertex.pos.x), min.y.min(vertex.pos.y));
            max = Vec2::new(max.x.max(vertex.pos.x), max.y.max(vertex.pos.y));
        }
        Vec2::new((min.x + max.x) * 0.5, (min.y + max.y) * 0.5)
    }

    fn test_bindings(world: &World, resources: &Resources) -> ResourceBindings {
        ResourceBindings::new(world.behavior_pack(), resources.pack())
    }

    /// A document borrowing `world`, `ids` and its element bindings without a
    /// frame.
    fn document<'a>(
        world: &'a World,
        ids: &'a DocumentIds,
        bindings: &'a ResourceBindings,
    ) -> ViewDocument<'a> {
        ViewDocument {
            world,
            ids,
            frame: None,
            diagnostics: &[],
            routes: crate::schematic::empty_test_routes(),
            merge: crate::schematic::merge::empty_test_merge(),
            bindings,
        }
    }

    /// A viewport rectangle anchored at the origin.
    fn pane(width: f32, height: f32) -> Rect {
        Rect::from_corners(Vec2::ZERO, Vec2::new(width, height))
    }

    #[test]
    fn an_empty_document_draws_nothing() {
        let world = World::new(pack(TileRegistry::default(), Registry::default()));
        let ids = DocumentIds::new();
        let resources = empty_resources();
        let view = ViewState::new();
        let mut api = RecordingApi::default();

        render(
            &mut api,
            pane(800.0, 600.0),
            &view,
            document(&world, &ids, &test_bindings(&world, &resources)),
            &resources,
        );

        assert!(api.draws.is_empty(), "no geometry is submitted");
        assert!(api.texts.is_empty(), "no labels are submitted");
        assert_eq!(
            api.depth,
            vec![true, false, false],
            "geometry uses depth, annotations and labels do not"
        );
    }

    #[test]
    fn terrain_regions_draw_one_quad_per_cell() {
        let mut tiles = PalettedContainer::new(2, TileStateId::new(0));
        tiles.set(1, TileStateId::new(1));
        let mut world = World::new(pack(two_state_tiles(), Registry::default()));
        world
            .add_terrain_region(TerrainRegion {
                origin: Vec2::new(0, 0),
                size: Vec2::new(2, 1),
                tiles,
            })
            .expect("the states belong to the tile registry");
        let ids = DocumentIds::new();
        let resources = empty_resources();
        let view = ViewState::new();
        let mut api = RecordingApi::default();

        render(
            &mut api,
            pane(800.0, 600.0),
            &view,
            document(&world, &ids, &test_bindings(&world, &resources)),
            &resources,
        );

        assert_eq!(
            api.draws,
            vec![(Primitive::Triangles, 12)],
            "two cells form one six-vertex batch each"
        );
        assert!(api.texts.is_empty());
    }

    #[test]
    fn an_element_without_a_model_still_draws_a_placeholder_and_a_label() {
        let element_def = unit_definition();
        let proto = element_def
            .find("test.unit")
            .expect("the definition exists");
        let mut world = World::new(pack(TileRegistry::default(), element_def));
        world
            .add_element(
                proto,
                Transform::at(Vec3::new(2.0, 3.0, 0.0)),
                SchematicPlacement::IDENTITY,
            )
            .expect("the definition is valid");
        let ids = DocumentIds::new();
        let resources = empty_resources();
        let view = ViewState::new();
        let mut api = RecordingApi::default();

        render(
            &mut api,
            pane(800.0, 600.0),
            &view,
            document(&world, &ids, &test_bindings(&world, &resources)),
            &resources,
        );

        assert_eq!(
            api.draws,
            vec![(Primitive::Triangles, 36)],
            "the placeholder is one box, i.e. six quads of six vertices"
        );
        assert_eq!(
            api.texts,
            vec![String::from("test.unit")],
            "the stable key labels an unnamed element"
        );
    }

    #[test]
    fn a_placement_preview_is_translucent_and_has_no_label() {
        let element_def = unit_definition();
        let proto = element_def
            .find("test.unit")
            .expect("the definition exists");
        let world = World::new(pack(TileRegistry::default(), element_def));
        let ids = DocumentIds::new();
        let resources = empty_resources();
        let mut view = ViewState::new();
        view.tool = Tool::PlaceElement(proto);
        view.set_preview_pointer(Some(Vec2::new(400.0, 300.0)));
        let mut api = RecordingApi::default();

        render(
            &mut api,
            pane(800.0, 600.0),
            &view,
            document(&world, &ids, &test_bindings(&world, &resources)),
            &resources,
        );

        assert_eq!(
            api.draws,
            vec![(Primitive::Triangles, 36)],
            "the missing model falls back to one placeholder box"
        );
        assert!(api.texts.is_empty(), "a preview carries no element label");
        assert!(api
            .vertices
            .iter()
            .flatten()
            .all(|vertex| vertex.color.a == 102));
        assert_eq!(
            api.depth,
            vec![true, false, true, false, false],
            "only the preview pass turns depth testing off and it is restored; annotations and labels do not use depth"
        );
    }

    #[test]
    fn a_selected_element_draws_a_world_space_frame_with_transparent_faces() {
        let element_def = unit_definition();
        let proto = element_def
            .find("test.unit")
            .expect("the definition exists");
        let mut world = World::new(pack(TileRegistry::default(), element_def));
        let mut transform = Transform::at(Vec3::new(2.0, 3.0, 0.0));
        transform.yaw = 0.6;
        let element = world
            .add_element(proto, transform, SchematicPlacement::IDENTITY)
            .expect("the definition is valid");
        let ids = DocumentIds::new();
        let resources = empty_resources();
        let mut view = ViewState::new();
        view.selection = vec![Selection::Element(element)];
        let mut api = RecordingApi::default();

        render(
            &mut api,
            pane(800.0, 600.0),
            &view,
            document(&world, &ids, &test_bindings(&world, &resources)),
            &resources,
        );

        assert_eq!(
            api.draws,
            vec![
                (Primitive::Triangles, 36),
                (Primitive::Triangles, 432),
                (Primitive::Triangles, 6),
                (Primitive::Triangles, 6),
                (Primitive::Triangles, 6),
                (Primitive::Triangles, 6),
                (Primitive::Triangles, 6),
                (Primitive::Triangles, 6),
            ],
            "the placeholder, the twelve solid edge bars and six translucent faces are batches"
        );
        let bars = &api.vertices[1];
        assert!(
            bars.iter().all(|vertex| vertex.color.a == 255)
                && bars.iter().any(|vertex| vertex.color == SELECTION_COLOR),
            "the frame bars are opaque selection-coloured scene geometry"
        );
        let z_extent = bars
            .iter()
            .map(|vertex| vertex.pos.z)
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(min, max), z| {
                (min.min(z), max.max(z))
            });
        assert!(
            z_extent.0 < 0.0 && z_extent.1 > 0.5,
            "the bars span the model height in world space"
        );
        let x_extent = bars
            .iter()
            .map(|vertex| vertex.pos.x)
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(min, max), x| {
                (min.min(x), max.max(x))
            });
        assert!(
            x_extent.1 - x_extent.0 > 0.75,
            "the frame follows the element rotation"
        );
        let faces: Vec<&Vertex> = api.vertices[2..].iter().flatten().collect();
        assert!(
            faces.iter().all(|vertex| vertex.color.a == 38),
            "the box faces are translucent"
        );
        assert_eq!(
            api.vertices[2..]
                .iter()
                .map(|batch| batch.len())
                .collect::<Vec<_>>(),
            vec![6, 6, 6, 6, 6, 6],
            "each translucent face is submitted separately for depth sorting"
        );
        assert_eq!(
            api.draw_states,
            vec![
                (true, true),
                (true, true),
                (true, false),
                (true, false),
                (true, false),
                (true, false),
                (true, false),
                (true, false),
            ],
            "the bars write depth while the faces are tested but never write depth"
        );
        assert_eq!(
            api.depth_writes,
            vec![true, false, true],
            "the translucent pass restores depth writing"
        );
    }

    #[test]
    fn translucent_frame_faces_are_sorted_back_to_front_across_elements() {
        let element_def = unit_definition();
        let proto = element_def
            .find("test.unit")
            .expect("the definition exists");
        let mut world = World::new(pack(TileRegistry::default(), element_def));
        let first = world
            .add_element(
                proto,
                Transform::at(Vec3::new(2.0, 3.0, 0.0)),
                SchematicPlacement::IDENTITY,
            )
            .expect("the definition is valid");
        let second = world
            .add_element(
                proto,
                Transform::at(Vec3::new(-8.0, 7.0, 0.0)),
                SchematicPlacement::IDENTITY,
            )
            .expect("the definition is valid");
        let ids = DocumentIds::new();
        let resources = empty_resources();
        let viewport = pane(800.0, 600.0);
        let mut view = ViewState::new();
        view.selection = vec![Selection::Element(first), Selection::Element(second)];
        let projection = view_projection(
            &view,
            viewport,
            document(&world, &ids, &test_bindings(&world, &resources)),
            &resources,
        );
        let mut api = RecordingApi::default();

        render(
            &mut api,
            viewport,
            &view,
            document(&world, &ids, &test_bindings(&world, &resources)),
            &resources,
        );

        let faces = &api.vertices[4..];
        assert_eq!(faces.len(), 12, "both frames submit their six faces");
        let mut previous = f32::INFINITY;
        for face in faces {
            assert_eq!(face.len(), 6);
            let center = [face[0], face[1], face[2], face[5]]
                .into_iter()
                .fold(Vec3::ZERO, |sum, vertex| {
                    sum + Vec3::new(vertex.pos.x, vertex.pos.y, vertex.pos.z)
                })
                * 0.25;
            let clip = projection.transform(Vec4::point(center.x, center.y, center.z));
            let depth = clip.z / clip.w;
            assert!(
                depth <= previous + 1e-5,
                "faces are drawn from the farthest to the nearest"
            );
            previous = depth;
        }
    }

    #[test]
    fn a_port_marker_is_centred_on_the_projected_terminal_anchor() {
        let (world, resources, port) = terminal_fixture();
        let ids = DocumentIds::new();
        let viewport = pane(800.0, 600.0);
        let view = ViewState::new();
        let projection = view_projection(
            &view,
            viewport,
            document(&world, &ids, &test_bindings(&world, &resources)),
            &resources,
        );
        let bindings = test_bindings(&world, &resources);
        let anchor = port_position(&world, &resources, &bindings, port).expect("the port resolves");
        let expected = project(&projection, viewport, anchor).expect("the anchor projects");

        let mut open = RecordingApi::default();
        draw_port_markers(
            &mut open,
            viewport,
            &projection,
            &world,
            &resources,
            &bindings,
            &[],
        );
        let open_vertices: Vec<&Vertex> = open
            .vertices
            .iter()
            .flatten()
            .filter(|vertex| vertex.color == PORT_OPEN_COLOR)
            .collect();
        assert!(
            !open_vertices.is_empty(),
            "a free port submits its hollow marker"
        );
        let center = vertex_center(open_vertices.into_iter());
        assert!(
            (center.x - expected.x).abs() < 1e-3 && (center.y - expected.y).abs() < 1e-3,
            "marker centre {center:?} differs from the anchor projection {expected:?}"
        );

        let mut connected = RecordingApi::default();
        draw_port_markers(
            &mut connected,
            viewport,
            &projection,
            &world,
            &resources,
            &bindings,
            &[port],
        );
        assert!(
            connected
                .vertices
                .iter()
                .flatten()
                .any(|vertex| vertex.color == PORT_CONNECTED_COLOR),
            "a wired port submits its filled marker"
        );
        assert!(
            connected
                .vertices
                .iter()
                .flatten()
                .all(|vertex| vertex.color != PORT_OPEN_COLOR),
            "a wired port has no hollow marker"
        );
    }

    #[test]
    fn port_markers_wait_for_close_zoom() {
        let (world, resources, _) = terminal_fixture();
        let ids = DocumentIds::new();
        let viewport = pane(800.0, 600.0);
        let mut view = ViewState::new();

        let mut far = RecordingApi::default();
        render(
            &mut far,
            viewport,
            &view,
            document(&world, &ids, &test_bindings(&world, &resources)),
            &resources,
        );
        assert!(
            far.vertices
                .iter()
                .flatten()
                .all(|vertex| vertex.color != PORT_OPEN_COLOR),
            "no terminal marker appears below the marker zoom"
        );

        view.camera_mut(ViewKind::Map).zoom = PORT_MARKER_ZOOM;
        let mut selecting = RecordingApi::default();
        render(
            &mut selecting,
            viewport,
            &view,
            document(&world, &ids, &test_bindings(&world, &resources)),
            &resources,
        );
        assert!(
            selecting
                .vertices
                .iter()
                .flatten()
                .all(|vertex| vertex.color != PORT_OPEN_COLOR),
            "the select tool shows no terminal marker at the marker zoom"
        );

        view.tool = Tool::PlaceWire {
            wire: RegistryId::<LineDef>::new(0),
        };
        let mut near = RecordingApi::default();
        render(
            &mut near,
            viewport,
            &view,
            document(&world, &ids, &test_bindings(&world, &resources)),
            &resources,
        );
        assert!(
            near.vertices
                .iter()
                .flatten()
                .any(|vertex| vertex.color == PORT_OPEN_COLOR),
            "the wire placement tool shows the terminal marker at the marker zoom"
        );
        for (batch, (depth_test, _)) in near.vertices.iter().zip(&near.draw_states) {
            if batch.iter().any(|vertex| vertex.color == PORT_OPEN_COLOR) {
                assert!(
                    !depth_test,
                    "the terminal marker is not occluded by the model depth"
                );
            }
        }
    }

    #[test]
    fn an_overhead_line_is_a_solid_catenary() {
        let supports = [Vec3::new(0.0, 0.0, 5.0), Vec3::new(10.0, 0.0, 5.0)];
        let mut api = RecordingApi::default();
        draw_overhead_line(&mut api, &supports, 100.0);

        assert!(
            api.draws
                .iter()
                .all(|(primitive, _)| *primitive == Primitive::Triangles),
            "a committed overhead line submits triangles, never a line primitive"
        );
        let vertices: Vec<&Vertex> = api.vertices.iter().flatten().collect();
        assert!(vertices.iter().all(|vertex| {
            vertex.pos.x.is_finite() && vertex.pos.y.is_finite() && vertex.pos.z.is_finite()
        }));
        let lowest = vertices
            .iter()
            .map(|vertex| vertex.pos.z)
            .fold(f32::INFINITY, f32::min);
        assert!(
            lowest < 4.6 && lowest > 4.55,
            "the solid tube minimum {lowest} is not on the 0.4 m sag"
        );

        assert!((conductor_radius(100.0) - 0.02).abs() < 1e-6);
        let far = conductor_radius(1.0);
        assert!(
            far * 2.0 * 1.0 >= 2.0 - 1e-5,
            "a far conductor keeps its two-pixel projected width"
        );
    }
}
