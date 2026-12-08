//! The world object model shared by main and render: elements, nets and lines,
//! all owned by slot arenas.
//!
//! The world is pure data plus the small set of structural edits main performs
//! on it. Simulation state (the compiled netlist, the run state, the
//! configuration) lives in `ccineud-main`, not here: this crate must not depend
//! on `ccineud-core`. Main mirrors the electrical part of the world into the
//! core's netlist; both sides exchange [`sync::WorkspaceDeltaUpdate`] values:
//! main applies validated client proposals and broadcasts authoritative changes,
//! while render applies the authoritative stream in order. The workspace is
//! generic over the per-side extra data of a document ([`Document::extra`]);
//! only the shared part travels between the two sides.
//!
//! Terrain is *not* part of this object graph. The map is infinite, so terrain
//! is stored separately as [`terrain::ServerChunkMap`] on main and as
//! [`terrain::ClientChunkMap`] on render; only the latter is a per-camera window.
//! The objects in this module are mirrored in full on both sides, which is why
//! slot handles remain meaningful in commands, selections and frames.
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
//! * an element's `internal_nets` has exactly one entry per internal network the
//!   definition declares ([`ElementDef::internal_net_count`]), and every entry
//!   names an existing element-private node;
//! * each internal network belongs to exactly one node, and every external port
//!   group maps to a single node shared by all of its internal networks;
//! * a net handle is either vacant or present in the element's `nets`, and the
//!   net lists exactly that terminal back;
//! * every line endpoint addresses an element port of its declared range, and the
//!   two endpoints belong to different elements;
//! * `from_port <= to_port`, and each line waypoint is listed in the referenced
//!   element's `waypoints_lines` slot with the same line and position.

pub mod chunk;
pub mod sync;
pub mod terrain;

use std::fmt;

use ccineud_util::id::Id;
use ccineud_util::io::{Encode, Error as CodecError, Read, Write};
use ccineud_util::slab::Slab;
use ccineud_util::str::Str;

use crate::expression::{Symbol, Value};
use crate::math::Transform;
use crate::registry::element::{ElementDef, ElementPort, InternalNet};
use crate::registry::line::LineDef;
use crate::registry::{Registries, RegistryKey};

use terrain::TerrainInfo;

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

/// Backreference from an element waypoint slot to the line mounted there.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WaypointNodeRef {
    /// Line mounted on the waypoint.
    pub line: Id<Line>,
    /// Position of this waypoint in the line's `waypoints` list.
    pub waypoint: u32,
}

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

/// Handle of one element-private electrical node.
///
/// The handle addresses a slot of [`Element::nodes`] and carries no generation:
/// nodes live exactly as long as the element instance and are rebuilt together
/// with it. Two internal networks share a node exactly when their handles are
/// equal.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ElementNodeId(u16);

impl ElementNodeId {
    /// Builds a node handle from a raw slot index.
    #[inline]
    pub const fn new(index: u16) -> ElementNodeId {
        ElementNodeId(index)
    }

    /// Raw slot index into [`Element::nodes`].
    #[inline]
    pub const fn index(self) -> u16 {
        self.0
    }
}

/// One electrical node private to an element instance.
///
/// The definition separates *internal networks* (its own equipotential points)
/// from *external ports* (terminal groups). An instance collapses the internal
/// networks of every port group and of every short made by a primitive into
/// nodes; a node may be exposed by one or more ports or stay internal. Core
/// nodes are not stored here: their handles live in main's bindings, so the
/// shared world model stays independent of the simulation.
///
/// A node exists exactly as long as its element and is not shared with another
/// element instance.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ElementNode {
    /// Whether a structural ground primitive of the definition marks this node
    /// as the preferred solver reference. Like the world-level
    /// [`Net::preferred_reference`] this is a preference, not a denial.
    pub preferred_reference: bool,
}

/// Instance slot of one internal network declared by an element definition.
///
/// The slot is indexed by [`InternalNet`] in definition order, so
/// `internal_nets[net.index()]` names the node that network belongs to. Slots
/// are kept even for internal networks no primitive or port references, which
/// keeps the definition index and the instance index aligned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElementInternalNet {
    /// Definition index this slot instantiates.
    pub net: InternalNet,
    /// Node the internal network belongs to.
    pub node: ElementNodeId,
}

/// One placed element instance.
///
/// Elements never move on their own; a move is an edit like any other. The
/// transform positions the element in the world (the same placement the map
/// view draws), not the schematic position in the single-line view.
///
/// The instance carries the element's private electrical structure: one
/// [`ElementInternalNet`] per internal network declared by the definition and
/// the nodes those networks belong to. Internal networks of one port group
/// share that port's node; an internal network only used inside the device gets
/// a node of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    /// Definition.
    pub proto: RegistryKey<ElementDef>,
    /// Player-visible name; empty means the UI derives one from the definition.
    pub display_name: Box<str>,
    /// Parameter values in definition order.
    pub params: Vec<Value>,
    /// Internal network instances, indexed by [`InternalNet::index`].
    pub internal_nets: Vec<ElementInternalNet>,
    /// Element-private nodes, addressed by [`ElementNodeId`].
    pub nodes: Vec<ElementNode>,
    /// Net of each external port; `None` means "not connected yet".
    pub nets: Vec<Option<Id<Net>>>,
    /// Line mounted on each waypoint; `None` means the waypoint is free.
    pub waypoints_lines: Vec<Option<WaypointNodeRef>>,
    /// Placement in the world.
    pub transform: Transform,
}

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
    /// An invariant of the world was violated.
    Invariant(&'static str),
}

