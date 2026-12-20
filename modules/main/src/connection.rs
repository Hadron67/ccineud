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
//!   (`Open`/`Save`/`ListSaves`) that also carry their request id;
//! * a protocol error closes only that session with a `Fatal`; other sessions and
//!   the workspace are unaffected. Closing sets [`ClientConnection::closed`];
//!   the tick flushes the outbox once and then removes the session.
//!
//! ## Tick coupling
//!
//! `ConnectionManager::tick` runs last in the fixed tick order and is the only
//! outbox sending point: every message queued by the workspace during the same
//! tick is encoded and handed to the host here. The intents it publishes are read
//! by the workspace tick of the **next** tick.
//!
//! ## Ordering
//!
//! Storage is a `HashMap` because lookup by connection id dominates; every
//! public iteration, flush and broadcast sorts by [`ConnectionId`], so the output
//! order stays deterministic.

use std::collections::{HashMap, VecDeque};

use ccineud_common::proto::buffer::{ChannelBuffer, ChannelError, PacketLimits};
use ccineud_common::proto::c2s::{ClientToServer, WorkspaceCommand};
use ccineud_common::proto::s2c::ServerToClient;
use ccineud_common::proto::{ContentCatalog, RequestId, PROTOCOL_VERSION};
use ccineud_common::registry::BehaviorPack;
use ccineud_common::world::DocId;
use ccineud_resources::registry::Registry;

use crate::content::{catalog, find_pack, preset_infos};
use crate::document::ServerWorkspace;
use crate::host::{ConnectionId, Host, HostEvent};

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
    /// One encoded message exceeds the configured packet limit; the session must
    /// be disconnected instead of sending it.
    TooLarge,
}

/// One connected client.
#[derive(Debug)]
pub struct ClientConnection {
    /// Protocol phase.
    state: ClientState,
    /// Byte buffer of the connection, receive and send side.
    channel_buffer: ChannelBuffer,
    /// Decoded messages that have not been dispatched yet.
    incoming: VecDeque<ClientToServer>,
}

impl ClientConnection {
    /// Creates a session waiting for its handshake with the given size limits.
    pub fn new(limits: PacketLimits) -> ClientConnection {
        ClientConnection {
            state: ClientState::AwaitingHello,
            channel_buffer: ChannelBuffer::with_limits(limits),
            incoming: VecDeque::new(),
        }
    }

    /// Marks the session closed.
    ///
    /// A disconnected connection, a protocol error and an outbox overflow all
    /// set this flag; the tick that observes it flushes the outbox once and then
    /// removes the session.
    pub fn close(&mut self) {
        self.state = ClientState::Closing;
    }

    /// Whether the session is closed.
    pub fn closed(&self) -> bool {
        matches!(self.state, ClientState::Closing)
    }

    /// Saves `data` in the channel buffer and decodes every complete packet into
    /// [`ClientConnection::incoming`].
    ///
    /// A malformed or oversized packet is a protocol error for this session
    /// only.
    pub fn on_data(&mut self, data: &[u8]) -> Result<(), ConnectionError> {
        let messages = self
            .channel_buffer
            .on_data::<ClientToServer>(data)
            .map_err(map_channel_error)?;
        self.incoming.extend(messages);
        Ok(())
    }

    /// Queues one message.
    ///
    /// A closed session is [`OutboxError::Closing`], a full outbox is
    /// [`OutboxError::Full`] and one message above the packet limit is
    /// [`OutboxError::TooLarge`]; the caller must close the session instead of
    /// dropping the message.
    pub fn send(&mut self, message: ServerToClient) -> Result<(), OutboxError> {
        if self.closed() {
            return Err(OutboxError::Closing);
        }
        self.channel_buffer
            .write(message)
            .map_err(|error| match error {
                ChannelError::OutboxFull => OutboxError::Full,
                ChannelError::PacketTooLarge | ChannelError::Malformed => OutboxError::TooLarge,
            })
    }

