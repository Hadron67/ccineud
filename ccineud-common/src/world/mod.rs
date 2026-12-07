//! SCAFFOLDING ITEM
//!
//! The world object model shared by main and render: the chunked terrain,
//! elements, nets and lines, all owned by slot arenas.
//!
//! The world is pure data plus the small set of structural edits main performs
//! on it. Simulation state (the compiled netlist, the run state, the
//! configuration) lives in `ccineud-main`, not here: this crate must not depend
//! on `ccineud-core`. Main mirrors the electrical part of the world into the
//! core's netlist; render holds a replica of the whole [`Workspace`] and applies
//! [`sync::WorkspaceDeltaUpdate`] messages in order.
//!
//! The map is infinite. Terrain is therefore not one grid but a
//! [`ChunkMap`]: a generator plus the chunks that were edited.
//! Only dirty chunks are kept in memory and written to a document, so a large
//! untouched world costs nothing to store.
//!
//! There are two kinds of objects:
//! * **Elements** are placed, occupy map tiles and never move on their own. They
//!   include electrical devices and buildings; a building is simply an element
//!   with no external ports.
//! * **Lines** are electrical branches. A line connects two element ports and may
//!   pass through element waypoints; it owns no path of its own, its geometry is
//!   derived from the port and waypoint anchors.
//!
//! Nets tie element ports together ideally. A port belongs to at most one net, but
//! any number of lines may attach to the same port.
//!
//! Handles are [`ccineud_util::id::Id`] values over the arenas. They carry no
//! generation: removing an object frees its slot and a later insertion may reuse
//! the index, so an old handle can address a new object. Lifetime bookkeeping is
//! the caller's job.
//!
//! Invariants (checked by [`World::check_invariants`]):
//! * an element's `nets` has exactly one entry per external port of its
//!   definition, and `waypoints_lines` exactly one per waypoint;
//! * a net handle is either vacant or present in the element's `nets`, and the
//!   net lists exactly that terminal back;
//! * every line endpoint addresses an element port of its declared range, and the
//!   two endpoints belong to different elements;
//! * `from_port <= to_port`, and each line waypoint is listed in the referenced
//!   element's `waypoints_lines` slot with the same line and position;
//! * every stored tile state resolves in `regs.tiles`.

pub mod chunk;
pub mod sync;

use std::fmt;

use ccineud_util::id::Id;
use ccineud_util::io::{Encode, Error as CodecError, Read, Write};
use ccineud_util::slab::Slab;
use ccineud_util::str::Str;

use crate::expression::{Symbol, Value};
use crate::math::Transform;
use crate::registry::element::{ElementDef, ElementPort};
use crate::registry::line::LineDef;
use crate::registry::tile::{MapPreset, TileStateId};
use crate::registry::{Registries, RegistryKey};

use chunk::{ChunkMap, TilePos};

/// SCAFFOLDING ITEM
///
/// Reference to one external port of one element.
///
/// This is the identity of a terminal across the world model, edit commands and
/// the protocol: the element handle plus the external port index content assigns.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ElementPortRef {
    /// Element the port belongs to.
    pub element: Id<Element>,
    /// External port index.
    pub port: ElementPort,
}

/// SCAFFOLDING ITEM
///
/// Reference to one waypoint slot of one element.
///
/// `waypoint` is below the element definition's `waypoint_count`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WaypointPortRef {
    /// Element that hosts the waypoint.
    pub element: Id<Element>,
    /// Waypoint index on that element.
    pub waypoint: u32,
}

/// SCAFFOLDING ITEM
///
/// Backreference from an element waypoint slot to the line mounted there.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WaypointNodeRef {
    /// Line mounted on the waypoint.
    pub line: Id<Line>,
    /// Position of this waypoint in the line's `waypoints` list.
    pub waypoint: u32,
}

/// SCAFFOLDING ITEM
///
/// One electrical node of the world: the set of element terminals tied together.
///
/// Nets are the world-level counterpart of the core netlist's nodes. An empty
/// net is legal between edits and is removed by [`World::disconnect`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Net {
    /// Terminals on this net, in insertion order.
    pub terminals: Vec<ElementPortRef>,
    /// Whether the solver should prefer this node as the reference node.
    pub preferred_reference: bool,
}

