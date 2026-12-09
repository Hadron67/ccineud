//! Messages from render (the "front end") to main (the "back end").
//!
//! Render owns presentation and input; it turns user intent into
//! [`WorkspaceCommand`] values. A command that edits a document carries a
//! [`WorldUpdateRequest`] describing the wanted change, never the identity of a
//! new object: main is the only allocator of `DocId` and `ObjId`, validates the
//! request and answers with the authoritative
//! [`crate::proto::s2c::ServerToClient::DocumentUpdate`] stream. Render never
//! treats its own request as applied.
//!
//! Every command addresses an open document by its [`DocId`] and the objects
//! inside it by the `ObjId` received from main. A stale identity resolves to no
//! object and is rejected, so a command from a divergent replica never silently
//! edits a recycled slot. Divergence is detected with
//! [`crate::world::Workspace::sync_hash`]; a replica that detects a gap
//! reconnects or waits for a fresh snapshot instead of guessing.
//!
//! Terrain is part of the world: tile edits and terrain region additions or
//! removals travel as ordinary [`WorldUpdateRequest`] values, so the terrain is
//! validated, applied and echoed by the same path as the object edits.

use ccineud_util::str::Str;

use ccineud_util::io::{Decode, Encode};

use crate::proto::element::WorldUpdateRequest;
use crate::registry::tile::MapPreset;
use crate::registry::RegistryKey;
use crate::world::DocId;

/// One workspace-level command of a client.
///
/// The same value travels in [`ClientToServer::Command`] and is kept by the
/// main-side connection layer as its session intent, so the command set is
/// defined once.
#[derive(Clone, Debug, PartialEq)]
pub enum WorkspaceCommand {
    /// Creates an empty document from the content provider.
    NewDocument {
        /// Requested title; `None` lets main derive one.
        name: Option<Str>,
        /// Terrain preset, or `None` for the provider default.
        preset: Option<RegistryKey<MapPreset>>,
    },
    /// Closes a document and drops its identity.
    CloseDocument {
        /// Target document.
        doc: DocId,
    },
    /// One edit request for one document, including terrain edits.
    DocumentRequest {
        /// Target document.
        doc: DocId,
        /// What to create or edit.
        request: WorldUpdateRequest,
    },
    /// Simulation control in one document.
    Simulation {
        /// Target document.
        doc: DocId,
        /// The command.
        command: SimCommand,
    },
    /// Asks for an immediate frame even while the simulation is paused (used
    /// after an edit).
    RequestFrame {
        /// Target document.
        doc: DocId,
    },
    /// Reverts the last build edit of a document.
    Undo {
        /// Target document.
        doc: DocId,
    },
    /// Reapplies the edit undone last, if any.
    Redo {
        /// Target document.
        doc: DocId,
    },
}

/// Messages render sends to main.
#[derive(Debug)]
pub enum ClientToServer {
    /// Startup handshake.
    Hello {
        /// Protocol version of render.
        protocol_version: u16,
    },
    /// Opens a saved document; main reads and decodes it.
    OpenDocument {
        /// File path, interpreted by main through `ccineud-lib`.
        path: Box<str>,
    },
    /// One workspace-level command.
    Command(WorkspaceCommand),
    /// Saves a document; `path` overrides the document's current path.
    Save {
        /// Target document.
        doc: DocId,
        /// Destination path, or `None` to save in place.
        path: Option<Box<str>>,
    },
    /// Liveness check.
    Ping {
        /// Echoed back in [`crate::proto::s2c::ServerToClient::Pong`].
        nonce: u32,
    },
}

impl Decode for ClientToServer {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let _ = source;
        todo!()
    }
}

impl Encode for ClientToServer {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let _ = sink;
        todo!()
    }
}

/// Simulation control.
#[derive(Clone, Debug, PartialEq)]
pub enum SimCommand {
    /// Starts or resumes stepping.
    Run,
    /// Pauses stepping; the state keeps its values.
    Pause,
    /// Advances exactly `steps` steps while paused.
    Step {
        /// Number of steps.
        steps: u32,
    },
    /// Sets the real-time speed factor used to derive the wall-clock step
    /// budget.
    SetSpeed {
        /// Factor; must be positive and finite.
        speed: f32,
    },
    /// Switches the integration scheme.
    SetScheme {
        /// New scheme.
        scheme: SimScheme,
    },
}

/// Integration scheme selected by the user; mirrors the core's `Scheme`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum SimScheme {
    /// Trapezoidal rule.
    Trapezoidal,
    /// Implicit Euler.
    ImplicitEuler,
}
