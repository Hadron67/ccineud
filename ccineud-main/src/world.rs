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
//! connection tick's intents, ticks every document (which applies edits and
//! advances simulation) and encodes the requested saves.
//! `ServerDocument::tick` is the single-document owner; there is no separate
//! simulation module. Terrain and the mirrored simulation state have no tick of
//! their own, because they are ordinary data inside the shared world. Neither
//! function calls another member's `tick`; the one-tick delay of the connection
//! intents is documented on those functions.
//!
//! The circuit is built by module-local free functions ([`build_runtime`] and
//! the incremental patch helpers), not by an assembler type. A validated update
//! is applied to the shared world first and then mirrored into the circuit and
//! the bindings in the same call; a core commit failure faults the document
//! instead of rolling the world back.
//!
//! ## Invariants
//!
//! * every open document carries a runtime, and a closed document's runtime is
//!   dropped with it;
//! * `circuit` is compiled from that document's shared world; terrain and the
//!   mirrored simulation state are exactly `shared.world.terrain` and
//!   `shared.world.sim`;
//! * the world is the sole authority of its registries (`shared.world.regs()`);
//!   main keeps no second copy and never replaces them;
//! * [`CircuitBindings`] covers exactly the elements, lines and nets of the
//!   shared world that the circuit models: no vacant object has a binding and no
//!   modelled object is missing one; several ports or nets may share one core
//!   node;
//! * bindings and circuit are patched together; a rejected update leaves both
//!   untouched, while a core commit failure keeps the world and the netlist in
//!   step and faults the document;
//! * a [`DocId`] names the same document on both replicas even though the
//!   concrete runtime differs;
//! * `ids` covers exactly the live objects of `shared.world` and is never saved.

use std::collections::BTreeMap;

use ccineud_common::proto::c2s::{SimCommand, WorkspaceCommand};
use ccineud_common::proto::element::{WorldUpdate, WorldUpdateRequest};
use ccineud_common::proto::s2c::{DiagnosticWire, DocumentDelta, Frame, ServerToClient, Severity};
use ccineud_common::proto::{CreatedObject, DocumentIds};
use ccineud_common::world::terrain::TerrainError;
use ccineud_common::world::{
    DocId, Document, Element, Line, Net, SharedDocumentPart, Workspace, World,
};
use ccineud_core::diag::{Diagnostics, Severity as CoreSeverity};
use ccineud_core::model::{Element as CoreElement, Node as CoreNode};
use ccineud_core::world::Circuit;
use ccineud_util::id::Id;
use ccineud_util::io::{Decode, Encode};
use ccineud_util::str::Str;

use crate::clock::{Clock, TickInfo};
use crate::connection::ConnectionManager;
use crate::file_io::{FileIo, FileWrite};
use crate::content::ContentPack;
use crate::settings::Settings;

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
/// A line expands into its own branch elements. Multi-conductor lines are
/// separate [`Line`] objects; there is no group handle shared between them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineBinds {
    /// Core branch elements of the line, in definition order.
    pub branches: Vec<Id<CoreElement>>,
}

/// Correspondence between the shared object world and the compiled circuit.
///
/// The shared world addresses objects by its local arena handles; the core
/// netlist addresses them by [`Id<CoreElement>`] and [`Id<CoreNode>`]. Main owns
/// this map because it builds both from the same
/// [`ccineud_common::world::World`]; render never sees it. A core element without an entry has no world counterpart, which is
/// legal: the compiler and the runtime builder may add internal helpers.
///
/// The map is built together with the circuit when the document is inserted,
/// and patched locally by the assembly functions when one element, one line or
/// one net changes. A patch and the circuit edit it belongs to are applied in
/// the same call, so no caller observes a circuit with stale bindings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CircuitBindings {
    /// Bindings of every world element the circuit models.
    pub elements: BTreeMap<Id<Element>, ElementBinds>,
    /// Bindings of every world line the circuit models.
    pub lines: BTreeMap<Id<Line>, LineBinds>,
    /// Core node of every world net.
    ///
    /// A net is one electrical node of the world model; connecting two ports
    /// merges nets, disconnecting splits one. Several world nets may map to the
    /// same core node when an element internally shorts its ports: the values of
    /// this map are allowed to repeat. Ports that share an `ElementNode` also
    /// share the same `Id<CoreNode>` in `ElementBinds::port_node`.
    pub nets: BTreeMap<Id<Net>, Id<CoreNode>>,
}

