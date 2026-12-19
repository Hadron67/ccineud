//! Messages from render (the "front end") to main (the "back end").
//!
//! Render owns presentation and input; it turns user intent into
//! [`WorkspaceCommand`] values. A command that edits a document carries a list
//! of [`WorldUpdateRequest`]s describing the wanted changes, never the identity
//! of a new object: main is the only allocator of `DocId` and `ObjId`, applies
//! the list in order, and answers with the authoritative
//! [`crate::proto::s2c::ServerToClient::DocumentUpdate`] stream. The list is not
//! transactional: the first failing request stops it and earlier requests stay
//! applied.
//!
//! Every state-changing request carries a [`RequestId`] allocated by the
//! client (a `Ping` is correlated by its nonce instead). The server sends
//! exactly one correlated reply (`CommandResult`, `Saved` or `OpenFailed`); the
//! reply says whether the request was applied, partially applied or rejected and
//! only reports the identities of objects it created. Render never treats its
//! own request as applied: it waits for the reply
//! to leave a placement mode or to clear an optimistic draft, and takes the
//! world changes from the authoritative update stream.
//!
//! Every command addresses an open document by its [`DocId`] and the objects
//! inside it by the `ObjId` received from main. Wire identities are never
//! reused, so a stale identity resolves to no object and is rejected instead of
//! silently editing whatever now occupies a recycled slot. Divergence is a bug:
//! the ordered update stream is the only synchronization mechanism and there is
//! no resync message.
//!
//! Terrain is part of the world: tile edits and terrain region additions or
//! removals travel as ordinary [`WorldUpdateRequest`] values, so the terrain is
//! validated, applied and echoed by the same path as the object edits.

use ccineud_codec_macros::{Decode as DeriveDecode, Encode as DeriveEncode};
use ccineud_util::str::Str;

use crate::proto::element::WorldUpdateRequest;
use crate::proto::RequestId;
use crate::world::DocId;

/// One workspace-level command of a client.
///
/// The same value travels in [`ClientToServer::Command`] and is kept by the
/// main-side connection layer as its session intent, so the command set is
/// defined once. The correlation id lives next to the command, not inside it.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub enum WorkspaceCommand {
    /// Creates an empty document from one loaded content pack.
    NewDocument {
        /// Requested title; `None` lets main derive one.
        name: Option<Str>,
        /// Stable name of the content pack that supplies the behavior pack.
        pack: Box<str>,
        /// Map preset stable key, or `None` for the pack default.
        preset: Option<Box<str>>,
    },
    /// Closes a document and drops its identity.
    CloseDocument {
        /// Target document.
        doc: DocId,
    },
    /// One ordered group of edit requests for one document, including terrain
    /// edits.
    ///
    /// Requests are applied in order. The first failure stops the group and
    /// leaves the already applied prefix in place; see
    /// [`crate::proto::s2c::CommandResult::PartiallyApplied`].
    DocumentRequest {
        /// Target document.
        doc: DocId,
        /// What to create or edit; an empty list is rejected.
        request: Vec<WorldUpdateRequest>,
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
}

/// Messages render sends to main.
#[derive(Debug, DeriveEncode, DeriveDecode)]
pub enum ClientToServer {
    /// Startup handshake.
    Hello {
        /// Protocol version of render; main compares it with
        /// [`crate::proto::PROTOCOL_VERSION`].
        protocol_version: u16,
    },
    /// Lists the map presets of one loaded content pack.
    ListPresets {
        /// Correlation id of this request.
        request: RequestId,
        /// Stable name of the content pack.
        pack: Box<str>,
    },
    /// Opens a saved document; main reads and decodes it.
    OpenDocument {
        /// Correlation id of this request.
        request: RequestId,
        /// File path, interpreted by main through `ccineud-lib`.
        path: Box<str>,
    },
    /// One workspace-level command.
    Command {
        /// Correlation id of this request.
        request: RequestId,
        /// The command itself.
        command: WorkspaceCommand,
    },
    /// Saves a document.
    ///
    /// `path` overrides the document's current path; `None` saves in place or,
    /// for a document that has never been written, lets main choose a unique
    /// path under `saves/`.
    Save {
        /// Correlation id of this request.
        request: RequestId,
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
    /// Requests the list of saves in the application storage.
    ListSaves {
        /// Correlation id of this request.
        request: RequestId,
    },
}

/// Simulation control.
///
/// Commands are fire-and-forget requests: each is applied by a later tick and
/// answered by one `CommandResult`. `Step` advances a paused document by the
/// requested simulation time; the remaining time is kept in main-only pending
/// state and can be discarded with `CancelStep`. Running documents advance a
/// fixed number of core steps per loop tick, controlled by
/// [`crate::world::SimState::steps_per_tick`].
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub enum SimCommand {
    /// Starts or resumes stepping.
    Run,
    /// Pauses stepping; the state keeps its values.
    Pause,
    /// Advances a paused document by the requested simulation time.
    Step {
        /// Simulation seconds to advance; positive and finite.
        seconds: f64,
    },
    /// Discards any remaining paused-step time.
    CancelStep,
    /// Sets the time of day at simulation time zero.
    SetStartTime {
        /// Seconds since midnight, in `[0, 86400)`.
        seconds: f64,
    },
}

impl WorkspaceCommand {
    /// Document the command addresses, or `None` when it creates a document.
    pub fn doc(&self) -> Option<DocId> {
        match self {
            WorkspaceCommand::NewDocument { .. } => None,
            WorkspaceCommand::CloseDocument { doc }
            | WorkspaceCommand::DocumentRequest { doc, .. }
            | WorkspaceCommand::Simulation { doc, .. }
            | WorkspaceCommand::RequestFrame { doc } => Some(*doc),
        }
    }
}
