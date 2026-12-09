//! Session table, handshake and per-client play state.
//!
//! [`ConnectionManager`] is a table of connections, not "the one renderer". Each
//! connection gets a stable [`ClientId`] and a [`ClientConnection`] holding its
//! protocol phase, outbox and per-document [`DocPlayState`]. The workspace itself
//! is not per session: there is exactly one authoritative workspace, and every
//! ready session sees the same mirror of it.
//!
//! ## Lifecycle
//!
//! * a connection reported by the host creates a session in
//!   [`ClientState::AwaitingHello`];
//! * the first accepted `Hello` checks the schema and content hash, queues
//!   `Welcome` and the whole workspace, and moves the session to
//!   [`ClientState::Ready`];
//! * a ready session's messages are decoded and published as [`SessionIntent`]s
//!   (document/edit/simulation work), [`FileIntent`]s (`Open`/`Save`) and reload
//!   requests; the terrain view command is applied to the session's own
//!   [`DocPlayState::desired`] and goes nowhere else;
//! * a protocol error closes only that session with a `Fatal`; other sessions and
//!   the workspace are unaffected.
//!
//! ## Tick coupling
//!
//! `ConnectionManager::tick` runs last in the fixed tick order and is the only
//! outbox sending point: every message queued by the workspace, the file layer
//! and the terrain tick during the same tick is encoded and handed to the host
//! here. The intents and the terrain `desired` views it publishes are read by the
//! workspace and terrain ticks of the **next** tick. That one-tick delay is
//! deliberate: the view and edit proposals received this tick are applied
//! together with the next tick's document state.
//!
//! ## Ordering
//!
//! Messages are queued in the session's outbox in the order they are produced and
//! flushed in that order. The handshake queues the whole workspace before any
//! delta, so a session can never receive a delta that references a document or
//! object it has not seen. Terrain snapshots and frames obey the same rule: their
//! insertion update is queued first by the workspace tick.

use std::collections::{BTreeSet, VecDeque};

use ccineud_common::proto::buffer::ChannelBuffer;
use ccineud_common::proto::c2s::{ClientToServer, SimCommand, TerrainEdit};
use ccineud_common::proto::s2c::ServerToClient;
use ccineud_common::registry::tile::MapPreset;
use ccineud_common::registry::RegistryKey;
use ccineud_common::world::chunk::ChunkPos;
use ccineud_common::world::sync::WorkspaceDeltaUpdate;
use ccineud_common::world::DocId;
use ccineud_util::slab::Slab;

use crate::content::Content;
use crate::host::{ConnectionId, Host, HostEvent};
use crate::world::ServerWorkspace;

/// Handle of one connected client.
///
/// The value is the session slot of the connection table and is stable for the
/// lifetime of the session. It is main-internal and never appears on the wire.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClientId(u32);

impl ClientId {
    /// Builds a client handle from a raw session slot.
    pub const fn new(index: u32) -> ClientId {
        ClientId(index)
    }

    /// Raw session slot.
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// The terrain window one session currently wants and already owns.
///
/// A view is a square window: `center` is the center chunk and `radius` is its
/// half-extent in chunks. There are no loading levels; a claimed chunk is either
/// loaded or not.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct TerrainView {
    /// Center chunk of the window.
    pub center: ChunkPos,
    /// Half-extent of the window, in chunks.
    pub radius: u32,
}

/// Per-document terrain state of one session.
///
/// The session table writes [`DocPlayState::desired`]; the document's
/// `ServerChunkMap::tick` writes [`DocPlayState::applied`]. The map moves loading
/// tickets only when the two differ, so a repeated `Set` with the same center and
/// radius is a no-op and a ticket is added once and removed once.
///
/// `scan` is not a sent set: it is only the cursor of the not-yet-streamed part
/// of a view change, used to bound the snapshots one tick may enqueue. A camera
/// jump without it can fill the outbox and close the session.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct DocPlayState {
    /// View the session asked for; written by `ConnectionManager::tick`.
    pub desired: Option<TerrainView>,
    /// View whose loading tickets are in the map; written by `ServerChunkMap::tick`.
    pub applied: Option<TerrainView>,
    /// Remaining new chunks of the current view change, if it is being scanned.
    pub scan: Option<(ChunkPos, u32)>,
}