/// Main-side extra data of one open document: everything main keeps that is not
/// part of the shared [`ccineud_common::world::SharedDocumentPart`].
///
/// This is the concrete `E` of main's [`ccineud_common::world::Document`], and
/// therefore of the authoritative workspace in [`crate::game::Game`]. It is
/// derived from the document's shared part and never crosses the wire: the
/// compiled circuit and bindings between the two, main-only simulation scratch
/// and the session-only identity tables. Terrain and the mirrored simulation
/// state are not here: they are `shared.world.terrain` and `shared.world.sim`.
///
/// The pending updates and the circuit state are written only by
/// [`ServerDocument::apply_update`], [`ServerDocument::apply_sim_command`] and
/// [`ServerDocument::tick`]; the rest of the crate reads them through the
/// accessors.
///
/// Invariants:
/// * `circuit` is compiled from the owning document's `shared.world`;
/// * `bindings` maps exactly the objects of `shared.world` that the circuit
///   models;
/// * `diagnostics` and `last_frame` are transient and never saved;
/// * the runtime is rebuilt whenever the shared world is reloaded, never edited
///   independently of it.
#[derive(Debug)]
pub struct ServerDocument {
    /// Compiled simulation circuit.
    circuit: Circuit,
    /// Bindings between the circuit and the world electrical elements.
    bindings: CircuitBindings,
    /// Main-only settings of this document, initialised from the game settings.
    settings: Settings,
    /// Steps requested while paused; consumed by the next document tick.
    pending_steps: u32,
    /// Simulation time requested by running ticks but not yet stepped.
    pending_sim_time: f64,
    /// Last diagnostics of the document, most severe first.
    diagnostics: Vec<DiagnosticWire>,
    /// Last frame produced by the document, already sent or not.
    last_frame: Option<Frame>,
    /// Step size of the last accepted step, for the next frame.
    last_step_dt: f64,
    /// Session-only translation between local slots and wire identities.
    ///
    /// Main is the only allocator; the tables are never saved, sent or compared.
    ids: DocumentIds,
    /// Authoritative updates waiting to be broadcast, in application order.
    pending_updates: Vec<DocumentDelta>,
}

/// Encoded form of one saved document.
///
/// The world carries its own registries, terrain, simulation state and object
/// arenas, so the save format needs no external content header and no external
/// registry argument. The compiled circuit and the bindings are derived data:
/// they are rebuilt with the runtime builder after decoding, never written to
/// the file.
pub struct DocumentStorage {
    /// The whole shared world, including the registries it owns.
    pub world: World,
    /// Displayed title.
    pub title: Str,
    /// File path once the document has been saved or opened.
    pub path: Option<Str>,
    /// Whether there were unsaved edits when the document was encoded.
    pub dirty: bool,
}

impl DocumentStorage {
    /// Extracts the saved form of one open document.
    pub fn from_doc(doc: Document<ServerDocument>) -> Self {
        Self {
            world: doc.shared.world,
            title: doc.shared.title,
            path: doc.shared.path,
            dirty: doc.shared.dirty,
        }
    }
}

impl Encode for DocumentStorage {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let _ = (self, sink);
        todo!("encode the world and the document metadata")
    }
}

impl Decode for DocumentStorage {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let _ = source;
        todo!("decode the world and the document metadata")
    }
}

impl ServerDocument {
    /// Builds the runtime of a freshly inserted document.
    ///
    /// Only the [`World`] is needed: the circuit and the bindings are built by
    /// [`build_runtime`] from its registries, terrain and object arenas. The
    /// document's title, path and dirty flag stay on [`Document::shared`] and
    /// never participate in the build, so taking `&SharedDocumentPart` here
    /// would over-constrain the caller. `settings` becomes the document's
    /// main-only initial settings.
    pub fn new(world: &World, settings: Settings) -> Result<ServerDocument, WorkspaceError> {
        let _ = (world, settings);
        todo!("build the circuit and bindings of the document")
    }

    /// Main-only settings of this document.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Mutable main-only settings of this document.
    pub fn settings_mut(&mut self) -> &mut Settings {
        &mut self.settings
    }

