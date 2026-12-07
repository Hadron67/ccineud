//! SCAFFOLDING ITEM
//!
//! Messages from main (the "back end") to render (the "front end").
//!
//! Main is authoritative: it sends the registry once, the document list whenever
//! the workspace changes, a scene graph whenever the object set or the terrain
//! changes, a snapshot whenever the simulation advances, and diagnostics after
//! every commit. Render renders; it never asks for state, it only reacts.
//!
//! Ordering contract: for one document, `Scene` always precedes the first
//! `Frame` that refers to it, and a `Frame` never refers to objects outside the
//! last `Scene` sent for that document. A `DocumentClosed` makes all later
//! messages for that document invalid.

use ccineud_util::palette::PalettedContainer;

use crate::math::Aabb;
use crate::registry::tile::{TileSource, TileStateId};
use crate::registry::Registries;
use crate::world::chunk::ChunkPos;
use crate::world::{Element, Line};

use super::{DocId, ObjectRef};

/// SCAFFOLDING ITEM
///
/// Messages main sends to render.
#[derive(Clone, Debug, PartialEq)]
pub enum ServerToClient {
    /// Handshake answer: the session is accepted and this is the content render
    /// must render with. `Box` keeps the enum small; the payload is sent once.
    Welcome {
        /// Protocol version of main.
        protocol: u16,
        /// The complete content registry of the session.
        registries: Box<Registries>,
    },
    /// The workspace changed; the whole list is resent.
    Documents {
        /// Documents in tab order.
        list: Vec<DocumentInfo>,
        /// Active document, if any.
        active: Option<DocId>,
    },
    /// One document's objects changed (or the document was just opened).
    Scene {
        /// Target document.
        doc: DocId,
        /// The complete object set.
        graph: Box<SceneGraph>,
    },
    /// One simulation frame.
    Frame {
        /// Target document.
        doc: DocId,
        /// The frame.
        snapshot: Box<Snapshot>,
    },
    /// Diagnostics of one document; replaces the previous list.
    Diagnostics {
        /// Target document.
        doc: DocId,
        /// Current diagnostics, most severe first.
        list: Vec<DiagnosticWire>,
    },
    /// A document was closed; render drops its tab and caches.
    DocumentClosed {
        /// Closed document.
        doc: DocId,
    },
    /// Result of a save request.
    Saved {
        /// Target document.
        doc: DocId,
        /// Outcome.
        outcome: SaveOutcome,
    },
    /// Session-level failure (content rejected, message malformed, worker
    /// crashed). Render shows it and stops talking to this session.
    Fatal {
        /// Human-readable reason; already localized by main.
        message: Box<str>,
    },
    /// Answer to [`crate::proto::ClientToServer::Ping`].
    Pong {
        /// The nonce of the ping.
        nonce: u32,
    },
}

/// SCAFFOLDING ITEM
///
/// The complete object set of one document, in arena slot order, plus the terrain
/// chunks that differ from the generator.
///
/// Sent whole (never as a delta) whenever the object set or any object's
/// transform, name, parameters or connections change, and whenever a terrain tile
/// was painted. Elements and lines are the world's own data types, so main does
/// not keep a second wire projection; render only reads them and never mutates
/// them.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneGraph {
    /// Terrain: the generator plus the dirty chunks.
    pub terrain: SceneTerrain,
    /// Elements in arena slot order.
    pub elements: Vec<SceneElement>,
    /// Lines in arena slot order.
    pub lines: Vec<SceneLine>,
    /// World-space bounds of everything, for camera fitting on open.
    pub bounds: Aabb,
}

/// SCAFFOLDING ITEM
///
/// The terrain part of one scene graph.
///
/// Only dirty chunks travel: render owns the same pure generator as main (both
/// live in this crate), so every clean chunk is regenerated locally from `source`
/// instead of being streamed. This keeps the message proportional to the edited
/// terrain, not to the map.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneTerrain {
    /// Generator of virgin chunks.
    pub source: TileSource,
    /// Chunks that differ from the generated terrain.
    pub chunks: Vec<SceneChunk>,
}

/// SCAFFOLDING ITEM
///
/// One dirty chunk of the scene terrain.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneChunk {
    /// Position in the infinite chunk grid.
    pub pos: ChunkPos,
    /// Cells in x-major order, exactly `CHUNK_CELLS` of them.
    pub cells: PalettedContainer<TileStateId>,
}

