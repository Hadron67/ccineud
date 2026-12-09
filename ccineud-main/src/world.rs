//! Main-side authoritative workspace and the world-to-circuit bindings.
//!
//! [`ServerWorkspace`] wraps the shared
//! [`Workspace`] with main's private
//! per-document data [`ServerDocument`]. The shared part of each document is
//! mirrored to render; the runtime never crosses the wire.
//!
//! The bindings in this module are the *only* correspondence between the shared
//! object world and the compiled core netlist. They point from world handles to
//! core handles, never the other way: the core is a derived product, so a core
//! handle is meaningful only together with the bindings of the current
//! compilation. There is deliberately no reverse table; a reverse lookup is done
//! on demand by scanning the one-way map, which keeps the invariant "one source
//! of truth" cheap to hold.
//!
//! ## Element instance structure
//!
//! An element instance is not "one core element". It is a small subgraph:
//! external ports ([`Element::nets`]), element-private internal networks
//! ([`Element::internal_nets`]), the nodes those networks and port groups meet
//! at ([`Element::nodes`]), and the electrical and structural primitives of the
//! definition. [`ElementBinds`] records the core counterpart of every part of
//! that subgraph, in definition order, so a later local update can replace one
//! instance without disturbing its neighbours.
//!
//! ## Tick responsibilities
//!
//! `ServerWorkspace::tick` is the document owner: it applies the previous
//! connection tick's intents, ticks every document (which applies edits, advances
//! simulation and ticks the document's terrain) and encodes the requested saves.
//! `ServerDocument::tick` is the single-document owner and calls
//! `ServerChunkMap::tick` as the sole terrain update point. Neither function
//! calls another member's `tick`; the one-tick delay of the connection intents is
//! documented on those functions.
//!
//! ## Invariants
//!
//! * every open document carries a runtime, and a closed document's runtime is
//!   dropped with it;
//! * `terrain.info()` equals the owning document's shared terrain metadata, and
//!   `circuit` is compiled from that document's shared world;
//! * [`CircuitBindings`] covers exactly the elements, lines and nets of the
//!   shared world that the circuit models: no vacant object has a binding and no
//!   modelled object is missing one;
//! * bindings and circuit are replaced together; a world change never leaves a
//!   half-updated binding, and a failed update keeps the previous runtime and
//!   bindings intact;
//! * a [`DocId`] names the same document on both replicas even though the
//!   concrete runtime differs;
//! * `ids` covers exactly the live objects of `shared.world` and is never saved.

use std::collections::BTreeMap;

use ccineud_common::proto::c2s::WorkspaceCommand;
use ccineud_common::proto::element::{WorldUpdate, WorldUpdateRequest};
use ccineud_common::proto::s2c::{DocumentDelta, ServerToClient};
use ccineud_common::proto::DocumentIds;
use ccineud_common::world::sync::WorkspaceHash;
use ccineud_common::world::{
    DocId, Document, Element, Line, Net, SharedDocumentPart, Workspace, World,
};
use ccineud_core::model::{Element as CoreElement, Node as CoreNode};
use ccineud_core::world::Circuit;
use ccineud_util::id::Id;
use ccineud_util::io::{Decode, Encode};

use crate::chunk::ServerChunkMap;
use crate::chunk_io::ChunkIo;
use crate::clock::{Clock, TickInfo};
use crate::connection::{ClientId, ConnectionManager};
use crate::file_io::{FileIo, FileWrite};
use crate::game::ContentProvider;
use crate::host::{ChunkStoreId, Host};
use crate::sim::SimState;

/// Handle of one line group.
///
/// A line definition elaborates to one or more core branch elements. Multi-pole
/// lines that are wired together share one group and therefore one binding set;
/// a solo line is a group of one. The handle is main-private and is allocated by
/// the assembler while the document is assembled.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LineGroupId(u32);

impl LineGroupId {
    /// Builds a group handle from a raw index.
    pub const fn new(index: u32) -> LineGroupId {
        LineGroupId(index)
    }

