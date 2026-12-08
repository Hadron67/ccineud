//! Session table, handshake and per-client state.
//!
//! `Server` is a table of connections, not "the one renderer". Each connection
//! gets a stable [`ClientId`] and a [`ClientSession`] holding its protocol phase,
//! outbox, terrain view and selection. The workspace itself is not per session:
//! there is exactly one authoritative workspace, and every ready session sees
//! the same mirror of it.
//!
//! ## Lifecycle
//!
//! * a connection reported by the host creates a session in
//!   [`SessionPhase::AwaitingHello`];
//! * the first accepted [`ClientToServer::Hello`] checks the schema and content
//!   hash, queues `Welcome` (the registry) followed by the whole workspace, and
//!   moves the session to [`SessionPhase::Ready`];
//! * a ready session's messages are turned into [`Intent`]s in arrival order;
//!   the game loop applies them in the document phase;
//! * a protocol error closes only that session with a `Fatal`; other sessions and
//!   the workspace are unaffected.
//!
//! ## Ordering
//!
//! Messages are queued in the session's outbox in the order they are produced
//! and flushed in that order. The handshake queues the whole workspace before
//! any delta, so a session can never receive a delta that references a document
//! or object it has not seen. Terrain snapshots and frames obey the same rule:
//! their insertion update is queued first by the game loop.
//!
//! The outbox is bounded. A session that cannot keep up is disconnected rather
//! than silently losing messages, because a lost workspace delta makes a slot
//! handle address the wrong object and is not repairable by guessing.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use ccineud_common::proto::c2s::{
    ClientToServer, DocumentCommand, Selection, SimCommand, TerrainEdit, TerrainViewCommand,
};
use ccineud_common::proto::s2c::ServerToClient;
use ccineud_common::proto::{Message, ObjectRef};
use ccineud_common::registry::tile::MapPreset;
use ccineud_common::registry::{ContentHash, Registries, RegistryKey};
use ccineud_common::world::chunk::ChunkPos;
use ccineud_common::world::sync::WorkspaceDeltaUpdate;
use ccineud_common::world::DocId;

use crate::host::ConnectionId;
use crate::world::ServerWorkspace;

/// Stable identity of one connection inside main.
///
/// The handle is allocated when the connection is accepted and never reused. It
/// is main-internal: the wire only names documents and objects, never clients.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClientId(u64);

impl ClientId {
    /// Builds a client handle from a raw counter value.
    pub const fn new(value: u64) -> ClientId {
        ClientId(value)
    }

    /// Raw counter value.
    pub const fn value(self) -> u64 {
        self.0
    }
}

/// Protocol phase of one session.
///
/// The phase decides which messages the session may send; an out-of-phase
/// message is a protocol error and closes the session.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum SessionPhase {
    /// Connected but the handshake has not been accepted yet.
    AwaitingHello,
    /// Handshake accepted; commands and proposals are processed.
    Ready,
    /// The session is being closed; its outbox is flushed and then dropped.
    Closing,
}

/// Number of messages a session may accumulate before it is considered too slow.
///
/// The limit is on messages, not bytes: a single message can carry a whole
/// workspace, which is a legitimate spike. A session that exceeds it is closed
/// instead of dropping messages, because dropping a delta desynchronizes the
/// replica irreparably.
pub const MAX_OUTBOX_MESSAGES: usize = 256;

/// Failure to queue one message for a session.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum OutboxError {
    /// The client handle is vacant.
    VacantClient,
    /// The session is already closing.
    Closing,
    /// The outbox is full; the session must be disconnected.
    Full,
}

