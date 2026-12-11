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
//! `ServerWorkspace::tick` is the document owner: it applies the previous
//! connection tick's intents, ticks every document (which applies edits and
//! advances simulation) and encodes the requested saves.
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

use ccineud_common::proto::c2s::{SimCommand, WorkspaceCommand};
use ccineud_common::proto::element::{WorldUpdate, WorldUpdateRequest};
use ccineud_common::proto::s2c::{DiagnosticWire, DocumentDelta, Frame, ServerToClient, Severity};
use ccineud_common::proto::{CreatedObject, DocumentIds};
use ccineud_common::world::terrain::TerrainError;
use ccineud_common::world::{DocId, Document, SharedDocumentPart, Workspace, WorldError};
use ccineud_core::diag::Severity as CoreSeverity;

use crate::clock::{Clock, TickInfo};
use crate::connection::ConnectionManager;
use crate::content::ContentPack;
use crate::file_io::{FileIo, FileWrite};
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
    /// and is queued for broadcast; the document becomes `Faulted`. A later
    /// successful commit is the recovery path and returns the document to
    /// `Paused`. A core failure is not reported as a rejected command: the
    /// authoritative world has changed.
    ///
    /// When the commit reports [`ccineud_core::world::DirtyLevel::Numeric`] or
    /// [`ccineud_core::world::DirtyLevel::Structure`], the document opens an
    /// implicit-Euler window of `transient_window_s` seconds through
    /// [`WorldCircuit::set_scheme_window`] so a switching operation does not
    /// ring under the trapezoidal rule. The window length comes from
    /// [`Settings::transient_window_s`].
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
        transient_window_s: f64,
    ) -> Result<(), WorkspaceError> {
        let _ = (doc, update, transient_window_s);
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
        transient_window_s: f64,
    ) -> RequestOutcome {
        let _ = (doc, requests, transient_window_s);
        todo!("apply the request list in order and report the applied prefix")
    }

    /// Applies an ordered iterator of authoritative updates to one document.
    ///
    /// The steps are applied in order. On success the accumulated circuit edits
    /// are committed once at the end. If a step fails, the already applied
    /// prefix is committed and queued for broadcast before the error is
    /// returned: earlier steps are never rolled back. A core assembly or commit
    /// failure keeps the applied world updates and faults the document; the
    /// command is treated as applied (or partially applied) by the caller.
    ///
    /// Any accepted world step sets [`SharedDocumentPart::dirty`] and queues one
    /// [`DocumentDelta::Meta`] on the false-to-true transition.
    fn apply_steps<I>(
        doc: &mut Document<Self>,
        steps: I,
        transient_window_s: f64,
    ) -> Result<(), WorkspaceError>
    where
        I: IntoIterator<Item = WorldUpdate>,
    {
        let _ = (doc, steps, transient_window_s);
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
    /// [`ServerWorkspace::tick`], and `shared.world.sim` holds the mirrored run
    /// state. In order, the tick:
    /// 1. does nothing for `Faulted`, clearing pending paused-step time;
    /// 2. for `Running`, advances `1 / info.target_tps` simulation seconds with
    ///    at most `sim.steps_per_tick` core steps; the nominal step size is
    ///    `1 / (info.target_tps * sim.steps_per_tick)`. No simulation time is
    ///    carried into the next tick: if the core stops early, the next tick
    ///    starts from the accepted time;
    /// 3. for `Paused`, advances toward `sim.time + pending_sim_time` with the
    ///    same step budget; the remaining time stays in `pending_sim_time` until
    ///    `CancelStep`, `Run` or `Pause` clears it;
    /// 4. after accepted steps, updates `sim.time` and coalesces the result into
    ///    one [`DocumentDelta::Sim`]; if at least one step was accepted or
    ///    `frame_requested` is set, builds a frame and queues it on every ready
    ///    session;
    /// 5. replaces the document diagnostics from
    ///    [`WorldCircuit::diagnostics`] plus this tick's
    ///    [`ccineud_core::world::StepReport::warnings`] and queues `Diagnostics`
    ///    when the list changed; a core error faults the document and keeps its
    ///    diagnostics.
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

/// The authoritative workspace held by main.
///
/// The struct is a thin, invariant-preserving wrapper around
/// `Workspace<ServerDocumentPart>`: it is the only place that inserts or removes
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
    ws: Workspace<ServerDocumentPart>,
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
    /// is the game-level settings: `config` is the initial configuration of a
    /// new document, and `transient_window_s` is passed to every applied edit.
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
    /// In order, it:
    /// 1. applies the [`FileOutcome`](crate::file_io::FileOutcome)s published by
    ///    the previous [`FileIo::tick`] (insert an opened document, update the tab
    ///    metadata of a saved one and clears its dirty flag, drop a failed one), applies the previous
    ///    connection tick's [`WorkspaceCommand`]s and queues
    ///    `NewDocument`/`CloseDocument` for the sessions; every command is
    ///    answered on the originating session with exactly one `CommandResult`,
    ///    including `PartiallyApplied` for a failed edit list;
    /// 2. visits the documents in workspace (tab) order and calls
    ///    [`ServerDocumentPart::tick`];
    /// 3. reads the previous connection tick's `Save` intents, encodes the
    ///    documents after all edits are applied with [`DocumentStorage`] and
    ///    publishes the bytes in [`ServerWorkspace::file_writes`];
    /// 4. removes closed documents and calls
    ///    [`FileIo::cancel_document`](crate::file_io::FileIo::cancel_document) so
    ///    in-flight saves for them are answered with a failure; their terrain is
    ///    part of the shared world, so there is no separate terrain cleanup;
    /// 5. drains every document's `pending_updates` and sends `DocumentUpdate`
    ///    values in order; simulation deltas and frames queued by the document
    ///    ticks leave in the same outbox flush.
    ///
    /// The document-level commands and file outcomes are one tick old: they were
    /// published by members that run later in the same tick. The messages queued
    /// here are sent by the final [`ConnectionManager::tick`] of this tick.
    ///
    /// `settings` is game-level: `config` is the initial configuration of a
    /// newly created document and `transient_window_s` is passed to edits. An
    /// opened document takes its configuration from the save and normalizes
    /// `sim.time` to the core state time, `status = Paused` and
    /// `frame_requested = true`.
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
/// [`WorldCircuit::load`] reject a state that does not match the rebuilt
/// netlist; the workspace is never handed a half-decoded document.
pub mod storage {
    use ccineud_common::world::Document;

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
    /// A malformed file, a mismatching magic or version, a behavior pack whose
    /// hash does not match its tables and a state that does not fit the rebuilt
    /// netlist are all rejected. On success the runtime is built and the wire
    /// identities are assigned before the document is returned.
    ///
    /// Opening normalizes the run state: `sim.time` is taken from the core
    /// `State` (the core is authoritative), the status becomes `Paused` even if
    /// the file was saved while running, and `frame_requested` starts `true` so
    /// the first tick produces a frame.
    pub fn decode(bytes: &[u8]) -> Result<Document<ServerDocumentPart>, StorageError> {
        let _ = bytes;
        todo!("check the magic and version, decode the shared part, load the circuit and assign identities")
    }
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
            WorkspaceError::BadParameter("step").to_string(),
            "invalid parameter: step"
        );
        assert_eq!(
            WorkspaceError::Core("boom".into()).to_string(),
            "runtime failure: boom"
        );
    }
}
