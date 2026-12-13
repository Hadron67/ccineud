//! The 3D map and single-line views.
//!
//! A view owns only its navigation state and editing state; the document data
//! is read from the workspace mirror and the resources from the client pack.
//! Views do not know about the widget tree, the protocol or the session. Editing
//! is a draft in the view until the pointer is released, when the view returns
//! [`ViewAction`] values that the shell translates into requests.
//!
//! Both views are drawn with the same [`RenderApi`](crate::gfx::RenderApi): a
//! fixed basis and the camera form the world-to-clip matrix, labels are
//! projected to screen space and drawn with the screen transform.

pub mod hit;
pub mod map;
pub mod schematic;

use ccineud_common::math::{SchematicPlacement, Transform, Vec3};
use ccineud_common::registry::element::ElementDef;
use ccineud_common::registry::RegistryId;
use ccineud_common::world::{Element, ElementPortRef, Line, World};
use ccineud_ui::{
    Axis, Click, ClickEvent, Focus, HitTest, Input, Layout, LayoutCtx, Measure, MeasureCtx, Render,
    RenderCtx, Size, SurfaceId,
};
use ccineud_util::id::Id;
use ccineud_util::math::{Rect, Vec2};

use crate::document::ClientDocumentPart;
use crate::gfx::{Mat4, RenderApi};
use crate::input::{InputEvent, InputState};
use crate::resources::Resources;

/// Which main view a document tab shows.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ViewKind {
    /// The orthographic 3D map.
    Map,
    /// The single-line diagram.
    Schematic,
}

impl ViewKind {
    /// Surface identity this view publishes to the host.
    pub fn surface_id(self) -> SurfaceId {
        match self {
            ViewKind::Map => SurfaceId(0),
            ViewKind::Schematic => SurfaceId(1),
        }
    }

    /// View a published surface identity names, if it names one.
    pub fn from_surface_id(id: SurfaceId) -> Option<ViewKind> {
        match id.0 {
            0 => Some(ViewKind::Map),
            1 => Some(ViewKind::Schematic),
            _ => None,
        }
    }
}

/// Current editing tool.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Tool {
    /// Select, drag and box-select.
    Select,
    /// Pan the view.
    Pan,
    /// Connect two element ports.
    Connect,
    /// Place a new element of the given definition.
    PlaceElement(RegistryId<ElementDef>),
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
#[derive(Clone, Debug, PartialEq)]
pub enum ViewAction {
    /// Move an element on the map.
    MoveElementOnMap {
        /// Element to move.
        element: Id<Element>,
        /// New placement.
        transform: Transform,
    },
    /// Move an element in the single-line diagram.
    MoveElementInSchematic {
        /// Element to move.
        element: Id<Element>,
        /// New placement.
        placement: SchematicPlacement,
    },
    /// Replace the route of a line in the single-line diagram.
    SetLineSchematic {
        /// Line to edit.
        line: Id<Line>,
        /// Complete route.
        bends: Vec<Vec2<f32>>,
    },
    /// Connect two element ports.
    Connect {
        /// First port.
        from: ElementPortRef,
        /// Second port.
        to: ElementPortRef,
    },
    /// Place a new element.
    PlaceElement {
        /// Definition to instantiate.
        proto: RegistryId<ElementDef>,
        /// Placement on the map.
        transform: Transform,
        /// Placement in the single-line diagram.
        schematic: SchematicPlacement,
    },
}

/// Navigation state of one view.
///
/// The camera stores no view basis: the fixed basis lives in the view module
/// that owns it, and hit testing uses the same matrix as drawing.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ViewCamera {
    /// Centre of the view in world coordinates.
    pub center: Vec2<f32>,
    /// Scale in logical pixels per metre.
    pub zoom: f32,
}

impl ViewCamera {
    /// A camera at the origin with a unit scale.
    pub fn new() -> ViewCamera {
        todo!()
    }

    /// Projects a world point to window coordinates.
    pub fn project(&self, viewport: Rect, basis: &Mat4, point: Vec3<f32>) -> Vec2<f32> {
        todo!()
    }

    /// Intersects a window ray with the ground plane and returns the world
    /// point.
    pub fn unproject_ground(&self, viewport: Rect, basis: &Mat4, screen: Vec2<f32>) -> Vec3<f32> {
        todo!()
    }

    /// Pans by a world-space delta.
    pub fn pan(&mut self, delta: Vec2<f32>) {
        todo!()
    }

    /// Zooms by `factor` around a world-space anchor.
    pub fn zoom_at(&mut self, anchor: Vec2<f32>, factor: f32) {
        todo!()
    }

    /// Fits `bounds` into `viewport`.
    pub fn fit(&mut self, viewport: Rect, bounds: Rect) {
        todo!()
    }

    /// World-to-clip matrix of this camera for the given fixed basis.
    pub fn view_projection(&self, viewport: Rect, basis: &Mat4) -> Mat4 {
        todo!()
    }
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
    /// Gesture in progress, if any.
    pub draft: Option<Draft>,
}

/// One editing gesture between its press and its release.
///
/// A draft only moves the local preview; the view turns it into a
/// [`ViewAction`] when the pointer is released.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Draft {
    /// Dragging one element from its current placements.
    MoveElement {
        /// Element being dragged.
        element: Id<Element>,
        /// Placement on the map when the drag started.
        transform: Transform,
        /// Placement in the single-line diagram when the drag started.
        placement: SchematicPlacement,
    },
    /// Dragging a new connection out of one port.
    Connect {
        /// Port the connection starts from.
        from: ElementPortRef,
    },
    /// Dragging a selection rectangle.
    BoxSelect {
        /// Window position where the rectangle started.
        anchor: Vec2<f32>,
    },
}