impl fmt::Display for WorldError {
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
            WorldError::Invariant(message) => write!(f, "world invariant violated: {message}"),
        }
    }
}

/// The electrical world: registries and the object arenas.
///
/// Terrain is deliberately not part of this type. The infinite map is stored as
/// [`terrain::ServerChunkMap`] on main and streamed to render as a
/// [`terrain::ClientChunkMap`]; the world here is mirrored in full on both sides,
/// so slot handles stay valid across commands, selections and frames.
///
/// Elements are immovable and occupy map tiles; lines connect element ports and
/// may pass through element waypoints.
///
/// Saving writes the object arenas only; the document file adds the terrain.
#[derive(Clone, Debug, PartialEq)]
pub struct World {
    /// Content the world was built against.
    pub regs: Registries,
    /// Electrical nodes.
    pub nets: Slab<Net>,
    /// Element instances.
    pub elements: Slab<Element>,
    /// Line instances.
    pub lines: Slab<Line>,
}

impl World {
    /// An empty object world on top of a registry clone.
    ///
    /// The terrain is created separately from the document's map preset, so a
    /// world can be built before its terrain is loaded.
    pub fn new(regs: Registries) -> World {
        World {
            regs,
            nets: Slab::new(),
            elements: Slab::new(),
            lines: Slab::new(),
        }
    }

    /// Adds an element with the definition's default parameters, no connections
    /// and every waypoint free.
    ///
    /// The instance's internal networks and nodes are instantiated from the
    /// definition: one [`ElementInternalNet`] per declared internal network,
    /// nodes merged across every port group, and a private node for each network
    /// that no port exposes. The element starts with no external connection, so
    /// its ports still use their private port nodes; attaching it to a net is
    /// [`World::connect`]'s job.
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

    /// Removes a line and frees the element waypoints it occupied.
    pub fn remove_line(&mut self, line: Id<Line>) -> Result<Line, WorldError> {
        let _ = line;
        todo!()
    }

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

    /// Detaches a terminal from its net. A net that becomes empty is removed.
    pub fn disconnect(&mut self, terminal: ElementPortRef) -> Result<(), WorldError> {
        let _ = self;
        let _ = terminal;
        todo!()
    }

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

    /// Checks the object invariants; used by document loading and by the
    /// integration harness.
    ///
    /// The walk is non-recursive: every element, net and line is visited once from
    /// the arenas. For each element it also checks that the internal network
    /// slots and nodes line up with the definition and that each external port
    /// group resolves to one node. Terrain is checked separately by
    /// [`terrain::ServerChunkMap`].
    pub fn check_invariants(&self) -> Result<(), WorldError> {
        let _ = self;
        todo!("walk elements, nets and lines")
    }

    /// Serializes the object arenas.
    ///
    /// This writes only the three arenas in a fixed order; the document file adds
    /// the content header and the loaded terrain (see
    /// [`terrain::ServerChunkMap::save`]).
    /// Element instances are written whole, including their internal networks
    /// and element-private nodes, so an opened document reproduces the same
    /// internal topology without recomputing it.
    /// Vacant slots are preserved (`Slab::entry` / `Slab::from_entries`) so that
    /// handles in other parts of the document keep addressing the same objects.
    pub fn save<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        let _ = (sink, self);
        todo!("write the three arenas")
    }

    /// Reads object arenas written by [`World::save`] against the given registry.
    ///
    /// The content header is checked by the document loader before this is
    /// called; a mismatching schema or content hash is rejected there, never a
    /// silently reinterpreted world.
    pub fn load<R: Read + ?Sized>(
        source: &mut R,
        regs: Registries,
    ) -> Result<World, CodecError<R::Err>> {
        let _ = (source, regs);
        todo!("read the three arenas")
    }

    /// Checks that an endpoint addresses an existing element and a declared
    /// external port.
    #[allow(dead_code)]
    fn check_port(&self, terminal: ElementPortRef) -> Result<(), WorldError> {
        let _ = terminal;
        todo!("check_port")
    }
}

/// Encodes a world through [`World::save`]. There is deliberately no `Decode`
/// implementation: decoding needs the registry, so callers use [`World::load`].
impl Encode for World {
    /// Delegates to [`World::save`].
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.save(sink)
    }
}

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

