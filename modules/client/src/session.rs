//! The client side of one protocol session.
//!
//! A session owns the connection state, the packet buffer and the request id
//! counter. It decodes inbound frames, encodes outbound requests and performs
//! the handshake; it knows nothing about the workspace, the views or the UI.
//!
//! There is exactly one connection to main. The session is `Closed` until the
//! host reports `Connected`, then `Handshaking` until `Welcome`, then `Ready`.
//! Any protocol or decode failure closes it.

use ccineud_common::proto::buffer::{ChannelBuffer, ChannelError, PacketLimits};
use ccineud_common::proto::c2s::{ClientToServer, WorkspaceCommand};
use ccineud_common::proto::s2c::ServerToClient;
use ccineud_common::proto::{RequestId, PROTOCOL_VERSION};
use ccineud_common::world::DocId;

use crate::host::ClientEvent;

/// One request the shell asks the session to send.
#[derive(Debug)]
pub enum Request {
    /// Lists the map presets of one content pack.
    ListPresets {
        /// Stable pack name.
        pack: Box<str>,
    },
    /// Opens a saved document.
    OpenDocument {
        /// File path.
        path: Box<str>,
    },
    /// One workspace command.
    Command(WorkspaceCommand),
    /// Saves a document, optionally to a new path.
    Save {
        /// Document to save.
        doc: DocId,
        /// Destination path, or `None` to save in place.
        path: Option<Box<str>>,
    },
    /// Lists the saves in the application storage.
    ListSaves,
}

/// Failure of one session operation.
#[derive(Debug)]
pub enum SessionError {
    /// The session is not ready to issue requests.
    NotConnected,
    /// The peer violated the protocol.
    Protocol(&'static str),
    /// An inbound frame could not be decoded.
    Decode(ChannelError),
    /// The outbox could not accept another frame.
    Outbox(ChannelError),
}

/// Connection phase of one session.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum SessionState {
    /// No connection.
    Closed,
    /// Connected, waiting for `Welcome`.
    Handshaking,
    /// Handshake complete.
    Ready,
}

/// One client connection to main.
pub struct Session {
    state: SessionState,
    limits: PacketLimits,
    channel: ChannelBuffer,
    next_request: RequestId,
}

impl Session {
    /// A closed session that will use `limits` for the next connection.
    pub fn new(limits: PacketLimits) -> Session {
        Session {
            state: SessionState::Closed,
            limits,
            channel: ChannelBuffer::with_limits(limits),
            next_request: RequestId::new(0),
        }
    }

    /// Replaces the packet limits; they take effect on the next connection.
    pub fn set_limits(&mut self, limits: PacketLimits) {
        self.limits = limits;
    }

    /// Consumes the connection-related events of one frame and decodes every
    /// complete inbound message.
    pub fn on_events(
        &mut self,
        events: &[ClientEvent],
    ) -> Result<Vec<ServerToClient>, SessionError> {
        let mut messages = Vec::new();
        for event in events {
            match event {
                ClientEvent::Disconnected => {
                    self.close();
                }
                ClientEvent::Connected => {
                    if self.state == SessionState::Closed {
                        self.state = SessionState::Handshaking;
                        self.channel = ChannelBuffer::with_limits(self.limits);
                        let hello = ClientToServer::Hello {
                            protocol_version: PROTOCOL_VERSION,
                        };
                        if let Err(error) = self.channel.write(hello) {
                            self.close();
                            return Err(SessionError::Outbox(error));
                        }
                    }
                }
                ClientEvent::Message { frame } => {
                    if self.state == SessionState::Closed {
                        continue;
                    }
                    let decoded = match self.channel.on_data::<ServerToClient>(frame) {
                        Ok(decoded) => decoded,
                        Err(error) => {
                            self.close();
                            return Err(SessionError::Decode(error));
                        }
                    };
                    for message in decoded {
                        if matches!(message, ServerToClient::Welcome) {
                            self.state = SessionState::Ready;
                        }
                        messages.push(message);
                    }
                }
                ClientEvent::Clock { .. } | ClientEvent::Input(_) | ClientEvent::Resized(_) => {}
            }
        }
        Ok(messages)
    }

    /// Sends one request and returns the id its reply will carry.
    pub fn issue(&mut self, request: Request) -> Result<RequestId, SessionError> {
        if self.state != SessionState::Ready {
            return Err(SessionError::NotConnected);
        }
        let id = self.next_request;
        let message = match request {
            Request::ListPresets { pack } => ClientToServer::ListPresets { request: id, pack },
            Request::OpenDocument { path } => ClientToServer::OpenDocument { request: id, path },
            Request::Command(command) => ClientToServer::Command {
                request: id,
                command,
            },
            Request::Save { doc, path } => ClientToServer::Save {
                request: id,
                doc,
                path,
            },
            Request::ListSaves => ClientToServer::ListSaves { request: id },
        };
        self.channel.write(message).map_err(SessionError::Outbox)?;
        self.next_request = RequestId::new(id.index() + 1);
        Ok(id)
    }

    /// Whether the handshake completed.
    pub fn is_ready(&self) -> bool {
        self.state == SessionState::Ready
    }

    /// Takes the encoded frames queued since the last call.
    pub fn take_outbox(&mut self) -> Vec<u8> {
        if self.state == SessionState::Closed {
            return Vec::new();
        }
        self.channel.take_outbox()
    }