    /// Raw group index.
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// Core counterpart of one element instance.
///
/// The vectors are positional and follow the definition, never the arena slot:
/// `prim_element` has one entry per *electrical* primitive (structural
/// primitives such as grounding occupy no slot),
/// [`ccineud_common::registry::element::ElementDef::electrical_primitive_count`]
/// gives its length; `net_node` has one entry per internal network, indexed by
/// [`ccineud_common::registry::element::InternalNet::index`]; `port_node` has one
/// entry per external port; `ground` names the node each structural ground
/// primitive marks. Re-assembling the element must not permute these vectors.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ElementBinds {
    /// Core element of each electrical primitive, in definition order.
    pub prim_element: Vec<Id<CoreElement>>,
    /// Core node of each internal network, indexed by `InternalNet::index`.
    pub net_node: Vec<Id<CoreNode>>,
    /// Core node of each external port group.
    pub port_node: Vec<Id<CoreNode>>,
    /// Core node of each grounding primitive, in definition order.
    pub ground: Vec<Id<CoreNode>>,
}

/// Core counterpart of one line instance.
///
/// A line expands into a branch network; when several lines are part of the same
/// physical group (for example the poles of one circuit), the group owns one set
/// of branch elements and every member line points at it through `group`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineBinds {
    /// Group the line belongs to.
    pub group: LineGroupId,
    /// Core branch elements of the group, in definition order.
    pub branches: Vec<Id<CoreElement>>,
}

/// Correspondence between the shared object world and the compiled circuit.
///
/// The shared world addresses objects by its local arena handles; the core
/// netlist addresses them by [`Id<CoreElement>`] and [`Id<CoreNode>`]. Main owns
/// this map because it builds both from the same
/// [`ccineud_common::world::World`]; render never sees it. A core element without an entry has no world counterpart, which is
/// legal: the compiler and the assembler may add internal helpers.
///
/// The map is rebuilt together with the circuit when the document is assembled,
/// and patched locally when one element, one line or one net changes. Every
/// patch is atomic with respect to the circuit: the two are swapped in as one
/// unit, so no caller can observe a circuit with stale bindings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CircuitBindings {
    /// Bindings of every world element the circuit models.
    pub elements: BTreeMap<Id<Element>, ElementBinds>,
    /// Bindings of every world line the circuit models.
    pub lines: BTreeMap<Id<Line>, LineBinds>,
    /// Core node of every world net.
    ///
    /// A net is one electrical node of the world model; connecting two ports
    /// merges nets, disconnecting splits one. The map follows those operations so
    /// that an exposed internal network always uses the node of the world net it
    /// is attached to.
    pub nets: BTreeMap<Id<Net>, Id<CoreNode>>,
}

/// Main-side extra data of one open document: everything main keeps that is not
/// part of the shared [`ccineud_common::world::SharedDocumentPart`].
///
/// This is the concrete `E` of main's [`ccineud_common::world::Document`], and
/// therefore of the authoritative workspace in [`crate::game::Game`]. It is
/// derived from the document's shared part and never crosses the wire: the
/// authoritative terrain, the compiled circuit and bindings between the two, the
/// simulation run state and the chunk-store key.
///
/// The pending updates and the terrain, circuit and simulation state are written
/// only by [`ServerDocument::apply_update`] and [`ServerDocument::tick`]; the
/// rest of the crate reads them through the accessors.
///
/// Invariants:
/// * `terrain.info()` equals the owning document's `shared.terrain`;
/// * `circuit` is compiled from the owning document's `shared.world`;
/// * `bindings` maps exactly the objects of `shared.world` that the circuit
///   models;
/// * `sim` describes the same document as `shared.status`;
/// * the runtime is rebuilt whenever the shared world is reloaded, never edited
///   independently of it, and a failed rebuild leaves the previous runtime
///   intact.
#[derive(Debug)]
pub struct ServerDocument {
    /// Authoritative terrain of the document.
    terrain: ServerChunkMap,
    /// Compiled simulation circuit.
    circuit: Circuit,
    /// Bindings between the circuit and the world electrical elements.
    bindings: CircuitBindings,
    /// Run state, diagnostics and frame scratch of the document.
    sim: SimState,
    /// Key of the document's chunk store on the host.
    store: ChunkStoreId,
    /// Session-only translation between local slots and wire identities.
    ///
    /// Main is the only allocator; the tables are never saved, sent or compared.
    ids: DocumentIds,
    /// Authoritative updates waiting to be broadcast, in application order.
    pending_updates: Vec<DocumentDelta>,
}

pub struct DocumentStorage {
    pub world: World,
    pub circuit: Circuit,
    pub bindings: CircuitBindings,
}