/// The part of a document that both sides hold identically: its electrical
/// object world, terrain metadata and the tab metadata both sides display.
///
/// This is the only part of a document that crosses the workspace wire form. It
/// is stored as [`Document::shared`]; each side adds its own private
/// [`Document::extra`] on top and never sends it.
///
/// The content registry inside [`SharedDocumentPart::world`] is main's clone of
/// the session registry. It is not part of the workspace wire form: the replica
/// builds its worlds from the registry received in
/// [`crate::proto::ServerToClient::Welcome`].
///
/// [`SharedDocumentPart::terrain`] is only metadata: the authoritative chunk map
/// lives in main's [`terrain::ServerChunkMap`] (inside main's document extra),
/// and render keeps a [`terrain::ClientChunkMap`] for the active document (its
/// document extra). The workspace stream therefore never carries chunk cells.
#[derive(Clone, Debug, PartialEq)]
pub struct SharedDocumentPart {
    /// The document's electrical object world.
    pub world: World,
    /// Terrain generator and tile scale, used to build the terrain stores.
    pub terrain: TerrainInfo,
    /// Displayed title (file stem, or "untitled N").
    pub title: Str,
    /// File path once the document has been saved or opened.
    pub path: Option<Str>,
    /// Whether there are unsaved edits.
    pub dirty: bool,
    /// Simulation phase shown in the tab.
    pub status: DocumentStatus,
}

/// One open document as held by one replica: the [`SharedDocumentPart`] both
/// sides keep equal, plus the per-side `extra` data that never crosses the wire.
///
/// Main's extra holds everything render neither needs nor may see: the
/// authoritative terrain (generator, loading tickets and the loaded chunk
/// window), the compiled circuit and the bindings between circuit elements and
/// world electrical elements. Render's extra holds the
/// [`terrain::ClientChunkMap`] of the document.
///
/// The extra data is derived from the shared part when the document is inserted
/// or when the shared world changes; it is replica-private state and must never
/// be edited from the peer. Nothing in the wire form mentions `E`, so both sides
/// may use different concrete types for the same document slot.
///
/// Invariants:
/// * `extra` stays consistent with `shared`: main's terrain metadata equals
///   `shared.terrain` and its circuit is compiled from `shared.world`; render's
///   client chunk map is built from `shared.terrain`;
/// * a [`DocId`] addresses the same document slot on both sides even though the
///   concrete `E` differs.
#[derive(Clone, Debug, PartialEq)]
pub struct Document<E> {
    /// The part of the document mirrored between main and render.
    pub shared: SharedDocumentPart,
    /// Replica-private data derived from `shared`; never part of the wire form.
    pub extra: E,
}

/// Handle of one document in a [`Workspace`]: its slot index in
/// [`Workspace::docs`].
///
/// [`Document`] is generic over the per-side extra data, so there is no single
/// [`Id`] instantiating "a document". `DocId` is that identity instead: it
/// names the document slot, which both replicas keep identical, and it is what
/// commands, frames and the delta stream carry.
///
/// Like [`Id`] it carries no generation: closing a document vacates its slot
/// and a later document may reuse the index, so a stale `DocId` can silently
/// address a new document. Lifetime bookkeeping is the caller's job.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocId(u32);

impl DocId {
    /// Builds a document handle from a raw slot index.
    #[inline]
    pub const fn new(index: u32) -> DocId {
        DocId(index)
    }

    /// Raw slot index into [`Workspace::docs`].
    #[inline]
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// The workspace shared by main and render: the open documents and the active
/// one.
///
/// The workspace is generic over `E`, the per-document extra data each side
/// keeps privately (see [`Document`]). Only [`Document::shared`] is mirrored:
/// main owns the authoritative instance, applies validated client proposals and
/// broadcasts the accepted changes; render keeps a replica and applies the
/// authoritative [`sync::WorkspaceDeltaUpdate`] stream. Messages name documents
/// by [`DocId`] and objects by the same [`Id`] slot handles the arenas use, so
/// both copies must keep the same slab layout, including vacant slots and the
/// free list. An update that is lost or applied twice makes a handle silently
/// address another object; that is a bug, and [`Workspace::sync_hash`] exposes
/// it by fingerprinting the shared replica for comparison.
///
/// Terrain is not part of the shared workspace. The infinite map is streamed
/// separately by [`crate::proto::ServerToClient::TerrainChunks`]; only the
/// document's [`TerrainInfo`] travels here. Consequently `sync_hash` covers
/// documents, object arenas and terrain metadata, never chunk cells.
///
/// Invariants:
/// * `opened_doc` is either vacant or addresses an occupied document;
/// * a document's world is built against the session's registry, so all
///   documents share one schema and content hash;
/// * `docs` has the same slot layout on both sides and every document's
///   `shared` part is equal on both sides; `extra` is not compared;
/// * every live document has a matching authoritative terrain on main and may
///   have at most one loaded client chunk map on render.
#[derive(Clone, Debug, PartialEq)]
pub struct Workspace<E> {
    /// Open documents in tab order.
    pub docs: Slab<Document<E>>,
    /// Active document, if any.
    pub opened_doc: Option<DocId>,
}

/// The wire form of a whole [`Workspace`]: every document's
/// [`SharedDocumentPart`] with the per-side extra data erased.
///
/// Used wherever a workspace must cross the boundary or be compared between the
/// two sides. A receiver rebuilds its own typed workspace by pairing each shared
/// part with extra data derived from it (see [`Document`]).
pub type SharedWorkspace = Workspace<()>;
