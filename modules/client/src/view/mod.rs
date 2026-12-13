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

    /// Draws the world; labels and overlays are drawn after the geometry.
    pub fn render<H: RenderApi>(
        &self,
        host: &mut H,
        viewport: Rect,
        world: &World,
        document: &ClientDocumentPart,
        resources: &Resources,
    ) {
        todo!()
    }
}