/// Per-client terrain window.
///
/// The view belongs to the session, not to the document: two sessions looking at
/// the same document may have different centers and radii. The server map's
/// tickets are the union of all views (see [`crate::terrain`]); this struct only
/// records one session's own window and what it has been sent.
///
/// Invariants:
/// * `sent` is a subset of the target window plus one retention ring;
/// * a position is either in `sent` or in `pending`, never in both;
/// * `radius` is already clamped by main.
#[derive(Clone, Debug, PartialEq)]
pub struct ClientTerrainView {
    /// Document whose terrain the session is looking at.
    pub doc: DocId,
    /// Center chunk of the visible window.
    pub center: ChunkPos,
    /// Clamped half-extent of the window, in chunks.
    pub radius: u32,
    /// Chunks this session already holds.
    pub sent: BTreeSet<ChunkPos>,
    /// Chunks that entered the window but are not ready to be sent yet.
    pub pending: VecDeque<ChunkPos>,
}

impl ClientTerrainView {
    /// A window that has not sent anything yet.
    pub fn new(doc: DocId, center: ChunkPos, radius: u32) -> ClientTerrainView {
        ClientTerrainView {
            doc,
            center,
            radius,
            sent: BTreeSet::new(),
            pending: VecDeque::new(),
        }
    }

    /// Whether a chunk lies inside the visible window.
    ///
    /// The window is square: Chebyshev distance from the center at most
    /// `radius`.
    pub fn contains(&self, pos: ChunkPos) -> bool {
        let _ = (self, pos);
        todo!("compare the Chebyshev distance against the radius")
    }

    /// Whether a chunk is still retained after the camera moved.
    ///
    /// Retention is one ring wider than the visible window
    /// ([`crate::terrain::RETENTION_MARGIN`]); a chunk in this ring is kept (not
    /// unloaded) so that small camera moves do not resend it, but it is not
    /// required to be loaded for this session.
    pub fn retains(&self, pos: ChunkPos) -> bool {
        let _ = (self, pos);
        todo!("compare the Chebyshev distance against radius plus the margin")
    }

    /// Resets the view for a new window on the same or another document.
    ///
    /// The sent set and the pending queue are cleared, because the stream is
    /// rebuilt from scratch for the new window. The old window's chunks are
    /// unloaded by the terrain phase.
    pub fn reset(&mut self, doc: DocId, center: ChunkPos, radius: u32) {
        self.doc = doc;
        self.center = center;
        self.radius = radius;
        self.sent.clear();
        self.pending.clear();
    }
}

/// One connected client.
///
/// The session owns only per-client state. Anything shared (documents, world
/// objects, terrain chunk data) stays in the authoritative workspace; a session
/// holds handles into it. When the connection ends the whole session is dropped,
/// which also drops its terrain view and selection.
#[derive(Debug)]
pub struct ClientSession {
    /// Stable client identity.
    pub id: ClientId,
    /// Host connection used to send frames and close the session.
    pub connection: ConnectionId,
    /// Protocol phase.
    pub phase: SessionPhase,
    /// Queued messages, in production order.
    pub outbox: VecDeque<ServerToClient>,
    /// Terrain window of this session, if it is looking at a map.
    pub terrain: Option<ClientTerrainView>,
    /// Current selection, mirrored for UI state and save-time defaults.
    pub selection: Selection,
}

impl ClientSession {
    /// Creates a session waiting for its handshake.
    pub fn new(id: ClientId, connection: ConnectionId) -> ClientSession {
        ClientSession {
            id,
            connection,
            phase: SessionPhase::AwaitingHello,
            outbox: VecDeque::new(),
            terrain: None,
            selection: Selection::default(),
        }
    }

    /// Queues one message, enforcing the backlog limit.
    pub fn enqueue(&mut self, message: ServerToClient) -> Result<(), OutboxError> {
        if self.phase == SessionPhase::Closing {
            return Err(OutboxError::Closing);
        }
        if self.outbox.len() >= MAX_OUTBOX_MESSAGES {
            return Err(OutboxError::Full);
        }
        self.outbox.push_back(message);
        Ok(())
    }

    /// Drains the outbox in production order.
    ///
    /// The flush phase encodes each message and hands it to the host. A message
    /// that fails to encode is a bug in the codec, not a client error; the
    /// session is closed and the failure is reported as a session-level
    /// diagnostic.
    pub fn take_outbox(&mut self) -> Vec<ServerToClient> {
        self.outbox.drain(..).collect()
    }
}

