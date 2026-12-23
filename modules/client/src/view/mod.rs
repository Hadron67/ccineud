//! The 3D map and single-line views.
//!
//! A view owns only its navigation state and editing state; the document data
//! is borrowed from the owning `GameScreen` for one drawing, hit test or input
//! pass and the resources come from the client pack. Views do not know about the
//! widget tree, the protocol or the session. Editing produces [`ViewAction`]
//! values that the shell translates into requests; a view never mutates a
//! document.
//!
//! Both views draw through the same [`RenderApi`](crate::gfx::RenderApi): a
//! fixed basis and the camera form the world-to-clip matrix, hit testing uses
//! the same matrix, and text is submitted in the current space so the matrix
//! scales it together with the geometry.
//!
//! Coordinates: the world is right-handed, Z-up and measured in metres; the
//! single-line diagram uses the `z = 0` plane and takes `Vec2` schematic metres
//! directly. Screen positions are logical pixels with the origin at the top
//! left and `y` pointing down. Every view function takes the rectangle that
//! layout assigned to its pane and never the whole window.

pub mod hit;
pub(crate) mod line_curve;
pub mod map;
pub mod schematic;

use ccineud_common::math::{SchematicPlacement, Transform, Vec3};
use ccineud_common::proto::s2c::{DiagnosticWire, Frame};
use ccineud_common::proto::DocumentIds;
use ccineud_common::registry::bindings::ResourceBindings;
use ccineud_common::registry::element::ElementDef;
use ccineud_common::registry::line::LineDef;
use ccineud_common::world::geometry::line_route;
use ccineud_common::world::{Element, ElementPortRef, Line, World};
use ccineud_resources::registry::RegistryId;
use ccineud_ui::{
    Axis, Click, ClickEvent, Focus, HitTest, Input, Layout, LayoutCtx, Measure, MeasureCtx,
    Painter, Size, TextMetrics,
};
use ccineud_util::id::Id;
use ccineud_util::math::{Rect, Rgba, Vec2};

use crate::gfx::{
    screen_transform, HostPainter, Mat4, Primitive, RenderApi, TextRun, Vec4, Vertex,
};
use crate::input::{InputEvent, InputState, PointerButton};
use crate::resources::Resources;
use crate::schematic::merge::MergeView;
use crate::schematic::SchematicRoutes;

/// Smallest scale in logical pixels per metre the camera may reach.
pub const MIN_ZOOM: f32 = 0.05;
/// Largest scale in logical pixels per metre the camera may reach.
pub const MAX_ZOOM: f32 = 200.0;
/// Pointer travel in logical pixels that turns a primary press into a pan.
const DRAG_THRESHOLD: f32 = 4.0;
/// Margin added to the scene depth range so geometry on the boundary survives
/// clipping.
const DEPTH_MARGIN: f32 = 2.0;
/// Depth range used for an empty or degenerate scene.
const FALLBACK_DEPTH: (f32, f32) = (-50.0, 50.0);

/// Read-only document data of one drawing, hit test or input pass.
///
/// The owner builds it for the call and never stores it; the mutable state
/// itself stays in the `GameScreen` that owns the view.
#[derive(Clone, Copy)]
pub struct ViewDocument<'a> {
    /// Electrical world of the document.
    pub world: &'a World,
    /// Wire-to-local identity tables of this replica.
    pub ids: &'a DocumentIds,
    /// Last frame received for the document, if any.
    pub frame: Option<&'a Frame>,
    /// Last diagnostic list received for the document.
    pub diagnostics: &'a [DiagnosticWire],
    /// Derived single-line routes of the document.
    pub(crate) routes: &'a SchematicRoutes,
    /// Derived single-line merge view of the document.
    pub(crate) merge: &'a MergeView,
    /// Element-to-model bindings of the document.
    pub(crate) bindings: &'a ResourceBindings,
}

/// Which main view a document tab shows.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ViewKind {
    /// The orthographic 3D map.
    Map,
    /// The single-line diagram.
    Schematic,
}

/// Current editing tool.
///
/// Placement tools stay active after one object; [`Tool::Select`] is the
/// neutral mode. The wire placement tool is the only way to create lines, so a
/// wire type must be chosen before a port click can create one.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Tool {
    /// Select objects; navigation is always available.
    Select,
    /// Place a new element of the given definition on the next ground click.
    PlaceElement(RegistryId<ElementDef>),
    /// Connect two element ports of the given wire type.
    PlaceWire {
        /// Wire type the new line is created with.
        wire: RegistryId<LineDef>,
    },
}

/// One selected object.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Selection {
    /// An element.
    Element(Id<Element>),
    /// A line.
    Line(Id<Line>),
}

/// What lies under the pointer.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Hit {
    /// An element body.
    Element(Id<Element>),
    /// One external port of an element.
    ElementPort(ElementPortRef),
    /// A line.
    Line(Id<Line>),
    /// One terrain tile.
    Terrain(ccineud_common::world::terrain::TilePos),
}

/// One editing intent produced by a view.
///
/// The shell translates the local handles into wire identities and requests;
/// the view never talks to the protocol.
#[derive(Clone, Debug, PartialEq)]
pub enum ViewAction {
    /// Place a new element at the clicked ground position.
    PlaceElement {
        /// Definition to instantiate.
        proto: RegistryId<ElementDef>,
        /// Placement on the map.
        transform: Transform,
        /// Placement in the single-line diagram.
        schematic: SchematicPlacement,
    },
    /// Complete one wire from `from` to `to`.
    PlaceWire {
        /// Wire type the line is created with.
        wire: RegistryId<LineDef>,
        /// First port.
        from: ElementPortRef,
        /// Second port.
        to: ElementPortRef,
    },
    /// Move one element to a new single-line placement.
    MoveElement {
        /// Element to move.
        element: Id<Element>,
        /// New placement in the single-line diagram; the rotation is unchanged.
        schematic: SchematicPlacement,
    },
}

/// Navigation state of one view.
///
/// The fixed basis lives in the view module that owns it and is not stored
/// here; the camera only holds the ground-plane centre and the scale.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ViewCamera {
    /// Centre of the view in ground-plane metres.
    pub center: Vec2<f32>,
    /// Scale in logical pixels per metre.
    pub zoom: f32,
}

impl ViewCamera {
    /// A camera at the origin with a unit scale.
    pub fn new() -> ViewCamera {
        ViewCamera {
            center: Vec2::ZERO,
            zoom: 1.0,
        }
    }

    /// Pans by a world-space delta on the ground plane.
    pub fn pan(&mut self, delta: Vec2<f32>) {
        self.center -= delta;
    }

    /// Zooms by `factor` around a ground-plane anchor, clamped to the zoom
    /// range.
    ///
    /// The centre moves by the ratio that actually took effect, so the anchor
    /// stays under the cursor even when the scale is clamped.
    pub fn zoom_at(&mut self, anchor: Vec2<f32>, factor: f32) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let next = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        let ratio = self.zoom / next;
        self.center = anchor + (self.center - anchor).scale(ratio);
        self.zoom = next;
    }

    /// Fits `bounds` into `viewport` with a ten per cent margin.
    ///
    /// The fit projects the four bounds corners through the current camera with
    /// an axis-aligned ground basis. Both fixed bases are rotations of that
    /// plane, so the resulting scale is conservative: the content always fits.
    /// A degenerate viewport or an empty bounds leaves the camera unchanged.
    pub fn fit(&mut self, viewport: Rect, bounds: Rect) {
        let width = viewport.max.x - viewport.min.x;
        let height = viewport.max.y - viewport.min.y;
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            return;
        }
        let extent = Vec2::new(bounds.max.x - bounds.min.x, bounds.max.y - bounds.min.y);
        if !extent.x.is_finite() || !extent.y.is_finite() {
            return;
        }
        if extent.x <= 0.0 && extent.y <= 0.0 {
            return;
        }
        self.center = bounds.center();
        self.zoom = 1.0;
        let projection = self.view_projection(
            viewport,
            &Mat4::basis(
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(0.0, 1.0, 0.0),
                Vec3::new(0.0, 0.0, -1.0),
            ),
            -1.0,
            1.0,
        );
        let corners = [
            bounds.min,
            Vec2::new(bounds.min.x, bounds.max.y),
            Vec2::new(bounds.max.x, bounds.min.y),
            bounds.max,
        ];
        let mut screen = Rect::EMPTY;
        for corner in corners {
            if let Some(pos) = project(&projection, viewport, Vec3::new(corner.x, corner.y, 0.0)) {
                grow_rect(&mut screen, pos);
            }
        }
        if !rect_is_finite(screen) {
            return;
        }
        let screen_extent = Vec2::new(screen.max.x - screen.min.x, screen.max.y - screen.min.y);
        let factor_x = if screen_extent.x > 1e-6 {
            width / screen_extent.x
        } else {
            f32::INFINITY
        };
        let factor_y = if screen_extent.y > 1e-6 {
            height / screen_extent.y
        } else {
            f32::INFINITY
        };
        let factor = factor_x.min(factor_y);
        if factor.is_finite() && factor > 0.0 {
            self.zoom = (factor * 0.9).clamp(MIN_ZOOM, MAX_ZOOM);
        }
    }

    /// World-to-clip matrix of this camera for the given fixed basis.
    ///
    /// The composition, applied right to left, is: the basis maps the world to
    /// camera space, `D` maps the depth range to `[-1, 1]`, the scale converts
    /// metres to pixels with the screen `y` axis flipped, the centre translation
    /// puts the camera centre at the pane centre, and `screen_transform` maps
    /// pane pixels to clip space.
    pub fn view_projection(&self, viewport: Rect, basis: &Mat4, near: f32, far: f32) -> Mat4 {
        let (near, far) = if far > near && near.is_finite() && far.is_finite() {
            (near, far)
        } else {
            FALLBACK_DEPTH
        };
        let depth = far - near;
        let depth_to_clip = Mat4::from_cols(
            Vec4::new(1.0, 0.0, 0.0, 0.0),
            Vec4::new(0.0, 1.0, 0.0, 0.0),
            Vec4::new(0.0, 0.0, 2.0 / depth, 0.0),
            Vec4::new(0.0, 0.0, -(far + near) / depth, 1.0),
        );
        let to_camera = basis.mul(Mat4::translation(-self.center.x, -self.center.y, 0.0));
        let scale = Mat4::scale(self.zoom, -self.zoom, 1.0);
        let centre = Mat4::translation(viewport.center().x, viewport.center().y, 0.0);
        screen_transform(viewport)
            .mul(centre)
            .mul(scale)
            .mul(depth_to_clip)
            .mul(to_camera)
    }
}

impl Default for ViewCamera {
    /// The camera of [`ViewCamera::new`].
    fn default() -> ViewCamera {
        ViewCamera::new()
    }
}

/// Projects a world point to pane pixels through `projection`.
///
/// Returns `None` for a point that is not visible: a non-positive or
/// non-finite `w`, or a non-finite result. The check costs nothing for the
/// current orthographic camera (`w` is always `1`) and keeps the function valid
/// for a future perspective projection.
pub(crate) fn project(projection: &Mat4, pane: Rect, point: Vec3<f32>) -> Option<Vec2<f32>> {
    let width = pane.max.x - pane.min.x;
    let height = pane.max.y - pane.min.y;
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return None;
    }
    let clip = projection.transform(Vec4::point(point.x, point.y, point.z));
    if !clip.w.is_finite() || clip.w <= 0.0 {
        return None;
    }
    let ndc_x = clip.x / clip.w;
    let ndc_y = clip.y / clip.w;
    if !ndc_x.is_finite() || !ndc_y.is_finite() {
        return None;
    }
    Some(Vec2::new(
        pane.min.x + (ndc_x + 1.0) * 0.5 * width,
        pane.min.y + (1.0 - ndc_y) * 0.5 * height,
    ))
}