/// SCAFFOLDING ITEM
///
/// One placed element instance.
///
/// Elements never move on their own; a move is an edit like any other. The
/// transform positions the element in the world (the same placement the map
/// view draws), not the schematic position in the single-line view.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    /// Definition.
    pub proto: RegistryKey<ElementDef>,
    /// Player-visible name; empty means the UI derives one from the definition.
    pub display_name: Box<str>,
    /// Parameter values in definition order.
    pub params: Vec<Value>,
    /// Net of each external port; `None` means "not connected yet".
    pub nets: Vec<Option<Id<Net>>>,
    /// Line mounted on each waypoint; `None` means the waypoint is free.
    pub waypoints_lines: Vec<Option<WaypointNodeRef>>,
    /// Placement in the world.
    pub transform: Transform,
}

/// SCAFFOLDING ITEM
///
/// One drawn line instance.
///
/// The endpoints are normalized so that `from_port <= to_port`; the electrical
/// model is symmetric, so the order only exists to make the stored form unique.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// Definition.
    pub proto: RegistryKey<LineDef>,
    /// Endpoint attached to the first element port.
    pub from_port: ElementPortRef,
    /// Endpoint attached to the second element port.
    pub to_port: ElementPortRef,
    /// Element waypoints the route passes through, in order from `from` to `to`.
    pub waypoints: Vec<WaypointPortRef>,
    /// Parameter values in definition order.
    pub params: Vec<Value>,
}

/// SCAFFOLDING ITEM
///
/// Structural edit failure of the world model.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum WorldError {
    /// The definition key does not belong to the world's registry.
    UnknownProto,
    /// The handle addresses a vacant slot.
    Vacant,
    /// The port index is outside the element's declared ports.
    PortOutOfRange,
    /// The waypoint index is outside the element's declared waypoints.
    WaypointOutOfRange,
    /// The waypoint already carries a line.
    WaypointOccupied,
    /// The element is still referenced by a line or a waypoint.
    ElementInUse,
    /// The terminal is already connected to a net.
    TerminalAlreadyConnected,
    /// The terminal is not connected.
    TerminalNotConnected,
    /// The state id does not belong to the world's tile registry.
    UnknownTile,
    /// An invariant of the world was violated.
    Invariant(&'static str),
}

impl fmt::Display for WorldError {
    /// SCAFFOLDING ITEM
    ///
    /// Human-readable description for diagnostics.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WorldError::UnknownProto => f.write_str("unknown prototype"),
            WorldError::Vacant => f.write_str("handle addresses a vacant slot"),
            WorldError::PortOutOfRange => f.write_str("port index out of range"),
            WorldError::WaypointOutOfRange => f.write_str("waypoint index out of range"),
            WorldError::WaypointOccupied => f.write_str("waypoint already carries a line"),
            WorldError::ElementInUse => f.write_str("element is still referenced by a line"),
            WorldError::TerminalAlreadyConnected => f.write_str("terminal already connected"),
            WorldError::TerminalNotConnected => f.write_str("terminal not connected"),
            WorldError::UnknownTile => f.write_str("tile state is not in the registry"),
            WorldError::Invariant(message) => write!(f, "world invariant violated: {message}"),
        }
    }
}

/// SCAFFOLDING ITEM
///
/// The game world: registries, terrain and the object arenas.
///
/// A world consists of objects on top of the infinite, chunked terrain.
/// Elements are immovable and occupy map tiles; lines connect element ports and
/// may pass through element waypoints.
///
/// Saving writes the terrain source plus the dirty chunks and the object arenas;
/// clean terrain is regenerated on load, so the save size depends on how much of
/// the map was actually edited.
#[derive(Clone, Debug, PartialEq)]
pub struct World {
    /// Content the world was built against.
    pub regs: Registries,
    /// Infinite terrain; only dirty chunks are stored and saved.
    pub terrain: ChunkMap,
    /// Electrical nodes.
    pub nets: Slab<Net>,
    /// Element instances.
    pub elements: Slab<Element>,
    /// Line instances.
    pub lines: Slab<Line>,
}