/// One intent produced by the session phase.
///
/// Session dispatch does not touch the workspace: it only validates the protocol
/// phase and translates the message into an intent. The document phase applies
/// intents in arrival order, which keeps all workspace mutation in one place and
/// makes the order independent of which client sent what.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionIntent {
    /// Session that produced the intent.
    pub client: ClientId,
    /// What to do.
    pub intent: Intent,
}

/// A request extracted from one client message.
///
/// Intents are *proposals*: the document and edit phases still validate them
/// against the authoritative workspace and the registry. A rejected intent
/// produces a diagnostic for [`SessionIntent::client`] and leaves the workspace
/// unchanged.
#[derive(Clone, Debug, PartialEq)]
pub enum Intent {
    /// Create a new document.
    NewDocument {
        /// Terrain preset, or the default one.
        preset: Option<RegistryKey<MapPreset>>,
    },
    /// Open a saved document from a path.
    OpenDocument {
        /// File path.
        path: Box<str>,
    },
    /// Close a document.
    CloseDocument {
        /// Target document.
        doc: DocId,
    },
    /// Make a document the shared active one.
    ActivateDocument {
        /// Target document.
        doc: DocId,
    },
    /// Save a document, optionally to a new path.
    SaveDocument {
        /// Target document.
        doc: DocId,
        /// New path, or `None` to save in place.
        path: Option<Box<str>>,
    },
    /// Validate and apply a batch of edit proposals.
    ApplyUpdates {
        /// Proposed workspace changes, in order.
        updates: Vec<WorkspaceDeltaUpdate>,
    },
    /// Paint tiles of a document's authoritative terrain.
    EditTerrain {
        /// Target document.
        doc: DocId,
        /// Cells to overwrite, in order.
        edits: Vec<TerrainEdit>,
    },
    /// Set the session's terrain window.
    SetTerrainView {
        /// Target document.
        doc: DocId,
        /// Center chunk.
        center: ChunkPos,
        /// Requested radius; main clamps it.
        radius: u32,
    },
    /// Clear the session's terrain window.
    ClearTerrainView {
        /// Document whose terrain is dropped.
        doc: DocId,
    },
    /// Apply a simulation command.
    Simulation {
        /// Target document.
        doc: DocId,
        /// The command.
        command: SimCommand,
    },
    /// Mirror a new selection.
    Select {
        /// Target document.
        doc: DocId,
        /// New selection.
        selection: Selection,
    },
    /// Produce a frame even while the document is paused.
    RequestFrame {
        /// Target document.
        doc: DocId,
    },
    /// Resend the whole workspace to the requesting session only.
    RequestWorkspace,
    /// Rebuild the content registry; only legal while the workspace is empty.
    ReloadContent,
    /// Revert the last build edit of a document.
    Undo {
        /// Target document.
        doc: DocId,
    },
    /// Reapply the last undone edit of a document.
    Redo {
        /// Target document.
        doc: DocId,
    },
    /// Answer a liveness check.
    Ping {
        /// Nonce to echo.
        nonce: u32,
    },
}

/// Protocol violation of one session.
///
/// Every variant closes the offending session with `Fatal`; none of them touches
/// the workspace or another session.
#[derive(Clone, Debug, PartialEq)]
pub enum ProtocolError {
    /// A message in the wrong direction was delivered to the server.
    WrongDirection,
    /// The message is not legal in the session's current phase.
    UnexpectedPhase {
        /// Current phase.
        phase: SessionPhase,
    },
    /// The client speaks a different framing version.
    VersionMismatch {
        /// Version announced by the client.
        peer: u16,
        /// Version of this build.
        local: u16,
    },
    /// The client was built against a different registry schema.
    SchemaMismatch {
        /// Schema announced by the client.
        peer: u16,
        /// Schema of the authoritative registry.
        local: u16,
    },
    /// The client was built against different content.
    ContentMismatch {
        /// Content hash announced by the client.
        peer: ContentHash,
        /// Content hash of the authoritative registry.
        local: ContentHash,
    },
    /// The frame could not be decoded.
    Malformed(Box<str>),
}