/// Terrain state of one ready session, indexed by document slot.
#[derive(Debug, Default)]
pub struct ClientPlayState {
    /// Per-document play state; a missing entry means `desired == applied == None`.
    doc_states: Slab<DocPlayState>,
}

impl ClientPlayState {
    /// The play state of one document, or `None` when the session never looked at
    /// it.
    pub fn play_state(&self, doc: DocId) -> Option<&DocPlayState> {
        self.doc_states.get(doc.index())
    }

    /// Mutable play state of one document, or `None` when the session never
    /// looked at it.
    pub fn play_state_mut(&mut self, doc: DocId) -> Option<&mut DocPlayState> {
        self.doc_states.get_mut(doc.index())
    }

    /// Gets the play state of a document, creating the default entry first.
    ///
    /// Used by `ConnectionManager::tick` when the session sets the first view of
    /// a document.
    pub fn play_state_or_default(&mut self, doc: DocId) -> &mut DocPlayState {
        let _ = (self, doc);
        todo!("intern a default play state at the document slot")
    }
}

/// Protocol phase of one session.
///
/// The phase decides which messages the session may send; an out-of-phase
/// message is a protocol error and closes the session.
#[derive(Debug)]
pub enum ClientState {
    /// Connected but the handshake has not been accepted yet.
    AwaitingHello,
    /// Handshake accepted; commands and proposals are processed.
    Ready(ClientPlayState),
    /// The session is being closed; its outbox is flushed and then dropped.
    Closing,
}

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

/// One connected client.
///
/// The session owns only per-client state. Anything shared (documents, world
/// objects, terrain chunk data) stays in the authoritative workspace; a session
/// holds handles into it. When the connection ends the whole session is dropped,
/// which also drops its terrain views.
#[derive(Debug)]
pub struct ClientConnection {
    /// Host connection used to send frames and close the session.
    connection: ConnectionId,
    /// Protocol phase and per-document play state.
    state: ClientState,
    /// Content generation of the accepted handshake.
    content_generation: u64,
    /// Byte buffer of the connection.
    channel_buffer: ChannelBuffer,
    /// Decoded messages that have not been dispatched yet.
    incoming: VecDeque<ClientToServer>,
}

impl ClientConnection {
    /// Creates a session waiting for its handshake.
    pub fn new(connection: ConnectionId) -> ClientConnection {
        let _ = connection;
        todo!("create an awaiting-hello session with an empty buffer")
    }

    /// Saves `data` in the channel buffer and decodes every complete packet into
    /// [`ClientConnection::incoming`].
    ///
    /// A malformed packet is a protocol error for this session only.
    pub fn on_data(&mut self, data: &[u8]) -> Result<(), ConnectionError> {
        let _ = (self, data);
        todo!("feed the channel buffer and decode the queued packets")
    }

    /// Queues one message.
    ///
    /// A full outbox is [`OutboxError::Full`]; the caller must close the session
    /// instead of dropping the message.
    pub fn send(&mut self, message: ServerToClient) -> Result<(), OutboxError> {
        let _ = (self, message);
        todo!("encode the message into the session outbox")
    }

    /// The host connection of this session.
    pub fn connection(&self) -> ConnectionId {
        self.connection
    }

    /// Whether the handshake has been accepted.
    pub fn is_ready(&self) -> bool {
        matches!(self.state, ClientState::Ready(_))
    }

    /// The play state of one document, or `None` when the session is not ready or
    /// never looked at the document.
    pub fn play_state(&self, doc: DocId) -> Option<&DocPlayState> {
        match &self.state {
            ClientState::Ready(play) => play.play_state(doc),
            _ => None,
        }
    }

    /// Mutable play state of one document, used by the terrain tick to compare
    /// `desired` with `applied` and to write `applied`.
    pub fn play_state_mut(&mut self, doc: DocId) -> Option<&mut DocPlayState> {
        match &mut self.state {
            ClientState::Ready(play) => play.play_state_mut(doc),
            _ => None,
        }
    }
}