    /// Queues one message and closes the session when the outbox rejects it.
    ///
    /// A business message that cannot be queued ends the session, so the same
    /// rule applies to the handshake, the replies and the broadcasts: nothing is
    /// dropped silently. A best-effort `Fatal` reports the outbox failure before
    /// the session closes; when the outbox has no room left for it, the session
    /// is closed without it.
    pub(crate) fn send_or_close(&mut self, message: ServerToClient) {
        match self.send(message) {
            Ok(()) => {}
            Err(error @ (OutboxError::TooLarge | OutboxError::Full)) => {
                let fatal = match error {
                    OutboxError::TooLarge => fatal_message(&ConnectionError::OutboxTooLarge),
                    _ => fatal_message(&ConnectionError::OutboxOverflow),
                };
                let _ = self.send(fatal);
                self.close();
            }
            Err(OutboxError::VacantConnection | OutboxError::Closing) => {}
        }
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
///
/// The connection layer only translates the wire message; the workspace tick of
/// the **next** tick consumes the intent, submits the host request and handles
/// the completion itself.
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
        /// Destination path, or `None` to save in place; for a document that
        /// has never been written, main chooses a unique path under `saves/`.
        path: Option<Box<str>>,
    },
    /// Lists the saves in application storage.
    ListSaves {
        /// Session that asked for the list.
        connection: ConnectionId,
        /// Correlation id chosen by the client.
        request: RequestId,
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
    /// An inbound packet exceeded the configured packet limit.
    PacketTooLarge,
    /// One outbound message exceeded the configured packet limit.
    OutboxTooLarge,
    /// The session outbox exceeded its configured limit.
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
            ConnectionError::PacketTooLarge => f.write_str("inbound packet exceeds the size limit"),
            ConnectionError::OutboxTooLarge => {
                f.write_str("outbound message exceeds the size limit")
            }
            ConnectionError::OutboxOverflow => f.write_str("session outbox is full"),
        }
    }
}

/// Maps a receive-side channel failure to the session error it reports.
fn map_channel_error(error: ChannelError) -> ConnectionError {
    match error {
        ChannelError::PacketTooLarge => ConnectionError::PacketTooLarge,
        ChannelError::Malformed => ConnectionError::BadPacket,
        ChannelError::OutboxFull => ConnectionError::OutboxOverflow,
    }
}

/// Stable main-side code of one session error.
///
/// The client localizes the code against its own resource pack; the values are
/// part of the protocol and must not change.
fn fatal_code(error: &ConnectionError) -> u16 {
    match error {
        ConnectionError::BadPacket => 1,
        ConnectionError::UnknownMessage => 2,
        ConnectionError::OutOfPhase => 3,
        ConnectionError::VersionMismatch { .. } => 4,
        ConnectionError::PacketTooLarge => 5,
        ConnectionError::OutboxTooLarge => 6,
        ConnectionError::OutboxOverflow => 7,
    }
}

/// The `Fatal` message of one session error.
fn fatal_message(error: &ConnectionError) -> ServerToClient {
    ServerToClient::Fatal {
        code: fatal_code(error),
        message: error.to_string().into_boxed_str(),
    }
}

/// Reports one session error and closes the session.
///
/// The `Fatal` is queued first so the last flush of the tick delivers it; the
/// session is closed afterwards in every case, including when the outbox no
/// longer accepts the message.
fn fail(session: &mut ClientConnection, error: &ConnectionError) {
    let _ = session.send(fatal_message(error));
    session.close();
}

/// The connection table.
///
/// The map is keyed by [`ConnectionId`]; the host's id is the only session
/// identity. Iteration is sorted by that key so broadcasts are deterministic.
#[derive(Debug)]
pub struct ConnectionManager {
    /// Host connection to session.
    connections: HashMap<ConnectionId, ClientConnection>,
    /// Limits given to sessions created from now on.
    limits: PacketLimits,
    /// Workspace commands published by the last tick.
    intents: Vec<SessionIntent>,
    /// File commands published by the last tick.
    file_intents: Vec<FileIntent>,
}

impl ConnectionManager {
    /// Protocol version accepted by this server.
    pub const PROTOCOL_VERSION: u16 = PROTOCOL_VERSION;

    /// An empty connection table with unlimited sessions.
    pub fn new() -> ConnectionManager {
        ConnectionManager::with_limits(PacketLimits::default())
    }

