//! Main-side authoritative workspace and its per-document runtime.
//!
//! [`ServerWorkspace`] wraps the shared
//! [`Workspace`] with main's private
//! per-document data [`ServerDocumentPart`]. The shared part of each document is
//! mirrored to render; the runtime never crosses the wire.
//!
//! The bindings of [`crate::world`] are the *only* correspondence between the
//! shared object world and the compiled core netlist. They point from world
//! handles to core handles, never the other way: the core is a derived product,
//! so a core handle is meaningful only together with the bindings of the current
//! compilation. There is deliberately no reverse table; a reverse lookup is done
//! on demand by scanning the one-way map, which keeps the invariant "one source
//! of truth" cheap to hold.
//!
//! ## Element instance structure
//!
//! An element instance is not "one core element". It is a small subgraph:
//! external ports ([`Element::nets`]), element-private internal networks
//! ([`Element::internal_nets`]), the node slots those networks and port groups
//! meet at ([`Element::node_count`]), and the electrical and structural
//! primitives of the definition. [`crate::world::ElementBinds`] records the core
//! counterpart of every part of that subgraph, in definition order, so a later
//! local update can replace one instance without disturbing its neighbours.
//!
//! ## Tick responsibilities
//!
//! `ServerWorkspace::tick` is the document owner: it applies the host file
//! events, the previous connection tick's intents, ticks every document (which
//! applies edits and advances simulation) and queues the requested reads and
//! writes on the shared [`FileIoManager`]. The workspace owns only its own
//! in-flight file requests: the manager allocates their ids and publishes them
//! to the host after every member has ticked.
//! `ServerDocumentPart::tick` is the single-document owner; there is no separate
//! simulation module. Terrain and the mirrored simulation state have no tick of
//! their own, because they are ordinary data inside the shared world. Neither
//! function calls another member's `tick`; the one-tick delay of the connection
//! intents is documented on those functions.
//!
//! The circuit and the bindings are owned by one [`WorldCircuit`], built from a
//! whole world and patched by its assembly methods; the same value advances the
//! simulation. A validated update is applied to the shared world first and then
//! mirrored into the circuit and the bindings in the same call; a core commit
//! failure faults the document instead of rolling the world back.
//!
//! ## Invariants
//!
//! * every open document carries a runtime, and a closed document's runtime is
//!   dropped with it;
//! * `circuit` is compiled from that document's shared world; terrain and the
//!   mirrored simulation state are exactly `shared.world.terrain` and
//!   `shared.world.sim`;
//! * the world is the sole authority of its behavior pack
//!   (`shared.world.behavior_pack()`); main keeps no second copy and never
//!   replaces it;
//! * [`crate::world::CircuitBindings`] covers exactly the elements, lines and
//!   nets of the shared world that the circuit models: no vacant object has a
//!   binding and no modelled object is missing one; several ports or nets may
//!   share one core node;
//! * bindings and circuit are patched together; a rejected update leaves both
//!   untouched, while a core commit failure keeps the world and the netlist in
//!   step and faults the document;
//! * a [`DocId`] names the same document on both replicas even though the
//!   concrete runtime differs;
//! * `ids` covers exactly the live objects of `shared.world` and is never saved.

use std::collections::BTreeMap;

use ccineud_common::proto::c2s::{SimCommand, WorkspaceCommand};
use ccineud_common::proto::element::{WorldUpdate, WorldUpdateRequest};
use ccineud_common::proto::s2c::{DiagnosticWire, DocumentDelta, Frame, ServerToClient};
use ccineud_common::proto::{CreatedObject, DocumentIds, RequestId};
use ccineud_common::world::terrain::TerrainError;
use ccineud_common::world::{DocId, Document, SharedDocumentPart, Workspace, WorldError};

