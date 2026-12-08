//! Messages from render (the "front end") to main (the "back end").
//!
//! Render owns presentation and input; it turns user intent into these
//! commands and into [`crate::world::sync::WorkspaceDeltaUpdate`] edit
//! proposals. Main owns document and file lifecycle, world edits and simulation
//! control; it validates a proposal against the authoritative workspace,
//! applies it and echoes the accepted change as a
//! [`crate::world::sync::WorkspaceDeltaUpdate`], plus frames and diagnostics.
//! Render never treats its own proposal as applied.
//!
//! Edits travel as [`crate::world::sync::WorkspaceDeltaUpdate`] batches, the
//! same type main sends in the other direction. The direction only changes the
//! authority: a value sent by render is a proposal, and main accepts or rejects
//! it before any replica applies it.
//!
//! Every command addresses an open document by its [`DocId`] and the objects
//! inside it by the slot handles of the shared workspace. A handle is meaningful
//! only against the workspace revision both sides hold; a command from a
//! divergent replica may address another object. Divergence is detected with
//! [`crate::world::Workspace::sync_hash`] and repaired by a whole
//! workspace resend, not by guessing.
//!
//! Main replies only to the originating document; ordering within one document
//! is preserved. A command whose slot is vacant is rejected without touching
//! another document. A [`DocId`] names the document slot and nothing about the
//! per-side extra data of the document, which never crosses the boundary.
//!
//! Objects are mirrored in full, so slot handles stay valid in every message.
//! Terrain is the exception: render only loads a window of chunks, and asks for
//! it with [`TerrainViewCommand`]. A tile edit is not part of the object delta
//! (it has no `WorldDeltaUpdate` variant); it travels as a separate terrain edit
//! message, which main routes to the authoritative terrain and answers with
//! chunk updates for the same document. Every document is independent, so
//! terrain messages are addressed by [`DocId`] alone.

use crate::registry::tile::{MapPreset, TileStateId};
use crate::registry::{ContentHash, RegistryKey};
use crate::world::chunk::{ChunkPos, TilePos};
use crate::world::sync::WorkspaceDeltaUpdate;
use crate::world::DocId;

use super::ObjectRef;