    /// An empty connection table whose new sessions inherit `limits`.
    pub fn with_limits(limits: PacketLimits) -> ConnectionManager {
        ConnectionManager {
            connections: HashMap::new(),
            limits,
            intents: Vec::new(),
            file_intents: Vec::new(),
        }
    }

    /// Replaces the limits inherited by sessions created from now on.
    ///
    /// Existing sessions keep their buffers; `0` means unlimited.
    pub fn set_limits(&mut self, limits: PacketLimits) {
        self.limits = limits;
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
        packs: &Registry<BehaviorPack>,
        host: &mut dyn Host,
    ) {
        self.intents.clear();
        self.file_intents.clear();

        for event in events {
            if let HostEvent::Disconnected { connection } = event {
                self.remove(*connection);
            }
        }

        for event in events {
            let HostEvent::Connected { connection } = event else {
                continue;
            };
            if self.insert(*connection).is_some() {
                host.close_connection(*connection);
            }
        }

        for event in events {
            let HostEvent::Message { connection, frame } = event else {
                continue;
            };
            let Some(mut session) = self.connections.remove(connection) else {
                continue;
            };
            if session.closed() {
                self.connections.insert(*connection, session);
                continue;
            }
            match session.on_data(frame) {
                Err(error) => fail(&mut session, &error),
                Ok(()) => {
                    while let Some(message) = session.incoming.pop_front() {
                        let outcome = Self::dispatch(
                            *connection,
                            &mut session,
                            message,
                            &mut self.intents,
                            &mut self.file_intents,
                            workspace,
                            packs,
                        );
                        if let Err(error) = outcome {
                            fail(&mut session, &error);
                            session.incoming.clear();
                            break;
                        }
                    }
                }
            }
            self.connections.insert(*connection, session);
        }

        for (connection, session) in self.connections.iter_mut() {
            if session.closed() || session.channel_buffer.outbox_len() > 0 {
                let bytes = session.channel_buffer.take_outbox();
                host.send(*connection, &bytes);
            }
        }

        let closing: Vec<ConnectionId> = self
            .connections
            .iter()
            .filter(|(_, session)| session.closed())
            .map(|(connection, _)| *connection)
            .collect();
        for connection in closing {
            self.remove(connection);
            host.close_connection(connection);
        }
    }

    /// Closes every session: flushes each outbox once, tells the host to release
    /// the connection and empties the table.
    ///
    /// Called by [`Game::shutdown`](crate::game::Game::shutdown); the sessions are
    /// marked closed before their last flush so no business message is queued
    /// afterwards.
    pub(crate) fn shutdown(&mut self, host: &mut dyn Host) {
        for (connection, session) in self.iter_mut() {
            session.close();
            let bytes = session.channel_buffer.take_outbox();
            host.send(connection, &bytes);
            host.close_connection(connection);
        }
        self.connections.clear();
    }

    /// Dispatches one decoded message of one session.
    ///
    /// A session in [`ClientState::AwaitingHello`] accepts only the handshake; a
    /// ready session turns every message into a reply, a [`SessionIntent`] or a
    /// [`FileIntent`]; a closing session ignores its remaining messages.
    fn dispatch(
        connection: ConnectionId,
        session: &mut ClientConnection,
        message: ClientToServer,
        intents: &mut Vec<SessionIntent>,
        file_intents: &mut Vec<FileIntent>,
        workspace: &ServerWorkspace,
        packs: &Registry<BehaviorPack>,
    ) -> Result<(), ConnectionError> {
        if session.closed() {
            return Ok(());
        }
        if session.is_ready() {
            match message {
                ClientToServer::Hello { .. } => Err(ConnectionError::OutOfPhase),
                ClientToServer::Ping { nonce } => {
                    session.send_or_close(ServerToClient::Pong { nonce });
                    Ok(())
                }
                ClientToServer::ListPresets { request, pack } => {
                    let reply = match find_pack(packs, &pack) {
                        Some(found) => ServerToClient::PresetList {
                            request,
                            pack,
                            presets: preset_infos(found),
                            error: None,
                        },
                        None => {
                            let error = format!("unknown content pack `{pack}`").into_boxed_str();
                            ServerToClient::PresetList {
                                request,
                                pack,
                                presets: Vec::new(),
                                error: Some(error),
                            }
                        }
                    };
                    session.send_or_close(reply);
                    Ok(())
                }
                ClientToServer::Command { request, command } => {
                    intents.push(SessionIntent {
                        connection,
                        request,
                        command,
                    });
                    Ok(())
                }
                ClientToServer::OpenDocument { request, path } => {
                    file_intents.push(FileIntent::Open {
                        connection,
                        request,
                        path,
                    });
                    Ok(())
                }
                ClientToServer::Save { request, doc, path } => {
                    file_intents.push(FileIntent::Save {
                        connection,
                        request,
                        doc,
                        path,
                    });
                    Ok(())
                }
                ClientToServer::ListSaves { request } => {
                    file_intents.push(FileIntent::ListSaves {
                        connection,
                        request,
                    });
                    Ok(())
                }
            }
        } else {
            let ClientToServer::Hello { protocol_version } = message else {
                return Err(ConnectionError::OutOfPhase);
            };
            if protocol_version != ConnectionManager::PROTOCOL_VERSION {
                return Err(ConnectionError::VersionMismatch {
                    client: protocol_version,
                    server: ConnectionManager::PROTOCOL_VERSION,
                });
            }
            session.send_or_close(ServerToClient::Welcome);
            let content = catalog(packs);
            session.send_or_close(ServerToClient::ContentCatalog {
                packs: content.packs,
            });
            for message in workspace.snapshot() {
                session.send_or_close(message);
            }
            if !session.closed() {
                session.state = ClientState::Ready;
            }
            Ok(())
        }
    }

