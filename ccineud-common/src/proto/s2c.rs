//! SCAFFOLDING ITEM
//!
//! Messages from main (the "back end") to render (the "front end").
//!
//! Main is authoritative: it sends the registry once, the whole workspace, and
//! then a stream of [`WorkspaceDeltaUpdate`] batches. Render owns a replica of
//! the workspace and applies the updates in order; it renders the replica, it
//! never asks for a projection and never mutates anything itself. Simulation
//! values are transient and travel separately as [`Snapshot`] frames; they are
//! not part of the saved or synced workspace.
//!
//! Ordering contract: the first message is [`ServerToClient::Welcome`], followed
//! by exactly one [`ServerToClient::Workspace`]. A [`ServerToClient::Workspace`]
//! replaces the replica and carries every slab entry, including vacant slots, so
//! slot handles survive a resend. After that, every
//! [`ServerToClient::WorkspaceUpdate`] is applied in order to the last state, so
//! both sides hold equal workspaces. A lost update makes a handle silently point
//! at another object; replicas are compared with
//! [`crate::world::Workspace::sync_hash`] and repaired by another whole
//! workspace. A frame may refer only to objects present in the last applied
//! state. A [`ServerToClient::Fatal`] ends the session and invalidates
//! everything after it.

use ccineud_util::id::Id;

use crate::registry::Registries;
use crate::world::sync::WorkspaceDeltaUpdate;
use crate::world::{Document, Element, Line, Workspace};

use super::ObjectRef;

/// SCAFFOLDING ITEM
///
/// Messages main sends to render.
#[derive(Clone, Debug, PartialEq)]
pub enum ServerToClient {
    /// Handshake answer: the session is accepted and this is the content both
    /// sides must use. `Box` keeps the enum small; the payload is sent once.
    Welcome {
        /// Protocol version of main.
        protocol: u16,
        /// The complete content registry of the session.
        registries: Box<Registries>,
    },
    /// The complete workspace: every document and world, with the exact slab
    /// layout of main, including vacant slots.
    ///
    /// Sent once after [`ServerToClient::Welcome`] and again in answer to
    /// [`crate::proto::ClientToServer::RequestWorkspace`]. It replaces the
    /// replica wholesale, which is the only safe repair after a lost update
    /// because the slot handles must keep their meaning.
    Workspace {
        /// The authoritative state.
        state: Box<Workspace>,
    },
    /// Ordered incremental changes, applied on top of the last workspace state.
    WorkspaceUpdate {
        /// The changes, to apply in order.
        updates: Vec<WorkspaceDeltaUpdate>,
    },
    /// One simulation frame of one document.
    ///
    /// The refresh rate follows the display, not the simulation step. When the
    /// simulation runs faster than the display, main merges the steps in
    /// between into one frame (last value wins for instant quantities) instead
    /// of sending every step.
    Frame {
        /// Target document.
        doc: Id<Document>,
        /// The frame.
        snapshot: Box<Snapshot>,
    },
    /// Diagnostics of one document; replaces the previous list.
    Diagnostics {
        /// Target document.
        doc: Id<Document>,
        /// Current diagnostics, most severe first.
        list: Vec<DiagnosticWire>,
    },
    /// Result of a save request.
    Saved {
        /// Target document.
        doc: Id<Document>,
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
/// The values of one simulation frame.
///
/// A frame names objects by their slot handles in the workspace both sides
/// share. A frame produced before an edit may name a slot that has since been
/// vacated or reused; render drops values whose slot no longer holds the
/// expected object kind. The arrays only contain objects with a value in this
/// frame; an absent object keeps its previous displayed value.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    /// Monotone frame counter, used to drop stale frames.
    pub seq: u64,
    /// Simulation time at the end of the last merged step.
    pub sim_time: f64,
    /// Current step size.
    pub dt: f64,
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
    /// Slot of the element.
    pub element: Id<Element>,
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
    /// Slot of the line.
    pub line: Id<Line>,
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