    /// Applies one simulation command to this document.
    ///
    /// Updates `doc.shared.world.sim` and queues the matching
    /// [`DocumentDelta::Sim`] on `pending_updates`. `Faulted` documents reject
    /// `Run`/`Step`; an invalid speed or a zero step count is rejected without
    /// touching the state.
    pub fn apply_sim_command(
        doc: &mut Document<Self>,
        command: SimCommand,
    ) -> Result<(), WorkspaceError> {
        let _ = (doc, command);
        todo!("validate the command and update the mirrored simulation state")
    }

    /// Builds one frame for a document, even while it is paused.
    ///
    /// Reads the circuit's current output columns and maps circuit handles back
    /// to world handles through the one-way bindings and the session identity
    /// tables. The frame is transient: it is never saved and never enters the
    /// workspace.
    pub fn build_frame(doc: &mut Document<Self>) -> Result<Frame, WorkspaceError> {
        let _ = doc;
        todo!("refresh the output columns and build a frame")
    }

    /// Checks this runtime against the owning document's shared part.
    ///
    /// The check is read-only and non-recursive: it verifies that the circuit's
    /// shape matches the bindings, and checks that the binding maps cover exactly
    /// the modelled world objects and that `ids` covers exactly the live world
    /// objects. Terrain and the mirrored simulation state are checked by
    /// [`World::check_invariants`] through the shared part.
    pub fn check_invariants(&self, shared: &SharedDocumentPart) -> Result<(), WorkspaceError> {
        let _ = (self, shared);
        todo!("compare circuit shape and binding coverage")
    }

    /// Applies one authoritative world update to the document.
    ///
    /// This is the **only** place that mutates the shared world of a document on
    /// main. The update names objects by wire identity; it is resolved through
    /// `ids`, never by trusting a slot handle from a peer.
    ///
    /// Validation runs first and rejects the whole update before anything is
    /// mutated. Once accepted, the shared [`World`] is changed, then
    /// [`apply_runtime_update`] patches the compiled [`Circuit`] and the
    /// [`CircuitBindings`] together, and [`commit_runtime`] commits the core
    /// edits. A core compile or initial-plan failure does not roll the world
    /// back: the world and the netlist stay in step, the document becomes
    /// `Faulted`, and the failure is broadcast as diagnostics.
    ///
    /// Terrain and simulation-state updates mutate the shared world only and
    /// leave the circuit and bindings untouched. On success the accepted update
    /// is appended to `pending_updates`; it is broadcast later by
    /// [`crate::world::ServerWorkspace::tick`].
    ///
    /// New-object identities were already allocated by
    /// [`ServerDocument::apply_requests`] or by
    /// [`ServerDocument::assign_identities`] when an opened document was
    /// loaded; this function only binds them after the object exists.
    pub fn apply_update(
        doc: &mut Document<Self>,
        update: &WorldUpdate,
    ) -> Result<(), WorkspaceError> {
        let _ = (doc, update);
        todo!("resolve the wire update, apply it to the world, then patch the circuit and bindings")
    }

    /// Applies one client request and records the resulting authoritative
    /// updates.
    ///
    /// Main resolves the existing `ObjId`s, allocates the identities of every
    /// new object, builds the primitive [`WorldUpdate`] sequence (a new element
    /// followed by its name/parameter updates, a complete new line, net merge
    /// steps, terrain tiles and region edits, and so on), validates the request
    /// as a whole, and applies each step through [`apply_runtime_update`] with a
    /// single commit at the end. Validation failures leave the document exactly
    /// as before; a core commit failure faults the document after all steps have
    /// been applied.
    pub fn apply_requests(
        doc: &mut Document<Self>,
        requests: &[WorldUpdateRequest],
    ) -> Result<Vec<CreatedObject>, WorkspaceError> {
        let _ = (doc, requests);
        todo!("validate the request list, allocate identities, build the authoritative updates and apply them")
    }

    /// Assigns a fresh identity to every live object of a loaded document.
    ///
    /// Used when a saved document is opened: the file stores only local slots,
    /// so main allocates a new identity set in deterministic net/element/line/
    /// line-group order. The tables are runtime-only and are never written
    /// back.
    pub fn assign_identities(doc: &mut Document<Self>) {
        let _ = doc;
        todo!("allocate a fresh identity for every live object")
    }

    /// Builds the snapshot update sequence of an open document.
    ///
    /// The sequence starts from an empty object replica and reproduces the
    /// current shared world's objects: elements with their names/parameters and
    /// schematic placement, empty nets plus their terminal connections, complete
    /// lines with endpoints, waypoints, parameters, display names, schematic
    /// routes and manual groups, plus the line groups themselves. Terrain and
    /// simulation run state are not replayed: `NewDocument` already carries
    /// them. It is used after
    /// `NewDocument` for a new session and after an opened document is inserted.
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