impl DocumentStorage {
    pub fn from_doc(doc: Document<ServerDocument>) -> Self {
        Self {
            world: doc.shared.world,
            circuit: doc.extra.circuit,
            bindings: doc.extra.bindings,
        }
    }
}

impl Encode for DocumentStorage {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        todo!()
    }
}

impl Decode for DocumentStorage {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        todo!()
    }
}

impl ServerDocument {
    /// Builds the runtime of a freshly inserted document.
    ///
    /// The terrain starts empty (no ticket, no chunk) with the metadata of the
    /// shared part, the circuit is compiled from the shared world, and the
    /// bindings are built by the assembler. The call is atomic: on failure
    /// nothing is returned and the caller must not insert the document.
    pub fn new(
        shared: &SharedDocumentPart,
        store: ChunkStoreId,
    ) -> Result<ServerDocument, WorkspaceError> {
        let _ = (shared, store);
        todo!("build the authoritative terrain, circuit and bindings of the document")
    }

    /// Checks this runtime against the owning document's shared part.
    ///
    /// The check is read-only and non-recursive: it compares the terrain
    /// metadata, verifies that the circuit's shape matches the bindings, and
    /// checks that the binding maps cover exactly the modelled world objects and
    /// that `ids` covers exactly the live world objects.
    pub fn check_invariants(&self, shared: &SharedDocumentPart) -> Result<(), WorkspaceError> {
        let _ = (self, shared);
        todo!("compare terrain metadata, circuit shape and binding coverage")
    }

    /// Applies one authoritative world update to the document.
    ///
    /// This is the **only** place that mutates the shared world of a document on
    /// main. The update names objects by wire identity; it is resolved through
    /// `ids`, never by trusting a slot handle from a peer, and
    /// the shared [`World`], the compiled [`Circuit`] and the
    /// [`CircuitBindings`] are updated together so no observer can see a
    /// half-updated runtime.
    ///
    /// The call is atomic: a rejected update leaves the world, circuit, bindings
    /// and `pending_updates` untouched and returns the error.
    /// On success the accepted update is appended to `pending_updates`; it is
    /// broadcast later by [`crate::world::ServerWorkspace::tick`].
    ///
    /// New-object identities were already allocated by
    /// [`ServerDocument::apply_request`] or by
    /// [`ServerDocument::assign_identities`] when an opened document was
    /// loaded; this function only binds them after the object exists.
    pub fn apply_update(
        doc: &mut Document<Self>,
        update: &WorldUpdate,
    ) -> Result<(), WorkspaceError> {
        let _ = (doc, update);
        todo!(
            "resolve the wire update, apply it to the world, circuit and bindings, then record it"
        )
    }

    /// Applies one client request and records the resulting authoritative
    /// updates.
    ///
    /// Main resolves the existing `ObjId`s, allocates the identities of every
    /// new object, builds the primitive [`WorldUpdate`] sequence (a new element
    /// followed by its name/parameter updates, a complete new line, net merge
    /// steps, and so on), and applies each step through
    /// [`ServerDocument::apply_update`]. A multi-step request is transactional:
    /// a failure leaves the document exactly as before.
    pub fn apply_request(
        doc: &mut Document<Self>,
        request: WorldUpdateRequest,
    ) -> Result<(), WorkspaceError> {
        let _ = (doc, request);
        todo!("validate the request, allocate identities, build the authoritative updates and apply them")
    }

    /// Assigns a fresh identity to every live object of a loaded document.
    ///
    /// Used when a saved document is opened: the file stores only local slots,
    /// so main allocates a new identity set in deterministic element/net/line
    /// order. The tables are runtime-only and are never written back.
    pub fn assign_identities(doc: &mut Document<Self>) {
        let _ = doc;
        todo!("allocate a fresh identity for every live object")
    }

    /// Builds the snapshot update sequence of an open document.
    ///
    /// The sequence starts from an empty replica and reproduces the current
    /// shared world: elements with their names/parameters, empty nets plus their
    /// terminal connections, and complete lines with endpoints, waypoints and
    /// parameters. It is used after `NewDocument` for a new session and after an
    /// opened document is inserted.
    pub fn replay(doc: &Document<Self>) -> Vec<DocumentDelta> {
        let _ = doc;
        todo!("emit the world as an ordered DocumentDelta::World sequence")
    }

