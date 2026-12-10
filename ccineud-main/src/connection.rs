//! Session table, handshake and per-client state.
//!
//! [`ConnectionManager`] is a table keyed by the host's [`ConnectionId`]. There
//! is no second session identity: the host guarantees that a connection id is
//! unique for the lifetime of the connection, so a late file completion can
//! never be delivered to a different session.
//!
//! ## Lifecycle
//!
//! * a connection reported by the host creates a session in
//!   [`ClientState::AwaitingHello`];
//! * the first accepted `Hello` checks the protocol version against
//!   [`ConnectionManager::PROTOCOL_VERSION`], queues `Welcome`, the content
//!   catalog and the workspace snapshot (`NewDocument` plus the replay updates of
//!   every open document) and moves the session to [`ClientState::Ready`]; a
//!   version mismatch closes the session with `Fatal`;
//! * a ready session's messages are decoded and published as [`SessionIntent`]s
//!   carrying a [`RequestId`] and a [`WorkspaceCommand`], plus [`FileIntent`]s
//!   (`Open`/`Save`) that also carry their request id;
//! * a protocol error closes only that session with a `Fatal`; other sessions and
//!   the workspace are unaffected. Closing sets [`ClientConnection::closed`];
//!   the tick flushes the outbox once and then removes the session.
//!
//! ## Tick coupling
//!
//! `ConnectionManager::tick` runs last in the fixed tick order and is the only
//! outbox sending point: every message queued by the workspace and the file layer
//! during the same tick is encoded and handed to the host here. The intents it
//! publishes are read by the workspace tick of the **next** tick.
//!
//! ## Ordering
//!
//! Storage is a `HashMap` because lookup by connection id dominates; every
//! public iteration, flush and broadcast sorts by [`ConnectionId`], so the output
//! order stays deterministic.

use std::collections::{HashMap, VecDeque};

use ccineud_common::proto::buffer::ChannelBuffer;
use ccineud_common::proto::c2s::{ClientToServer, WorkspaceCommand};
use ccineud_common::proto::s2c::ServerToClient;
use ccineud_common::proto::{ContentCatalog, RequestId, PROTOCOL_VERSION};
use ccineud_common::world::DocId;

use crate::content::{catalog, ContentPack};
use crate::document::ServerWorkspace;
use crate::host::{ConnectionId, Host, HostEvent};

/// Largest number of bytes one session may queue between two ticks.
///
/// A session that exceeds it is closed: a message is never silently dropped.
pub const MAX_OUTBOX_BYTES: usize = 4 * 1024 * 1024;

/// Protocol phase of one session.
#[derive(Debug)]
pub enum ClientState {
    /// Connected but the handshake has not been accepted yet.
    AwaitingHello,
    /// Handshake accepted; commands and proposals are processed.
    Ready,
    /// The session is being closed; its outbox is flushed and then dropped.
    Closing,
}

/// Failure to queue one message for a session.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum OutboxError {
    /// No session is stored under the connection id.
    VacantConnection,
    /// The session is already closing.
    Closing,
    /// The outbox is full; the session must be disconnected.
    Full,
}

/// One connected client.
#[derive(Debug)]
pub struct ClientConnection {
    /// Protocol phase.
    state: ClientState,
    /// Whether the session is closed: no further message may be queued and the
    /// next tick flushes the outbox and drops the session.
    closed: bool,
    /// Byte buffer of the connection, receive and send side.
    channel_buffer: ChannelBuffer,
    /// Decoded messages that have not been dispatched yet.
    incoming: VecDeque<ClientToServer>,
}

impl ClientConnection {
    /// Creates a session waiting for its handshake.
    pub fn new() -> ClientConnection {
        ClientConnection {
            state: ClientState::AwaitingHello,
            closed: false,
            channel_buffer: ChannelBuffer::new(),
            incoming: VecDeque::new(),
        }
    }

    /// Marks the session closed.
    ///
    /// A disconnected connection, a protocol error and an outbox overflow all
    /// set this flag; the tick that observes it flushes the outbox once and then
    /// removes the session.
    pub fn close(&mut self) {
        self.closed = true;
        self.state = ClientState::Closing;
    }

    /// Whether the session is closed.
    pub fn closed(&self) -> bool {
        self.closed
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
    /// A closed session is [`OutboxError::Closing`] and a full outbox is
    /// [`OutboxError::Full`]; the caller must close the session instead of
    /// dropping the message.
    pub fn send(&mut self, message: ServerToClient) -> Result<(), OutboxError> {
        let _ = (message, &mut self.channel_buffer);
        todo!("encode the message into the session outbox")
    }

    /// Whether the handshake has been accepted.
    pub fn is_ready(&self) -> bool {
        matches!(self.state, ClientState::Ready)
    }
}

/// One command of a ready session addressed to the workspace.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionIntent {
    /// Session that sent the command.
    pub connection: ConnectionId,
    /// Correlation id chosen by the client.
    pub request: RequestId,
    /// The command itself.
    pub command: WorkspaceCommand,
}

/// One file command of a ready session.
#[derive(Clone, Debug, PartialEq)]
pub enum FileIntent {
    /// Opens a saved document.
    Open {
        /// Session that asked for the open.
        connection: ConnectionId,
        /// Correlation id chosen by the client.
        request: RequestId,
        /// File path, interpreted by the host.
        path: Box<str>,
    },
    /// Saves a document, possibly to a new path.
    Save {
        /// Session that asked for the save.
        connection: ConnectionId,
        /// Correlation id chosen by the client.
        request: RequestId,
        /// Target document.
        doc: DocId,
        /// Destination path, or `None` to save in place.
        path: Option<Box<str>>,
    },
}

