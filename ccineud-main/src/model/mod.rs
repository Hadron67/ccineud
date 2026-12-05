//! `WorldModel`: the content of one document.
//!
//! The model holds the map (seed, `MapSpec`, sparse chunk overrides), elements,
//! lines, props, pins, display bundles, the object-id reverse index and the
//! object-model version. It is plain data plus small deterministic helpers; all
//! rules live in `edit`, `assemble` and `sim`.

pub mod create;
pub mod layout;
pub mod line_groups;
pub mod map;
pub mod params;

use std::collections::BTreeMap;

use ccineud_common::proto::{ObjId, ObjKind};
use ccineud_common::registry::{
    ChunkKey, ConductorType, DiagramPos, Dims, ElementDef, GeoPos, GeoPos3, GroupId, MapSpec,
    ParamSet, StateSet, Tile, TileRect,
};
use ccineud_util::{Id, Slab};

use crate::error::ErrorCode;
use crate::id::{self, Arena, ObjSlot, Slot};

/// Map position and rotation (quarter turns) of an object.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Placement {
    /// Single-line position and rotation.
    pub diagram: Option<(DiagramPos, u8)>,
    /// Tile footprint and rotation.
    pub map: (TileRect, u8),
}

/// An overhead-line anchor on a structure element.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RoutePort {
    /// Unrotated local offset from the footprint center.
    pub pos: GeoPos,
    /// Height above ground.
    pub height: f32,
}

/// An element: definition, dimensions, parameters, states, ports, anchors and
/// both placements. Every element is independent; there are no containers.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    /// Definition.
    pub def: Id<ElementDef>,
    /// Preset index.
    pub preset: u16,
    /// Player-given name; empty means the preset/definition name.
    pub name: String,
    /// Dimensions.
    pub dims: Dims,
    /// Placements.
    pub placement: Placement,
    /// Build parameters.
    pub params: ParamSet,
    /// Runtime states.
    pub states: StateSet,
    /// Fixed-port pins in definition order.
    pub ports: Vec<Id<Pin>>,
    /// Tap pins.
    pub taps: Vec<Id<Pin>>,
    /// Resolved anchors in definition order.
    pub route_ports: Vec<RoutePort>,
    /// Single-line grouping box id.
    pub group: Option<GroupId>,
    /// Display bundle.
    pub bundle: Option<Id<Bundle>>,
}

/// A route node of a line.
#[derive(Clone, Debug, PartialEq)]
pub enum RouteNode {
    /// A bend without a structure.
    Waypoint(GeoPos),
    /// An anchor on a structure element.
    Tower {
        /// Structure element.
        tower: Id<Element>,
        /// Anchor index on that element.
        route_port: u32,
    },
}

/// A single-conductor two-terminal branch.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// Line definition.
    pub def: Id<ElementDef>,
    /// Player-given name.
    pub name: String,
    /// First pin.
    pub a: Id<Pin>,
    /// Second pin.
    pub b: Id<Pin>,
    /// Conductor type.
    pub conductor: ConductorType,
    /// Route from `a` to `b`.
    pub route: Vec<RouteNode>,
    /// Advanced parameter overrides.
    pub params: ParamSet,
    /// Display bundle.
    pub bundle: Option<Id<Bundle>>,
    /// Derived length in kilometers.
    pub length_km: f64,
}

/// A map decoration.
#[derive(Clone, Debug, PartialEq)]
pub struct Prop {
    /// Definition.
    pub def: Id<ElementDef>,
    /// Player-given name.
    pub name: String,
    /// Map placement.
    pub placement: (TileRect, u8),
    /// Parameters.
    pub params: ParamSet,
}

/// A port or tap reference of a pin.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PortRef {
    /// Fixed port index.
    Port(u16),
    /// Tap on an internal network.
    TapNet(u16),
}

/// A connection point owned by an element.
#[derive(Clone, Debug, PartialEq)]
pub struct Pin {
    /// Owning element.
    pub owner: Id<Element>,
    /// Port or tap.
    pub at: PortRef,
    /// Single-line position.
    pub frame: DiagramPos,
    /// Map anchor; `None` for taps.
    pub map: Option<GeoPos3>,
    /// Label.
    pub label: String,
}

/// A display bundle member.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BundleMember {
    /// Element.
    Element(Id<Element>),
    /// Line.
    Line(Id<Line>),
    /// Pin.
    Pin(Id<Pin>),
}

/// A display bundle: only affects rendering.
#[derive(Clone, Debug, PartialEq)]
pub struct Bundle {
    /// Label.
    pub label: String,
    /// Whether the bundle is expanded.
    pub expanded: bool,
    /// Members.
    pub members: Vec<BundleMember>,
}

/// Sparse tile overrides of one chunk.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChunkEdit {
    /// Cell index inside the chunk to overridden tile type.
    pub tiles: BTreeMap<u32, Id<Tile>>,
}

/// The map: a specification plus sparse overrides.
#[derive(Clone, Debug, PartialEq)]
pub struct TileMap {
    /// Terrain specification, copied from the scene preset on creation.
    pub map: MapSpec,
    /// Sparse overrides by chunk.
    pub edits: BTreeMap<ChunkKey, ChunkEdit>,
    /// Edit epoch; every map patch increments it.
    pub edit_epoch: u64,
}