    /// Takes the authoritative updates queued since the last call.
    pub fn take_updates(doc: &mut Document<Self>) -> Vec<DocumentDelta> {
        std::mem::take(&mut doc.extra.pending_updates)
    }

    /// Session-only identity tables of this document.
    pub(crate) fn ids(&self) -> &DocumentIds {
        &self.ids
    }

    /// Compiled circuit of this document.
    pub(crate) fn circuit(&self) -> &Circuit {
        &self.circuit
    }

    /// Bindings between the circuit and the shared world.
    pub(crate) fn bindings(&self) -> &CircuitBindings {
        &self.bindings
    }

    /// Simulation state of this document.
    pub(crate) fn sim(&self) -> &SimState {
        &self.sim
    }

    /// Mutable simulation state of this document.
    pub(crate) fn sim_mut(&mut self) -> &mut SimState {
        &mut self.sim
    }

    /// Advances one document by exactly one tick.
    ///
    /// This is the single-document owner. In order, it:
    /// 1. processes the edits already applied by the workspace command pass;
    /// 2. advances the simulation according to `info` and `sim.running`, turns
    ///    core step reports and diagnostics into wire diagnostics and updates the
    ///    shared status;
    /// 3. ticks the document's terrain with
    ///    [`ServerChunkMap::tick`], passing the session table and the chunk
    ///    request table so tickets, I/O and streaming are updated in one place;
    /// 4. queues the outgoing frames and diagnostics on the session outboxes;
    ///    the final `ConnectionManager::tick` sends them.
    ///
    /// The edits of the current connection tick are not visible here: they are
    /// applied by [`crate::world::ServerWorkspace::tick`] before this is called.
    /// The messages queued here are sent in the current tick.
    pub fn tick(
        doc_id: DocId,
        doc: &mut Document<Self>,
        info: &TickInfo,
        conn: &mut ConnectionManager,
        io: &mut ChunkIo,
        host: &mut dyn Host,
    ) -> Result<(), WorkspaceError> {
        let _ = (doc_id, doc, info, conn, io, host);
        todo!("advance simulation, tick terrain and queue outgoing messages")
    }
}

/// Failure of a workspace operation.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum WorkspaceError {
    /// The document identity is unknown.
    Vacant,
    /// The document identity is already occupied.
    Occupied,
    /// The shared part and the main-side runtime describe different documents.
    RuntimeMismatch(&'static str),
    /// An invariant of the workspace was violated.
    Invariant(&'static str),
}

impl core::fmt::Display for WorkspaceError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            WorkspaceError::Vacant => f.write_str("document identity is unknown"),
            WorkspaceError::Occupied => f.write_str("document identity is occupied"),
            WorkspaceError::RuntimeMismatch(message) => {
                write!(
                    f,
                    "document runtime does not match its shared part: {message}"
                )
            }
            WorkspaceError::Invariant(message) => {
                write!(f, "workspace invariant violated: {message}")
            }
        }
    }
}

/// The authoritative workspace held by main.
///
/// The struct is a thin, invariant-preserving wrapper around
/// `Workspace<ServerDocument>`: it is the only place that inserts or removes
/// documents, so it can guarantee that the shared part and the runtime enter and
/// leave together. It also produces the shared projection that is sent to
/// render, the [`WorkspaceHash`] used by tests to detect divergence and the
/// encoded file writes requested by the sessions.
///
/// The workspace is not a per-session value: there is exactly one, and every
/// ready session mirrors it. Per-session state (terrain view, outbox) lives in
/// [`ClientConnection`](crate::connection::ClientConnection) and
/// [`DocPlayState`](crate::connection::DocPlayState).
#[derive(Debug)]
pub struct ServerWorkspace {
    /// The mirrored workspace plus main's per-document runtime.
    ws: Workspace<ServerDocument>,
    /// Encoded document files waiting for the file layer of the same tick.
    file_writes: Vec<FileWrite>,
    /// Next document identity to hand out. Identities are never reused.
    next_doc: u64,
}

impl Default for ServerWorkspace {
    /// An empty workspace: no document and no encoded file.
    fn default() -> ServerWorkspace {
        ServerWorkspace::new()
    }
}