/// Intersects the screen ray with the ground plane `z = 0`.
///
/// The input is normalized device coordinates; the caller converts pane pixels
/// once. `projection` absorbs the basis, the centre, the scale and the pane, so
/// changing the projection type needs no change here. A singular matrix, a ray
/// parallel to the ground or a non-finite result yields `None`, and the caller
/// then performs no edit.
pub(crate) fn unproject_ground(projection: &Mat4, ndc: Vec2<f32>) -> Option<Vec3<f32>> {
    let inverse = projection.inverse()?;
    let near = homogeneous(inverse.transform(Vec4::new(ndc.x, ndc.y, -1.0, 1.0)))?;
    let far = homogeneous(inverse.transform(Vec4::new(ndc.x, ndc.y, 1.0, 1.0)))?;
    let direction = far - near;
    if !direction.z.is_finite() || direction.z.abs() < 1e-9 {
        return None;
    }
    let t = -near.z / direction.z;
    if !t.is_finite() {
        return None;
    }
    let point = near + direction.scale(t);
    if !(point.x.is_finite() && point.y.is_finite()) {
        return None;
    }
    Some(Vec3::new(point.x, point.y, 0.0))
}

/// Divides a homogeneous point by its `w`.
fn homogeneous(point: Vec4<f32>) -> Option<Vec3<f32>> {
    if !point.w.is_finite() || point.w.abs() < 1e-9 {
        return None;
    }
    let x = point.x / point.w;
    let y = point.y / point.w;
    let z = point.z / point.w;
    if !(x.is_finite() && y.is_finite() && z.is_finite()) {
        return None;
    }
    Some(Vec3::new(x, y, z))
}

/// Converts a pane position to normalized device coordinates.
pub(crate) fn screen_to_ndc(pane: Rect, screen: Vec2<f32>) -> Vec2<f32> {
    let width = pane.max.x - pane.min.x;
    let height = pane.max.y - pane.min.y;
    Vec2::new(
        (screen.x - pane.min.x) / width * 2.0 - 1.0,
        1.0 - (screen.y - pane.min.y) / height * 2.0,
    )
}

/// Intersects a pane position with the ground plane.
pub(crate) fn ground_under(projection: &Mat4, pane: Rect, screen: Vec2<f32>) -> Option<Vec3<f32>> {
    unproject_ground(projection, screen_to_ndc(pane, screen))
}

/// Placement a ground point produces when an element is created there.
///
/// The click and the placement preview both use this mapping, so the world
/// transform and the single-line placement cannot drift apart.
pub(crate) fn placement_at(ground: Vec3<f32>) -> (Transform, SchematicPlacement) {
    (
        Transform::at(ground),
        SchematicPlacement {
            pos: Vec2::new(ground.x, ground.y),
            yaw: 0.0,
        },
    )
}

/// Whether a pane rectangle has a usable area.
pub(crate) fn valid_pane(pane: Rect) -> bool {
    let width = pane.max.x - pane.min.x;
    let height = pane.max.y - pane.min.y;
    width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0
}

/// Grows `bounds` to contain `point`.
pub(crate) fn grow_rect(bounds: &mut Rect, point: Vec2<f32>) {
    bounds.min.x = bounds.min.x.min(point.x);
    bounds.min.y = bounds.min.y.min(point.y);
    bounds.max.x = bounds.max.x.max(point.x);
    bounds.max.y = bounds.max.y.max(point.y);
}

/// Grows `bounds` to contain another rectangle.
pub(crate) fn union_rect(bounds: &mut Rect, other: Rect) {
    grow_rect(bounds, other.min);
    grow_rect(bounds, other.max);
}

/// Whether both corners of a rectangle are finite.
pub(crate) fn rect_is_finite(rect: Rect) -> bool {
    rect.min.x.is_finite()
        && rect.min.y.is_finite()
        && rect.max.x.is_finite()
        && rect.max.y.is_finite()
}

/// The fixed basis of `kind`.
pub(crate) fn basis_of(kind: ViewKind) -> Mat4 {
    match kind {
        ViewKind::Map => map::basis(),
        ViewKind::Schematic => schematic::basis(),
    }
}

/// One row of a basis matrix; `row` is `0` for right, `1` for up and `2` for
/// forward.
fn basis_row(basis: &Mat4, row: usize) -> Vec3<f32> {
    match row {
        0 => Vec3::new(basis.cols[0].x, basis.cols[1].x, basis.cols[2].x),
        1 => Vec3::new(basis.cols[0].y, basis.cols[1].y, basis.cols[2].y),
        _ => Vec3::new(basis.cols[0].z, basis.cols[1].z, basis.cols[2].z),
    }
}

/// Depth range of the visible scene along the camera forward axis.
///
/// Every piece of visible geometry contributes: terrain region corners, the
/// transformed model bounds of each element and the world route of each line.
/// `far - near` therefore grows with the scene instead of being a fixed global
/// limit. An empty, non-finite or degenerate scene falls back to a small fixed
/// range, so the linear depth mapping never collapses.
pub(crate) fn depth_range(
    document: &ViewDocument<'_>,
    resources: &Resources,
    basis: &Mat4,
    center: Vec2<f32>,
) -> (f32, f32) {
    let forward = basis_row(basis, 2);
    let origin = Vec3::new(center.x, center.y, 0.0);
    let depth = |point: Vec3<f32>| point.dot(forward) - origin.dot(forward);
    let mut min = f32::INFINITY;
    let mut max = f32::NEG_INFINITY;
    let mut observe = |point: Vec3<f32>| {
        let value = depth(point);
        if value.is_finite() {
            min = min.min(value);
            max = max.max(value);
        }
    };

    let terrain = &document.world.data.terrain;
    for region in terrain.regions.values() {
        let size = terrain.tile_size_m;
        let min_x = region.origin.x as f32 * size;
        let min_y = region.origin.y as f32 * size;
        let max_x = min_x + region.size.x as f32 * size;
        let max_y = min_y + region.size.y as f32 * size;
        for (x, y) in [
            (min_x, min_y),
            (min_x, max_y),
            (max_x, min_y),
            (max_x, max_y),
        ] {
            observe(Vec3::new(x, y, 0.0));
        }
    }
    let pack = document.world.behavior_pack();
    for (_, element) in document.world.data.elements.iter() {
        let mut model_bounds = None;
        if let Some(binding) = document.bindings.element(element.proto) {
            if binding.model_error.is_none() {
                model_bounds = binding
                    .model
                    .and_then(|id| resources.model_at(id))
                    .map(|model| model.bounds);
            }
        }
        let _ = pack;
        match model_bounds {
            Some(bounds) => {
                for index in 0..8 {
                    let x = if index & 1 == 0 {
                        bounds.lower.x
                    } else {
                        bounds.upper.x
                    };
                    let y = if index & 2 == 0 {
                        bounds.lower.y
                    } else {
                        bounds.upper.y
                    };
                    let z = if index & 4 == 0 {
                        bounds.lower.z
                    } else {
                        bounds.upper.z
                    };
                    observe(transform_world_point(element.transform, Vec3::new(x, y, z)));
                }
            }
            None => observe(element.transform.pos),
        }
    }
    for (index, instance) in document.world.data.lines.iter() {
        let route = line_route(
            document.world,
            document.bindings,
            resources.pack(),
            Id::new(index),
        );
        match route {
            Some(route) => {
                for point in route {
                    observe(point);
                }
            }
            None => {
                // The same degradation the map uses: an unresolved anchor
                // falls back to the endpoint and waypoint element origins.
                let mut elements = Vec::with_capacity(instance.waypoints.len() + 2);
                elements.push(instance.from_port.element);
                for waypoint in &instance.waypoints {
                    elements.push(waypoint.element);
                }
                elements.push(instance.to_port.element);
                for element in elements {
                    if let Some(placed) = document.world.data.elements.get(element.index()) {
                        observe(placed.transform.pos);
                    }
                }
            }
        }
    }

    if !min.is_finite() || !max.is_finite() || min >= max {
        return FALLBACK_DEPTH;
    }
    let margin = ((max - min) * 0.05).max(DEPTH_MARGIN);
    let near = min - margin;
    let far = max + margin;
    if !near.is_finite() || !far.is_finite() || far - near < 1e-3 {
        return FALLBACK_DEPTH;
    }
    (near, far)
}

/// World-to-clip matrix of one view, including its depth range.
///
/// Rendering, hit testing and input all go through this function, so they agree
/// on the projection by construction. The single-line view disables depth
/// testing; its depth range only satisfies the shared projection entry and is
/// not used for sorting.
pub(crate) fn view_projection(
    view: &ViewState,
    viewport: Rect,
    document: ViewDocument<'_>,
    resources: &Resources,
) -> Mat4 {
    let kind = view.kind;
    let basis = basis_of(kind);
    let camera = view.camera(kind);
    let (near, far) = match kind {
        ViewKind::Map => depth_range(&document, resources, &basis, camera.center),
        ViewKind::Schematic => (-1.0, 1.0),
    };
    camera.view_projection(viewport, &basis, near, far)
}

/// Scales, rotates around `+z` and translates one model-local point.
///
/// This is the same transform the geometry helpers apply on the server; the
/// client keeps its own copy because the server helper is crate-private.
pub(crate) fn transform_world_point(transform: Transform, point: Vec3<f32>) -> Vec3<f32> {
    let (sin, cos) = transform.yaw.sin_cos();
    let scaled = point.scale(transform.scale);
    Vec3::new(
        transform.pos.x + scaled.x * cos - scaled.y * sin,
        transform.pos.y + scaled.x * sin + scaled.y * cos,
        transform.pos.z + scaled.z,
    )
}

/// Bounding rectangle of the content of one view, for the first fit.
///
/// The map fits the union of its terrain regions and falls back to the element
/// positions; the single-line view fits the element schematic positions and the
/// line routes. `None` means there is nothing to fit and the default camera is
/// kept.
pub(crate) fn content_bounds(kind: ViewKind, document: &ViewDocument<'_>) -> Option<Rect> {
    let mut bounds = Rect::EMPTY;
    let world = document.world;
    match kind {
        ViewKind::Map => {
            let terrain = &world.data.terrain;
            for region in terrain.regions.values() {
                let size = terrain.tile_size_m;
                let min = Vec2::new(region.origin.x as f32 * size, region.origin.y as f32 * size);
                let max = Vec2::new(
                    min.x + region.size.x as f32 * size,
                    min.y + region.size.y as f32 * size,
                );
                union_rect(&mut bounds, Rect { min, max });
            }
            if !rect_is_finite(bounds) {
                for (_, element) in world.data.elements.iter() {
                    grow_rect(
                        &mut bounds,
                        Vec2::new(element.transform.pos.x, element.transform.pos.y),
                    );
                }
            }
        }
        ViewKind::Schematic => {
            for (_, element) in world.data.elements.iter() {
                grow_rect(&mut bounds, element.schematic.pos);
            }
            if let Some(route_bounds) = document.routes.bounds() {
                union_rect(&mut bounds, route_bounds);
            }
        }
    }
    if !rect_is_finite(bounds) {
        return None;
    }
    // A single point or a straight line still needs a non-degenerate box for the
    // fit scale computation.
    if bounds.max.x - bounds.min.x <= 1e-6 {
        bounds.min.x -= 1.0;
        bounds.max.x += 1.0;
    }
    if bounds.max.y - bounds.min.y <= 1e-6 {
        bounds.min.y -= 1.0;
        bounds.max.y += 1.0;
    }
    Some(bounds)
}