    /// Advances one document by exactly one tick.
    ///
    /// This is the single-document owner; there is no separate simulation module.
    /// The edits of the current connection tick have already been applied by
    /// [`crate::world::ServerWorkspace::tick`], and `shared.world.sim` holds the
    /// mirrored run state. In order, the tick:
    /// 1. does nothing for `Faulted`, dropping any pending step request;
    /// 2. for `Running`, adds
    ///    `info.logic_ticks as f64 * info.logic_dt_s * sim.speed` to
    ///    `pending_sim_time` and advances toward that target with a bounded
    ///    number of core steps;
    /// 3. for `Paused`, takes at most `min(pending_steps, step budget)` core
    ///    steps from the pending step request;
    /// 4. after every accepted step, updates `sim.time` and queues one
    ///    [`DocumentDelta::Sim`]; if at least one step was accepted, builds a
    ///    frame and queues it on every ready session;
    /// 5. replaces the document diagnostics with the converted core diagnostics
    ///    and queues `Diagnostics` when the list changed; a core error faults the
    ///    document and is queued the same way.
    ///
    /// The messages queued here are sent by the final `ConnectionManager::tick`
    /// of the same tick. Terrain has no tick of its own: edits already landed in
    /// `shared.world.terrain`.
    pub fn tick(
        doc_id: DocId,
        doc: &mut Document<Self>,
        info: &TickInfo,
        conn: &mut ConnectionManager,
    ) -> Result<(), WorkspaceError> {
        let _ = (doc_id, doc, info, conn);
        todo!("advance simulation and queue outgoing messages")
    }
}

/// Result of one applied workspace command.
#[derive(Clone, Debug, PartialEq)]
pub struct CommandOutcome {
    /// Document the command addressed, or the document created by
    /// `NewDocument`.
    pub doc: Option<DocId>,
    /// Objects created by the command, tagged with their request index.
    pub created: Vec<CreatedObject>,
}