impl ViewState {
    /// An empty map view with the select tool.
    pub fn new() -> ViewState {
        todo!()
    }

    /// Updates hover, selection and draft state, returning the completed
    /// editing intents.
    ///
    /// `document` carries the last frame and the identity tables, so hit
    /// testing picks the same symbol variant the render pass draws.
    pub fn input(
        &mut self,
        viewport: Rect,
        events: &[InputEvent],
        input: &InputState,
        world: &World,
        document: &ClientDocumentPart,
        resources: &Resources,
    ) -> Vec<ViewAction> {
        todo!()
    }

    /// Draws the view `kind` of `world`; labels and overlays are drawn after the
    /// geometry.
    ///
    /// The view is selected by the caller rather than by [`ViewState::kind`],
    /// because one frame may show both views in separate widgets.
    pub fn render(
        &self,
        kind: ViewKind,
        host: &mut dyn RenderApi,
        viewport: Rect,
        world: &World,
        document: &ClientDocumentPart,
        resources: &Resources,
    ) {
        match kind {
            ViewKind::Map => map::render(host, viewport, self, world, document, resources),
            ViewKind::Schematic => {
                schematic::render(host, viewport, self, world, document, resources)
            }
        }
    }
}

/// Rectangle the active document view is drawn in.
///
/// The shell keeps one tree for every document, so the pane owns no view state:
/// layout assigns its rectangle and [`Render`] publishes it together with its
/// [`ViewKind`] to the host through [`ccineud_ui::Painter::surface`]. The host
/// draws that view there; the pane is stretchable on both axes, so a flex parent
/// hands it the leftover space.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewPane {
    /// Rectangle assigned by `layout`.
    pub rect: Rect,
    /// View this pane asks the host to draw.
    pub kind: ViewKind,
}

impl Measure for ViewPane {
    /// The pane wants no space of its own; a flex parent gives it the rest.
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

impl Render for ViewPane {
    /// Publishes the rectangle and the view kind to the host.
    fn render(&self, cx: &mut RenderCtx<'_>) {
        cx.painter.surface(self.rect, self.kind.surface_id());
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
    /// The shell routes pointer events to the view itself, because the view
    /// needs the world mirror a handler context does not carry.
    fn on_click(&mut self, _ctx: &mut C, _event: &ClickEvent) {}
}

impl<C> Input<C> for ViewPane {
    /// See [`Click`] of this type.
    fn on_input(&mut self, _ctx: &mut C, _event: &crate::input::InputEvent) {}
}

#[cfg(test)]
mod tests {
    use super::{ViewKind, ViewPane};
    use ccineud_ui::paint::{Painter, SurfaceId, TextMetrics};
    use ccineud_ui::{Align, Render, RenderCtx, Row, Size, Theme};
    use ccineud_util::math::{Rect, Rgba, Vec2};

    struct TestMetrics;

    impl TextMetrics for TestMetrics {
        fn measure(&self, text: &str, size: f32) -> Size {
            Size {
                w: text.chars().count() as f32 * size,
                h: size,
            }
        }
    }

    #[derive(Default)]
    struct RecordingPainter {
        surfaces: Vec<(Rect, SurfaceId)>,
    }

    impl TextMetrics for RecordingPainter {
        fn measure(&self, text: &str, size: f32) -> Size {
            TestMetrics.measure(text, size)
        }
    }

    impl Painter for RecordingPainter {
        fn rect(&mut self, _rect: Rect, _color: Rgba) {}

        fn line(&mut self, _from: Vec2<f32>, _to: Vec2<f32>, _width: f32, _color: Rgba) {}

        fn text(&mut self, _pos: Vec2<f32>, _text: &str, _size: f32, _color: Rgba) {}

        fn surface(&mut self, rect: Rect, id: SurfaceId) {
            self.surfaces.push((rect, id));
        }
    }

    fn rect(min_x: f32, min_y: f32, max_x: f32, max_y: f32) -> Rect {
        Rect::from_corners(Vec2::new(min_x, min_y), Vec2::new(max_x, max_y))
    }

    #[test]
    fn surface_ids_round_trip_through_view_kinds() {
        for kind in [ViewKind::Map, ViewKind::Schematic] {
            assert_eq!(ViewKind::from_surface_id(kind.surface_id()), Some(kind));
        }
        assert_eq!(ViewKind::from_surface_id(SurfaceId(99)), None);
    }

    #[test]
    fn one_render_pass_publishes_every_pane() {
        let row = Row {
            children: vec![
                ViewPane {
                    rect: rect(0.0, 0.0, 100.0, 50.0),
                    kind: ViewKind::Map,
                },
                ViewPane {
                    rect: rect(100.0, 0.0, 200.0, 50.0),
                    kind: ViewKind::Schematic,
                },
            ],
            gap: 0.0,
            align: Align::Stretch,
            flex: 0.0,
        };
        let theme = Theme::default();
        let mut painter = RecordingPainter::default();

        row.render(&mut RenderCtx {
            painter: &mut painter,
            theme: &theme,
        });

        assert_eq!(
            painter.surfaces,
            vec![
                (rect(0.0, 0.0, 100.0, 50.0), ViewKind::Map.surface_id()),
                (
                    rect(100.0, 0.0, 200.0, 50.0),
                    ViewKind::Schematic.surface_id()
                ),
            ]
        );
    }
}
