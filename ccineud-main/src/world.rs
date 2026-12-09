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
//! * every occupied document slot of the workspace carries a runtime, and a
//!   vacant slot carries none;
//! * `terrain.info()` equals the owning document's shared terrain metadata, and
//!   `circuit` is compiled from that document's shared world;
//! * [`CircuitBindings`] covers exactly the elements, lines and nets of the
//!   shared world that the circuit models: no vacant object has a binding and no
//!   modelled object is missing one;
//! * bindings and circuit are replaced together; a world change never leaves a
//!   half-updated binding, and a failed update keeps the previous runtime and
//!   bindings intact;
//! * a [`DocId`] addresses the same document slot on both replicas even though
//!   the concrete runtime differs.

use std::collections::BTreeMap;

use ccineud_common::world::sync::{WorkspaceDeltaUpdate, WorkspaceHash, WorldDeltaUpdate};
use ccineud_common::world::{
    DocId, Document, Element, Line, Net, SharedDocumentPart, SharedWorkspace, Workspace, World,
};
use ccineud_core::model::{Element as CoreElement, Node as CoreNode};
use ccineud_core::world::Circuit;
use ccineud_util::id::Id;
use ccineud_util::io::{Decode, Encode};
use ccineud_util::slab::Slab;

use crate::chunk::ServerChunkMap;
use crate::chunk_io::ChunkIo;
use crate::clock::{Clock, TickInfo};
use crate::connection::ConnectionManager;
use crate::content::Content;
use crate::file_io::{FileIo, FileWrite};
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
/// The shared world addresses objects by its own slot handles; the core netlist
/// addresses them by [`Id<CoreElement>`] and [`Id<CoreNode>`]. Main owns this
/// map because it builds both from the same
/// [`ccineud_common::world::World`]; render never
/// sees it. A core element without an entry has no world counterpart, which is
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
/// only by [`ServerDocument::tick`] and [`ServerDocument::handle_update`]; the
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
    /// Authoritative world updates waiting to be broadcast.
    pending_updates: Vec<WorldDeltaUpdate>,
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

    /// Authoritative terrain of the document.
    pub fn terrain(&self) -> &ServerChunkMap {
        &self.terrain
    }

    /// Mutable terrain, used by the document tick's terrain phase.
    pub fn terrain_mut(&mut self) -> &mut ServerChunkMap {
        &mut self.terrain
    }

    /// Key of the document's chunk store.
    pub fn store(&self) -> &ChunkStoreId {
        &self.store
    }

    /// Compiled circuit of the document.
    pub fn circuit(&self) -> &Circuit {
        &self.circuit
    }

    /// Simulation run state of the document.
    pub fn sim(&self) -> &SimState {
        &self.sim
    }

    /// Mutable simulation state, used by the document tick's simulation phase.
    pub fn sim_mut(&mut self) -> &mut SimState {
        &mut self.sim
    }

    /// Checks this runtime against the owning document's shared part.
    ///
    /// The check is read-only and non-recursive: it compares the terrain
    /// metadata, verifies that the circuit's shape matches the bindings, and
    /// checks that the binding maps cover exactly the modelled world objects.
    pub fn check_invariants(&self, shared: &SharedDocumentPart) -> Result<(), WorkspaceError> {
        let _ = (self, shared);
        todo!("compare terrain metadata, circuit shape and binding coverage")
    }

    /// Handles one world update.
    ///
    /// This is the **only way** to update the document, so that every update to
    /// the document can be intercepted and recorded in
    /// [`ServerDocument::pending_updates`], and to be sent to clients later.
    ///
    /// When updating the world, update [`ServerDocument::circuit`] and the
    /// bindings accordingly. The call is atomic: a rejected update leaves the
    /// world, circuit and bindings untouched and returns the error.
    pub fn handle_update(
        doc: &mut Document<Self>,
        delta: WorldDeltaUpdate,
    ) -> Result<(), WorkspaceError> {
        doc.extra.pending_updates.push(delta);
        todo!()
    }

    /// Advances one document by exactly one tick.
    ///
    /// This is the single-document owner. In order, it:
    /// 1. applies the edit proposals published by the previous
    ///    [`ConnectionManager::tick`], through [`ServerDocument::handle_update`];
    /// 2. advances the simulation according to `info` and `sim.running`, turns
    ///    core step reports and diagnostics into wire diagnostics and updates the
    ///    shared status;
    /// 3. ticks the document's terrain with
    ///    [`ServerChunkMap::tick`], passing the session table and the chunk
    ///    request table so tickets, I/O and streaming are updated in one place;
    /// 4. queues the outgoing world deltas, frames and diagnostics on the
    ///    session outboxes; the final `ConnectionManager::tick` sends them.
    ///
    /// The edits of the current connection tick are not visible here: they are
    /// applied on the next tick, after `connections` has published them. The
    /// messages queued here are sent in the current tick.
    pub fn tick(
        doc_id: DocId,
        doc: &mut Document<Self>,
        info: &TickInfo,
        content: &Content,
        conn: &mut ConnectionManager,
        io: &mut ChunkIo,
        host: &mut dyn Host,
    ) -> Result<(), WorkspaceError> {
        let _ = (doc_id, doc, info, content, conn, io, host);
        todo!("apply edits, advance simulation, tick terrain and queue outgoing messages")
    }
}