/// Failure of a workspace operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkspaceError {
    /// The document identity is unknown.
    Vacant,
    /// The document identity is already occupied.
    Occupied,
    /// The shared part and the main-side runtime describe different documents.
    RuntimeMismatch(&'static str),
    /// Terrain generation or a terrain edit was rejected.
    Terrain(TerrainError),
    /// A simulation command parameter is out of range.
    BadParameter(&'static str),
    /// The command is recognized but not implemented yet.
    Unsupported(&'static str),
    /// The runtime could not be built or committed; carries a short summary.
    Core(Box<str>),
    /// An invariant of the workspace was violated.
    Invariant(&'static str),
}

impl WorkspaceError {
    /// Stable error code used by `CommandResult::Rejected`.
    pub fn code(&self) -> u16 {
        let _ = self;
        todo!("map the error to a stable code")
    }

    /// Human-readable message for a reply.
    pub fn message(&self) -> Box<str> {
        let _ = self;
        todo!("localize the error message")
    }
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
            WorkspaceError::Terrain(error) => error.fmt(f),
            WorkspaceError::BadParameter(message) => write!(f, "invalid parameter: {message}"),
            WorkspaceError::Unsupported(message) => {
                write!(f, "unsupported operation: {message}")
            }
            WorkspaceError::Core(message) => write!(f, "runtime failure: {message}"),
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
/// render and the encoded file writes requested by the sessions.
///
/// The workspace is not a per-session value: there is exactly one, and every
/// ready session mirrors it. Per-session state (the outbox) lives in
/// [`ClientConnection`](crate::connection::ClientConnection).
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

    /// Takes the encoded document files produced by the last [`ServerWorkspace::tick`].
    ///
    /// [`FileIo::tick`](crate::file_io::FileIo::tick) drains this in the same tick
    /// and submits the writes to the host; the workspace does not touch the file
    /// layer directly.
    pub(crate) fn take_file_writes(&mut self) -> Vec<FileWrite> {
        std::mem::take(&mut self.file_writes)
    }

    /// Applies one command published by the connection layer.
    ///
    /// This is the **only way** a client changes the workspace. Document
    /// creation/removal, world request lists (including terrain tile and region
    /// edits) and simulation control all enter here; a request list is forwarded
    /// to [`ServerDocument::apply_requests`]. The call is atomic per command: a
    /// rejected value leaves the workspace unchanged.
    ///
    /// The returned [`CommandOutcome`] carries the addressed or newly created
    /// `DocId` and the objects created by an edit list. The result is not sent by
    /// this function: [`ServerWorkspace::tick`] turns it into the correlated
    /// `CommandResult` reply for the originating session.
    ///
    /// `packs` supplies the content registries for a newly created document; an
    /// opened document decodes its own registries from the save. `settings` is
    /// the initial per-document main-side settings.
    pub fn apply_command(
        &mut self,
        command: WorkspaceCommand,
        packs: &[ContentPack],
        settings: &Settings,
    ) -> Result<CommandOutcome, WorkspaceError> {
        let _ = (self, command, packs, settings);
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

    /// Builds the complete snapshot a new session needs.
    ///
    /// In workspace order, every open document is introduced with
    /// [`ServerToClient::NewDocument`] (carrying the document's registries,
    /// terrain and simulation run state) followed by its object replay updates.
    /// A new session starts from an empty replica, so this is the only way it
    /// learns the current state without a whole-workspace message.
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
    ///    `NewDocument`/`CloseDocument` for the sessions; every command is
    ///    answered on the originating session with exactly one `CommandResult`;
    /// 2. visits the documents in workspace (tab) order and calls
    ///    [`ServerDocument::tick`];
    /// 3. reads the previous connection tick's `Save` intents, encodes the
    ///    documents after all edits are applied and publishes the bytes in
    ///    [`ServerWorkspace::file_writes`];
    /// 4. removes closed documents; their terrain is part of the shared world, so
    ///    there is no separate terrain cleanup;
    /// 5. drains every document's `pending_updates` and sends `DocumentUpdate`
    ///    values in order; simulation deltas and frames queued by the document
    ///    ticks leave in the same outbox flush.
    ///
    /// The document-level commands and file outcomes are one tick old: they were
    /// published by members that run later in the same tick. The messages queued
    /// here are sent by the final [`ConnectionManager::tick`] of this tick.
    pub fn tick(
        &mut self,
        clock: &Clock,
        conn: &mut ConnectionManager,
        file_io: &mut FileIo,
        packs: &[ContentPack],
        settings: &Settings,
    ) {
        let _ = (self, clock, conn, file_io, packs, settings);
        todo!("apply file outcomes and commands, tick documents, encode saves, broadcast updates and remove closed documents")
    }
}

/// Seed of one zero-impedance component to rebuild after a port or net change.
///
/// Ports that share an `ElementNode` and world nets attached through those ports
/// form one electrical component; all member terminals must end up on one core
/// node. The seed selects the component to recompute.
enum ComponentSeed {
    /// Recompute the component that contains this world net.
    Net(Id<Net>),
    /// Recompute the component that contains this element's ports.
    Element(Id<Element>),
}

/// Builds the whole circuit and bindings of one world.
///
/// This is the only whole-world builder: it is used by [`ServerDocument::new`],
/// by tests, and as the recovery path when an internal runtime error leaves the
/// incremental state unusable. It reads the registries from `world.regs()`.
fn build_runtime(world: &World) -> Result<(Circuit, CircuitBindings), Diagnostics> {
    let _ = world;
    todo!("build the circuit and the bindings from the whole world")
}

/// Applies one accepted world update to the circuit and the bindings.
///
/// The world has already been mutated by [`ServerDocument::apply_update`]; this
/// function mirrors the change into the compiled circuit and the one-way
/// bindings. `commit` runs [`commit_runtime`] after the patch; a batch request
/// passes `false` for every step and commits once at the end.
///
/// The patch is local to the element, line, net or terrain the update names.
/// `port_node` and `net_node` entries may legitimately contain the same
/// `Id<CoreNode>` for several ports or nets; attach/detach and net merges call
/// [`recompute_component`] instead of assuming a one-to-one mapping.
fn apply_runtime_update(
    doc: &mut Document<ServerDocument>,
    update: &WorldUpdate,
    commit: bool,
) -> Result<(), WorkspaceError> {
    let _ = (doc, update, commit);
    todo!("patch the circuit and bindings for one accepted world update")
}

/// Commits the pending core edits of one document.
///
/// On success the document leaves `Faulted` and becomes `Paused` if it had been
/// faulted, and the matching [`DocumentDelta::Sim`] is queued. On failure the
/// document becomes `Faulted`, the core diagnostics are converted with
/// [`diagnostics_to_wire`] and `Diagnostics` is queued; the world and the
/// netlist stay in step, because the edit is not rolled back.
fn commit_runtime(doc: &mut Document<ServerDocument>) {
    let _ = doc;
    todo!("finish core edits and map success or failure to the document state")
}

/// Rebuilds the core counterpart of one element instance.
///
/// Used when a parameter change can change the electrical primitives or their
/// terminal count. Every core element and node owned by the previous instance is
/// removed first; the new primitives are connected to the element's nodes and,
/// for connected ports, to the nodes of their world nets.
fn rebuild_element_runtime(
    doc: &mut Document<ServerDocument>,
    element: Id<Element>,
) -> Result<(), WorkspaceError> {
    let _ = (doc, element);
    todo!("remove and rebuild one element's primitives and bindings")
}

/// Rebuilds the core counterpart of one line instance.
///
/// The line length is the first line parameter; it is recomputed with
/// [`ccineud_common::world::geometry::line_length_m`] from the polyline through
/// the endpoint model ports and every waypoint anchor, then the line
/// characteristics (resistance and inductance per kilometre) are evaluated to
/// build the branch element.
fn rebuild_line_runtime(
    doc: &mut Document<ServerDocument>,
    line: Id<Line>,
) -> Result<(), WorkspaceError> {
    let _ = (doc, line);
    todo!("rebuild one line's branch elements and bindings")
}

/// Refreshes every line attached to a moved element.
///
/// A move or a waypoint change alters the geometric route and therefore the
/// electrical length of the lines that touch the element. Those lines are
/// rebuilt through [`rebuild_line_runtime`].
fn refresh_attached_line_lengths(
    doc: &mut Document<ServerDocument>,
    moved: Id<Element>,
) -> Result<(), WorkspaceError> {
    let _ = (doc, moved);
    todo!("recompute and rebuild every line attached to the moved element")
}

/// Recomputes one zero-impedance component after a port or net change.
///
/// Walks from `seed` through world nets (`Net::terminals`) and the element
/// port-to-node mapping, picks one core node as the representative, migrates
/// every terminal of the component to it, and updates the affected
/// `CircuitBindings::nets`, `ElementBinds::port_node` and
/// `ElementBinds::net_node` entries. Duplicate `Id<CoreNode>` values in those
/// arrays are the normal result when ports share an `ElementNode`.
fn recompute_component(
    doc: &mut Document<ServerDocument>,
    seed: ComponentSeed,
) -> Result<(), WorkspaceError> {
    let _ = (doc, seed);
    todo!("recompute the affected zero-impedance component")
}

/// Converts core diagnostics into wire diagnostics with wire object references.
///
/// The reverse lookup (core handle to world handle) is a one-shot scan of the
/// one-way bindings; it is not cached, because the bindings are rebuilt whenever
/// the world changes. The world handle is then translated to the session's
/// [`ObjId`](ccineud_common::proto::ObjId) with the document's identity tables.
/// A diagnostic whose target no longer exists keeps only its message and code.
pub fn diagnostics_to_wire(
    diagnostics: &Diagnostics,
    bindings: &CircuitBindings,
    ids: &DocumentIds,
    time: f64,
) -> Vec<DiagnosticWire> {
    let _ = (diagnostics, bindings, ids, time);
    todo!("map every core diagnostic to a DiagnosticWire")
}

/// Maps the core's severity onto the protocol severity.
pub fn severity(severity: CoreSeverity) -> Severity {
    match severity {
        CoreSeverity::Error => Severity::Critical,
        CoreSeverity::Warning => Severity::Warning,
        CoreSeverity::Info => Severity::Normal,
    }
}

#[cfg(test)]
mod tests {
    use super::{ServerWorkspace, WorkspaceError};

    #[test]
    fn an_empty_workspace_has_no_pending_file_writes() {
        let mut workspace = ServerWorkspace::new();
        assert!(workspace.take_file_writes().is_empty());
    }

    #[test]
    fn workspace_errors_render_their_new_variants() {
        assert_eq!(
            WorkspaceError::BadParameter("speed").to_string(),
            "invalid parameter: speed"
        );
        assert_eq!(
            WorkspaceError::Core("boom".into()).to_string(),
            "runtime failure: boom"
        );
    }
}