/// State of the view of one document.
#[derive(Debug)]
pub struct ViewState {
    /// Which view is shown.
    pub kind: ViewKind,
    /// Navigation of the map view.
    pub map_camera: ViewCamera,
    /// Navigation of the single-line view.
    pub schematic_camera: ViewCamera,
    /// Current selection.
    pub selection: Vec<Selection>,
    /// Object under the pointer.
    pub hover: Option<Hit>,
    /// Current editing tool.
    pub tool: Tool,
    /// Gesture or wiring state in progress, if any.
    pub draft: Option<Draft>,
    /// Pointer position in window coordinates while a pointer-following
    /// preview may be drawn, or `None` when the pointer is not available to
    /// the view.
    preview_pointer: Option<Vec2<f32>>,
    /// Whether the last pointer event forwarded to the view targeted it.
    ///
    /// Overlapping containers route pointer input to the topmost hit widget and
    /// send `PointerLeft` to the covered ones, so this follows the hit tests of
    /// the widget tree without any geometry in the view.
    pointer_over: bool,
    /// A primary press that may still become a click, a pan or an element
    /// drag.
    press: Option<Press>,
    /// Whether the map camera was fitted once.
    fitted_map: bool,
    /// Whether the single-line camera was fitted once.
    fitted_schematic: bool,
}

/// A primary press that has not yet become a gesture.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Press {
    /// Pane position of the press.
    pos: Vec2<f32>,
    /// Element that dragging from the press may move instead of panning.
    ///
    /// `None` when the press must become a pan or a click, for example outside
    /// the select tool or in the map view.
    element: Option<Id<Element>>,
}

/// One gesture or wiring state.
///
/// A pan covers one drag between press and release; a wire stores the first
/// port and the waypoints committed so far. Both are local preview state and
/// never reach the world.
#[derive(Clone, Debug, PartialEq)]
pub enum Draft {
    /// Dragging the view; `last` is the pane position of the previous move.
    Pan {
        /// Pane position of the previous pointer move.
        last: Vec2<f32>,
    },
    /// Wiring from one port to a second port.
    Wire {
        /// First port of the wire.
        from: ElementPortRef,
    },
    /// Dragging one element to a new single-line position; the position is a
    /// local preview and is not written to the world.
    MoveElement {
        /// Element being moved.
        element: Id<Element>,
        /// Placement before the drag started.
        original: SchematicPlacement,
        /// Ground offset from the pointer to the element origin, so the symbol
        /// keeps the point grabbed at the press.
        grab: Vec2<f32>,
        /// Current placement under the pointer.
        placement: SchematicPlacement,
    },
}

impl ViewState {
    /// An empty map view with the select tool.
    pub fn new() -> ViewState {
        ViewState {
            kind: ViewKind::Map,
            map_camera: ViewCamera::new(),
            schematic_camera: ViewCamera::new(),
            selection: Vec::new(),
            hover: None,
            tool: Tool::Select,
            draft: None,
            preview_pointer: None,
            pointer_over: false,
            press: None,
            fitted_map: false,
            fitted_schematic: false,
        }
    }

    /// Records where the shell sees the pointer, or `None` when no
    /// pointer-following preview may be drawn.
    pub(crate) fn set_preview_pointer(&mut self, pointer: Option<Vec2<f32>>) {
        self.preview_pointer = pointer;
    }

    /// Whether the pointer is currently over the view according to the input
    /// events the widget tree forwarded.
    pub(crate) fn pointer_over(&self) -> bool {
        self.pointer_over
    }

    /// Drops selections and gestures that still name a removed element.
    pub(crate) fn discard_element(&mut self, element: Id<Element>) {
        self.selection.retain(
            |selection| !matches!(selection, Selection::Element(selected) if *selected == element),
        );
        if matches!(
            self.hover,
            Some(Hit::Element(hovered)) if hovered == element
        ) || matches!(
            self.hover,
            Some(Hit::ElementPort(port)) if port.element == element
        ) {
            self.hover = None;
        }
        if self
            .press
            .is_some_and(|press| press.element == Some(element))
        {
            self.press = None;
        }
        if matches!(&self.draft, Some(Draft::Wire { from }) if from.element == element)
            || matches!(
                &self.draft,
                Some(Draft::MoveElement {
                    element: moved,
                    ..
                }) if *moved == element
            )
        {
            self.draft = None;
        }
    }

    /// Drops selections and gestures that still name a removed line.
    pub(crate) fn discard_line(&mut self, line: Id<Line>) {
        self.selection.retain(
            |selection| !matches!(selection, Selection::Line(selected) if *selected == line),
        );
        if matches!(self.hover, Some(Hit::Line(hovered)) if hovered == line) {
            self.hover = None;
        }
    }

    /// Element, world transform and schematic placement of the placement
    /// preview, if the tool is active, a pointer is available and the result
    /// does not overlap an existing element.
    pub(crate) fn placement_preview(
        &self,
        viewport: Rect,
        projection: &Mat4,
        world: &World,
    ) -> Option<(RegistryId<ElementDef>, Transform, SchematicPlacement)> {
        if matches!(self.draft, Some(Draft::Pan { .. })) {
            return None;
        }
        self.placement_candidate(viewport, projection, self.preview_pointer?, world)
    }

    /// Placement the tool would perform at `pointer`, or `None` when the
    /// pointer misses the ground, the definition is unknown or the result
    /// overlaps an existing element.
    fn placement_candidate(
        &self,
        viewport: Rect,
        projection: &Mat4,
        pointer: Vec2<f32>,
        world: &World,
    ) -> Option<(RegistryId<ElementDef>, Transform, SchematicPlacement)> {
        let Tool::PlaceElement(proto) = self.tool else {
            return None;
        };
        let ground = ground_under(projection, viewport, pointer)?;
        let (transform, schematic) = placement_at(ground);
        match world.placement_overlaps(proto, transform, None) {
            Ok(false) => Some((proto, transform, schematic)),
            Ok(true) | Err(_) => None,
        }
    }

    /// The camera of `kind`.
    pub(crate) fn camera(&self, kind: ViewKind) -> &ViewCamera {
        match kind {
            ViewKind::Map => &self.map_camera,
            ViewKind::Schematic => &self.schematic_camera,
        }
    }

    /// The mutable camera of `kind`.
    pub(crate) fn camera_mut(&mut self, kind: ViewKind) -> &mut ViewCamera {
        match kind {
            ViewKind::Map => &mut self.map_camera,
            ViewKind::Schematic => &mut self.schematic_camera,
        }
    }

    /// Fits the camera of the current view once, when its pane first has an
    /// area. Returns whether a fit ran.
    pub fn fit_once(&mut self, viewport: Rect, document: ViewDocument<'_>) -> bool {
        if !valid_pane(viewport) {
            return false;
        }
        let kind = self.kind;
        let fitted = match kind {
            ViewKind::Map => &mut self.fitted_map,
            ViewKind::Schematic => &mut self.fitted_schematic,
        };
        if *fitted {
            return false;
        }
        *fitted = true;
        if let Some(bounds) = content_bounds(kind, &document) {
            self.camera_mut(kind).fit(viewport, bounds);
        }
        true
    }

