//! SCAFFOLDING ITEM
//!
//! Messages from render (the "front end") to main (the "back end").
//!
//! Render owns presentation and input; it turns user intent into these
//! commands and never mutates the world itself. Main owns document and file
//! lifecycle, world edits and simulation control, and answers by mutating its
//! authoritative workspace and emitting
//! [`crate::world::sync::WorkspaceDeltaUpdate`] messages, plus frames and
//! diagnostics.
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
//! Objects are mirrored in full, so slot handles stay valid in every command.
//! Terrain is the exception: render only loads a window of chunks, and asks for
//! it with [`TerrainViewCommand`]. A tile edit still travels as an ordinary
//! [`EditOp::SetTile`]; main routes it to the authoritative terrain and emits
//! chunk updates only to the current terrain view.

use ccineud_util::id::Id;

use crate::expression::{Symbol, Value};
use crate::math::Transform;
use crate::registry::element::ElementDef;
use crate::registry::line::LineDef;
use crate::registry::tile::{MapPreset, TileStateId};
use crate::registry::{ContentHash, RegistryKey};
use crate::world::chunk::{ChunkPos, TilePos};
use crate::world::terrain::TerrainViewId;
use crate::world::{DocId, Element, Line};

use super::{ObjectRef, TerminalRef, WaypointRef};

/// SCAFFOLDING ITEM
///
/// Commands render sends to main.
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
    /// One world edit in one document.
    Edit {
        /// Target document.
        doc: DocId,
        /// The edit.
        op: EditOp,
    },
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
}

/// SCAFFOLDING ITEM
///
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

/// SCAFFOLDING ITEM
///
/// Terrain window control.
///
/// Render only needs the chunks around the current map camera. Each request
/// carries a view id; main echoes it in every terrain message so that late
/// chunks of a replaced view can be dropped. The object `Workspace` is unaffected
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
        /// View identity allocated by render.
        view: TerrainViewId,
        /// Center chunk of the window.
        center: ChunkPos,
        /// Window half-extent in chunks; clamped by main.
        radius: u32,
    },
    /// Stops showing terrain of one document.
    Clear {
        /// Document whose terrain was shown.
        doc: DocId,
        /// View identity being cleared.
        view: TerrainViewId,
    },
    /// Requests a fresh snapshot of one chunk after a revision gap.
    Resync {
        /// Document whose terrain is shown.
        doc: DocId,
        /// View identity the snapshot belongs to.
        view: TerrainViewId,
        /// Chunk to resend.
        pos: ChunkPos,
    },
}

/// SCAFFOLDING ITEM
///
/// One world edit.
///
/// Edits are expressed in content terms (definition keys, external ports,
/// parameter keys), never in terms of simulation internals. Main validates the
/// edit against the registry and the world invariants; an invalid edit produces
/// a diagnostic and leaves the world unchanged.
#[derive(Clone, Debug, PartialEq)]
pub enum EditOp {
    /// Places one element with explicit parameters; missing parameters take the
    /// definition's defaults.
    PlaceElement {
        /// Definition.
        proto: RegistryKey<ElementDef>,
        /// Placement.
        transform: Transform,
        /// Parameter overrides.
        params: Vec<Value>,
    },
    /// Removes one element; it must no longer be referenced by a line.
    RemoveElement {
        /// Target element.
        element: Id<Element>,
    },
    /// Moves and/or rotates one element.
    Move {
        /// Target element.
        element: Id<Element>,
        /// New placement.
        transform: Transform,
    },
    /// Changes one parameter of one object.
    SetParam {
        /// Target object.
        target: ObjectRef,
        /// Parameter key.
        key: Symbol,
        /// New value.
        value: Value,
    },
    /// Renames one object.
    Rename {
        /// Target object.
        target: ObjectRef,
        /// New name.
        name: Box<str>,
    },
    /// Connects two element terminals, merging their nets.
    Connect {
        /// First terminal.
        a: TerminalRef,
        /// Second terminal.
        b: TerminalRef,
    },
    /// Disconnects one terminal from its net.
    Disconnect {
        /// The terminal.
        terminal: TerminalRef,
    },
    /// Places one line between two element ports, through element waypoints.
    PlaceLine {
        /// Definition.
        proto: RegistryKey<LineDef>,
        /// Endpoint on the first side.
        from: TerminalRef,
        /// Endpoint on the second side.
        to: TerminalRef,
        /// Waypoints the route passes through, in order from `from` to `to`.
        waypoints: Vec<WaypointRef>,
        /// Parameter overrides.
        params: Vec<Value>,
    },
    /// Removes one line; the waypoints it occupied become free.
    RemoveLine {
        /// Target line.
        line: Id<Line>,
    },
    /// Paints one terrain tile.
    ///
    /// Main writes the authoritative terrain; the containing chunk is
    /// materialized and becomes dirty, so the edit is written by the next save.
    /// Only the current terrain view receives a chunk update, and only when the
    /// chunk is loaded; otherwise the change simply appears in the next chunk
    /// snapshot.
    SetTile {
        /// Tile position in the infinite map.
        pos: TilePos,
        /// New state; must belong to the document's tile registry.
        state: TileStateId,
    },
}

/// SCAFFOLDING ITEM
///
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

/// SCAFFOLDING ITEM
///
/// Integration scheme selected by the user; mirrors the core's `Scheme`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum SimScheme {
    /// Trapezoidal rule.
    Trapezoidal,
    /// Implicit Euler.
    ImplicitEuler,
}

/// SCAFFOLDING ITEM
///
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