    /// Creates a session for a host connection.
    ///
    /// Returns the session that already occupied the id, if any; the caller must
    /// close the old host connection before using the new one.
    pub fn insert(&mut self, connection: ConnectionId) -> Option<ClientConnection> {
        self.connections
            .insert(connection, ClientConnection::new(self.limits))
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

    /// File commands published by the last tick, consumed by the next
    /// [`ServerWorkspace::tick`](crate::document::ServerWorkspace::tick).
    pub fn file_intents(&self) -> &[FileIntent] {
        &self.file_intents
    }

    /// The content catalog of the currently loaded packs.
    pub fn catalog(packs: &Registry<BehaviorPack>) -> ContentCatalog {
        catalog(packs)
    }
}

impl Default for ConnectionManager {
    /// An empty connection table.
    fn default() -> ConnectionManager {
        ConnectionManager::new()
    }
}

#[cfg(test)]
mod tests {
    use ccineud_codec::binary::{BinaryDecode, BinaryEncode};
    use ccineud_common::proto::buffer::PacketLimits;
    use ccineud_common::proto::c2s::ClientToServer;
    use ccineud_common::proto::s2c::ServerToClient;
    use ccineud_common::proto::PROTOCOL_VERSION;
    use ccineud_resources::registry::Registry;
    use ccineud_util::packet::{write_packet, Splitter};

    use super::{ClientConnection, ConnectionError, ConnectionManager, OutboxError};
    use crate::document::ServerWorkspace;
    use crate::host::{ConnectionId, Host, HostEvent};

    /// Records what the session layer hands to the platform.
    #[derive(Debug, Default)]
    struct RecordingHost {
        sent: Vec<(ConnectionId, Vec<u8>)>,
        closed: Vec<ConnectionId>,
    }

    impl Host for RecordingHost {
        fn send(&mut self, connection: ConnectionId, frame: &[u8]) {
            self.sent.push((connection, frame.to_vec()));
        }

        fn close_connection(&mut self, connection: ConnectionId) {
            self.closed.push(connection);
        }
    }

    fn frame(message: ClientToServer) -> Box<[u8]> {
        let payload = message.to_bytes().expect("a client message encodes");
        let mut frame = Vec::new();
        write_packet(&mut frame, &payload).expect("the payload gets its length prefix");
        frame.into_boxed_slice()
    }

    fn frames(bytes: &[u8]) -> Vec<ServerToClient> {
        let mut splitter = Splitter::new();
        let mut packets = Vec::new();
        splitter
            .on_data(bytes, |packet| packets.push(packet.to_vec()))
            .expect("the server splits its own frames");
        packets
            .iter()
            .map(|packet| ServerToClient::from_bytes(packet).expect("a frame decodes"))
            .collect()
    }

