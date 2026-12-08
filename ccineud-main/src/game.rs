//! Main-side composition root and the single main loop.
//!
//! [`Game`] owns everything main has: the immutable content registry, the
//! authoritative [`ServerWorkspace`], the connection table, the document, edit,
//! terrain, simulation and sync subsystems, and the loop budget. It implements
//! `MainHandler`: the host calls [`Game::main_loop`] once per iteration with a
//! batch of [`HostEvent`]s, and the loop processes a bounded amount of work and
//! returns.
//!
//! ## Loop phases
//!
//! Each call performs the same fixed sequence:
//!
//! 1. **events** — connections, messages, clock and I/O completions, bounded in
//!    number and bytes so one client cannot starve the others;
//! 2. **sessions** — protocol dispatch and handshake only, producing
//!    [`SessionIntent`]s; no document work happens here;
//! 3. **documents** — apply intents in arrival order: open/save/close/activate,
//!    proposals, terrain edits and simulation commands; failed intents produce
//!    diagnostics, not rollbacks of unrelated changes;
//! 4. **terrain** — aggregate view tickets, tick the authoritative maps, submit
//!    storage requests and stream chunks to sessions;
//! 5. **simulation** — advance running documents within the budget and produce
//!    frames and diagnostics for the sync phase;
//! 6. **sync** — broadcast the accumulated workspace deltas and serve whole
//!    workspace resend requests;
//! 7. **flush** — encode every outbox in order, submit host requests and reclaim
//!    completed ones.
//!
//! Determinism: within one tick, events keep their arrival order, documents are
//! visited by ascending slot, sessions by ascending client handle, and terrain
//! chunks by ascending coordinates. A replay with the same initial state and the
//! same event sequence therefore produces the same frames.
//!
//! ## Content lifecycle
//!
//! At startup main builds the registry from its [`RegistryProvider`], validates
//! it and computes the content hash. A reload is only accepted while the
//! workspace is empty; connected sessions are told to handshake again with
//! `ContentReplaced`. The handshake checks schema and content hash.
//!
//! ## Failure policy
//!
//! Nothing in this module may panic. Malformed protocol messages close the
//! offending session with `Fatal`; illegal edits produce diagnostics; a
//! corrupted save is rejected without touching the workspace; a failed storage
//! read becomes a diagnostic and a retry decision. The loop never blocks and
//! never busy-waits on the host.

use ccineud_common::proto::s2c::{DiagnosticWire, ServerToClient};
use ccineud_common::proto::SchemaTag;
use ccineud_common::registry::{ContentHash, ContentIssue, Registries};
use ccineud_common::world::DocId;

use crate::document::DocumentManager;
use crate::edit::EditSystem;
use crate::host::{Host, HostEvent};
use crate::server::{Server, SessionIntent};
use crate::sim::SimSystem;
use crate::sync::SyncSystem;
use crate::terrain::TerrainSystem;
use crate::world::{ServerWorkspace, WorkspaceError};

/// Source of the immutable content registry.
///
/// The game logic never embeds content: it asks the provider for the registries
/// once at startup and again only on an accepted reload. The provider may build
/// the content pack on the spot or return a previously validated clone; the
/// returned value must already be deterministic and internally consistent,
/// because [`Game::new`] validates it instead of rebuilding it.
pub trait RegistryProvider {
    /// Current registries of the session.
    ///
    /// The returned value is cloned into the game; the provider keeps ownership
    /// of its own copy. The same content source must always return the same
    /// schema and content hash.
    fn registries(&self) -> Registries;
}

/// Failure to create a [`Game`].
///
/// Startup is the only place where invalid content can stop the game; afterwards
/// every error is a diagnostic or a session-level failure.
#[derive(Debug)]
pub enum StartupError {
    /// The registry failed cross-table validation.
    ContentRejected(Vec<ContentIssue>),
    /// The registry's stored hash does not match a freshly computed one.
    HashMismatch {
        /// Hash stored in the registry.
        stored: ContentHash,
        /// Hash computed from the tables.
        computed: ContentHash,
    },
}

impl core::fmt::Display for StartupError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            StartupError::ContentRejected(issues) => {
                write!(f, "content registry is invalid ({} issue(s))", issues.len())
            }
            StartupError::HashMismatch { .. } => f.write_str("content hash does not match"),
        }
    }
}

/// Bounds of one loop iteration.
///
/// The budget keeps one client or one large document from starving the rest of
/// the work. Work that does not fit is left for the next call; the loop never
/// spins to catch up.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct LoopBudget {
    /// Maximum host events processed per call.
    pub max_events: usize,
    /// Maximum message bytes decoded per call.
    pub max_message_bytes: usize,
    /// Maximum documents advanced per simulation phase.
    pub max_documents: usize,
    /// Maximum snapshots streamed per session per call.
    pub max_snapshots_per_session: usize,
}