impl TileMap {
    /// Builds a map from a specification.
    pub fn new(map: MapSpec) -> TileMap {
        TileMap {
            map,
            edits: BTreeMap::new(),
            edit_epoch: 0,
        }
    }

    /// The override of one cell, if any.
    pub fn tile_override(&self, tx: i32, ty: i32) -> Option<Id<Tile>> {
        let key = ChunkKey::from_tile(tx, ty);
        let edit = self.edits.get(&key)?;
        let lx = tx.rem_euclid(ccineud_common::registry::CHUNK);
        let ly = ty.rem_euclid(ccineud_common::registry::CHUNK);
        let index = (ly * ccineud_common::registry::CHUNK + lx) as u32;
        edit.tiles.get(&index).copied()
    }
}

/// The whole content of one document.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldModel {
    /// World seed.
    pub seed: u64,
    /// Map.
    pub map: TileMap,
    /// Elements.
    pub elements: Arena<Element>,
    /// Lines.
    pub lines: Arena<Line>,
    /// Props.
    pub props: Arena<Prop>,
    /// Pins.
    pub pins: Arena<Pin>,
    /// Bundles.
    pub bundles: Arena<Bundle>,
    /// Next object id.
    pub next_obj: u64,
    /// Object id reverse index.
    pub objects: BTreeMap<ObjId, ObjSlot>,
    /// Object model version.
    pub version: u64,
}

impl WorldModel {
    /// An empty world.
    pub fn new(seed: u64, map: MapSpec) -> WorldModel {
        WorldModel {
            seed,
            map: TileMap::new(map),
            elements: Slab::new(),
            lines: Slab::new(),
            props: Slab::new(),
            pins: Slab::new(),
            bundles: Slab::new(),
            next_obj: 0,
            objects: BTreeMap::new(),
            version: 0,
        }
    }

    /// Allocates an object id, returning `IdExhausted` at `u64::MAX`.
    pub fn alloc_obj(&mut self) -> Result<ObjId, ErrorCode> {
        id::alloc_obj(&mut self.next_obj)
    }

    /// Bumps the object-model version.
    pub fn bump_version(&mut self) {
        self.version = self.version.wrapping_add(1);
    }

    /// Reverse lookup of an object id.
    pub fn obj(&self, id: ObjId) -> Option<ObjSlot> {
        self.objects.get(&id).copied()
    }

    /// Object kind of an id.
    pub fn obj_kind(&self, id: ObjId) -> Option<ObjKind> {
        self.obj(id).map(|slot| match slot {
            ObjSlot::Element(_) => ObjKind::Element,
            ObjSlot::Line(_) => ObjKind::Line,
            ObjSlot::Prop(_) => ObjKind::Prop,
            ObjSlot::Pin(_) => ObjKind::Pin,
            ObjSlot::Bundle(_) => ObjKind::Bundle,
        })
    }

    /// The id of an element.
    pub fn element_id(&self, handle: Id<Element>) -> Option<ObjId> {
        id::obj_of(&self.elements, handle)
    }

    /// The id of a line.
    pub fn line_id(&self, handle: Id<Line>) -> Option<ObjId> {
        id::obj_of(&self.lines, handle)
    }

    /// The id of a prop.
    pub fn prop_id(&self, handle: Id<Prop>) -> Option<ObjId> {
        id::obj_of(&self.props, handle)
    }

    /// The id of a pin.
    pub fn pin_id(&self, handle: Id<Pin>) -> Option<ObjId> {
        id::obj_of(&self.pins, handle)
    }

    /// The id of a bundle.
    pub fn bundle_id(&self, handle: Id<Bundle>) -> Option<ObjId> {
        id::obj_of(&self.bundles, handle)
    }

    /// Inserts an element and registers its id.
    pub fn insert_element(&mut self, obj: ObjId, element: Element) -> Id<Element> {
        id::insert(&mut self.elements, &mut self.objects, obj, element, ObjSlot::Element)
    }

    /// Inserts a line and registers its id.
    pub fn insert_line(&mut self, obj: ObjId, line: Line) -> Id<Line> {
        id::insert(&mut self.lines, &mut self.objects, obj, line, ObjSlot::Line)
    }

    /// Inserts a prop and registers its id.
    pub fn insert_prop(&mut self, obj: ObjId, prop: Prop) -> Id<Prop> {
        id::insert(&mut self.props, &mut self.objects, obj, prop, ObjSlot::Prop)
    }

    /// Inserts a pin and registers its id.
    pub fn insert_pin(&mut self, obj: ObjId, pin: Pin) -> Id<Pin> {
        id::insert(&mut self.pins, &mut self.objects, obj, pin, ObjSlot::Pin)
    }

    /// Inserts a bundle and registers its id.
    pub fn insert_bundle(&mut self, obj: ObjId, bundle: Bundle) -> Id<Bundle> {
        id::insert(&mut self.bundles, &mut self.objects, obj, bundle, ObjSlot::Bundle)
    }

