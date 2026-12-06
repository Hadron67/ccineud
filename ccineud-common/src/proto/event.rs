//! SCAFFOLDING ITEM
//!
//! Messages from main (the "back end") to render (the "front end").
//!
//! Main is authoritative: it sends the registry projection once, the document
//! list whenever the workspace changes, a scene graph whenever the object set
//! changes, a snapshot whenever the simulation advances, and diagnostics after
//! every commit. Render renders; it never asks for state, it only reacts.
//!
//! Ordering contract: for one document, `Scene` always precedes the first
//! `Frame` that refers to it, and a `Frame` never refers to objects outside the
//! last `Scene` sent for that document. A `DocumentClosed` makes all later
//! messages for that document invalid.

use crate::registry::rule::Severity;
use crate::registry::{ContentHash, RegistryMeta};

use super::snapshot::Snapshot;
use super::wire::{ObjectRef, SceneGraph};
use super::DocId;

/// SCAFFOLDING ITEM
///
/// Messages main sends to render.
#[derive(Clone, Debug, PartialEq)]
pub enum MainToRender {
    /// Handshake answer: the session is accepted and this is the content render
    /// must render with. `Box` keeps the enum small; the payload is sent once.
    Welcome {
        /// Protocol version of main.
        protocol: u16,
        /// Registry schema version.
        schema: u16,
        /// Content hash of the loaded registry.
        content: ContentHash,
        /// Render-facing registry projection.
        meta: Box<RegistryMeta>,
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
    /// Answer to [`crate::proto::RenderToMain::Ping`].
    Pong {
        /// The nonce of the ping.
        nonce: u32,
    },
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