use crate::clock::{Clock, TickInfo};
use crate::connection::ConnectionManager;
use crate::content::ContentPack;
use crate::host::{ConnectionId, FileIoManager, FileRequestId, HostEvent};
use crate::settings::Settings;
use crate::world::WorldCircuit;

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
/// [`ServerDocumentPart::apply_steps`],
/// [`ServerDocumentPart::apply_requests`],
/// [`ServerDocumentPart::apply_sim_command`] and [`ServerDocumentPart::tick`];
/// the rest of the crate reads them through the accessors.
///
/// Invariants:
/// * `circuit` is compiled from the owning document's `shared.world`;
/// * `bindings` maps exactly the objects of `shared.world` that the circuit
///   models;
/// * `diagnostics` and `last_frame` are transient and never saved;
/// * the runtime is rebuilt whenever the shared world is reloaded, never edited
///   independently of it.
#[derive(Debug)]
pub struct ServerDocumentPart {
    circuit: WorldCircuit,
    /// Simulation time requested by a paused `Step` and not yet stepped.
    ///
    /// Cleared by `Run`, `Pause`, `CancelStep` and when the document faults.
    pending_sim_time: f64,
    /// Set by `WorkspaceCommand::RequestFrame`; cleared after the document tick
    /// built and queued one frame.
    frame_requested: bool,
    /// Last diagnostics of the document, most severe first.
    diagnostics: Vec<DiagnosticWire>,
    /// Last frame produced by the document, already sent or not.
    last_frame: Option<Frame>,
    /// Session-only translation between local slots and wire identities.
    ///
    /// Main is the only allocator; the tables are never saved, sent or compared.
    ids: DocumentIds,
    /// Authoritative updates waiting to be broadcast, in application order.
    pending_updates: Vec<DocumentDelta>,
}

impl ServerDocumentPart {
    /// Creates the runtime of a freshly built circuit.
    ///
    /// The document's configuration lives in the circuit; `Settings` is
    /// game-level and is not copied per document. The first tick produces a
    /// frame even while paused (`frame_requested` starts `true`).
    pub fn new(circuit: WorldCircuit) -> Result<ServerDocumentPart, WorkspaceError> {
        let _ = circuit;
        todo!("initialise the document runtime from the compiled circuit")
    }

    /// Whether a frame was requested and has not been produced yet.
    pub fn frame_requested(&self) -> bool {
        self.frame_requested
    }

    /// Applies one simulation command to this document.
    ///
    /// Updates `doc.shared.world.sim` and queues the matching
    /// [`DocumentDelta::Sim`] on `pending_updates`. `Run` is accepted only while
    /// paused and clears pending paused-step time; `Pause` stops a running
    /// document and also clears it; `Step` is accepted only while paused and
    /// adds its seconds to main-only pending time; `CancelStep` discards that
    /// pending time; `SetStartTime` accepts `[0, 86400)`. `Faulted` documents
    /// reject `Run`/`Step`. Invalid parameters are rejected without touching the
    /// state.
    pub fn apply_sim_command(
        &mut self,
        shared: &mut SharedDocumentPart,
        command: SimCommand,
    ) -> Result<(), WorkspaceError> {
        let _ = (self, shared, command);
        todo!("validate the command and update the mirrored simulation state")
    }