/// One document or world command of a ready session.
///
/// These are the commands whose consumer is the workspace or the simulation: they
/// are published by [`ConnectionManager::tick`] and applied by the next
/// `ServerWorkspace::tick`. `Open`, `Save`, `ReloadContent` and terrain view
/// commands are not here; they have their own consumer or are applied to the
/// session state directly.
#[derive(Clone, Debug, PartialEq)]
pub enum SessionCommand {
    /// Creates an empty document, possibly with a terrain preset.
    NewDocument {
        /// Terrain preset, or `None` for the default.
        preset: Option<RegistryKey<MapPreset>>,
    },
    /// Closes a document and drops its slot.
    CloseDocument {
        /// Target document.
        doc: DocId,
    },
    /// One batch of edit proposals.
    WorkspaceUpdate {
        /// Proposed changes, to validate in order.
        updates: Vec<WorkspaceDeltaUpdate>,
    },
    /// Paints tiles of one authoritative terrain.
    TerrainEdit {
        /// Target document.
        doc: DocId,
        /// Cells to overwrite, applied in order.
        edits: Vec<TerrainEdit>,
    },
    /// One simulation control command.
    Simulation {
        /// Target document.
        doc: DocId,
        /// The command.
        command: SimCommand,
    },
    /// Asks for an immediate frame even while the document is paused.
    RequestFrame {
        /// Target document.
        doc: DocId,
    },
    /// Reverts the last build edit of a document.
    Undo {
        /// Target document.
        doc: DocId,
    },
    /// Reapplies the last undone edit of a document.
    Redo {
        /// Target document.
        doc: DocId,
    },
}

/// One command of a ready session addressed to the workspace.
///
/// The client is kept because a failed command produces a diagnostic for the
/// originating session only.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionIntent {
    /// Session that sent the command.
    pub client: ClientId,
    /// The command itself.
    pub command: SessionCommand,
}

/// One file command of a ready session.
///
/// `Open` is consumed by [`crate::file_io::FileIo::tick`]; `Save` is consumed by
/// `ServerWorkspace::tick` and turned into a `FileWrite` there, so the encoded
/// bytes see every edit applied in the same tick.
#[derive(Clone, Debug, PartialEq)]
pub enum FileIntent {
    /// Opens a saved document.
    Open {
        /// Session that asked for the open.
        client: ClientId,
        /// File path, interpreted by the host.
        path: Box<str>,
    },
    /// Saves a document, possibly to a new path.
    Save {
        /// Session that asked for the save.
        client: ClientId,
        /// Target document.
        doc: DocId,
        /// Destination path, or `None` to save in place.
        path: Option<Box<str>>,
    },
}

/// One terrain view to drop loading tickets for.
///
/// Published when a session disconnects or closes a view, so the next terrain
/// tick can remove the tickets of the **applied** view (the desired view may
/// never have received a ticket). The list is rebuilt by every
/// `ConnectionManager::tick`; no document clears it.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct RemovedView {
    /// Document the view belonged to.
    pub doc: DocId,
    /// View whose tickets the terrain tick must remove.
    pub view: TerrainView,
}

/// Protocol violation of one session.
///
/// Every variant closes the offending session with `Fatal`; none of them touches
/// the workspace or another session.
#[derive(Clone, Debug, PartialEq)]
pub enum ConnectionError {
    /// Placeholder until the protocol failure cases are enumerated.
    Error,
    // TODO
}

impl core::fmt::Display for ConnectionError {
    fn fmt(&self, _f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        todo!()
    }
}

/// The connection table.
///
/// Sessions are stored in a slab keyed by [`ClientId`]; iteration is in client
/// order, which is the deterministic order the loop uses for flushing and
/// broadcasting. The table also owns the per-tick handoff to the other members:
/// session/file intents, reload requests and removed terrain views.
#[derive(Debug)]
pub struct ConnectionManager {
    /// Connection to client lookup.
    connections: Slab<ClientConnection>,
    /// Applied views of sessions that disconnected or closed a view this tick.
    removed_views: Vec<RemovedView>,
    /// Workspace commands published by the last tick.
    intents: Vec<SessionIntent>,
    /// File commands published by the last tick.
    file_intents: Vec<FileIntent>,
    /// Sessions that asked for a content reload.
    reload_intents: Vec<ClientId>,
}