    /// Updates hover, selection, camera and wiring state from one frame's input,
    /// returning the completed editing intents.
    ///
    /// Navigation is always available. Editing is gated by `editable`: a modal
    /// dialog or a read-only client passes `false`, so the view still pans and
    /// zooms but never selects, places, moves or appends waypoints.
    pub fn input(
        &mut self,
        viewport: Rect,
        events: &[InputEvent],
        input: &InputState,
        document: ViewDocument<'_>,
        resources: &Resources,
        editable: bool,
    ) -> Vec<ViewAction> {
        let mut actions = Vec::new();
        if !valid_pane(viewport) {
            return actions;
        }
        let kind = self.kind;
        for event in events {
            let projection = view_projection(self, viewport, document, resources);
            if matches!(
                event,
                InputEvent::PointerMoved { .. }
                    | InputEvent::PointerButton { pressed: true, .. }
                    | InputEvent::Wheel { .. }
            ) {
                self.pointer_over = true;
            }
            match event {
                InputEvent::PointerMoved { pos } => match self.draft.clone() {
                    Some(Draft::Pan { last }) => {
                        self.hover = hit::pick(self, viewport, document, resources, *pos);
                        if let (Some(from), Some(to)) = (
                            ground_under(&projection, viewport, last),
                            ground_under(&projection, viewport, *pos),
                        ) {
                            self.camera_mut(kind)
                                .pan(Vec2::new(to.x - from.x, to.y - from.y));
                        }
                        self.draft = Some(Draft::Pan { last: *pos });
                    }
                    Some(Draft::MoveElement { .. }) => {
                        if editable {
                            self.preview_move(*pos, viewport, &projection);
                        } else {
                            self.draft = None;
                        }
                    }
                    _ => {
                        self.hover = hit::pick(self, viewport, document, resources, *pos);
                        if let Some(press) = self.press {
                            if (*pos - press.pos).length() > DRAG_THRESHOLD {
                                self.press = None;
                                match press.element {
                                    Some(element) if editable => self.begin_element_drag(
                                        element,
                                        press.pos,
                                        *pos,
                                        viewport,
                                        &projection,
                                        document,
                                    ),
                                    Some(_) => {}
                                    None => {
                                        if let (Some(from), Some(to)) = (
                                            ground_under(&projection, viewport, press.pos),
                                            ground_under(&projection, viewport, *pos),
                                        ) {
                                            self.camera_mut(kind)
                                                .pan(Vec2::new(to.x - from.x, to.y - from.y));
                                        }
                                        self.draft = Some(Draft::Pan { last: *pos });
                                    }
                                }
                            }
                        }
                    }
                },
                InputEvent::PointerButton {
                    pos,
                    button,
                    pressed: true,
                    modifiers,
                } => {
                    self.hover = hit::pick(self, viewport, document, resources, *pos);
                    match button {
                        PointerButton::Secondary => {
                            self.tool = Tool::Select;
                            self.draft = None;
                            self.press = None;
                        }
                        PointerButton::Middle => {
                            self.press = None;
                            if matches!(self.draft, Some(Draft::MoveElement { .. })) {
                                self.draft = None;
                            } else {
                                self.draft = Some(Draft::Pan { last: *pos });
                            }
                        }
                        PointerButton::Primary => {
                            if modifiers.alt {
                                self.press = None;
                                self.draft = Some(Draft::Pan { last: *pos });
                            } else {
                                let element = if self.tool == Tool::Select
                                    && kind == ViewKind::Schematic
                                    && editable
                                {
                                    match self.hover {
                                        Some(Hit::Element(element)) => Some(element),
                                        Some(Hit::ElementPort(port)) => Some(port.element),
                                        _ => None,
                                    }
                                } else {
                                    None
                                };
                                self.press = Some(Press { pos: *pos, element });
                            }
                        }
                    }
                }
                InputEvent::PointerButton {
                    button: PointerButton::Primary,
                    pressed: false,
                    ..
                } if matches!(self.draft, Some(Draft::MoveElement { .. })) => {
                    if let Some(Draft::MoveElement {
                        element,
                        original,
                        placement,
                        ..
                    }) = self.draft.take()
                    {
                        if editable
                            && placement != original
                            && document.world.data.elements.get(element.index()).is_some()
                        {
                            actions.push(ViewAction::MoveElement {
                                element,
                                schematic: placement,
                            });
                        }
                    }
                }
                InputEvent::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    ..
                } if self.press.is_some() && !matches!(self.draft, Some(Draft::Pan { .. })) => {
                    self.press = None;
                    if editable && self.pointer_over {
                        self.primary_click(
                            viewport,
                            *pos,
                            &projection,
                            document.world,
                            &mut actions,
                        );
                    }
                }
                InputEvent::PointerButton {
                    button,
                    pressed: false,
                    ..
                } if matches!(self.draft, Some(Draft::Pan { .. }))
                    && matches!(button, PointerButton::Primary | PointerButton::Middle) =>
                {
                    self.draft = None;
                }
                InputEvent::PointerButton { pressed: false, .. } => {}
                InputEvent::PointerLeft => {
                    self.hover = None;
                    self.pointer_over = false;
                    // A synthetic leave from an overlapping container arrives
                    // while the pointer is still inside the window; it only
                    // clears hover. The window leave clears an unfinished drag.
                    if !input.inside {
                        self.draft = None;
                        self.press = None;
                    }
                }
                InputEvent::Wheel { pos, delta, .. } if input.inside && viewport.contains(*pos) => {
                    if let Some(anchor) = ground_under(&projection, viewport, *pos) {
                        let factor = 1.1f32.powf(-delta.y / 40.0);
                        self.camera_mut(kind)
                            .zoom_at(Vec2::new(anchor.x, anchor.y), factor);
                    }
                    if matches!(self.draft, Some(Draft::MoveElement { .. })) {
                        if editable {
                            let projection = view_projection(self, viewport, document, resources);
                            self.preview_move(*pos, viewport, &projection);
                        } else {
                            self.draft = None;
                        }
                    }
                }
                InputEvent::Wheel { .. } => {}
                _ => {}
            }
        }
        actions
    }

    /// Turns a primary press on an element into a single-line drag.
    #[allow(clippy::too_many_arguments)]
    fn begin_element_drag(
        &mut self,
        element: Id<Element>,
        press: Vec2<f32>,
        pos: Vec2<f32>,
        viewport: Rect,
        projection: &Mat4,
        document: ViewDocument<'_>,
    ) {
        let Some(instance) = document.world.data.elements.get(element.index()) else {
            return;
        };
        let (Some(from), Some(to)) = (
            ground_under(projection, viewport, press),
            ground_under(projection, viewport, pos),
        ) else {
            return;
        };
        let original = instance.schematic;
        let grab = Vec2::new(original.pos.x - from.x, original.pos.y - from.y);
        self.selection = vec![Selection::Element(element)];
        self.hover = None;
        self.draft = Some(Draft::MoveElement {
            element,
            original,
            grab,
            placement: SchematicPlacement {
                pos: Vec2::new(to.x + grab.x, to.y + grab.y),
                yaw: original.yaw,
            },
        });
    }

    /// Moves the element under the active drag to the ground point below
    /// `pos`, keeping the grabbed offset and rotation.
    fn preview_move(&mut self, pos: Vec2<f32>, viewport: Rect, projection: &Mat4) {
        let Some(Draft::MoveElement {
            grab, placement, ..
        }) = &mut self.draft
        else {
            return;
        };
        let Some(ground) = ground_under(projection, viewport, pos) else {
            return;
        };
        placement.pos = Vec2::new(ground.x + grab.x, ground.y + grab.y);
    }

    /// Handles one primary press with the current tool.
    #[allow(clippy::too_many_arguments)]
    fn primary_click(
        &mut self,
        viewport: Rect,
        pos: Vec2<f32>,
        projection: &Mat4,
        world: &World,
        actions: &mut Vec<ViewAction>,
    ) {
        match self.tool {
            Tool::Select => {
                self.selection = match self.hover {
                    Some(Hit::Element(element)) => vec![Selection::Element(element)],
                    Some(Hit::ElementPort(port)) => vec![Selection::Element(port.element)],
                    Some(Hit::Line(line)) => vec![Selection::Line(line)],
                    _ => Vec::new(),
                };
            }
            Tool::PlaceElement(_) => {
                if let Some((proto, transform, schematic)) =
                    self.placement_candidate(viewport, projection, pos, world)
                {
                    actions.push(ViewAction::PlaceElement {
                        proto,
                        transform,
                        schematic,
                    });
                }
            }
            Tool::PlaceWire { wire } => {
                self.wire_click(wire, actions);
            }
        }
    }

    /// Handles one primary press while the wire tool is active.
    fn wire_click(&mut self, wire: RegistryId<LineDef>, actions: &mut Vec<ViewAction>) {
        if let Some(Hit::ElementPort(port)) = self.hover {
            match &self.draft {
                None => {
                    self.draft = Some(Draft::Wire { from: port });
                }
                Some(Draft::Wire { from }) => {
                    // A wire must join two different elements; the same port or
                    // another port of the same element is not a target.
                    if port == *from || port.element == from.element {
                        return;
                    }
                    actions.push(ViewAction::PlaceWire {
                        wire,
                        from: *from,
                        to: port,
                    });
                    self.draft = None;
                }
                Some(Draft::Pan { .. } | Draft::MoveElement { .. }) => {}
            }
        }
    }

    /// Draws the view `kind` of the document; labels and overlays are drawn
    /// after the geometry.
    ///
    /// The view is selected by the caller rather than by [`ViewState::kind`],
    /// because one frame may show both views in separate widgets.
    pub fn render(
        &self,
        kind: ViewKind,
        host: &mut dyn RenderApi,
        viewport: Rect,
        document: ViewDocument<'_>,
        resources: &Resources,
    ) {
        if !valid_pane(viewport) {
            return;
        }
        match kind {
            ViewKind::Map => map::render(host, viewport, self, document, resources),
            ViewKind::Schematic => schematic::render(host, viewport, self, document, resources),
        }
    }
}

impl Default for ViewState {
    /// The view state of [`ViewState::new`].
    fn default() -> ViewState {
        ViewState::new()
    }
}

/// Appends the two triangles of a quad of `width` from `from` to `to`, in the
/// current space.
pub(crate) fn push_segment(
    vertices: &mut Vec<Vertex>,
    from: Vec2<f32>,
    to: Vec2<f32>,
    width: f32,
    color: Rgba,
) {
    let direction = (to - from).normalize_or_zero();
    if direction == Vec2::ZERO || !width.is_finite() || width <= 0.0 {
        return;
    }
    let offset = direction.perpendicular().scale(width * 0.5);
    let corner = |pos: Vec2<f32>| Vertex {
        pos: Vec4::point(pos.x, pos.y, 0.0),
        color,
    };
    let a = from + offset;
    let b = to + offset;
    let c = to - offset;
    let d = from - offset;
    vertices.extend_from_slice(&[corner(a), corner(b), corner(c)]);
    vertices.extend_from_slice(&[corner(a), corner(c), corner(d)]);
}

/// Limit of a miter corner measured from the vertex, in multiples of the
/// stroke half width. Corners beyond it fall back to a bevel.
const MITER_LIMIT: f32 = 4.0;

/// Appends a polyline stroked with `width` in the current space.
///
/// Every segment becomes a quad and adjacent segments share the intersection
/// of their offset edges as the corner vertex, so a bent stroke closes with a
/// sharp corner instead of leaving a notch. Open ends are cut flat at their
/// endpoints; a path whose last point repeats its first is closed and joins
/// its last and first segments. Parallel segments and corners beyond
/// [`MITER_LIMIT`] half widths fall back to a bevel.
pub(crate) fn push_stroke(
    vertices: &mut Vec<Vertex>,
    points: &[Vec2<f32>],
    width: f32,
    closed: bool,
    color: Rgba,
) {
    let mut path: Vec<Vec2<f32>> = Vec::with_capacity(points.len());
    for &point in points {
        if path.last() != Some(&point) {
            path.push(point);
        }
    }
    let mut closed = closed;
    if path.len() > 2 && path.first() == path.last() {
        path.pop();
        closed = true;
    }
    let count = path.len();
    if count < 2 || !width.is_finite() || width <= 0.0 {
        return;
    }
    let half = width * 0.5;
    let segment = |index: usize| {
        let from = path[index];
        let to = path[(index + 1) % count];
        let direction = (to - from).normalize_or_zero();
        (direction, direction.perpendicular())
    };
    let segments = if closed { count } else { count - 1 };
    // Miter point of each vertex per side; `None` means an open end or a
    // beveled corner, where each segment keeps its own offset.
    let mut left: Vec<Option<Vec2<f32>>> = vec![None; count];
    let mut right: Vec<Option<Vec2<f32>>> = vec![None; count];
    let corner = |point: Vec2<f32>| Vertex {
        pos: Vec4::point(point.x, point.y, 0.0),
        color,
    };
    for index in 0..count {
        let has_previous = closed || index > 0;
        let has_next = closed || index + 1 < count;
        if !has_previous || !has_next {
            continue;
        }
        let (previous_direction, previous_normal) = segment((index + count - 1) % count);
        let (next_direction, next_normal) = segment(index);
        for (side, slot) in [(1.0, &mut left), (-1.0, &mut right)] {
            let previous_offset = previous_normal.scale(half * side);
            let next_offset = next_normal.scale(half * side);
            match miter_point(
                path[index],
                previous_offset,
                previous_direction,
                next_offset,
                next_direction,
                half,
            ) {
                Some(point) => slot[index] = Some(point),
                None => vertices.extend_from_slice(&[
                    corner(path[index]),
                    corner(path[index] + previous_offset),
                    corner(path[index] + next_offset),
                ]),
            }
        }
    }
    for index in 0..segments {
        let (_, normal) = segment(index);
        let start = index;
        let end = (index + 1) % count;
        let offset = normal.scale(half);
        let start_left = left[start].unwrap_or(path[start] + offset);
        let start_right = right[start].unwrap_or(path[start] - offset);
        let end_left = left[end].unwrap_or(path[end] + offset);
        let end_right = right[end].unwrap_or(path[end] - offset);
        vertices.extend_from_slice(&[corner(start_left), corner(end_left), corner(end_right)]);
        vertices.extend_from_slice(&[corner(start_left), corner(end_right), corner(start_right)]);
    }
}

/// Intersection of the two offset edges at `vertex`, or `None` when they are
/// parallel or the corner exceeds the miter limit.
fn miter_point(
    vertex: Vec2<f32>,
    previous_offset: Vec2<f32>,
    previous_direction: Vec2<f32>,
    next_offset: Vec2<f32>,
    next_direction: Vec2<f32>,
    half_width: f32,
) -> Option<Vec2<f32>> {
    let denominator =
        previous_direction.x * next_direction.y - previous_direction.y * next_direction.x;
    if denominator.abs() < 1e-6 {
        return None;
    }
    let delta = next_offset - previous_offset;
    let distance = (delta.x * next_direction.y - delta.y * next_direction.x) / denominator;
    let point = vertex + previous_offset + previous_direction.scale(distance);
    ((point - vertex).length() <= MITER_LIMIT * half_width).then_some(point)
}

/// Appends the two triangles of an axis-aligned rectangle in the current space.
pub(crate) fn push_rect(vertices: &mut Vec<Vertex>, rect: Rect, color: Rgba) {
    let corner = |pos: Vec2<f32>| Vertex {
        pos: Vec4::point(pos.x, pos.y, 0.0),
        color,
    };
    let a = rect.min;
    let b = Vec2::new(rect.max.x, rect.min.y);
    let c = rect.max;
    let d = Vec2::new(rect.min.x, rect.max.y);
    vertices.extend_from_slice(&[corner(a), corner(b), corner(c)]);
    vertices.extend_from_slice(&[corner(a), corner(c), corner(d)]);
}