impl World {
    /// SCAFFOLDING ITEM
    ///
    /// An empty world on top of a registry clone and the terrain of `preset`.
    ///
    /// The terrain starts clean: nothing is materialized until the first tile is
    /// edited. `preset::terrain` must reference states of `regs.tiles`; main
    /// resolves and validates the preset before calling this.
    pub fn new(regs: Registries, preset: &MapPreset) -> World {
        World {
            regs,
            terrain: ChunkMap::new(preset.terrain.clone()),
            nets: Slab::new(),
            elements: Slab::new(),
            lines: Slab::new(),
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Terrain state at one tile of the infinite map.
    pub fn tile(&self, pos: TilePos) -> TileStateId {
        self.terrain.state_at(&self.regs.tiles, pos)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Overwrites one tile of the terrain.
    ///
    /// This is the only terrain edit: it materializes the containing chunk, which
    /// then becomes dirty and is written by the next save. Rejects a state id the
    /// registry does not know.
    pub fn set_tile(&mut self, pos: TilePos, state: TileStateId) -> Result<(), WorldError> {
        let _ = (pos, state);
        todo!("validate the state and materialize the chunk")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Adds an element with the definition's default parameters, no connections
    /// and every waypoint free.
    pub fn add_element(
        &mut self,
        proto: RegistryKey<ElementDef>,
        transform: Transform,
    ) -> Result<Id<Element>, WorldError> {
        let _ = self;
        let _ = proto;
        let _ = transform;
        todo!()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Removes an element and detaches its terminals from every net.
    ///
    /// Order matters: every terminal is detached before the slot is freed, so the
    /// net arena never keeps a dangling handle to this element. Removal is
    /// rejected while a line still attaches to one of its ports or waypoints
    /// ([`WorldError::ElementInUse`] / [`WorldError::WaypointOccupied`]); the
    /// editor removes those lines first.
    pub fn remove_element(&mut self, element: Id<Element>) -> Result<Element, WorldError> {
        let _ = self;
        let _ = element;
        todo!()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Adds a line between two element ports, through the given element
    /// waypoints.
    ///
    /// Contract: both endpoints must address existing elements and ports, the two
    /// endpoints must belong to different elements, every waypoint must be in
    /// range, free and listed at most once, and the stored endpoints are
    /// normalized to `from <= to`. A failed call leaves the world unchanged.
    pub fn add_line(
        &mut self,
        proto: RegistryKey<LineDef>,
        from: ElementPortRef,
        to: ElementPortRef,
        waypoints: Vec<WaypointPortRef>,
        params: Vec<Value>,
    ) -> Result<Id<Line>, WorldError> {
        let _ = self;
        let _ = proto;
        let _ = from;
        let _ = to;
        let _ = waypoints;
        let _ = params;
        todo!()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Removes a line and frees the element waypoints it occupied.
    pub fn remove_line(&mut self, line: Id<Line>) -> Result<Line, WorldError> {
        let _ = line;
        todo!()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Ties two terminals together by merging their nets.
    ///
    /// Contract: the operation is idempotent and order-free; when both terminals
    /// are already on the same net nothing changes, when one is unconnected the
    /// other's net is extended, and when both are connected the smaller net is
    /// merged into the older one (the surviving handle is returned).
    pub fn connect(&mut self, a: ElementPortRef, b: ElementPortRef) -> Result<Id<Net>, WorldError> {
        let _ = (a, b);
        todo!("merge the terminals' nets and update both element slots")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Detaches a terminal from its net. A net that becomes empty is removed.
    pub fn disconnect(&mut self, terminal: ElementPortRef) -> Result<(), WorldError> {
        let _ = self;
        let _ = terminal;
        todo!()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Sets one parameter value of an element; returns the previous value.
    ///
    /// Rejects an undeclared key and a value of the wrong type, leaving the
    /// element unchanged.
    pub fn set_element_param(
        &mut self,
        element: Id<Element>,
        key: Symbol,
        value: Value,
    ) -> Result<Option<Value>, WorldError> {
        let _ = self;
        let _ = element;
        let _ = key;
        let _ = value;
        todo!("set_element_param")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Checks the world invariants; used by document loading and by the
    /// integration harness.
    ///
    /// The walk is non-recursive: every element, net, line and materialized chunk
    /// is visited once from the arenas.
    pub fn check_invariants(&self) -> Result<(), WorldError> {
        let _ = self;
        todo!("walk elements, nets, lines and terrain")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Serializes the world as the document line format.
    ///
    /// The stream starts with the schema version and the content hash; a reader
    /// rejects a document whose content hash differs from its registry before
    /// decoding any object. Then come the terrain (source and dirty chunks only)
    /// and the three arenas in a fixed order. Vacant slots are preserved
    /// (`Slab::entry` / `Slab::from_entries`) so that handles in other parts of the
    /// document keep addressing the same objects.
    pub fn save<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        let _ = (sink, self);
        todo!("write the header, the terrain and the three arenas")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Reads a world written by [`World::save`] against the given registry.
    ///
    /// The header is checked before any object is decoded: a mismatching schema or
    /// content hash is [`CodecError::Malformed`] (or a caller-level error), never a
    /// silently reinterpreted world.
    pub fn load<R: Read + ?Sized>(
        source: &mut R,
        regs: Registries,
    ) -> Result<World, CodecError<R::Err>> {
        let _ = (source, regs);
        todo!("read and verify the header, then rebuild the terrain and arenas")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Checks that an endpoint addresses an existing element and a declared
    /// external port.
    #[allow(dead_code)]
    fn check_port(&self, terminal: ElementPortRef) -> Result<(), WorldError> {
        let _ = terminal;
        todo!("check_port")
    }
}

/// SCAFFOLDING ITEM
///
/// Encodes a world through [`World::save`]. There is deliberately no `Decode`
/// implementation: decoding needs the registry, so callers use [`World::load`].
impl Encode for World {
    /// SCAFFOLDING ITEM
    ///
    /// Delegates to [`World::save`].
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.save(sink)
    }
}

/// SCAFFOLDING ITEM
///
/// Simulation phase of one document, mirrored to render for the tab and the
/// view chrome.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum DocumentStatus {
    /// The document is being loaded; edits are rejected.
    Loading,
    /// Loaded and paused.
    Paused,
    /// Loaded and stepping.
    Running,
    /// Loaded with errors that block simulation (for example an unsolvable
    /// island); the world can still be edited.
    Faulted,
}

/// SCAFFOLDING ITEM
///
/// One open document: its world plus the tab metadata both sides display.
///
/// The content registry inside [`Document::world`] is main's clone of the
/// session registry. It is not part of the workspace wire form: the replica
/// builds its worlds from the registry received in
/// [`crate::proto::ServerToClient::Welcome`].
#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    /// The document's world.
    pub world: World,
    /// Displayed title (file stem, or "untitled N").
    pub title: Str,
    /// File path once the document has been saved or opened.
    pub path: Option<Str>,
    /// Whether there are unsaved edits.
    pub dirty: bool,
    /// Simulation phase shown in the tab.
    pub status: DocumentStatus,
}

/// SCAFFOLDING ITEM
///
/// The workspace shared by main and render: the open documents and the active
/// one.
///
/// Main owns the authoritative instance and mutates it; render keeps a replica
/// and applies the matching [`sync::WorkspaceDeltaUpdate`] stream. Messages name
/// objects by the same [`Id`] slot handles the arenas use, so both copies must
/// keep the same slab layout, including vacant slots and the free list. An
/// update that is lost or applied twice makes a handle silently address another
/// object; that is a bug, and [`Workspace::sync_hash`] exposes it by
/// fingerprinting the whole replica for comparison.
///
/// Invariants:
/// * `opened_doc` is either vacant or addresses an occupied document;
/// * a document's world is built against the session's registry, so all
///   documents share one schema and content hash.
#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    /// Open documents in tab order.
    pub docs: Slab<Document>,
    /// Active document, if any.
    pub opened_doc: Option<Id<Document>>,
}