    /// Builds one frame for a document, even while it is paused.
    ///
    /// Refreshes [`WorldCircuit::outputs`] from the shared world (which walks
    /// the definitions and the one-way bindings, including grounding resistors
    /// and line shunt branches), then converts each
    /// [`crate::world::OutputColumn`] into a
    /// [`ccineud_common::proto::s2c::FrameColumn`] with the terminal-major
    /// six-value layout and the session identity tables. The frame carries only
    /// simulation time and columns; the frame is transient and is never saved or
    /// entered into the workspace.
    pub fn build_frame(&mut self, shared: &SharedDocumentPart) -> Result<Frame, WorkspaceError> {
        let _ = (self, shared);
        todo!("refresh the terminal values and build a frame")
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
    /// Every authoritative world mutation goes through the ordered step path;
    /// this function is its single-update wrapper. The update names objects by
    /// wire identity; it is resolved through `ids`, never by trusting a slot
    /// handle from a peer.
    ///
    /// The implementation delegates to [`ServerDocumentPart::apply_steps`] with
    /// a single-item iterator. It is not transactional beyond what the single
    /// update's own validation provides.
    ///
    /// On a core assembly or commit failure the world update still stays applied
    /// and is queued for broadcast; the document becomes `Faulted`. Assembly
    /// failures surface as [`ccineud_core::diag::Diagnostics`] and commit
    /// failures as [`ccineud_core::world::CompileError`]; a later successful
    /// commit is the recovery path and returns the document to `Paused`. A core
    /// failure is not reported as a rejected command: the authoritative world has
    /// changed.
    ///
    /// A successful commit that reports
    /// [`ccineud_core::world::DirtyLevel::Numeric`] or
    /// [`ccineud_core::world::DirtyLevel::Structure`] makes the circuit arm its
    /// own implicit-Euler window (length [`Settings::transient_window_s`]) and
    /// choose the scheme per step, so a switching operation does not ring under
    /// the trapezoidal rule. The document does not track the window.
    ///
    /// Terrain and simulation-state updates mutate the shared world only and
    /// leave the circuit and bindings untouched. Accepted updates are appended
    /// to `pending_updates`; they are broadcast later by
    /// [`ServerWorkspace::tick`]. An accepted world change sets
    /// [`SharedDocumentPart::dirty`] and queues one
    /// [`DocumentDelta::Meta`] on the false-to-true transition.
    ///
    /// New-object identities were already allocated by
    /// [`ServerDocumentPart::apply_requests`] or by
    /// [`ServerDocumentPart::assign_identities`] when an opened document was
    /// loaded; this function only binds them after the object exists.
    pub fn apply_update(
        doc: &mut Document<Self>,
        update: &WorldUpdate,
    ) -> Result<(), WorkspaceError> {
        let _ = (doc, update);
        todo!("apply one update through the ordered step path")
    }

    /// Applies one client request list and records the resulting authoritative
    /// updates.
    ///
    /// Main resolves the existing `ObjId`s, allocates every new identity as the
    /// object is created, builds the primitive [`WorldUpdate`] sequence (a new
    /// element followed by its name/parameter updates, a complete new line, net
    /// merge steps, terrain tiles and region edits, and so on), and applies each
    /// request through [`ServerDocumentPart::apply_steps`].
    ///
    /// The list is **not transactional**: requests are applied in order, the
    /// first failure stops the list, and the already applied prefix stays
    /// committed and broadcast. No world/identity clone and no rollback are
    /// performed. The returned outcome reports the prefix's created objects and
    /// the index of the failing request.
    ///
    /// An accepted prefix sets [`SharedDocumentPart::dirty`] and queues one
    /// [`DocumentDelta::Meta`] on the false-to-true transition. Simulation
    /// progress never marks a document dirty.
    ///
    /// There is deliberately no snapshot: cloning `World` plus `DocumentIds` on
    /// every edit is O(document size), and inverse-operation rollback has to
    /// model net merges, terrain, identities and core assembly. A transaction is
    /// left to a later persistent-data-structure design.
    pub fn apply_requests(
        doc: &mut Document<Self>,
        requests: &[WorldUpdateRequest],
    ) -> RequestOutcome {
        let _ = (doc, requests);
        todo!("apply the request list in order and report the applied prefix")
    }

    /// Applies an ordered iterator of authoritative updates to one document.
    ///
    /// The steps are applied in order. On success the accumulated circuit edits
    /// are committed once at the end. If a step fails, the already applied
    /// prefix is committed and queued for broadcast before the error is
    /// returned: earlier steps are never rolled back. A core assembly or commit
    /// failure keeps the applied world updates and faults the document; the
    /// command is treated as applied (or partially applied) by the caller. A
    /// failed commit also leaves the core edit gate closed until the next
    /// successful commit.
    ///
    /// Any accepted world step sets [`SharedDocumentPart::dirty`] and queues one
    /// [`DocumentDelta::Meta`] on the false-to-true transition.
    fn apply_steps<I>(doc: &mut Document<Self>, steps: I) -> Result<(), WorkspaceError>
    where
        I: IntoIterator<Item = WorldUpdate>,
    {
        let _ = (doc, steps);
        todo!("apply the updates in order, commit the applied prefix and queue deltas")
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

    /// Advances one document by exactly one tick.
    ///
    /// This is the single-document owner; there is no separate simulation module.
    /// The edits of the current connection tick have already been applied by
    /// [`ServerWorkspace::tick`], so the circuit's edit gate is closed, and
    /// `shared.world.sim` holds the mirrored run state. In order, the tick:
    /// 1. does nothing for `Faulted`, clearing pending paused-step time;
    /// 2. for `Running`, performs `sim.steps_per_tick` nominal steps of size
    ///    `1 / (info.target_tps * sim.steps_per_tick)`. Each nominal step is one
    ///    [`WorldCircuit::advance`], which subdivides on non-convergence and
    ///    chooses its integration scheme internally; the accepted time is added
    ///    to `sim.time`. The nominal size is always finite and positive: the
    ///    clock rejects a non-positive target rate and the world invariant
    ///    requires `steps_per_tick > 0`. No simulation time is carried into the
    ///    next tick;
    /// 3. for `Paused`, performs the same nominal steps while `pending_sim_time`
    ///    remains, subtracting each accepted `dt`; the remainder stays in
    ///    `pending_sim_time` until `CancelStep`, `Run` or `Pause` clears it;
    /// 4. on an [`AdvanceError`](crate::world::AdvanceError), adds its
    ///    `advanced` seconds to `sim.time`, queues the [`DocumentDelta::Sim`] and
    ///    a frame if anything was accepted, faults the document and stops the
    ///    tick; otherwise, after accepted steps, updates `sim.time` and
    ///    coalesces the result into one [`DocumentDelta::Sim`]; if at least one
    ///    step was accepted or `frame_requested` is set, builds a frame and
    ///    queues it on every ready session;
    /// 5. replaces the document diagnostics from
    ///    [`WorldCircuit::diagnostics`] (a `check_with` pass using the circuit's
    ///    initial-value channels) and queues `Diagnostics` when the list changed;
    ///    a core error faults the document and keeps its diagnostics. The core
    ///    produces no run-time warnings.
    ///
    /// Simulation progress, pause/resume, paused stepping and start-time changes
    /// never mark the document dirty. The messages queued here are sent by the
    /// final `ConnectionManager::tick` of the same tick. Terrain has no tick of
    /// its own: edits already landed in `shared.world.terrain`.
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

/// The first request that stopped a sequential request list.
#[derive(Clone, Debug, PartialEq)]
pub struct PartialFailure {
    /// Index of the failing request in the submitted list.
    pub request_index: u32,
    /// Why the request failed.
    pub error: WorkspaceError,
}

/// Result of one sequential client request list.
#[derive(Clone, Debug, PartialEq)]
pub struct RequestOutcome {
    /// Objects created by the applied prefix.
    pub created: Vec<CreatedObject>,
    /// The request that stopped the list, if any.
    pub partial: Option<PartialFailure>,
}

/// Result of one workspace command, including a non-transactional edit prefix.
#[derive(Clone, Debug, PartialEq)]
pub struct CommandOutcome {
    /// Document the command addressed, or the document created by
    /// `NewDocument`.
    pub doc: Option<DocId>,
    /// Objects created by the command, tagged with their request index.
    pub created: Vec<CreatedObject>,
    /// The first failing request of a non-transactional request list, if any.
    pub partial: Option<PartialFailure>,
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
    /// A world-level edit was rejected.
    World(WorldError),
    /// A wire object identity does not resolve in this replica.
    UnknownIdentity,
    /// A wire object identity was already bound or is retired.
    IdentityNotFresh,
    /// A simulation command parameter is out of range.
    BadParameter(&'static str),
    /// The command is recognized but not implemented yet.
    Unsupported(&'static str),
    /// The runtime could not be built, committed or advanced; carries the
    /// `Display` summary of the underlying
    /// [`CircuitBuildError`](crate::world::CircuitBuildError),
    /// [`CompileError`](ccineud_core::world::CompileError) or
    /// [`AdvanceError`](crate::world::AdvanceError).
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

    /// English fallback for a reply; the client localizes by [`Self::code`].
    pub fn message(&self) -> Box<str> {
        let _ = self;
        todo!("return the English fallback message")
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
            WorkspaceError::World(error) => error.fmt(f),
            WorkspaceError::UnknownIdentity => f.write_str("wire identity does not resolve"),
            WorkspaceError::IdentityNotFresh => f.write_str("wire identity is not fresh"),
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

impl From<WorldError> for WorkspaceError {
    fn from(error: WorldError) -> WorkspaceError {
        match error {
            WorldError::Terrain(error) => WorkspaceError::Terrain(error),
            other => WorkspaceError::World(other),
        }
    }
}

/// One host file request submitted by the workspace and not completed yet.
///
/// The id is allocated by [`FileIoManager`]; the completion arrives in a later
/// event batch without a document handle, so the request remembers the session,
/// correlation id and target. A completion whose id is not present here is
/// discarded.
#[derive(Debug)]
enum PendingFileRequest {
    /// Reading a document file; a successful read is decoded and inserted.
    Open {
        /// Session that asked for the open.
        connection: ConnectionId,
        /// Correlation id chosen by the client.
        request: RequestId,
        /// Path being read.
        path: Box<str>,
    },
    /// Writing one encoded document; the completion updates tab metadata.
    Save {
        /// Session that asked for the save.
        connection: ConnectionId,
        /// Correlation id chosen by the client.
        request: RequestId,
        /// Document being saved.
        doc: DocId,
        /// Destination path, already resolved by the workspace.
        path: Box<str>,
    },
}

/// The authoritative workspace held by main.
///
/// The struct is a thin, invariant-preserving wrapper around
/// `Workspace<ServerDocumentPart>`: it is the only place that inserts or removes
/// documents, so it can guarantee that the shared part and the runtime enter and
/// leave together. It also owns the in-flight host file requests of its
/// documents and produces the shared projection that is sent to render.
///
/// The workspace is not a per-session value: there is exactly one, and every
/// ready session mirrors it. Per-session state (the outbox) lives in
/// [`ClientConnection`](crate::connection::ClientConnection).
#[derive(Debug)]
pub struct ServerWorkspace {
    /// The mirrored workspace plus main's per-document runtime.
    ws: Workspace<ServerDocumentPart>,
    /// In-flight host file requests of this workspace, keyed by their host id.
    pending_files: BTreeMap<FileRequestId, PendingFileRequest>,
    /// Next document identity to hand out. Identities are never reused.
    next_doc: u64,
}

impl Default for ServerWorkspace {
    /// An empty workspace: no document and no pending file request.
    fn default() -> ServerWorkspace {
        ServerWorkspace::new()
    }
}

impl ServerWorkspace {
    /// An empty workspace: no document and no pending file request.
    pub fn new() -> ServerWorkspace {
        ServerWorkspace {
            ws: Workspace::new(),
            pending_files: BTreeMap::new(),
            next_doc: 0,
        }
    }

    /// Applies one command published by the connection layer.
    ///
    /// This is the **only way** a client changes the workspace. Document
    /// creation/removal, world request lists (including terrain tile and region
    /// edits) and simulation control all enter here; a request list is forwarded
    /// to [`ServerDocumentPart::apply_requests`]. A single rejected value leaves
    /// the workspace unchanged; an edit list is sequential and reports a partial
    /// prefix through [`CommandOutcome::partial`].
    ///
    /// The returned [`CommandOutcome`] carries the addressed or newly created
    /// `DocId`, the objects created by an edit list, and the first failing
    /// request when the list was only partially applied. The result is not sent
    /// by this function: [`ServerWorkspace::tick`] turns it into the correlated
    /// `CommandResult` reply for the originating session.
    ///
    /// `packs` supplies the behavior packs for a newly created document; an
    /// opened document decodes its own behavior pack from the save. `settings`
    /// is the game-level settings: `config` and the step control
    /// ([`StepControl`](crate::world::StepControl)) are the initial values of a
    /// new document.
    ///
    /// `NewDocument` validates `settings.config` before any document exists: an
    /// invalid configuration is [`WorkspaceError::BadParameter`]
    /// (`"settings.config"`), other build failures are [`WorkspaceError::Core`],
    /// and neither leaves a half-built document behind.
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
        document: Document<ServerDocumentPart>,
    ) -> Result<DocId, WorkspaceError> {
        let _ = (self, document);
        todo!("allocate a DocId and append the document")
    }

    /// Builds the complete snapshot a new session needs.
    ///
    /// In workspace order, every open document is introduced with
    /// [`ServerToClient::NewDocument`] (carrying the document's behavior pack,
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
    /// It also owns the host file requests of its documents: it queues a read or
    /// write on the shared [`FileIoManager`] and handles the matching completion
    /// from `events` itself. The manager allocates the request ids, so several
    /// members can share the queue.
    ///
    /// In order, it:
    /// 1. applies the batch's `Disconnected` events first: every in-flight open
    ///    of the connection is dropped and its open intents of the previous
    ///    connection tick are not submitted; in-flight saves continue. Then it
    ///    applies `FileRead`/`FileWritten` in arrival order: a successful read is
    ///    decoded (see [`storage::decode`]), takes the requested path, its file
    ///    stem as title and `dirty = false`, is inserted, and is announced with
    ///    `NewDocument` plus its replay stream to every ready session while the
    ///    requester is answered with one `CommandResult::Applied`; a failed read
    ///    is answered with `OpenFailed`. A successful write updates the tab
    ///    metadata and is announced as one `DocumentUpdate::Meta`; a failed write
    ///    leaves the metadata untouched. Both are answered with exactly one
    ///    `Saved`. Unknown request ids are discarded;
    /// 2. applies the previous connection tick's [`WorkspaceCommand`]s and queues
    ///    `NewDocument`/`CloseDocument` for the sessions; every command is
    ///    answered on the originating session with exactly one `CommandResult`,
    ///    including `PartiallyApplied` for a failed edit list. A closed document
    ///    is retired immediately: it is not ticked any more, its in-flight saves
    ///    are answered with a failed `Saved`, and its data is dropped at the end
    ///    of the tick;
    /// 3. queues a read on [`FileIoManager::read`] for every `Open` file intent
    ///    of the previous connection tick, skipping intents whose requesting
    ///    session is already gone;
    /// 4. visits the documents in workspace (tab) order and calls
    ///    [`ServerDocumentPart::tick`];
    /// 5. resolves the previous connection tick's `Save` file intents after all
    ///    edits are applied, encodes the document with [`storage::encode`] and
    ///    queues the bytes with [`FileIoManager::write`]. An unknown or retired
    ///    document and a save in place of a document that has no path are
    ///    answered with a failed `Saved` without touching the host;
    /// 6. removes the closed documents and drops their pending updates;
    /// 7. drains every document's `pending_updates` and sends `DocumentUpdate`
    ///    values in order; simulation deltas and frames queued by the document
    ///    ticks leave in the same outbox flush.
    ///
    /// The workspace intents are one tick old: they were published by the
    /// previous connection tick. File completions are applied in the tick that
    /// delivers them, so a read or write is answered as soon as its event
    /// arrives. The requests queued here are published to the host by the
    /// composition root after every member has ticked; the messages queued here
    /// are sent by the final [`ConnectionManager::tick`] of this tick.
    ///
    /// `settings` is game-level: `config` and the step control are the initial
    /// values of a newly created document, and an opened document takes its step
    /// control ([`StepControl`](crate::world::StepControl)) from here as well,
    /// because it is not part of the save. An opened document takes its
    /// configuration and `sim.time` from the save, sets `status = Paused` and
    /// starts with `frame_requested = true`.
    pub fn tick(
        &mut self,
        events: &[HostEvent],
        clock: &Clock,
        conn: &mut ConnectionManager,
        file_io: &mut FileIoManager,
        packs: &[ContentPack],
        settings: &Settings,
    ) {
        let _ = (self, events, clock, conn, file_io, packs, settings);
        todo!("apply file events and commands, tick documents, queue file requests, broadcast updates and remove closed documents")
    }
}

/// Failure to read or write one document file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StorageError {
    /// The magic bytes or the structural layout do not match the save format.
    Malformed,
    /// The file was written by another save-format version.
    VersionMismatch {
        /// Version found in the file.
        found: u16,
        /// Version supported by this build.
        expected: u16,
    },
    /// The behavior pack's schema or content hash does not match its tables.
    ContentMismatch,
    /// The saved core configuration fails `Config::validate`.
    InvalidConfig,
    /// The core state does not match the configuration or the rebuilt netlist.
    StateMismatch,
    /// The core state could not be encoded.
    Encode,
}

impl core::fmt::Display for StorageError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            StorageError::Malformed => f.write_str("malformed document file"),
            StorageError::VersionMismatch { found, expected } => {
                write!(
                    f,
                    "save version {found} is not supported (expected {expected})"
                )
            }
            StorageError::ContentMismatch => {
                f.write_str("document behavior pack does not match its saved hash")
            }
            StorageError::InvalidConfig => f.write_str("document core configuration is invalid"),
            StorageError::StateMismatch => {
                f.write_str("document core state does not match its netlist")
            }
            StorageError::Encode => f.write_str("document core state could not be encoded"),
        }
    }
}

/// Codec module of one whole document file.
///
/// Layout, in order: a 16-byte magic, the [`storage::VERSION`], the
/// shared document part (which encodes the behavior pack, terrain, simulation
/// state and object arenas), and [`WorldCircuit::save`] (core configuration and
/// run state). `Settings` is game-level and is not part of a document file.
///
/// A decode checks the magic and the version before reading any table, checks
/// the behavior pack's schema and content hash, and lets
/// [`WorldCircuit::load`] reject an invalid configuration, an invalid rebuilt
/// netlist or a state that does not match it; the workspace is never handed a
/// half-decoded document.
pub mod storage {
    use ccineud_common::world::Document;

    use crate::world::StepControl;

    use super::{ServerDocumentPart, StorageError};

    /// Magic bytes at the start of every document file.
    pub const MAGIC: [u8; 16] = *b"__CCINEUD_SAVE__";

    /// Save-format version. Pre-alpha: the layout changes without migration.
    pub const VERSION: u16 = 2;

    /// Encodes one document file.
    pub fn encode(document: &Document<ServerDocumentPart>) -> Result<Vec<u8>, StorageError> {
        let _ = document;
        todo!("write the magic, version, shared part and core configuration/state")
    }

    /// Decodes one document file.
    ///
    /// [`StepControl`](crate::world::StepControl) is game-level and not saved,
    /// so the caller passes the current one; the restored circuit starts in the
    /// trapezoidal scheme with the window closed.
    ///
    /// A malformed file, a mismatching magic or version, a behavior pack whose
    /// hash does not match its tables, a core configuration that fails
    /// validation, a rebuilt netlist the core rejects and a state that does not
    /// fit it are all rejected. The mapping from
    /// [`WorldCircuit::load`](crate::world::WorldCircuit::load) failures is:
    /// `Codec → Malformed`, `Config → InvalidConfig`,
    /// `Core(_) → StateMismatch`. On success the runtime is built and the wire
    /// identities are assigned before the document is returned.
    ///
    /// Opening normalizes the run state: `sim.time` is the main-owned value from
    /// the save (the core carries no absolute time), the status becomes `Paused`
    /// even if the file was saved while running, and `frame_requested` starts
    /// `true` so the first tick produces a frame.
    pub fn decode(
        bytes: &[u8],
        step: StepControl,
    ) -> Result<Document<ServerDocumentPart>, StorageError> {
        let _ = (bytes, step);
        todo!("check the magic and version, decode the shared part, load the circuit and assign identities")
    }
}

#[cfg(test)]
mod tests {
    use super::WorkspaceError;

    #[test]
    fn workspace_errors_render_their_new_variants() {
        assert_eq!(
            WorkspaceError::BadParameter("step").to_string(),
            "invalid parameter: step"
        );
        assert_eq!(
            WorkspaceError::Core("boom".into()).to_string(),
            "runtime failure: boom"
        );
    }
}
