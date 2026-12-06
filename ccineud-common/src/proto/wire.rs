//! SCAFFOLDING ITEM
//!
//! Line-format objects: the flat, allocation-light projections main sends to
//! render.
//!
//! These are *messages*, not the world: render never sees slabs, nets or
//! electrical definitions. Main projects the world into a [`SceneGraph`]
//! whenever the object set changes (open, place, move, delete, parameter edit)
//! and the per-frame [`crate::proto::Snapshot`] whenever the simulation advances.
//!
//! Handle contract: `handle` fields are world arena slot indices, used as opaque
//! correlation keys between the scene graph and the snapshots. They stay valid
//! until main sends a new scene graph for the same document.

use crate::math::{Transform, Vec3};
use crate::registry::element::ElementDef;
use crate::registry::line::LineDef;
use crate::registry::object::MapObjectDef;
use crate::registry::param::ParamSet;
use crate::registry::RegistryKey;

/// SCAFFOLDING ITEM
///
/// Kind of a world object.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ObjectKind {
    /// Element instance.
    Element,
    /// Line instance.
    Line,
    /// Map object instance.
    Prop,
}

/// SCAFFOLDING ITEM
///
/// Reference to one world object by kind and arena slot index.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct ObjectRef {
    /// Kind.
    pub kind: ObjectKind,
    /// Arena slot index.
    pub index: u32,
}

/// SCAFFOLDING ITEM
///
/// Reference to one terminal of one element.
///
/// `element` is the element's arena slot index. Terminals are addressed by
/// external port index because that is the identity content assigns; the
/// simulation's internal terminal numbering never crosses the boundary.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct TerminalRef {
    /// Element arena slot index.
    pub element: u32,
    /// External port index.
    pub port: u16,
}

/// SCAFFOLDING ITEM
///
/// One element instance as render sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct ElementWire {
    /// Arena slot index.
    pub handle: u32,
    /// Definition; resolve through the presentation registry
    /// (`RegistryKey::cast`).
    pub proto: RegistryKey<ElementDef>,
    /// Placement.
    pub transform: Transform,
    /// Current parameter values, used for labels.
    pub params: ParamSet,
    /// Net handle of each external port; `None` means unconnected.
    pub nets: Vec<Option<u32>>,
    /// Player-visible name, if it differs from the derived default.
    pub name: Option<Box<str>>,
}

/// SCAFFOLDING ITEM
///
/// One line instance as render sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct LineWire {
    /// Arena slot index.
    pub handle: u32,
    /// Definition; resolve through the presentation registry.
    pub proto: RegistryKey<LineDef>,
    /// Exact routed path.
    pub path: Vec<Vec3>,
    /// Current parameter values, used for labels.
    pub params: ParamSet,
}

/// SCAFFOLDING ITEM
///
/// One map object instance as render sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct PropWire {
    /// Arena slot index.
    pub handle: u32,
    /// Definition; resolve through the presentation registry.
    pub proto: RegistryKey<MapObjectDef>,
    /// Placement.
    pub transform: Transform,
    /// Current parameter values, used for labels.
    pub params: ParamSet,
}

/// SCAFFOLDING ITEM
///
/// The complete object set of one document.
///
/// Sent whole (never as a delta) whenever the object set or any object's
/// transform, name or parameters change. A document with thousands of objects
/// still fits one message; the per-frame traffic is the snapshot instead.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SceneGraph {
    /// Elements in arena slot order.
    pub elements: Vec<ElementWire>,
    /// Lines in arena slot order.
    pub lines: Vec<LineWire>,
    /// Map objects in arena slot order.
    pub props: Vec<PropWire>,
    /// World-space bounds of everything, for camera fitting on open.
    pub bounds: crate::math::Aabb,
}