/// Appends a hollow rectangle outline of `width` in the current space.
pub(crate) fn push_rect_outline(vertices: &mut Vec<Vertex>, rect: Rect, width: f32, color: Rgba) {
    let corners = [
        rect.min,
        Vec2::new(rect.max.x, rect.min.y),
        rect.max,
        Vec2::new(rect.min.x, rect.max.y),
    ];
    push_stroke(vertices, &corners, width, true, color);
}

/// Rectangle the view of one document is drawn in.
///
/// Every document's `GameScreen` owns its own pane, so the pane only occupies a
/// slot: layout assigns its rectangle and the pane's render bridge asks the
/// frame renderer, through the page's render context, to draw the view there.
/// The pane is stretchable on both axes, so a stack gives it the whole middle
/// area behind the side panels. Its pointer input is forwarded by the owning
/// page from the widget tree's hit-tested dispatch.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewPane {
    /// Rectangle assigned by `layout`.
    pub rect: Rect,
}

impl Measure for ViewPane {
    /// The pane wants no space of its own; a stack parent gives it the area.
    fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
        Size::default()
    }

    /// The view fills whatever rectangle it is given.
    fn stretchable(&self, _axis: Axis) -> bool {
        true
    }
}

impl Layout for ViewPane {
    /// Stores the rectangle assigned by the parent.
    fn layout(&mut self, rect: Rect, _cx: &mut LayoutCtx<'_>) {
        self.rect = rect;
    }
}

/// A painter that can draw the view of one document page.
///
/// The render context of a page carries its data; the pane hands it to this
/// trait, so the page itself never touches the host drawing seam.
pub(crate) trait ViewRenderer: Painter + RenderApi {
    /// Draws the current view of `view` for `document` into `rect`.
    fn draw_view(&mut self, rect: Rect, view: &ViewState, document: ViewDocument<'_>);
}

impl<'a, H: RenderApi + TextMetrics> ViewRenderer for HostPainter<'a, H> {
    /// Draws through the host API with the frame's resource pack.
    fn draw_view(&mut self, rect: Rect, view: &ViewState, document: ViewDocument<'_>) {
        let (api, resources) = self.view_target(rect);
        view.render(view.kind, api, rect, document, resources);
    }
}

impl HitTest for ViewPane {
    /// Pointer events inside the pane belong to the view.
    fn hit_test(&self, pos: Vec2<f32>) -> bool {
        self.rect.contains(pos)
    }
}

impl Focus for ViewPane {
    /// The view owns no keyboard focus of the widget tree.
    fn clear_focus(&mut self) {}

    /// The view owns no keyboard focus of the widget tree.
    fn is_focused(&self) -> bool {
        false
    }
}

impl<C> Click<C> for ViewPane {
    /// The pane is a layout slot; the owning page handles its input.
    fn on_click(&mut self, _ctx: &mut C, _event: &ClickEvent) {}
}

impl<C> Input<C> for ViewPane {
    /// See [`Click`] of this type.
    fn on_input(&mut self, _ctx: &mut C, _event: &InputEvent) {}
}

/// Submits one batch of planar geometry in the current space as triangles.
pub(crate) fn draw_triangles(host: &mut dyn RenderApi, vertices: &[Vertex]) {
    if !vertices.is_empty() {
        host.draw(Primitive::Triangles, vertices);
    }
}

/// Opacity of an element that is being previewed but not placed yet.
pub(crate) const PLACEMENT_PREVIEW_OPACITY: f32 = 0.4;

/// Drawing seam that keeps the original colours but fades everything drawn
/// through it.
///
/// State calls are forwarded unchanged. Vertex and text colours have their
/// alpha scaled, so existing geometry code can be reused for a translucent
/// preview without an opacity parameter on every drawing helper.
pub(crate) struct Translucent<'a> {
    target: &'a mut dyn RenderApi,
    opacity: f32,
}

impl<'a> Translucent<'a> {
    /// Wraps `target`, multiplying the alpha of everything submitted through
    /// the returned seam by `opacity`.
    pub(crate) fn new(target: &'a mut dyn RenderApi, opacity: f32) -> Translucent<'a> {
        Translucent { target, opacity }
    }

    /// Applies the preview opacity to one colour.
    fn fade(&self, color: Rgba) -> Rgba {
        let alpha = (f32::from(color.a) * self.opacity).round();
        Rgba {
            a: alpha.clamp(0.0, 255.0) as u8,
            ..color
        }
    }
}

impl RenderApi for Translucent<'_> {
    fn clear(&mut self, color: Rgba) {
        self.target.clear(self.fade(color));
    }

    fn set_transform(&mut self, transform: &Mat4) {
        self.target.set_transform(transform);
    }

    fn set_depth_test(&mut self, enabled: bool) {
        self.target.set_depth_test(enabled);
    }

    fn set_depth_write(&mut self, enabled: bool) {
        self.target.set_depth_write(enabled);
    }

    fn set_scissor(&mut self, rect: Option<Rect>) {
        self.target.set_scissor(rect);
    }

    fn draw(&mut self, primitive: Primitive, vertices: &[Vertex]) {
        let faded: Vec<Vertex> = vertices
            .iter()
            .map(|vertex| Vertex {
                color: self.fade(vertex.color),
                ..*vertex
            })
            .collect();
        self.target.draw(primitive, &faded);
    }

    fn draw_text(&mut self, text: &TextRun<'_>) {
        let mut faded = *text;
        faded.color = self.fade(text.color);
        self.target.draw_text(&faded);
    }
}

/// Drawing seam for depth-tested translucent scene geometry.
///
/// The vertices keep their own colours and alpha. On entry depth testing is
/// enabled and depth writing is disabled, so the geometry is hidden by opaque
/// geometry in front of it without recording depth for geometry drawn later.
/// Geometry must already be ordered from far to near. Leaving the seam
/// restores the normal scene state: depth testing and writing both enabled.
pub(crate) struct TransparentPass<'a> {
    target: &'a mut dyn RenderApi,
}

impl<'a> TransparentPass<'a> {
    /// Starts the translucent pass on `target`.
    pub(crate) fn new(target: &'a mut dyn RenderApi) -> TransparentPass<'a> {
        target.set_depth_test(true);
        target.set_depth_write(false);
        TransparentPass { target }
    }

    /// The drawing host of the pass.
    pub(crate) fn target(&mut self) -> &mut dyn RenderApi {
        self.target
    }
}

impl Drop for TransparentPass<'_> {
    fn drop(&mut self) {
        self.target.set_depth_write(true);
        self.target.set_depth_test(true);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        content_bounds, depth_range, ground_under, placement_at, project, push_stroke,
        screen_to_ndc, unproject_ground, valid_pane, Draft, Hit, Press, Selection, Tool,
        ViewCamera, ViewDocument, ViewKind, ViewState,
    };
    use crate::gfx::{Mat4, Vertex};
    use crate::input::{InputEvent, InputState, Modifiers, PointerButton};
    use crate::resources::Resources;
    use crate::schematic::merge::MergeView;
    use ccineud_common::math::{SchematicPlacement, Transform, Vec3};
    use ccineud_common::proto::DocumentIds;
    use ccineud_common::registry::bindings::ResourceBindings;
    use ccineud_common::registry::element::ElementPort;
    use ccineud_common::registry::element::{ElementDef, ElementMeta};
    use ccineud_common::registry::symbol::OneLineModelDef;
    use ccineud_common::registry::tag::TagSet;
    use ccineud_common::registry::tile::TileRegistry;
    use ccineud_common::registry::{
        BehaviorPack, ContentHash, RegistryKey, ResourcePack, SCHEMA_VERSION,
    };
    use ccineud_common::world::{Element, ElementPortRef, Line, World};
    use ccineud_resources::registry::{Registry, RegistryBuilder, RegistryId};
    use ccineud_util::id::Id;
    use ccineud_util::math::{Rect, Rgba, Vec2};

    fn pane(width: f32, height: f32) -> Rect {
        Rect::from_corners(Vec2::ZERO, Vec2::new(width, height))
    }