impl core::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ProtocolError::WrongDirection => f.write_str("message has the wrong direction"),
            ProtocolError::UnexpectedPhase { phase } => {
                write!(f, "message is not allowed in phase {phase:?}")
            }
            ProtocolError::VersionMismatch { peer, local } => {
                write!(f, "protocol version {peer} does not match {local}")
            }
            ProtocolError::SchemaMismatch { peer, local } => {
                write!(f, "content schema {peer} does not match {local}")
            }
            ProtocolError::ContentMismatch { .. } => f.write_str("content hash does not match"),
            ProtocolError::Malformed(message) => write!(f, "malformed message: {message}"),
        }
    }
}

/// The connection table.
///
/// Sessions are stored in a map keyed by [`ClientId`]; iteration is in client
/// order, which is the deterministic order the loop uses for flushing and
/// broadcasting.
#[derive(Debug)]
pub struct ConnectionManager {
    /// Live sessions by client.
    sessions: BTreeMap<ClientId, ClientSession>,
    /// Connection to client lookup.
    connections: BTreeMap<ConnectionId, ClientId>,
    /// Next client handle to hand out.
    next_client: u64,
}

impl ConnectionManager {
    /// An empty connection table.
    pub fn new() -> ConnectionManager {
        ConnectionManager {
            sessions: BTreeMap::new(),
            connections: BTreeMap::new(),
            next_client: 0,
        }
    }

    /// Registers a new connection and creates its session.
    ///
    /// The session starts in [`SessionPhase::AwaitingHello`] and cannot do
    /// anything but handshake until it is accepted.
    pub fn connect(&mut self, connection: ConnectionId) -> ClientId {
        let _ = connection;
        todo!("allocate a ClientId and insert the awaiting session")
    }

    /// Removes the session of a closed connection and returns it.
    ///
    /// The caller tears down the session's terrain view and tickets. A
    /// connection the server does not know yields `None`.
    pub fn disconnect_connection(&mut self, connection: ConnectionId) -> Option<ClientSession> {
        let _ = connection;
        todo!("look up and remove the session by connection")
    }

    /// Removes one session by client handle and returns it.
    ///
    /// Used when main itself decides to disconnect a session (a slow outbox, a
    /// fatal protocol error). The caller closes the host connection and drops the
    /// terrain view and tickets of the session.
    pub fn disconnect_client(&mut self, client: ClientId) -> Option<ClientSession> {
        let _ = client;
        todo!("remove the session and its connection mapping")
    }

    /// One session by client handle.
    pub fn session(&self, client: ClientId) -> Option<&ClientSession> {
        self.sessions.get(&client)
    }

    /// Mutable access to one session.
    pub fn session_mut(&mut self, client: ClientId) -> Option<&mut ClientSession> {
        self.sessions.get_mut(&client)
    }

    /// The client of one connection, if it is live.
    pub fn client_for_connection(&self, connection: ConnectionId) -> Option<ClientId> {
        self.connections.get(&connection).copied()
    }