impl Default for LoopBudget {
    fn default() -> LoopBudget {
        LoopBudget {
            max_events: 256,
            max_message_bytes: 8 * 1024 * 1024,
            max_documents: 64,
            max_snapshots_per_session: crate::terrain::SNAPSHOTS_PER_FLUSH,
        }
    }
}

/// Main-side composition root.
///
/// The authoritative workspace is [`Workspace`](ccineud_common::world::Workspace)
/// with [`crate::world::DocumentRuntime`] as the per-document extra data: every document pairs
/// the shared part, which is mirrored to render by
/// [`ccineud_common::world::sync::WorkspaceDeltaUpdate`], with main's private
/// extra data (authoritative terrain, compiled circuit, bindings and simulation
/// state). Terrain chunks are not part of the shared part; only their metadata
/// is.
///
/// The session table holds transport state for N connections. Nothing in the
/// game is specialized to exactly one render connection: every loop that sends
/// something iterates all ready sessions.
///
/// Invariants:
/// * every occupied document slot carries a runtime whose terrain and circuit
///   match that document's shared part, and a vacant slot carries none;
/// * every session's terrain view names an occupied document, and its sent set
///   is a subset of the target window;
/// * the content registry is the same for every document in the workspace;
/// * the game never holds a pending request that a cancelled operation cannot
///   recognize.
pub struct Game<'a> {
    /// Registry source for new documents and content reloads.
    registry_source: &'a dyn RegistryProvider,
    /// Immutable content of the session; replaced only by [`Game::reload_content`].
    registries: Registries,
    /// Schema and content hash of `registries`, checked in the handshake.
    content: SchemaTag,
    /// Authoritative workspace mirrored to render; `DocumentRuntime` is main's
    /// per-document extra data.
    workspace: ServerWorkspace,
    /// Connection table and per-client state.
    server: Server,
    /// Document lifecycle and asynchronous file requests.
    documents: DocumentManager,
    /// Edit validation, application and undo history.
    edits: EditSystem,
    /// Terrain tickets, chunk storage requests and streaming.
    terrain: TerrainSystem,
    /// Simulation control, stepping, diagnostics and frames.
    sim: SimSystem,
    /// Authoritative delta queue and resend requests.
    sync: SyncSystem,
    /// Per-iteration work bounds.
    budget: LoopBudget,
    /// Wall-clock value of the last clock event, used to derive the loop delta.
    last_clock_millis: Option<u64>,
    /// Encoded messages received in the event phase, decoded by the session
    /// phase so that protocol dispatch stays out of event collection.
    inbox: Vec<(crate::host::ConnectionId, Box<[u8]>)>,
    /// Session-level diagnostics that do not belong to a document.
    session_diagnostics: Vec<DiagnosticWire>,
}