    fn primary_button(pos: Vec2<f32>, pressed: bool) -> InputEvent {
        InputEvent::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    fn covered(vertices: &[Vertex], point: Vec2<f32>) -> bool {
        let edge = |from: Vec2<f32>, to: Vec2<f32>| {
            (to.x - from.x) * (point.y - from.y) - (to.y - from.y) * (point.x - from.x)
        };
        vertices.chunks_exact(3).any(|triangle| {
            let corner = |vertex: &Vertex| Vec2::new(vertex.pos.x, vertex.pos.y);
            let ab = edge(corner(&triangle[0]), corner(&triangle[1]));
            let bc = edge(corner(&triangle[1]), corner(&triangle[2]));
            let ca = edge(corner(&triangle[2]), corner(&triangle[0]));
            let eps = 1e-6;
            (ab >= -eps && bc >= -eps && ca >= -eps) || (ab <= eps && bc <= eps && ca <= eps)
        })
    }

    #[test]
    fn discarding_removed_objects_clears_only_their_view_references() {
        let element = Id::<Element>::new(1);
        let other = Id::<Element>::new(2);
        let line = Id::<Line>::new(3);
        let mut view = ViewState::new();
        view.selection = vec![Selection::Element(element), Selection::Line(line)];
        view.hover = Some(Hit::ElementPort(ElementPortRef {
            element,
            port: ElementPort::new(0),
        }));
        view.draft = Some(Draft::Wire {
            from: ElementPortRef {
                element,
                port: ElementPort::new(0),
            },
        });
        view.press = Some(Press {
            pos: Vec2::ZERO,
            element: Some(element),
        });

        view.discard_element(element);
        assert_eq!(view.selection, vec![Selection::Line(line)]);
        assert!(view.hover.is_none());
        assert!(view.draft.is_none());
        assert!(view.press.is_none());

        view.selection = vec![Selection::Element(other), Selection::Line(line)];
        view.hover = Some(Hit::Line(line));
        view.discard_line(line);
        assert_eq!(view.selection, vec![Selection::Element(other)]);
        assert!(view.hover.is_none());
    }

    fn empty_world() -> World {
        World::new(BehaviorPack {
            schema: SCHEMA_VERSION,
            content_hash: ContentHash::ZERO,
            tag: Registry::default(),
            tiles: TileRegistry::default(),
            map_preset: Registry::default(),
            default_preset: None,
            element_def: Registry::default(),
            line_def: Registry::default(),
        })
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

    /// A world with one symbol-bearing element at the origin.
    fn element_fixture() -> (World, Resources, Id<Element>) {
        let mut elements = RegistryBuilder::new();
        elements.add(
            "test.element",
            ElementDef {
                bounding_box: ccineud_common::math::BoundingBox {
                    lower: ccineud_common::math::Vec3::new(-0.05, -0.05, -0.05),
                    upper: ccineud_common::math::Vec3::new(0.05, 0.05, 0.05),
                },
                tags: TagSet::default(),
                ports: Vec::new(),
                waypoint_count: 0,
                primitives: Vec::new(),
                params: Vec::new(),
                outputs: Vec::new(),
            },
        );
        let pack = BehaviorPack {
            schema: SCHEMA_VERSION,
            content_hash: ContentHash::ZERO,
            tag: Registry::default(),
            tiles: TileRegistry::default(),
            map_preset: Registry::default(),
            default_preset: None,
            element_def: elements.finish().expect("the test key is unique"),
            line_def: Registry::default(),
        };
        let mut world = World::new(pack);
        let element = world
            .add_element(
                RegistryId::new(0),
                Transform::at(Vec3::ZERO),
                SchematicPlacement {
                    pos: Vec2::ZERO,
                    yaw: 1.0,
                },
            )
            .expect("the test element is valid");
        let mut symbols = RegistryBuilder::new();
        symbols.add(
            "test.element",
            OneLineModelDef {
                drawing: ccineud_resources::shape::SymbolShape::default(),
                labels: Vec::new(),
                ports: Vec::new(),
                bounds: Rect::from_corners(Vec2::new(-1.0, -1.0), Vec2::new(1.0, 1.0)),
                params: Vec::new(),
                port_group: Vec::new(),
                port_group_def: Vec::new(),
            },
        );
        let mut metas = RegistryBuilder::new();
        metas.add(
            "test.element",
            ElementMeta {
                name: RegistryId::new(0),
                desc: RegistryId::new(0),
                one_line_model: Some(RegistryKey::from_str("test.element")),
                model: None,
            },
        );
        let resources = Resources::new(ResourcePack {
            l10n: Registry::default(),
            element_meta: metas.finish().expect("the test meta key is unique"),
            one_line_model: symbols.finish().expect("the test symbol key is unique"),
            model: Registry::default(),
            symbol_shape: Registry::default(),
            model_geometry: Registry::default(),
        });
        (world, resources, element)
    }

    fn map_projection(camera: &ViewCamera, viewport: Rect) -> Mat4 {
        camera.view_projection(viewport, &super::map::basis(), -1.0, 1.0)
    }

    #[test]
    fn the_camera_centre_projects_to_the_pane_centre() {
        let camera = ViewCamera {
            center: Vec2::new(10.0, 20.0),
            zoom: 4.0,
        };
        let viewport = pane(800.0, 600.0);
        let projection = map_projection(&camera, viewport);
        let screen = project(&projection, viewport, Vec3::new(10.0, 20.0, 0.0))
            .expect("the centre is visible");
        assert!((screen.x - 400.0).abs() < 1e-4);
        assert!((screen.y - 300.0).abs() < 1e-4);
    }

    #[test]
    fn projecting_a_ground_point_and_unprojecting_it_round_trips() {
        let camera = ViewCamera {
            center: Vec2::new(10.0, 20.0),
            zoom: 4.0,
        };
        let viewport = pane(800.0, 600.0);
        let projection = map_projection(&camera, viewport);
        let point = Vec3::new(13.0, 22.0, 0.0);
        let screen = project(&projection, viewport, point).expect("visible");
        let ground = unproject_ground(&projection, screen_to_ndc(viewport, screen))
            .expect("the ray hits the ground");
        assert!((ground.x - point.x).abs() < 1e-3);
        assert!((ground.y - point.y).abs() < 1e-3);
        assert_eq!(ground.z, 0.0);
    }

    #[test]
    fn zooming_keeps_the_anchor_under_the_cursor() {
        let viewport = pane(800.0, 600.0);
        let mut camera = ViewCamera {
            center: Vec2::new(10.0, 20.0),
            zoom: 4.0,
        };
        let anchor_screen = Vec2::new(600.0, 200.0);
        let anchor = ground_under(&map_projection(&camera, viewport), viewport, anchor_screen)
            .expect("the cursor is over the ground");
        let anchor = Vec2::new(anchor.x, anchor.y);
        camera.zoom_at(anchor, 2.5);
        let after = project(
            &map_projection(&camera, viewport),
            viewport,
            Vec3::new(anchor.x, anchor.y, 0.0),
        )
        .expect("the anchor stays visible");
        assert!((after.x - anchor_screen.x).abs() < 1e-3);
        assert!((after.y - anchor_screen.y).abs() < 1e-3);
    }

    #[test]
    fn zooming_clamps_without_moving_the_anchor() {
        let viewport = pane(800.0, 600.0);
        let mut camera = ViewCamera {
            center: Vec2::new(10.0, 20.0),
            zoom: super::MAX_ZOOM * 0.999,
        };
        let anchor_screen = Vec2::new(650.0, 250.0);
        let anchor = ground_under(&map_projection(&camera, viewport), viewport, anchor_screen)
            .expect("the cursor is over the ground");
        let anchor = Vec2::new(anchor.x, anchor.y);
        camera.zoom_at(anchor, 1000.0);
        assert_eq!(camera.zoom, super::MAX_ZOOM);
        let after = project(
            &map_projection(&camera, viewport),
            viewport,
            Vec3::new(anchor.x, anchor.y, 0.0),
        )
        .expect("the anchor stays visible");
        assert!((after.x - anchor_screen.x).abs() < 1e-2);
        assert!((after.y - anchor_screen.y).abs() < 1e-2);
    }

    #[test]
    fn panning_keeps_the_dragged_ground_point_under_the_cursor() {
        let viewport = pane(800.0, 600.0);
        let mut camera = ViewCamera {
            center: Vec2::new(10.0, 20.0),
            zoom: 4.0,
        };
        let start = Vec2::new(400.0, 300.0);
        let end = Vec2::new(401.0, 301.0);
        let before = ground_under(&map_projection(&camera, viewport), viewport, start)
            .expect("the start is over the ground");
        let from = Vec2::new(before.x, before.y);

        // The drag delta is the difference of the two world points under the
        // cursor; a vertical drag on the map basis has a non-zero z component,
        // which the ground-plane projection discards.
        let projection = map_projection(&camera, viewport);
        let p0 = ground_under(&projection, viewport, start).expect("ground");
        let p1 = ground_under(&projection, viewport, end).expect("ground");
        camera.pan(Vec2::new(p1.x - p0.x, p1.y - p0.y));

        let after = project(
            &map_projection(&camera, viewport),
            viewport,
            Vec3::new(from.x, from.y, 0.0),
        )
        .expect("the point stays visible");
        assert!((after.x - end.x).abs() < 1e-3);
        assert!((after.y - end.y).abs() < 1e-3);
    }

    #[test]
    fn fitting_places_the_bounds_inside_the_viewport() {
        let viewport = pane(800.0, 600.0);
        let bounds = Rect::from_corners(Vec2::new(-80.0, -40.0), Vec2::new(80.0, 40.0));
        let mut camera = ViewCamera::new();
        camera.fit(viewport, bounds);

        let projection = map_projection(&camera, viewport);
        for corner in [
            bounds.min,
            Vec2::new(bounds.min.x, bounds.max.y),
            Vec2::new(bounds.max.x, bounds.min.y),
            bounds.max,
        ] {
            let screen = project(&projection, viewport, Vec3::new(corner.x, corner.y, 0.0))
                .expect("a corner is visible");
            assert!(screen.x >= -1e-3 && screen.x <= 800.0 + 1e-3);
            assert!(screen.y >= -1e-3 && screen.y <= 600.0 + 1e-3);
        }
    }

    #[test]
    fn a_degenerate_fit_leaves_the_camera_alone() {
        let mut camera = ViewCamera::new();
        camera.fit(
            Rect::EMPTY,
            Rect::from_corners(Vec2::ZERO, Vec2::new(1.0, 1.0)),
        );
        assert_eq!(camera, ViewCamera::new());
        camera.fit(pane(10.0, 10.0), Rect::from_corners(Vec2::ZERO, Vec2::ZERO));
        assert_eq!(camera, ViewCamera::new());
    }

    #[test]
    fn points_outside_the_pane_project_outside_the_clip_square() {
        let camera = ViewCamera {
            center: Vec2::ZERO,
            zoom: 1.0,
        };
        let viewport = pane(100.0, 100.0);
        let projection = map_projection(&camera, viewport);
        let point = Vec3::new(1000.0, 0.0, 0.0);
        let screen = project(&projection, viewport, point).expect("visible");
        let ndc = screen_to_ndc(viewport, screen);
        assert!(ndc.x > 1.0 || ndc.y.abs() > 1.0);
    }

    #[test]
    fn the_inverse_projection_supports_a_perspective_matrix() {
        // A synthetic perspective projection: clip.w depends on z.
        let projection = Mat4::from_cols(
            super::Vec4::new(1.0, 0.0, 0.0, 0.0),
            super::Vec4::new(0.0, 1.0, 0.0, 0.0),
            super::Vec4::new(0.0, 0.0, 2.0, -1.0),
            super::Vec4::new(0.0, 0.0, -5.0, 10.0),
        );
        let ground = unproject_ground(&projection, Vec2::new(0.3, 0.4))
            .expect("a perspective matrix still hits the ground");
        assert!((ground.x - 3.0).abs() < 1e-4);
        assert!((ground.y - 4.0).abs() < 1e-4);
        assert_eq!(ground.z, 0.0);
    }

    #[test]
    fn an_empty_scene_has_a_finite_depth_range() {
        let world = empty_world();
        let ids = DocumentIds::new();
        let resources = empty_resources();
        let merge = test_merge(&world, &resources);
        let document = document(&world, &ids, &merge);
        let basis = super::map::basis();
        let (near, far) = depth_range(&document, &resources, &basis, Vec2::ZERO);
        assert!(near.is_finite() && far.is_finite());
        assert!(near < far);
        for depth in [near, 0.0, far] {
            let clip = 2.0 * (depth - near) / (far - near) - 1.0;
            assert!((-1.0..=1.0).contains(&clip));
        }
    }

    #[test]
    fn the_map_and_schematic_bases_are_orthonormal() {
        for basis in [super::map::basis(), super::schematic::basis()] {
            let rows = [
                super::basis_row(&basis, 0),
                super::basis_row(&basis, 1),
                super::basis_row(&basis, 2),
            ];
            for row in rows {
                assert!((row.length() - 1.0).abs() < 1e-5);
            }
            assert!(rows[0].dot(rows[1]).abs() < 1e-5);
            assert!(rows[0].dot(rows[2]).abs() < 1e-5);
            assert!(rows[1].dot(rows[2]).abs() < 1e-5);
        }
        let schematic = super::schematic::basis();
        assert_eq!(super::basis_row(&schematic, 0), Vec3::new(1.0, 0.0, 0.0));
        assert_eq!(super::basis_row(&schematic, 1), Vec3::new(0.0, 1.0, 0.0));
        assert_eq!(super::basis_row(&schematic, 2), Vec3::new(0.0, 0.0, -1.0));
    }

    #[test]
    fn a_new_view_fits_each_camera_once() {
        let mut view = ViewState::new();
        let world = empty_world();
        let ids = DocumentIds::new();
        let resources = empty_resources();
        let viewport = pane(800.0, 600.0);
        assert!(view.fit_once(
            viewport,
            document(&world, &ids, &test_merge(&world, &resources))
        ));
        assert!(!view.fit_once(
            viewport,
            document(&world, &ids, &test_merge(&world, &resources))
        ));
        view.kind = ViewKind::Schematic;
        assert!(view.fit_once(
            viewport,
            document(&world, &ids, &test_merge(&world, &resources))
        ));
    }

    #[test]
    fn placing_an_element_turns_a_click_into_a_placement_action() {
        let mut view = ViewState::new();
        view.tool = super::Tool::PlaceElement(RegistryId::<ElementDef>::new(0));
        let (mut world, resources, element) = element_fixture();
        world
            .remove_element(element)
            .expect("removing the fixture element");
        let ids = DocumentIds::new();
        let viewport = pane(800.0, 600.0);
        let mut state = InputState::new();
        let events = [
            InputEvent::PointerButton {
                pos: Vec2::new(400.0, 300.0),
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            InputEvent::PointerButton {
                pos: Vec2::new(400.0, 300.0),
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ];
        for event in &events {
            state.update(event);
        }
        let actions = view.input(
            viewport,
            &events,
            &state,
            document(&world, &ids, &test_merge(&world, &resources)),
            &resources,
            true,
        );
        assert_eq!(actions.len(), 1);
        match &actions[0] {
            super::ViewAction::PlaceElement {
                proto,
                transform,
                schematic,
            } => {
                assert_eq!(*proto, RegistryId::new(0));
                assert!((transform.pos.x - view.map_camera.center.x).abs() < 1e-3);
                assert!((transform.pos.y - view.map_camera.center.y).abs() < 1e-3);
                assert_eq!(transform.pos.z, 0.0);
                assert_eq!(schematic.pos, Vec2::new(transform.pos.x, transform.pos.y));
            }
            other => panic!("expected a placement action, got {other:?}"),
        }
    }

    #[test]
    fn a_read_only_view_does_not_edit_but_still_zooms() {
        let mut view = ViewState::new();
        view.tool = super::Tool::PlaceElement(RegistryId::<ElementDef>::new(0));
        let (mut world, resources, element) = element_fixture();
        world
            .remove_element(element)
            .expect("removing the fixture element");
        let ids = DocumentIds::new();
        let viewport = pane(800.0, 600.0);
        let mut state = InputState::new();
        let click = [
            InputEvent::PointerButton {
                pos: Vec2::new(400.0, 300.0),
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            InputEvent::PointerButton {
                pos: Vec2::new(400.0, 300.0),
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ];
        for event in &click {
            state.update(event);
        }
        assert!(view
            .input(
                viewport,
                &click,
                &state,
                document(&world, &ids, &test_merge(&world, &resources)),
                &resources,
                false
            )
            .is_empty());

        let wheel = [InputEvent::Wheel {
            pos: Vec2::new(400.0, 300.0),
            delta: Vec2::new(0.0, -40.0),
            modifiers: Modifiers::NONE,
        }];
        for event in &wheel {
            state.update(event);
        }
        let zoom = view.map_camera.zoom;
        view.input(
            viewport,
            &wheel,
            &state,
            document(&world, &ids, &test_merge(&world, &resources)),
            &resources,
            false,
        );
        assert!(view.map_camera.zoom > zoom);
    }

    #[test]
    fn a_middle_drag_pans_and_a_right_click_exits_the_tool() {
        let mut view = ViewState::new();
        view.tool = super::Tool::PlaceElement(RegistryId::<ElementDef>::new(0));
        let (mut world, resources, element) = element_fixture();
        world
            .remove_element(element)
            .expect("removing the fixture element");
        let ids = DocumentIds::new();
        let viewport = pane(800.0, 600.0);
        let mut state = InputState::new();
        let events = [
            InputEvent::PointerButton {
                pos: Vec2::new(400.0, 300.0),
                button: PointerButton::Middle,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            InputEvent::PointerMoved {
                pos: Vec2::new(420.0, 300.0),
            },
            InputEvent::PointerButton {
                pos: Vec2::new(420.0, 300.0),
                button: PointerButton::Middle,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ];
        for event in &events {
            state.update(event);
        }
        let center = view.map_camera.center;
        view.input(
            viewport,
            &events,
            &state,
            document(&world, &ids, &test_merge(&world, &resources)),
            &resources,
            true,
        );
        assert!(view.map_camera.center != center);
        assert!(view.draft.is_none());

        let right = [InputEvent::PointerButton {
            pos: Vec2::new(400.0, 300.0),
            button: PointerButton::Secondary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }];
        for event in &right {
            state.update(event);
        }
        view.input(
            viewport,
            &right,
            &state,
            document(&world, &ids, &test_merge(&world, &resources)),
            &resources,
            true,
        );
        assert_eq!(view.tool, super::Tool::Select);
        assert!(view.draft.is_none());
    }

    #[test]
    fn a_primary_drag_pans_with_the_select_tool() {
        let mut view = ViewState::new();
        let world = empty_world();
        let ids = DocumentIds::new();
        let resources = empty_resources();
        let viewport = pane(800.0, 600.0);
        let mut state = InputState::new();
        let events = [
            InputEvent::PointerButton {
                pos: Vec2::new(400.0, 300.0),
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            InputEvent::PointerMoved {
                pos: Vec2::new(420.0, 300.0),
            },
            InputEvent::PointerButton {
                pos: Vec2::new(420.0, 300.0),
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ];
        for event in &events {
            state.update(event);
        }
        let center = view.map_camera.center;
        let actions = view.input(
            viewport,
            &events,
            &state,
            document(&world, &ids, &test_merge(&world, &resources)),
            &resources,
            true,
        );
        assert!(actions.is_empty());
        assert!(view.map_camera.center != center);
        assert!(view.draft.is_none());
    }

    #[test]
    fn a_primary_drag_pans_instead_of_placing_with_a_placement_tool() {
        let mut view = ViewState::new();
        view.tool = super::Tool::PlaceElement(RegistryId::<ElementDef>::new(0));
        let (mut world, resources, element) = element_fixture();
        world
            .remove_element(element)
            .expect("removing the fixture element");
        let ids = DocumentIds::new();
        let viewport = pane(800.0, 600.0);
        let mut state = InputState::new();
        let events = [
            InputEvent::PointerButton {
                pos: Vec2::new(400.0, 300.0),
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            InputEvent::PointerMoved {
                pos: Vec2::new(420.0, 300.0),
            },
            InputEvent::PointerButton {
                pos: Vec2::new(420.0, 300.0),
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ];
        for event in &events {
            state.update(event);
        }
        let center = view.map_camera.center;
        let actions = view.input(
            viewport,
            &events,
            &state,
            document(&world, &ids, &test_merge(&world, &resources)),
            &resources,
            true,
        );
        assert!(actions.is_empty(), "a drag does not place an element");
        assert!(view.map_camera.center != center);
        assert!(view.draft.is_none());
    }

    #[test]
    fn dragging_an_element_previews_one_move_and_keeps_its_rotation() {
        let (world, resources, element) = element_fixture();
        let mut view = ViewState::new();
        view.kind = ViewKind::Schematic;
        view.schematic_camera = ViewCamera {
            center: Vec2::ZERO,
            zoom: 40.0,
        };
        let viewport = pane(800.0, 600.0);
        let ids = DocumentIds::new();
        let mut state = InputState::new();
        let events = [
            primary_button(Vec2::new(400.0, 300.0), true),
            InputEvent::PointerMoved {
                pos: Vec2::new(420.0, 300.0),
            },
            primary_button(Vec2::new(420.0, 300.0), false),
        ];
        for event in &events {
            state.update(event);
        }
        let actions = view.input(
            viewport,
            &events,
            &state,
            document(&world, &ids, &test_merge(&world, &resources)),
            &resources,
            true,
        );
        assert_eq!(actions.len(), 1);
        let super::ViewAction::MoveElement {
            element: moved,
            schematic,
        } = &actions[0]
        else {
            panic!("expected one element move");
        };
        assert_eq!(*moved, element);
        assert!((schematic.pos.x - 0.5).abs() < 1e-4);
        assert!(schematic.pos.y.abs() < 1e-4);
        assert_eq!(schematic.yaw, 1.0);
        let original = world
            .data
            .elements
            .get(element.index())
            .expect("the element exists");
        assert_eq!(original.schematic.pos, Vec2::ZERO);
    }

    #[test]
    fn a_primary_move_below_the_threshold_still_selects() {
        let (world, resources, element) = element_fixture();
        let mut view = ViewState::new();
        view.kind = ViewKind::Schematic;
        view.schematic_camera = ViewCamera {
            center: Vec2::ZERO,
            zoom: 40.0,
        };
        let viewport = pane(800.0, 600.0);
        let ids = DocumentIds::new();
        let mut state = InputState::new();
        let events = [
            primary_button(Vec2::new(400.0, 300.0), true),
            InputEvent::PointerMoved {
                pos: Vec2::new(402.0, 300.0),
            },
            primary_button(Vec2::new(402.0, 300.0), false),
        ];
        for event in &events {
            state.update(event);
        }
        let actions = view.input(
            viewport,
            &events,
            &state,
            document(&world, &ids, &test_merge(&world, &resources)),
            &resources,
            true,
        );
        assert!(actions.is_empty());
        assert_eq!(view.selection, vec![super::Selection::Element(element)]);
    }

    #[test]
    fn leaving_the_view_cancels_an_element_drag() {
        let (world, resources, _element) = element_fixture();
        let mut view = ViewState::new();
        view.kind = ViewKind::Schematic;
        view.schematic_camera = ViewCamera {
            center: Vec2::ZERO,
            zoom: 40.0,
        };
        let viewport = pane(800.0, 600.0);
        let ids = DocumentIds::new();
        let mut state = InputState::new();
        let events = [
            primary_button(Vec2::new(400.0, 300.0), true),
            InputEvent::PointerMoved {
                pos: Vec2::new(420.0, 300.0),
            },
            InputEvent::PointerLeft,
            primary_button(Vec2::new(420.0, 300.0), false),
        ];
        let merge = test_merge(&world, &resources);
        let mut actions = Vec::new();
        for event in &events {
            state.update(event);
            actions.extend(view.input(
                viewport,
                core::slice::from_ref(event),
                &state,
                document(&world, &ids, &merge),
                &resources,
                true,
            ));
        }
        assert!(actions.is_empty());
        assert!(view.draft.is_none());
    }

    #[test]
    fn a_covered_pointer_left_keeps_an_element_drag() {
        let (world, resources, element) = element_fixture();
        let mut view = ViewState::new();
        view.kind = ViewKind::Schematic;
        view.schematic_camera = ViewCamera {
            center: Vec2::ZERO,
            zoom: 40.0,
        };
        let viewport = pane(800.0, 600.0);
        let ids = DocumentIds::new();
        let merge = test_merge(&world, &resources);
        let mut state = InputState::new();
        let press = primary_button(Vec2::new(400.0, 300.0), true);
        state.update(&press);
        view.input(
            viewport,
            core::slice::from_ref(&press),
            &state,
            document(&world, &ids, &merge),
            &resources,
            true,
        );
        let moved = InputEvent::PointerMoved {
            pos: Vec2::new(420.0, 300.0),
        };
        state.update(&moved);
        view.input(
            viewport,
            core::slice::from_ref(&moved),
            &state,
            document(&world, &ids, &merge),
            &resources,
            true,
        );
        assert!(matches!(view.draft, Some(super::Draft::MoveElement { .. })));

        view.input(
            viewport,
            &[InputEvent::PointerLeft],
            &state,
            document(&world, &ids, &merge),
            &resources,
            true,
        );
        assert!(!view.pointer_over());
        assert!(matches!(view.draft, Some(super::Draft::MoveElement { .. })));

        let release = primary_button(Vec2::new(420.0, 300.0), false);
        state.update(&release);
        let actions = view.input(
            viewport,
            core::slice::from_ref(&release),
            &state,
            document(&world, &ids, &merge),
            &resources,
            true,
        );
        assert!(matches!(
            actions.as_slice(),
            [super::ViewAction::MoveElement { element: moved, .. }] if *moved == element
        ));
        assert!(view.draft.is_none());
    }

    #[test]
    fn a_covered_leave_then_release_does_not_click() {
        let (world, resources, _element) = element_fixture();
        let mut view = ViewState::new();
        view.kind = ViewKind::Schematic;
        view.schematic_camera = ViewCamera {
            center: Vec2::ZERO,
            zoom: 40.0,
        };
        let viewport = pane(800.0, 600.0);
        let ids = DocumentIds::new();
        let merge = test_merge(&world, &resources);
        let mut state = InputState::new();
        let press = primary_button(Vec2::new(400.0, 300.0), true);
        state.update(&press);
        view.input(
            viewport,
            core::slice::from_ref(&press),
            &state,
            document(&world, &ids, &merge),
            &resources,
            true,
        );
        view.input(
            viewport,
            &[InputEvent::PointerLeft],
            &state,
            document(&world, &ids, &merge),
            &resources,
            true,
        );
        let release = primary_button(Vec2::new(400.0, 300.0), false);
        state.update(&release);
        let actions = view.input(
            viewport,
            core::slice::from_ref(&release),
            &state,
            document(&world, &ids, &merge),
            &resources,
            true,
        );
        assert!(actions.is_empty());
        assert!(view.selection.is_empty());
        assert!(view.press.is_none());
    }

    #[test]
    fn a_middle_press_cancels_an_element_drag_without_panning() {
        let (world, resources, _element) = element_fixture();
        let mut view = ViewState::new();
        view.kind = ViewKind::Schematic;
        view.schematic_camera = ViewCamera {
            center: Vec2::ZERO,
            zoom: 40.0,
        };
        let viewport = pane(800.0, 600.0);
        let ids = DocumentIds::new();
        let mut state = InputState::new();
        let events = [
            primary_button(Vec2::new(400.0, 300.0), true),
            InputEvent::PointerMoved {
                pos: Vec2::new(420.0, 300.0),
            },
            InputEvent::PointerButton {
                pos: Vec2::new(420.0, 300.0),
                button: PointerButton::Middle,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            InputEvent::PointerButton {
                pos: Vec2::new(420.0, 300.0),
                button: PointerButton::Middle,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ];
        for event in &events {
            state.update(event);
        }
        let actions = view.input(
            viewport,
            &events,
            &state,
            document(&world, &ids, &test_merge(&world, &resources)),
            &resources,
            true,
        );
        assert!(actions.is_empty());
        assert!(view.draft.is_none());
        assert_eq!(view.schematic_camera.center, Vec2::ZERO);
    }

    #[test]
    fn alt_dragging_an_element_pans_instead_of_moving_it() {
        let (world, resources, _element) = element_fixture();
        let mut view = ViewState::new();
        view.kind = ViewKind::Schematic;
        view.schematic_camera = ViewCamera {
            center: Vec2::ZERO,
            zoom: 40.0,
        };
        let viewport = pane(800.0, 600.0);
        let ids = DocumentIds::new();
        let mut state = InputState::new();
        let events = [
            InputEvent::PointerButton {
                pos: Vec2::new(400.0, 300.0),
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers {
                    alt: true,
                    ..Modifiers::NONE
                },
            },
            InputEvent::PointerMoved {
                pos: Vec2::new(420.0, 300.0),
            },
            primary_button(Vec2::new(420.0, 300.0), false),
        ];
        for event in &events {
            state.update(event);
        }
        let actions = view.input(
            viewport,
            &events,
            &state,
            document(&world, &ids, &test_merge(&world, &resources)),
            &resources,
            true,
        );
        assert!(actions.is_empty());
        assert!(view.schematic_camera.center != Vec2::ZERO);
        assert!(view.draft.is_none());
    }

    #[test]
    fn a_read_only_view_pans_from_an_element_without_moving_it() {
        let (world, resources, _element) = element_fixture();
        let mut view = ViewState::new();
        view.kind = ViewKind::Schematic;
        view.schematic_camera = ViewCamera {
            center: Vec2::ZERO,
            zoom: 40.0,
        };
        let viewport = pane(800.0, 600.0);
        let ids = DocumentIds::new();
        let mut state = InputState::new();
        let events = [
            primary_button(Vec2::new(400.0, 300.0), true),
            InputEvent::PointerMoved {
                pos: Vec2::new(420.0, 300.0),
            },
            primary_button(Vec2::new(420.0, 300.0), false),
        ];
        for event in &events {
            state.update(event);
        }
        let actions = view.input(
            viewport,
            &events,
            &state,
            document(&world, &ids, &test_merge(&world, &resources)),
            &resources,
            false,
        );
        assert!(actions.is_empty());
        assert!(view.schematic_camera.center != Vec2::ZERO);
        assert!(view.draft.is_none());
    }

    #[test]
    fn content_bounds_covers_a_document_without_objects() {
        let world = empty_world();
        let ids = DocumentIds::new();
        let resources = empty_resources();
        let merge = test_merge(&world, &resources);
        let document = document(&world, &ids, &merge);
        assert!(content_bounds(ViewKind::Map, &document).is_none());
        assert!(content_bounds(ViewKind::Schematic, &document).is_none());
    }

    #[test]
    fn a_degenerate_pane_is_never_used() {
        assert!(!valid_pane(Rect::EMPTY));
        assert!(!valid_pane(Rect {
            min: Vec2::ZERO,
            max: Vec2::new(-1.0, 10.0),
        }));
        assert!(valid_pane(pane(10.0, 10.0)));
        assert!(ground_under(&Mat4::IDENTITY, Rect::EMPTY, Vec2::ZERO).is_none());

        let mut view = ViewState::new();
        let world = empty_world();
        let ids = DocumentIds::new();
        let resources = empty_resources();
        assert!(!view.fit_once(
            Rect::EMPTY,
            document(&world, &ids, &test_merge(&world, &resources))
        ));
    }

    #[test]
    fn a_joined_stroke_closes_a_corner_at_its_miter_point() {
        let mut vertices = Vec::new();
        push_stroke(
            &mut vertices,
            &[
                Vec2::new(-1.0, 0.0),
                Vec2::new(0.0, 0.0),
                Vec2::new(0.0, 1.0),
            ],
            0.1,
            false,
            Rgba::rgb(0, 0, 0),
        );
        let half = 0.05;
        assert!(
            covered(&vertices, Vec2::new(0.95 * half, -0.9 * half)),
            "the outer corner reaches the miter point"
        );
        assert!(
            !covered(&vertices, Vec2::new(1.1 * half, -1.1 * half)),
            "the corner is not rounded past the miter point"
        );
        assert!(
            covered(&vertices, Vec2::new(-0.5, 0.0)),
            "the segment itself is covered"
        );
        assert!(
            !covered(&vertices, Vec2::new(-1.0 - 0.1 * half, 0.0)),
            "an open end is cut flat at its endpoint"
        );
    }

    #[test]
    fn a_closed_stroke_joins_its_last_and_first_segments() {
        let mut vertices = Vec::new();
        push_stroke(
            &mut vertices,
            &[
                Vec2::new(0.0, 0.0),
                Vec2::new(1.0, 0.0),
                Vec2::new(1.0, 1.0),
                Vec2::new(0.0, 1.0),
            ],
            0.1,
            true,
            Rgba::rgb(0, 0, 0),
        );
        let half = 0.05;
        assert!(
            covered(&vertices, Vec2::new(1.0 + 0.9 * half, 1.0 + 0.9 * half)),
            "the closing corner is joined like the others"
        );
        assert!(
            covered(&vertices, Vec2::new(-0.9 * half, -0.9 * half)),
            "the seam between the last and first segments is covered"
        );
    }

    #[test]
    fn a_stroke_drops_degenerate_input() {
        let mut vertices = Vec::new();
        push_stroke(
            &mut vertices,
            &[Vec2::new(1.0, 1.0), Vec2::new(1.0, 1.0)],
            0.1,
            false,
            Rgba::rgb(0, 0, 0),
        );
        push_stroke(
            &mut vertices,
            &[
                Vec2::new(0.0, 0.0),
                Vec2::new(1.0, 0.0),
                Vec2::new(2.0, 0.0),
            ],
            0.0,
            false,
            Rgba::rgb(0, 0, 0),
        );
        assert!(vertices.is_empty());

        push_stroke(
            &mut vertices,
            &[
                Vec2::new(0.0, 0.0),
                Vec2::new(1.0, 0.0),
                Vec2::new(0.0, 0.0),
            ],
            0.1,
            false,
            Rgba::rgb(0, 0, 0),
        );
        assert!(!vertices.is_empty());
        assert!(vertices
            .iter()
            .all(|vertex| vertex.pos.x.is_finite() && vertex.pos.y.is_finite()));
    }

    #[test]
    fn a_ground_point_has_one_world_and_schematic_placement() {
        let ground = Vec3::new(3.0, 4.0, 0.0);

        let (transform, schematic) = placement_at(ground);

        assert_eq!(transform, Transform::at(ground));
        assert_eq!(
            schematic,
            SchematicPlacement {
                pos: Vec2::new(3.0, 4.0),
                yaw: 0.0,
            }
        );
    }

    #[test]
    fn an_occupied_placement_has_no_preview_and_no_click_action() {
        let viewport = pane(800.0, 600.0);
        let (mut world, resources, element) = element_fixture();
        let ids = DocumentIds::new();
        let mut view = ViewState::new();
        view.tool = Tool::PlaceElement(RegistryId::<ElementDef>::new(0));
        view.set_preview_pointer(Some(viewport.center()));
        let projection = map_projection(&view.map_camera, viewport);
        assert_eq!(view.placement_preview(viewport, &projection, &world), None);

        let events = [
            InputEvent::PointerButton {
                pos: viewport.center(),
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            InputEvent::PointerButton {
                pos: viewport.center(),
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ];
        let mut state = InputState::new();
        for event in &events {
            state.update(event);
        }
        assert!(view
            .input(
                viewport,
                &events,
                &state,
                document(&world, &ids, &test_merge(&world, &resources)),
                &resources,
                true
            )
            .is_empty());

        world
            .move_element(element, Transform::at(Vec3::new(10.0, 0.0, 0.0)))
            .expect("moving the fixture element");
        assert!(view
            .placement_preview(viewport, &projection, &world)
            .is_some());
        assert_eq!(
            view.input(
                viewport,
                &events,
                &state,
                document(&world, &ids, &test_merge(&world, &resources)),
                &resources,
                true
            )
            .len(),
            1
        );
    }

    #[test]
    fn a_placement_preview_follows_the_camera_and_the_pointer_availability() {
        let viewport = pane(800.0, 600.0);
        let proto = RegistryId::<ElementDef>::new(0);
        let (mut world, _, element) = element_fixture();
        world
            .remove_element(element)
            .expect("removing the fixture element");
        let mut view = ViewState::new();
        view.tool = Tool::PlaceElement(proto);
        view.set_preview_pointer(Some(viewport.center()));

        let before = view
            .placement_preview(
                viewport,
                &map_projection(&view.map_camera, viewport),
                &world,
            )
            .expect("the pointer is over the ground");
        assert_eq!(before.0, proto);
        assert!(before.1.pos.x.abs() < 1e-4 && before.1.pos.y.abs() < 1e-4);

        view.map_camera.center = Vec2::new(5.0, 0.0);
        let after = view
            .placement_preview(
                viewport,
                &map_projection(&view.map_camera, viewport),
                &world,
            )
            .expect("the pointer is still over the ground");
        assert!(
            (after.1.pos.x - 5.0).abs() < 1e-4,
            "the ground point follows the camera without another pointer event"
        );

        view.draft = Some(Draft::Pan {
            last: viewport.center(),
        });
        assert!(
            view.placement_preview(
                viewport,
                &map_projection(&view.map_camera, viewport),
                &world
            )
            .is_none(),
            "an active pan hides the preview"
        );

        view.draft = None;
        view.set_preview_pointer(None);
        assert!(view
            .placement_preview(
                viewport,
                &map_projection(&view.map_camera, viewport),
                &world
            )
            .is_none());

        view.set_preview_pointer(Some(viewport.center()));
        view.tool = Tool::Select;
        assert!(view
            .placement_preview(
                viewport,
                &map_projection(&view.map_camera, viewport),
                &world
            )
            .is_none());
    }
}
