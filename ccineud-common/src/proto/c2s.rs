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
//! Every command addresses an open document by its stable
//! [`crate::world::sync::ObjId`], and every object inside an edit by the same
//! kind of id. A command that refers to an object removed since render last saw
//! it is rejected; it can never address whatever reused the slot.
//!
//! Main replies only to the originating document; ordering within one document
//! is preserved. A stale command from a closed tab is rejected without touching
//! another document.

use crate::expression::{Symbol, Value};
use crate::math::Transform;
use crate::registry::element::ElementDef;
use crate::registry::line::LineDef;
use crate::registry::tile::{MapPreset, TileStateId};
use crate::registry::{ContentHash, RegistryKey};
use crate::world::chunk::TilePos;
use crate::world::sync::ObjId;
use crate::world::{Document, Element, Line};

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
    /// One world edit in one document.
    Edit {
        /// Target document.
        doc: ObjId<Document>,
        /// The edit.
        op: EditOp,
    },
    /// Simulation control in one document.
    Simulation {
        /// Target document.
        doc: ObjId<Document>,
        /// The command.
        command: SimCommand,
    },
    /// The selection changed; main mirrors it for saves and UI state.
    Selection {
        /// Target document.
        doc: ObjId<Document>,
        /// New selection.
        selection: Selection,
    },
    /// Saves the document; `path` overrides the document's current path.
    Save {
        /// Target document.
        doc: ObjId<Document>,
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
        doc: ObjId<Document>,
    },
    /// Asks for the workspace to be rebuilt.
    ///
    /// Render drops its replica and sends this after it detects a gap or cannot
    /// apply an update; main answers with the insertion stream that rebuilds the
    /// current state (documents first, then their objects) using the same object
    /// ids, instead of guessing.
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
        doc: ObjId<Document>,
    },
    /// Makes a document the active one.
    Activate {
        /// Target document.
        doc: ObjId<Document>,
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
        element: ObjId<Element>,
    },
    /// Moves and/or rotates one element.
    Move {
        /// Target element.
        element: ObjId<Element>,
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
        line: ObjId<Line>,
    },
    /// Paints one terrain tile.
    ///
    /// The containing chunk is materialized and becomes dirty, so the edit is
    /// written by the next save and only dirty chunks travel with the document.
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