    /// Iterates over live sessions in client order.
    pub fn iter(&self) -> impl Iterator<Item = &ClientSession> + '_ {
        self.sessions.values()
    }

    /// Iterates mutably over live sessions in client order.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut ClientSession> + '_ {
        self.sessions.values_mut()
    }

    /// Iterates over sessions that completed the handshake.
    pub fn ready(&self) -> impl Iterator<Item = &ClientSession> + '_ {
        self.sessions
            .values()
            .filter(|session| session.phase == SessionPhase::Ready)
    }

    /// Number of live sessions.
    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    /// Whether no connection is live.
    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    /// Queues one message for one session.
    ///
    /// A full outbox returns [`OutboxError::Full`]; the caller disconnects the
    /// session instead of dropping the message.
    pub fn enqueue(
        &mut self,
        client: ClientId,
        message: ServerToClient,
    ) -> Result<(), OutboxError> {
        let session = self
            .sessions
            .get_mut(&client)
            .ok_or(OutboxError::VacantClient)?;
        session.enqueue(message)
    }

    /// Starts closing a session: no message is accepted any more, but the
    /// already queued ones are still flushed.
    pub fn close(&mut self, client: ClientId) {
        if let Some(session) = self.sessions.get_mut(&client) {
            session.phase = SessionPhase::Closing;
        }
    }

    /// Handles one decoded message of one session and returns its intents.
    ///
    /// Handshake messages are answered directly by queueing `Welcome` and the
    /// whole workspace. Any protocol violation queues `Fatal`, marks the session
    /// closing and produces no intent. The function never mutates the workspace;
    /// it only reads it to validate handles and to build the initial mirror.
    pub fn on_message(
        &mut self,
        client: ClientId,
        message: Message,
        registries: &Registries,
        workspace: &ServerWorkspace,
    ) -> Vec<SessionIntent> {
        let _ = (client, message, registries, workspace);
        todo!("check the phase and direction, accept the handshake, translate the message")
    }

    /// Accepts a handshake and queues the initial mirror.
    ///
    /// The check covers the protocol version, the registry schema and the
    /// content hash. On success the session becomes ready and receives
    /// `Welcome` followed by exactly one whole workspace, so no later delta can
    /// reference an object it has not seen.
    fn accept_handshake(
        &mut self,
        client: ClientId,
        schema: u16,
        content: ContentHash,
        registries: &Registries,
        workspace: &ServerWorkspace,
    ) -> Result<(), ProtocolError> {
        let _ = (client, schema, content, registries, workspace);
        todo!("validate the handshake and queue Welcome followed by Workspace")
    }

    /// Queues `Fatal` for a protocol error and marks the session closing.
    fn fatal(&mut self, client: ClientId, error: ProtocolError) {
        let _ = client;
        let message = error.to_string();
        let _ = message;
        todo!("queue a fatal message and close the session")
    }

    /// Translates one ready-session message into an intent.
    ///
    /// Document slots are checked here against the authoritative workspace;
    /// object handles inside proposals are checked by the edit phase. A message
    /// that does not name an existing document is dropped with a diagnostic for
    /// the session rather than becoming an intent.
    fn translate(
        &self,
        client: ClientId,
        message: ClientToServer,
        workspace: &ServerWorkspace,
    ) -> Option<SessionIntent> {
        let _ = (client, message, workspace);
        todo!("translate a ready-session command into an intent")
    }
}

impl Default for ConnectionManager {
    fn default() -> ConnectionManager {
        ConnectionManager::new()
    }
}

/// Converts a document command into its intent.
///
/// Kept separate so that the session phase can reject malformed document
/// commands without duplicating the mapping in the dispatcher.
pub fn document_intent(command: DocumentCommand) -> Intent {
    match command {
        DocumentCommand::New { preset } => Intent::NewDocument { preset },
        DocumentCommand::Open { path } => Intent::OpenDocument { path },
        DocumentCommand::Close { doc } => Intent::CloseDocument { doc },
        DocumentCommand::Activate { doc } => Intent::ActivateDocument { doc },
    }
}

/// Converts a terrain view command into its intent.
pub fn terrain_view_intent(command: TerrainViewCommand) -> Intent {
    match command {
        TerrainViewCommand::Set {
            doc,
            center,
            radius,
        } => Intent::SetTerrainView {
            doc,
            center,
            radius,
        },
        TerrainViewCommand::Clear { doc } => Intent::ClearTerrainView { doc },
    }
}

/// Whether one object reference names an object that still exists.
///
/// Selection is session-private and may become stale when a document closes or
/// an object is deleted; the session phase uses this to drop stale references
/// instead of forwarding them.
pub fn object_exists(workspace: &ServerWorkspace, doc: DocId, object: ObjectRef) -> bool {
    let _ = (workspace, doc, object);
    todo!("resolve the object handle in the document's world")
}