/// Failure of a workspace operation.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum WorkspaceError {
    /// The document slot is vacant.
    Vacant,
    /// The document slot is already occupied.
    Occupied,
    /// Every document slot is in use.
    Full,
    /// The shared part and the main-side runtime describe different documents.
    RuntimeMismatch(&'static str),
    /// An invariant of the workspace was violated.
    Invariant(&'static str),
}

impl core::fmt::Display for WorkspaceError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            WorkspaceError::Vacant => f.write_str("document slot is vacant"),
            WorkspaceError::Occupied => f.write_str("document slot is occupied"),
            WorkspaceError::Full => f.write_str("no free document slot"),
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
            ws: Workspace { docs: Slab::new() },
            file_writes: Vec::new(),
        }
    }

    /// Identifies the document slot of a document that exists.
    pub fn get(&self, doc: DocId) -> Option<&Document<ServerDocument>> {
        self.ws.docs.get(doc.index())
    }

    /// Mutable access to one document, for invariant checks and tests.
    pub fn get_mut(&mut self, doc: DocId) -> Option<&mut Document<ServerDocument>> {
        self.ws.docs.get_mut(doc.index())
    }

    /// Iterates over the open documents in ascending `DocId` order.
    ///
    /// The order is the deterministic document order of every tick and every
    /// broadcast.
    pub fn iter_mut(
        &mut self,
    ) -> impl Iterator<Item = (DocId, &mut Document<ServerDocument>)> + '_ {
        self.ws
            .docs
            .iter_mut()
            .map(|(index, doc)| (DocId::new(index), doc))
    }

    /// Whether no document is open.
    ///
    /// Content reloads are only accepted in this state.
    pub fn is_empty(&self) -> bool {
        self.ws.docs.is_empty()
    }

    /// Inserts a document into an explicit slot.
    ///
    /// The slot must be vacant; inserting at the slot named by the update keeps
    /// the handle space of both replicas aligned. The runtime must already match
    /// the shared part; the caller built it with [`ServerDocument::new`].
    pub fn insert(
        &mut self,
        doc: DocId,
        document: Document<ServerDocument>,
    ) -> Result<(), WorkspaceError> {
        let _ = (self, doc, document);
        todo!("insert the document at its explicit slot")
    }

    /// Removes a document from its slot.
    ///
    /// The caller must have stopped the simulation, published the terrain view
    /// reset and discarded the document's chunk requests before removing it.
    pub fn remove(&mut self, doc: DocId) -> Result<Document<ServerDocument>, WorkspaceError> {
        let _ = (self, doc);
        todo!("remove the document at its slot")
    }

    /// Fingerprint of the shared part, for tests and debug builds.
    ///
    /// This is not sent over the wire and never used to repair a replica.
    pub fn sync_hash(&self) -> WorkspaceHash {
        self.ws.sync_hash()
    }

    /// Projects every document's shared part into a wire workspace.
    ///
    /// Used by the handshake and by a whole-workspace resend; the per-document
    /// runtime is erased. Vacant slots are preserved so that handles keep their
    /// meaning.
    pub fn shared(&self) -> SharedWorkspace {
        let _ = self;
        todo!("project every shared document part into a wire workspace")
    }

    /// Encoded document files produced by the current tick.
    ///
    /// [`FileIo::tick`] submits them after this tick's workspace tick, so the
    /// bytes include every edit applied in this tick.
    pub fn file_writes(&self) -> &[FileWrite] {
        &self.file_writes
    }

    /// Handles one workspace-level update.
    ///
    /// This is the **only way** to update the workspace. Document insertion and
    /// removal, tab metadata, status and world edits all enter here; a world edit
    /// is forwarded to the owning [`ServerDocument::handle_update`]. The call is
    /// atomic per update: a rejected value leaves the workspace unchanged.
    pub fn handle_update(&mut self, delta: WorkspaceDeltaUpdate) -> Result<(), WorkspaceError> {
        let _ = (self, delta);
        todo!("apply a workspace-level update")
    }

    /// Advances the whole workspace by one tick.
    ///
    /// This is the document owner and the only place that enumerates documents.
    /// In order, it:
    /// 1. applies the [`FileOutcome`](crate::file_io::FileOutcome)s published by
    ///    the previous [`FileIo::tick`] (insert an opened document, update the tab
    ///    metadata of a saved one, drop a failed one), applies the previous
    ///    connection tick's document-level intents and queues
    ///    `DocumentInserted`/`DocumentRemoved` for the sessions;
    /// 2. visits the documents in ascending `DocId` order and calls
    ///    [`ServerDocument::tick`];
    /// 3. reads the previous connection tick's `Save` intents, encodes the
    ///    documents after all edits are applied and publishes the bytes in
    ///    [`ServerWorkspace::file_writes`];
    /// 4. before removing a document, sends `TerrainViewReset` to every session
    ///    still looking at it and clears their `DocPlayState`;
    /// 5. on removal, calls [`ChunkIo::discard`] so no late completion or pending
    ///    request survives the map.
    ///
    /// The document-level intents and file outcomes are one tick old: they were
    /// published by members that run later in the same tick. The messages queued
    /// here are sent by the final [`ConnectionManager::tick`] of this tick.
    pub fn tick(
        &mut self,
        clock: &Clock,
        content: &Content,
        conn: &mut ConnectionManager,
        io: &mut ChunkIo,
        file_io: &mut FileIo,
        host: &mut dyn Host,
    ) {
        let _ = (self, clock, content, conn, io, file_io, host);
        todo!("apply file outcomes and intents, tick documents, encode saves and remove closed documents")
    }
}