impl ConnectionManager {
    /// An empty connection table.
    pub fn new() -> ConnectionManager {
        ConnectionManager {
            connections: Slab::new(),
            removed_views: Vec::new(),
            intents: Vec::new(),
            file_intents: Vec::new(),
            reload_intents: Vec::new(),
        }
    }

    /// Processes the connection events and all session work of the tick.
    ///
    /// This is the only place that sends frames and the only place that
    /// publishes intents and terrain `desired` views. The published values are
    /// read by the next tick, except the frames, which are sent in this tick.
    ///
    /// Inside the tick:
    /// * `Connected` creates a session, `Disconnected` removes it and publishes
    ///   its applied views to `removed_views`;
    /// * `Message` decodes the frame, completes the handshake or turns a ready
    ///   message into an intent, a view change or a direct answer (`Pong`);
    /// * a changed content generation queues `ContentReplaced` and returns every
    ///   ready session to `AwaitingHello`;
    /// * every session outbox is encoded and handed to the host; a session whose
    ///   outbox overflowed is closed, never silently truncated.
    pub fn tick(
        &mut self,
        events: &[HostEvent],
        workspace: &ServerWorkspace,
        content: &Content,
        host: &mut dyn Host,
    ) {
        let _ = (self, events, workspace, content, host);
        todo!("handle the connection events and flush every session outbox")
    }

    /// Creates a session for a host connection and returns its handle.
    pub fn insert(&mut self, connection: ConnectionId) -> ClientId {
        let _ = (self, connection);
        todo!("insert an awaiting-hello session")
    }

    /// Removes a session; returns it when the handle was occupied.
    ///
    /// The caller is responsible for publishing the applied terrain views of the
    /// removed session through `removed_views`.
    pub fn remove(&mut self, client: ClientId) -> Option<ClientConnection> {
        let _ = (self, client);
        todo!("remove the session at the client slot")
    }

    /// Reads one session.
    pub fn get(&self, client: ClientId) -> Option<&ClientConnection> {
        self.connections.get(client.index())
    }

    /// Mutably borrows one session.
    pub fn get_mut(&mut self, client: ClientId) -> Option<&mut ClientConnection> {
        self.connections.get_mut(client.index())
    }

    /// Iterates over sessions in client order.
    pub fn iter(&self) -> impl Iterator<Item = (ClientId, &ClientConnection)> + '_ {
        self.connections
            .iter()
            .map(|(index, session)| (ClientId::new(index), session))
    }

    /// Iterates mutably over sessions in client order.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (ClientId, &mut ClientConnection)> + '_ {
        self.connections
            .iter_mut()
            .map(|(index, session)| (ClientId::new(index), session))
    }

    /// Queues one message on one session.
    ///
    /// Used by the workspace and terrain ticks; the message is not sent until the
    /// final `ConnectionManager::tick` of the same tick, which preserves the
    /// order the producers emitted.
    pub fn send(&mut self, client: ClientId, message: ServerToClient) -> Result<(), OutboxError> {
        let _ = (self, client, message);
        todo!("queue the message on the session outbox")
    }

    /// Documents some session is currently looking at.
    ///
    /// Used by the simulation and terrain code to decide whether a frame or a
    /// snapshot is worth building. The walk is over the session table, in client
    /// order.
    pub fn viewed_documents(&self) -> BTreeSet<DocId> {
        let _ = self;
        todo!("collect the documents of every session's applied views")
    }

    /// Applied terrain views that must lose their loading tickets next tick.
    pub fn removed_views(&self) -> &[RemovedView] {
        &self.removed_views
    }

    /// Workspace commands published by the last tick.
    pub fn intents(&self) -> &[SessionIntent] {
        &self.intents
    }

    /// File commands published by the last tick.
    pub fn file_intents(&self) -> &[FileIntent] {
        &self.file_intents
    }

    /// Sessions that asked for a content reload in the last tick.
    pub fn reload_intents(&self) -> &[ClientId] {
        &self.reload_intents
    }
}

impl Default for ConnectionManager {
    /// An empty connection table.
    fn default() -> ConnectionManager {
        ConnectionManager::new()
    }
}