impl ServerWorkspace {
    /// An empty workspace: no document and no encoded file.
    pub fn new() -> ServerWorkspace {
        ServerWorkspace {
            ws: Workspace::new(),
            file_writes: Vec::new(),
            next_doc: 0,
        }
    }

    /// Fingerprint of the shared part, for tests and debug builds.
    ///
    /// This is not sent over the wire and never used to repair a replica.
    pub fn sync_hash(&self) -> WorkspaceHash {
        self.ws.sync_hash()
    }

    /// Applies one command published by the connection layer.
    ///
    /// This is the **only way** a client changes the workspace. Document
    /// creation/removal, world requests, terrain edits and simulation control all
    /// enter here; a world request is forwarded to
    /// [`ServerDocument::apply_request`]. The call is atomic per command: a
    /// rejected value leaves the workspace unchanged.
    ///
    /// `regs` supplies the content registry of a newly created document; an
    /// opened document carries its own.
    pub fn apply_command(
        &mut self,
        client: ClientId,
        command: WorkspaceCommand,
        regs: &mut dyn ContentProvider,
    ) -> Result<(), WorkspaceError> {
        let _ = (self, client, command, regs);
        todo!("apply one workspace command")
    }

    /// Inserts a document and returns its freshly allocated identity.
    ///
    /// The identity is allocated by main and never reused. The document is
    /// appended to the workspace, so the vector order is the tab/creation order.
    pub fn insert_document(
        &mut self,
        document: Document<ServerDocument>,
    ) -> Result<DocId, WorkspaceError> {
        let _ = (self, document);
        todo!("allocate a DocId and append the document")
    }

    /// Removes a document; returns it when it was open.
    pub fn remove_document(&mut self, doc: DocId) -> Option<Document<ServerDocument>> {
        self.ws.remove(doc)
    }

    /// Reads one open document.
    pub(crate) fn document(&self, doc: DocId) -> Option<&Document<ServerDocument>> {
        self.ws.get(doc)
    }

    /// Mutable access to one open document.
    pub(crate) fn document_mut(&mut self, doc: DocId) -> Option<&mut Document<ServerDocument>> {
        self.ws.get_mut(doc)
    }

    /// Builds the complete snapshot a new session needs.
    ///
    /// In workspace order, every open document is introduced with
    /// [`ServerToClient::NewDocument`] followed by its replay updates. A new
    /// session starts from an empty replica, so this is the only way it learns
    /// the current state without a whole-workspace message.
    pub fn snapshot(&self) -> Vec<ServerToClient> {
        let _ = self;
        todo!("emit NewDocument plus the replay stream of every open document")
    }

    /// Advances the whole workspace by one tick.
    ///
    /// This is the document owner and the only place that enumerates documents.
    /// In order, it:
    /// 1. applies the [`FileOutcome`](crate::file_io::FileOutcome)s published by
    ///    the previous [`FileIo::tick`] (insert an opened document, update the tab
    ///    metadata of a saved one, drop a failed one), applies the previous
    ///    connection tick's [`WorkspaceCommand`]s and queues
    ///    `NewDocument`/`CloseDocument` for the sessions;
    /// 2. visits the documents in workspace (tab) order and calls
    ///    [`ServerDocument::tick`];
    /// 3. reads the previous connection tick's `Save` intents, encodes the
    ///    documents after all edits are applied and publishes the bytes in
    ///    [`ServerWorkspace::file_writes`];
    /// 4. before removing a document, sends `TerrainViewReset` to every session
    ///    still looking at it and clears their `DocPlayState`;
    /// 5. on removal, calls [`ChunkIo::discard`] so no late completion or pending
    ///    request survives the map;
    /// 6. drains every document's `pending_updates` and sends `DocumentUpdate`
    ///    values in order.
    ///
    /// The document-level commands and file outcomes are one tick old: they were
    /// published by members that run later in the same tick. The messages queued
    /// here are sent by the final [`ConnectionManager::tick`] of this tick.
    pub fn tick(
        &mut self,
        clock: &Clock,
        conn: &mut ConnectionManager,
        io: &mut ChunkIo,
        file_io: &mut FileIo,
        regs: &mut dyn ContentProvider,
        host: &mut dyn Host,
    ) {
        let _ = (self, clock, conn, io, file_io, regs, host);
        todo!("apply file outcomes and commands, tick documents, encode saves, broadcast updates and remove closed documents")
    }
}