/// Protocol violation of one session.
///
/// Every variant closes the offending session with `Fatal`; none of them touches
/// the workspace or another session.
#[derive(Clone, Debug, PartialEq)]
pub enum ConnectionError {
    /// A frame could not be decoded into a known message.
    BadPacket,
    /// A decoded message is not part of the protocol.
    UnknownMessage,
    /// A message arrived before or after the phase that permits it.
    OutOfPhase,
    /// The client and server protocol versions differ.
    VersionMismatch {
        /// Version announced by the client.
        client: u16,
        /// Version supported by the server.
        server: u16,
    },
    /// The session outbox exceeded [`MAX_OUTBOX_BYTES`].
    OutboxOverflow,
}

impl core::fmt::Display for ConnectionError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ConnectionError::BadPacket => f.write_str("malformed protocol packet"),
            ConnectionError::UnknownMessage => f.write_str("unknown protocol message"),
            ConnectionError::OutOfPhase => {
                f.write_str("message arrived in the wrong protocol phase")
            }
            ConnectionError::VersionMismatch { client, server } => write!(
                f,
                "protocol version mismatch: client {client}, server {server}"
            ),
            ConnectionError::OutboxOverflow => f.write_str("session outbox is full"),
        }
    }
}

/// The connection table.
///
/// The map is keyed by [`ConnectionId`]; the host's id is the only session
/// identity. Iteration is sorted by that key so broadcasts are deterministic.
#[derive(Debug)]
pub struct ConnectionManager {
    /// Host connection to session.
    connections: HashMap<ConnectionId, ClientConnection>,
    /// Workspace commands published by the last tick.
    intents: Vec<SessionIntent>,
    /// File commands published by the last tick.
    file_intents: Vec<FileIntent>,
}

impl ConnectionManager {
    /// Protocol version accepted by this server.
    pub const PROTOCOL_VERSION: u16 = PROTOCOL_VERSION;

    /// An empty connection table.
    pub fn new() -> ConnectionManager {
        ConnectionManager {
            connections: HashMap::new(),
            intents: Vec::new(),
            file_intents: Vec::new(),
        }
    }

    /// Processes the connection events and all session work of the tick.
    ///
    /// This is the only place that sends frames and the only place that
    /// publishes intents. A `Connected` event inserts a session, a
    /// `Disconnected` event removes it, and a `Message` event is decoded and
    /// either completes the handshake or becomes an intent.
    pub fn tick(
        &mut self,
        events: &[HostEvent],
        workspace: &ServerWorkspace,
        packs: &[ContentPack],
        host: &mut dyn Host,
    ) {
        let _ = (self, events, workspace, packs, host);
        todo!("handle the connection events, handshake and flush every session outbox")
    }

    /// Creates a session for a host connection.
    ///
    /// Returns the session that already occupied the id, if any; the caller must
    /// close the old host connection before using the new one.
    pub fn insert(&mut self, connection: ConnectionId) -> Option<ClientConnection> {
        self.connections.insert(connection, ClientConnection::new())
    }

    /// Removes a session.
    pub fn remove(&mut self, connection: ConnectionId) -> Option<ClientConnection> {
        self.connections.remove(&connection)
    }

    /// Reads one session.
    pub fn get(&self, connection: ConnectionId) -> Option<&ClientConnection> {
        self.connections.get(&connection)
    }

    /// Mutably borrows one session.
    pub fn get_mut(&mut self, connection: ConnectionId) -> Option<&mut ClientConnection> {
        self.connections.get_mut(&connection)
    }

    /// Iterates over sessions in ascending [`ConnectionId`] order.
    pub fn iter(&self) -> impl Iterator<Item = (ConnectionId, &ClientConnection)> + '_ {
        let mut pairs: Vec<(ConnectionId, &ClientConnection)> = self
            .connections
            .iter()
            .map(|(id, session)| (*id, session))
            .collect();
        pairs.sort_by_key(|(id, _)| *id);
        pairs.into_iter()
    }

    /// Iterates mutably over sessions in ascending [`ConnectionId`] order.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (ConnectionId, &mut ClientConnection)> + '_ {
        let mut pairs: Vec<(ConnectionId, &mut ClientConnection)> = self
            .connections
            .iter_mut()
            .map(|(id, session)| (*id, session))
            .collect();
        pairs.sort_by_key(|(id, _)| *id);
        pairs.into_iter()
    }

    /// Queues one message on one session.
    pub fn send(
        &mut self,
        connection: ConnectionId,
        message: ServerToClient,
    ) -> Result<(), OutboxError> {
        let session = self
            .connections
            .get_mut(&connection)
            .ok_or(OutboxError::VacantConnection)?;
        session.send(message)
    }

    /// Workspace commands published by the last tick.
    pub fn intents(&self) -> &[SessionIntent] {
        &self.intents
    }

    /// File commands published by the last tick.
    pub fn file_intents(&self) -> &[FileIntent] {
        &self.file_intents
    }

    /// The content catalog of the currently loaded packs.
    pub fn catalog(packs: &[ContentPack]) -> ContentCatalog {
        catalog(packs)
    }
}

impl Default for ConnectionManager {
    /// An empty connection table.
    fn default() -> ConnectionManager {
        ConnectionManager::new()
    }
}