/// Messages render sends to main.
#[derive(Clone, Debug, PartialEq)]
pub enum ClientToServer {
    /// Startup handshake: render announces the schema and content hash it was
    /// built with. Main answers with [`crate::proto::ServerToClient::Welcome`]
    /// followed by the initial workspace batch, or rejects the session.
    Hello {
        /// Schema version of the render build.
        schema: u16,
        /// Content hash render was started with.
        content: ContentHash,
    },
    /// Document lifecycle.
    Document(DocumentCommand),
    /// Terrain window visibility.
    TerrainView(TerrainViewCommand),
    /// Simulation control in one document.
    Simulation {
        /// Target document.
        doc: DocId,
        /// The command.
        command: SimCommand,
    },
    /// The selection changed; main mirrors it for saves and UI state.
    Selection {
        /// Target document.
        doc: DocId,
        /// New selection.
        selection: Selection,
    },
    /// Saves the document; `path` overrides the document's current path.
    Save {
        /// Target document.
        doc: DocId,
        /// Destination path, or `None` to save in place.
        path: Option<Box<str>>,
    },
    /// Rebuilds the content registry from the content source. Only accepted
    /// when the workspace is empty, because a loaded document is bound to the
    /// content hash it was opened with.
    ReloadContent,
    /// Asks for an immediate frame even while the simulation is paused (used
    /// after an edit).
    RequestFrame {
        /// Target document.
        doc: DocId,
    },
    /// Asks for the whole workspace to be resent.
    ///
    /// Render sends this after it detects a gap or cannot apply an update; main
    /// answers with [`crate::proto::ServerToClient::Workspace`], which replaces
    /// the replica. A lost update can make a slot handle address another object,
    /// so a rebuild is the only safe repair.
    RequestWorkspace,
    /// Liveness check.
    Ping {
        /// Echoed back in [`crate::proto::ServerToClient::Pong`].
        nonce: u32,
    },
    /// One batch of edit proposals.
    ///
    /// The values are [`WorkspaceDeltaUpdate`] proposals, not authoritative
    /// changes: main validates them against the registry and the authoritative
    /// world, applies what it accepts and echoes the accepted, normalized values
    /// to every replica. A rejected proposal leaves the world untouched and is
    /// answered with diagnostics only. Proposals are applied in the order they
    /// arrive; main is the single serialization point for all clients.
    WorkspaceUpdate {
        /// Proposed changes, to validate in order.
        updates: Vec<WorkspaceDeltaUpdate>,
    },
    /// Paints one or more tiles of a document's authoritative terrain.
    ///
    /// Tile edits are deliberately not part of [`WorkspaceDeltaUpdate`]: the
    /// map is unbounded and its cells are streamed separately, so a tile edit
    /// names the document and the absolute tile positions. Main routes it to the
    /// authoritative terrain, and only loaded chunks can be edited; an edit of a
    /// chunk that is not loaded is rejected with a diagnostic instead of being
    /// buffered.
    EditTerrain {
        /// Target document.
        doc: DocId,
        /// Cells to overwrite, applied in order.
        edits: Vec<TerrainEdit>,
    },
    /// Reverts the last build edit of a document.
    ///
    /// Only construction edits are undoable; parameter changes and switch
    /// actions stay out of the stack. Main applies the recorded inverse and
    /// broadcasts it like any other authoritative change.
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

/// One tile overwrite of a document's terrain.
///
/// The state id is resolved in the content registry by main; a position in a
/// chunk that is not loaded is rejected. Several edits in one message are
/// applied in order, last write per tile winning.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct TerrainEdit {
    /// Absolute tile position in the document's infinite map.
    pub pos: TilePos,
    /// New state of the tile.
    pub state: TileStateId,
}

/// Document lifecycle commands.
#[derive(Clone, Debug, PartialEq)]
pub enum DocumentCommand {
    /// Creates a document. Without a preset main uses its default terrain preset;
    /// the object set is always empty.
    New {
        /// Terrain preset, if any.
        preset: Option<RegistryKey<MapPreset>>,
    },
    /// Opens a saved document.
    Open {
        /// File path, interpreted by main through `ccineud-lib`.
        path: Box<str>,
    },
    /// Closes a document, dropping its session.
    Close {
        /// Target document.
        doc: DocId,
    },
    /// Makes a document the active one.
    Activate {
        /// Target document.
        doc: DocId,
    },
}

/// Terrain window control.
///
/// Render only needs the chunks around the current map camera. Each document is
/// independent, so a command names its document and nothing else; main answers
/// with chunk messages for that document. The object `Workspace` is unaffected
/// by these commands.
#[derive(Clone, Debug, PartialEq)]
pub enum TerrainViewCommand {
    /// Sets the visible chunk window of one document.
    ///
    /// `center` and `radius` describe a square window in chunk coordinates.
    /// Main diffs it against what it already sent, with hysteresis, and answers
    /// with chunk snapshots, deltas and unload notifications.
    Set {
        /// Document whose terrain is shown.
        doc: DocId,
        /// Center chunk of the window.
        center: ChunkPos,
        /// Window half-extent in chunks; clamped by main.
        radius: u32,
    },
    /// Stops showing terrain of one document.
    Clear {
        /// Document whose terrain was shown.
        doc: DocId,
    },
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

/// The current selection.
///
/// Render owns selection; main mirrors it so that saves and UI state see the same
/// focus. `primary` is the object a property panel edits when several are
/// selected.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    /// Focused object.
    pub primary: Option<ObjectRef>,
    /// All selected objects, including the primary.
    pub objects: Vec<ObjectRef>,
}