/// SCAFFOLDING ITEM
///
/// One element instance together with its arena slot index.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneElement {
    /// Arena slot index; the correlation key for snapshots.
    pub handle: u32,
    /// The element.
    pub element: Element,
}

/// SCAFFOLDING ITEM
///
/// One line instance together with its arena slot index.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneLine {
    /// Arena slot index; the correlation key for snapshots.
    pub handle: u32,
    /// The line.
    pub line: Line,
}

/// SCAFFOLDING ITEM
///
/// One simulation frame.
///
/// The refresh rate follows the display, not the simulation step. When the
/// simulation runs faster than the display, main merges the steps in between
/// into one frame (last value wins for instant quantities) instead of sending
/// every step.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// Monotone frame counter, used to drop stale frames.
    pub seq: u64,
    /// Simulation time at the end of the last merged step.
    pub sim_time: f64,
    /// Current step size.
    pub dt: f64,
    /// Structural version of the world the frame was computed against; render
    /// discards a frame whose epoch predates the latest scene graph.
    pub topo_epoch: u32,
    /// Per-element values.
    pub elements: Vec<ElementFrame>,
    /// Per-line values.
    pub lines: Vec<LineFrame>,
}

/// SCAFFOLDING ITEM
///
/// Values of one element in one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ElementFrame {
    /// Element arena slot index; refers to the last [`SceneGraph`] sent for the
    /// same document.
    pub handle: u32,
    /// Terminal voltage magnitude, in volts.
    pub voltage: f32,
    /// Terminal current magnitude, in amperes.
    pub current: f32,
    /// Active power, in watts; sign convention is content-defined.
    pub power: f32,
    /// Severity that drives the symbol tint.
    pub severity: Severity,
}

/// SCAFFOLDING ITEM
///
/// Values of one line in one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct LineFrame {
    /// Line arena slot index; refers to the last [`SceneGraph`] sent for the
    /// same document.
    pub handle: u32,
    /// Current magnitude, in amperes.
    pub current: f32,
    /// Active power at the `from` end, in watts.
    pub from_power: f32,
    /// Active power at the `to` end, in watts.
    pub to_power: f32,
    /// Loading ratio, `0.0` when the definition declares no rating.
    pub loading: f32,
    /// Severity that drives the line tint.
    pub severity: Severity,
}

/// SCAFFOLDING ITEM
///
/// Severity of one object or one diagnostic, used by the UI for tinting and
/// filtering.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Severity {
    /// Within limits.
    Normal,
    /// Close to a limit.
    Warning,
    /// Over a limit.
    Alarm,
    /// Over a hard limit; the object may be unavailable.
    Critical,
}

/// SCAFFOLDING ITEM
///
/// One document in the workspace.
#[derive(Clone, Debug, PartialEq)]
pub struct DocumentInfo {
    /// Stable id for the lifetime of the open document.
    pub doc: DocId,
    /// Displayed title (file stem, or "untitled N").
    pub title: Box<str>,
    /// File path once the document has been saved or opened.
    pub path: Option<Box<str>>,
    /// Whether there are unsaved edits.
    pub dirty: bool,
    /// Simulation phase.
    pub sim: SimStatus,
}

/// SCAFFOLDING ITEM
///
/// Simulation phase of one document.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum SimStatus {
    /// The document is being loaded; edits are rejected.
    Loading,
    /// Loaded and paused.
    Paused,
    /// Loaded and stepping.
    Running,
    /// Loaded with errors that block simulation (for example an unsolvable
    /// island); the world can still be edited.
    Faulted,
}

/// SCAFFOLDING ITEM
///
/// Result of a save request.
#[derive(Clone, Debug, PartialEq)]
pub struct SaveOutcome {
    /// Whether the document was written.
    pub ok: bool,
    /// Path written to, when known.
    pub path: Option<Box<str>>,
    /// Human-readable failure reason, already localized by main.
    pub message: Option<Box<str>>,
}

/// SCAFFOLDING ITEM
///
/// One diagnostic crossing the boundary.
///
/// The code is the stable identifier; the message is already localized by main,
/// so render can display it without owning a translation table for engine
/// diagnostics.
#[derive(Clone, Debug, PartialEq)]
pub struct DiagnosticWire {
    /// Severity.
    pub severity: Severity,
    /// Stable diagnostic code (the core's `Code` discriminant, or a main code).
    pub code: u16,
    /// Localized message.
    pub message: Box<str>,
    /// Object the diagnostic points at, for clicking through to it.
    pub target: Option<ObjectRef>,
    /// Simulation time at which it was produced.
    pub time: f64,
}