    /// Removes an element.
    pub fn remove_element(&mut self, handle: Id<Element>) -> Option<Slot<Element>> {
        id::remove(&mut self.elements, &mut self.objects, handle)
    }

    /// Removes a line.
    pub fn remove_line(&mut self, handle: Id<Line>) -> Option<Slot<Line>> {
        id::remove(&mut self.lines, &mut self.objects, handle)
    }

    /// Removes a prop.
    pub fn remove_prop(&mut self, handle: Id<Prop>) -> Option<Slot<Prop>> {
        id::remove(&mut self.props, &mut self.objects, handle)
    }

    /// Removes a pin.
    pub fn remove_pin(&mut self, handle: Id<Pin>) -> Option<Slot<Pin>> {
        id::remove(&mut self.pins, &mut self.objects, handle)
    }

    /// Removes a bundle.
    pub fn remove_bundle(&mut self, handle: Id<Bundle>) -> Option<Slot<Bundle>> {
        id::remove(&mut self.bundles, &mut self.objects, handle)
    }

    /// Element by handle.
    pub fn element(&self, handle: Id<Element>) -> Option<&Element> {
        id::get(&self.elements, handle)
    }

    /// Mutable element by handle.
    pub fn element_mut(&mut self, handle: Id<Element>) -> Option<&mut Element> {
        id::get_mut(&mut self.elements, handle)
    }

    /// Line by handle.
    pub fn line(&self, handle: Id<Line>) -> Option<&Line> {
        id::get(&self.lines, handle)
    }

    /// Mutable line by handle.
    pub fn line_mut(&mut self, handle: Id<Line>) -> Option<&mut Line> {
        id::get_mut(&mut self.lines, handle)
    }

    /// Prop by handle.
    pub fn prop(&self, handle: Id<Prop>) -> Option<&Prop> {
        id::get(&self.props, handle)
    }

    /// Mutable prop by handle.
    pub fn prop_mut(&mut self, handle: Id<Prop>) -> Option<&mut Prop> {
        id::get_mut(&mut self.props, handle)
    }

    /// Pin by handle.
    pub fn pin(&self, handle: Id<Pin>) -> Option<&Pin> {
        id::get(&self.pins, handle)
    }

    /// Mutable pin by handle.
    pub fn pin_mut(&mut self, handle: Id<Pin>) -> Option<&mut Pin> {
        id::get_mut(&mut self.pins, handle)
    }

    /// Bundle by handle.
    pub fn bundle(&self, handle: Id<Bundle>) -> Option<&Bundle> {
        id::get(&self.bundles, handle)
    }

    /// Mutable bundle by handle.
    pub fn bundle_mut(&mut self, handle: Id<Bundle>) -> Option<&mut Bundle> {
        id::get_mut(&mut self.bundles, handle)
    }

    /// Elements in slot order.
    pub fn elements(&self) -> impl Iterator<Item = (Id<Element>, &Element)> + '_ {
        id::iter(&self.elements)
    }

    /// Lines in slot order.
    pub fn lines(&self) -> impl Iterator<Item = (Id<Line>, &Line)> + '_ {
        id::iter(&self.lines)
    }

    /// Props in slot order.
    pub fn props(&self) -> impl Iterator<Item = (Id<Prop>, &Prop)> + '_ {
        id::iter(&self.props)
    }

    /// Pins in slot order.
    pub fn pins(&self) -> impl Iterator<Item = (Id<Pin>, &Pin)> + '_ {
        id::iter(&self.pins)
    }

    /// Bundles in slot order.
    pub fn bundles(&self) -> impl Iterator<Item = (Id<Bundle>, &Bundle)> + '_ {
        id::iter(&self.bundles)
    }

    /// Lines attached to a pin (in slot order).
    pub fn lines_on_pin(&self, pin: Id<Pin>) -> Vec<Id<Line>> {
        self.lines()
            .filter(|(_, line)| line.a == pin || line.b == pin)
            .map(|(handle, _)| handle)
            .collect()
    }

    /// Whether any element or prop footprint overlaps the rectangle, ignoring
    /// `skip`.
    pub fn footprint_overlaps(&self, rect: TileRect, skip: Option<ObjId>) -> bool {
        for (handle, element) in self.elements() {
            if skip == self.element_id(handle) {
                continue;
            }
            if element.placement.map.0.overlaps(&rect) {
                return true;
            }
        }
        for (handle, prop) in self.props() {
            if skip == self.prop_id(handle) {
                continue;
            }
            if prop.placement.0.overlaps(&rect) {
                return true;
            }
        }
        false
    }

    /// Total line length in kilometers.
    pub fn total_line_km(&self) -> f64 {
        self.lines().map(|(_, line)| line.length_km).sum()
    }

    /// Slot counts, for the debug summary.
    pub fn counts(&self) -> (u32, u32, u32, u32, u32) {
        (
            id::occupied(&self.elements),
            id::occupied(&self.lines),
            id::occupied(&self.props),
            id::occupied(&self.pins),
            id::occupied(&self.bundles),
        )
    }
}
