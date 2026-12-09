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
//! ## Frame splitting
//! [`ClientConnection`] first split the stream into packets, by reading a [`u32`]
//! as the packet length, and then read that length of bytes.

use std::collections::VecDeque;

use ccineud_common::proto::buffer::ChannelBuffer;
use ccineud_common::proto::c2s::ClientToServer;
use ccineud_common::proto::s2c::ServerToClient;
use ccineud_common::world::chunk::ChunkPos;
use ccineud_common::world::terrain::ServerChunkMap;
use ccineud_util::slab::Slab;

use crate::host::ConnectionId;
use crate::world::ServerWorkspace;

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

#[derive(Debug)]
pub struct DocPlayState {
    /// Last chunk position.
    last_chunk_pos: ChunkPos,
    chunk_pos: ChunkPos,
}

#[derive(Debug)]
pub struct ClientPlayState {
    /// Per-doc state
    doc_states: Slab<DocPlayState>,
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
/// which also drops its terrain view and selection.
#[derive(Debug)]
pub struct ClientConnection {
    /// Host connection used to send frames and close the session.
    connection: ConnectionId,
    /// State.
    state: ClientState,
    /// Channel buffer
    channel_buffer: ChannelBuffer,
    /// queued messages
    incoming: VecDeque<ClientToServer>,
}

impl ClientConnection {
    /// Creates a session waiting for its handshake.
    pub fn new(connection: ConnectionId) -> ClientConnection {
        todo!()
    }

    /// save `data` to [`ClientConnection::buffer`], and decode packets to [`ClientConnection::incoming`].
    /// Note that multiple packets may be queued with one single call to this function.
    pub fn on_data(&mut self, data: &[u8]) -> Result<(), ConnectionError> {
        self.channel_buffer.on_data(data, |data: ClientToServer| {
            self.incoming.push_back(data);
        });
        todo!()
    }

    /// Queues one message.
    pub fn send(&mut self, message: ServerToClient) -> Result<(), OutboxError> {
        self.channel_buffer.write(message);
        todo!()
    }

    /// Run tick
    ///
    ///
    pub fn tick(&mut self) {
        todo!()
    }
}

/// Protocol violation of one session.
///
/// Every variant closes the offending session with `Fatal`; none of them touches
/// the workspace or another session.
#[derive(Clone, Debug, PartialEq)]
pub enum ConnectionError {
    Error,
    // TODO
}

impl core::fmt::Display for ConnectionError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        todo!()
    }
}

/// The connection table.
///
/// Sessions are stored in a map keyed by [`ClientId`]; iteration is in client
/// order, which is the deterministic order the loop uses for flushing and
/// broadcasting.
#[derive(Debug)]
pub struct ConnectionManager {
    /// Connection to client lookup.
    connections: Slab<ClientConnection>,
}

impl ConnectionManager {
    /// An empty connection table.
    pub fn new() -> ConnectionManager {
        ConnectionManager {
            connections: Slab::new(),
        }
    }

    pub fn tick(&mut self, chunks: &mut ServerWorkspace) {
        todo!()
    }
}

impl Default for ConnectionManager {
    fn default() -> ConnectionManager {
        ConnectionManager::new()
    }
}