impl<'a> Game<'a> {
    /// Builds the game from a registry source.
    ///
    /// The registry is validated and its content hash checked once; a rejected
    /// registry is the only startup failure. The workspace starts empty, the
    /// server table has no connections and the loop clock is unset until the
    /// first clock event.
    pub fn new(registry_source: &'a dyn RegistryProvider) -> Result<Game<'a>, StartupError> {
        let _ = registry_source;
        todo!("validate the registry and build the empty subsystem set")
    }

    /// This is the main entry point of the game; the host calls it in its event
    /// loop.
    ///
    /// One call handles a bounded batch of events and advances one tick. The
    /// method must return promptly: every host request is queued, never awaited,
    /// and work that does not fit the budget is deferred to the next call.
    pub fn main_loop<H: Host>(&mut self, host: &mut H, events: &[HostEvent]) {
        let _ = (host, events);
    }

    /// Replaces the content registry while the workspace is empty.
    ///
    /// Connected sessions are told to handshake again. The call is rejected when
    /// any document is open, because every document is bound to the content it
    /// was opened with; no session is disconnected by a rejection.
    pub fn reload_content(&mut self) -> Result<(), StartupError> {
        let _ = self;
        todo!("rebuild from the provider, validate and notify the sessions")
    }

    /// Checks the workspace-wide invariants.
    ///
    /// A diagnostic entry point for debug builds and integration tests; the loop
    /// itself assumes the invariants hold and does not pay for the walk.
    pub fn check_invariants(&self) -> Result<(), WorkspaceError> {
        self.workspace.check_invariants()
    }

    /// Handles one completed file read.
    ///
    /// An open completion is decoded and inserted in the document phase; a
    /// failure is reported to the session that asked for the open. Unknown
    /// request ids are discarded. The insertion delta is queued for the sync
    /// phase rather than sent immediately, so the document insertion always
    /// precedes any terrain or frame message referring to it.
    fn on_file_read(
        &mut self,
        host: &mut impl Host,
        request: crate::host::FileRequestId,
        result: Result<Box<[u8]>, crate::host::HostError>,
    ) {
        let _ = (host, request, result);
        todo!("dispatch the file read completion to the document manager")
    }

    /// Handles one completed file write.
    ///
    /// A successful save updates the document's path, title and dirty flag and
    /// queues `Saved` for the requesting session; a failed save keeps the dirty
    /// flag and queues the failure. Unknown request ids are discarded.
    fn on_file_written(
        &mut self,
        request: crate::host::FileRequestId,
        result: Result<(), crate::host::HostError>,
    ) {
        let _ = (request, result);
        todo!("dispatch the file write completion to the document manager")
    }

    /// Records one received frame for the session phase.
    ///
    /// The session phase is split from the document phase on purpose: protocol
    /// dispatch cannot mutate the workspace, so a malformed message is rejected
    /// before anything is applied.
    fn on_message(&mut self, connection: crate::host::ConnectionId, frame: Box<[u8]>) {
        self.inbox.push((connection, frame));
    }

    /// Applies one session intent in the document phase.
    ///
    /// Intents are applied in the order they were produced, which is the arrival
    /// order of the messages that produced them. An intent that fails yields a
    /// diagnostic for its session and leaves every other change untouched.
    fn apply_intent(&mut self, intent: SessionIntent) {
        let _ = intent;
        todo!("route a session intent to documents, edits, terrain or simulation")
    }

    /// Handles a connection that the host accepted.
    fn on_connect(&mut self, connection: crate::host::ConnectionId) {
        let _ = connection;
        todo!("create a session for the connection")
    }

    /// Reclaims the session of a closed connection.
    fn on_disconnect(&mut self, connection: crate::host::ConnectionId) {
        let _ = connection;
        todo!("drop the session, its terrain view and its request references")
    }

    /// Advances the loop clock and returns the wall-clock delta in milliseconds.
    ///
    /// The first clock event only establishes the reference and yields zero. The
    /// value is clamped so that a long suspension of the host does not cause a
    /// burst of simulation steps.
    fn on_clock(&mut self, now_millis: u64) -> f64 {
        let _ = (self, now_millis);
        todo!("convert the host clock event into a clamped loop delta")
    }

    /// Runs the session phase over the collected intents.
    ///
    /// This phase never mutates the workspace; it only translates messages and
    /// queues protocol-level responses (welcome, workspace, pong, fatal).
    fn session_phase(&mut self, intents: &mut Vec<SessionIntent>) {
        let _ = (self, intents);
        todo!("decode the inbox and collect intents")
    }

    /// Runs the document phase.
    ///
    /// Applies intents, performs the asynchronous file completions and updates
    /// runtimes. The loop visits intents in order; documents are only touched
    /// through [`ServerWorkspace`] so the runtime invariants stay in one place.
    fn document_phase(&mut self, host: &mut impl Host, intents: Vec<SessionIntent>) {
        let _ = (self, host, intents);
        todo!("apply intents and document work")
    }

    /// Runs the terrain phase.
    ///
    /// First recomputes the tickets from the session views, then ticks the maps,
    /// then submits the storage requests and finally streams the ready chunks.
    /// The drain happens even with no view open so pending lists cannot grow
    /// without bound.
    fn terrain_phase(&mut self, host: &mut impl Host) {
        let _ = (self, host);
        todo!("apply views, tick maps, submit requests and stream chunks")
    }

    /// Runs the simulation phase.
    ///
    /// Advances running documents within [`crate::sim::SimBudget`], collects diagnostics and
    /// frames, and updates the shared document status. Frames of documents no
    /// session is looking at are discarded instead of queued.
    fn simulation_phase(&mut self, wall_dt_ms: f64) {
        let _ = (self, wall_dt_ms);
        todo!("advance running documents and enqueue frames")
    }

    /// Runs the sync phase.
    ///
    /// Broadcasts the accumulated authoritative deltas and serves whole-workspace
    /// resend requests. Must run before the flush, after every change of the tick
    /// has been recorded.
    fn sync_phase(&mut self) {
        let _ = self;
        todo!("flush the delta queue and handle resend requests")
    }

    /// Runs the flush phase.
    ///
    /// Encodes every session outbox in order, submits the queued host requests
    /// and reclaims completed ones. A session whose outbox overflows is closed
    /// rather than losing messages.
    fn flush_phase(&mut self, host: &mut impl Host) {
        let _ = (self, host);
        todo!("encode outboxes and submit host requests")
    }

    /// Queues one message for a session, closing it on backlog overflow.
    ///
    /// This is the single place that decides what happens when a session cannot
    /// keep up: order and completeness win over liveness, so the session is
    /// disconnected. The workspace is not affected.
    fn send(&mut self, client: crate::server::ClientId, message: ServerToClient) {
        let _ = (self, client, message);
        todo!("enqueue the message or disconnect the slow session")
    }

    /// Collects the documents some session is currently looking at.
    ///
    /// Used by the simulation phase to decide whether a frame is worth building.
    /// The walk is over the session table, in client order.
    fn viewed_documents(&self) -> std::collections::BTreeSet<DocId> {
        let _ = self;
        todo!("collect the documents of all session terrain views")
    }
}