    /// Drops the connection state and every buffered frame.
    fn close(&mut self) {
        self.state = SessionState::Closed;
        self.channel = ChannelBuffer::with_limits(self.limits);
    }
}

#[cfg(test)]
mod tests {
    use super::{Request, Session, SessionError, SessionState};
    use crate::host::ClientEvent;
    use ccineud_common::proto::buffer::{ChannelBuffer, PacketLimits};
    use ccineud_common::proto::c2s::ClientToServer;
    use ccineud_common::proto::s2c::ServerToClient;
    use ccineud_common::proto::RequestId;
    use ccineud_common::world::DocId;

    fn closed_session() -> Session {
        Session::new(PacketLimits::default())
    }

    #[test]
    fn a_closed_session_refuses_requests_and_sends_nothing() {
        let mut session = closed_session();
        assert!(!session.is_ready());
        assert_eq!(session.take_outbox(), Vec::<u8>::new());
        match session.issue(Request::ListPresets {
            pack: "base".into(),
        }) {
            Err(SessionError::NotConnected) => {}
            other => panic!("expected NotConnected, got {other:?}"),
        }
    }

    #[test]
    fn connecting_rebuilds_the_channel_and_queues_the_hello() {
        let mut session = closed_session();
        let messages = session
            .on_events(&[ClientEvent::Connected])
            .expect("connecting cannot fail");
        assert!(messages.is_empty());
        assert_eq!(session.state, SessionState::Handshaking);
        assert!(!session.take_outbox().is_empty());
    }

    #[test]
    fn welcome_completes_the_handshake() {
        let mut session = closed_session();
        session
            .on_events(&[ClientEvent::Connected])
            .expect("connecting cannot fail");
        let _ = session.take_outbox();

        let mut sender = ChannelBuffer::new();
        sender
            .write(ServerToClient::Welcome)
            .expect("welcome encodes");
        let frame = sender.take_outbox();
        let messages = session
            .on_events(&[ClientEvent::Message {
                frame: frame.into_boxed_slice(),
            }])
            .expect("a welcome frame decodes");

        assert!(session.is_ready());
        assert!(matches!(messages.as_slice(), [ServerToClient::Welcome]));
    }

    #[test]
    fn a_closed_session_ignores_frames() {
        let mut session = closed_session();
        let mut sender = ChannelBuffer::new();
        sender
            .write(ServerToClient::Welcome)
            .expect("welcome encodes");
        let frame = sender.take_outbox();
        let messages = session
            .on_events(&[ClientEvent::Message {
                frame: frame.into_boxed_slice(),
            }])
            .expect("frames are ignored while closed");
        assert!(messages.is_empty());
        assert!(!session.is_ready());
    }

    #[test]
    fn request_ids_start_at_zero_after_the_handshake() {
        let mut session = closed_session();
        session
            .on_events(&[ClientEvent::Connected])
            .expect("connecting cannot fail");
        let mut sender = ChannelBuffer::new();
        sender
            .write(ServerToClient::Welcome)
            .expect("welcome encodes");
        session
            .on_events(&[ClientEvent::Message {
                frame: sender.take_outbox().into_boxed_slice(),
            }])
            .expect("a welcome frame decodes");
        let _ = session.take_outbox();

        let first = session
            .issue(Request::Save {
                doc: DocId::new(7),
                path: None,
            })
            .expect("a ready session accepts requests");
        let second = session
            .issue(Request::OpenDocument {
                path: "save.ccineud".into(),
            })
            .expect("a ready session accepts requests");

        assert_eq!(first, RequestId::new(0));
        assert_eq!(second, RequestId::new(1));
        assert!(!session.take_outbox().is_empty());
    }

    #[test]
    fn decoding_garbage_closes_the_session() {
        let mut session = closed_session();
        session
            .on_events(&[ClientEvent::Connected])
            .expect("connecting cannot fail");
        let mut sender = ChannelBuffer::new();
        sender.write(0xFFFFu16).expect("an unknown tag encodes");
        let frame = sender.take_outbox();
        match session.on_events(&[ClientEvent::Message {
            frame: frame.into_boxed_slice(),
        }]) {
            Err(SessionError::Decode(_)) => {}
            other => panic!("expected Decode, got {other:?}"),
        }
        assert_eq!(session.state, SessionState::Closed);
        assert!(session.take_outbox().is_empty());
    }

    #[test]
    fn list_saves_encodes_as_a_list_saves_message() {
        let mut session = closed_session();
        session
            .on_events(&[ClientEvent::Connected])
            .expect("connecting cannot fail");
        let mut sender = ChannelBuffer::new();
        sender
            .write(ServerToClient::Welcome)
            .expect("welcome encodes");
        session
            .on_events(&[ClientEvent::Message {
                frame: sender.take_outbox().into_boxed_slice(),
            }])
            .expect("a welcome frame decodes");
        let _ = session.take_outbox();

        let id = session
            .issue(Request::ListSaves)
            .expect("a ready session accepts requests");
        let mut decoder = ChannelBuffer::new();
        let messages = decoder
            .on_data::<ClientToServer>(&session.take_outbox())
            .expect("the outbox decodes");
        assert!(matches!(
            messages.as_slice(),
            [ClientToServer::ListSaves { request }] if *request == id
        ));
    }
}