    #[test]
    fn send_rejects_a_closed_session_and_maps_the_outbox_limits() {
        let mut closed = ClientConnection::new(PacketLimits::default());
        closed.close();
        assert_eq!(
            closed.send(ServerToClient::Pong { nonce: 0 }),
            Err(OutboxError::Closing)
        );

        let mut limited = ClientConnection::new(PacketLimits {
            max_packet_bytes: 1,
            max_outbox_bytes: 0,
        });
        assert_eq!(
            limited.send(ServerToClient::Pong { nonce: 0 }),
            Err(OutboxError::TooLarge)
        );

        let mut full = ClientConnection::new(PacketLimits {
            max_packet_bytes: 0,
            max_outbox_bytes: 8,
        });
        assert_eq!(
            full.send(ServerToClient::Pong { nonce: 0 }),
            Err(OutboxError::Full)
        );
    }

    #[test]
    fn on_data_decodes_frames_and_reports_malformed_and_oversized_ones() {
        let mut session = ClientConnection::new(PacketLimits::default());
        session
            .on_data(&frame(ClientToServer::Ping { nonce: 3 }))
            .expect("a ping decodes");
        assert_eq!(session.incoming.len(), 1);

        let mut malformed = Vec::new();
        write_packet(&mut malformed, &[9u8, 9, 9]).expect("the prefix is written");
        assert_eq!(session.on_data(&malformed), Err(ConnectionError::BadPacket));

        let mut limited = ClientConnection::new(PacketLimits {
            max_packet_bytes: 4,
            max_outbox_bytes: 0,
        });
        assert_eq!(
            limited.on_data(&frame(ClientToServer::Ping { nonce: 0 })),
            Err(ConnectionError::PacketTooLarge)
        );
    }

    #[test]
    fn a_message_before_hello_is_a_fatal_out_of_phase() {
        let connection = ConnectionId(0);
        let mut manager = ConnectionManager::new();
        let workspace = ServerWorkspace::new();
        let mut host = RecordingHost::default();

        manager.tick(
            &[
                HostEvent::Connected { connection },
                HostEvent::Message {
                    connection,
                    frame: frame(ClientToServer::Ping { nonce: 7 }),
                },
            ],
            &workspace,
            &Registry::default(),
            &mut host,
        );

        assert_eq!(host.closed, vec![connection]);
        assert!(manager.get(connection).is_none(), "the session is removed");
        let sent = frames(&host.sent[0].1);
        assert!(
            matches!(sent.as_slice(), [ServerToClient::Fatal { code: 3, .. }]),
            "expected one out-of-phase `Fatal`, got {sent:?}"
        );
    }

    #[test]
    fn a_version_mismatch_is_a_fatal_without_a_snapshot() {
        let connection = ConnectionId(1);
        let mut manager = ConnectionManager::new();
        let workspace = ServerWorkspace::new();
        let mut host = RecordingHost::default();

        manager.tick(
            &[
                HostEvent::Connected { connection },
                HostEvent::Message {
                    connection,
                    frame: frame(ClientToServer::Hello {
                        protocol_version: PROTOCOL_VERSION + 1,
                    }),
                },
            ],
            &workspace,
            &Registry::default(),
            &mut host,
        );

        assert_eq!(host.closed, vec![connection]);
        let sent = frames(&host.sent[0].1);
        assert!(
            matches!(sent.as_slice(), [ServerToClient::Fatal { code: 4, .. }]),
            "expected one version `Fatal`, got {sent:?}"
        );
        assert!(
            !sent
                .iter()
                .any(|message| matches!(message, ServerToClient::ContentCatalog { .. })),
            "a rejected handshake sends no catalog"
        );
    }

    #[test]
    fn a_replacing_connection_closes_the_old_host_connection() {
        let connection = ConnectionId(2);
        let mut manager = ConnectionManager::new();
        let workspace = ServerWorkspace::new();
        let mut host = RecordingHost::default();

        manager.tick(
            &[
                HostEvent::Connected { connection },
                HostEvent::Connected { connection },
            ],
            &workspace,
            &Registry::default(),
            &mut host,
        );

        assert_eq!(host.closed, vec![connection]);
        assert!(manager.get(connection).is_some());
    }
}
