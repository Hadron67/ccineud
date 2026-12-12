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
use ccineud_common::proto::c2s::WorkspaceCommand;
use ccineud_common::proto::s2c::ServerToClient;
use ccineud_common::proto::RequestId;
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
        todo!()
    }

    /// Replaces the packet limits; they take effect on the next connection.
    pub fn set_limits(&mut self, limits: PacketLimits) {
        todo!()
    }

    /// Consumes the connection-related events of one frame and decodes every
    /// complete inbound message.
    pub fn on_events(
        &mut self,
        events: &[ClientEvent],
    ) -> Result<Vec<ServerToClient>, SessionError> {
        todo!()
    }

    /// Sends one request and returns the id its reply will carry.
    pub fn issue(&mut self, request: Request) -> Result<RequestId, SessionError> {
        todo!()
    }

    /// Whether the handshake completed.
    pub fn is_ready(&self) -> bool {
        todo!()
    }

    /// Takes the encoded frames queued since the last call.
    pub fn take_outbox(&mut self) -> Vec<u8> {
        todo!()
    }
}
