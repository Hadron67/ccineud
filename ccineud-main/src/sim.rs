//! Per-document simulation control, stepping, diagnostics and frame snapshots.
//!
//! Simulation is driven from the document tick, never from a thread: the tick
//! reads the [`TickInfo`](crate::clock::TickInfo) snapshot of the clock, converts
//! it to a step budget with the document's speed factor, and steps the document
//! if [`SimState::running`] is set. A paused document only works when it is asked
//! for explicit steps or a frame.
//!
//! This module owns no world object: it reads and edits the
//! [`ServerDocument`](crate::world::ServerDocument) of one document, including
//! its compiled [`Circuit`](ccineud_core::world::Circuit) and the bindings
//! between the circuit and the shared world. The shared [`DocumentStatus`]
//! mirrored to render is updated through [`crate::world::ServerWorkspace`].
//!
//! Frames and diagnostics are transient: they are produced in
//! `ServerDocument::tick`, queued on the session outboxes, and never enter the
//! workspace or the save file. Diagnostics replace the previous list of their
//! document; a frame carries only the results of the step that produced it.

use ccineud_common::proto::c2s::{SimCommand, SimScheme};
use ccineud_common::proto::s2c::{DiagnosticWire, Frame, Severity};
use ccineud_common::proto::DocumentIds;
use ccineud_common::world::{DocId, DocumentStatus};
use ccineud_core::diag::{Diagnostics, Severity as CoreSeverity};

use crate::world::{CircuitBindings, ServerWorkspace};

/// Failure of one simulation command or of one advance.
///
/// Simulation failures never touch the shared world: an invalid command leaves
/// the document paused as it was, and a core error faults the document without
/// changing the netlist or the bindings.
#[derive(Debug)]
pub enum SimError {
    /// The document identity is unknown.
    DocVacant,
    /// The document is still loading and cannot be stepped.
    NotReady,
    /// The command or advance was rejected by the core.
    Core(Diagnostics),
    /// A command parameter is out of range.
    BadParameter(&'static str),
}

/// Running state of one document's simulation.
///
/// This is main-private data of a document: it is rebuilt when the document is
/// loaded and never crosses the wire. The mirrored phase is
/// [`DocumentStatus`] inside the document's shared part; `running` is the
/// authoritative input from which it is derived.
#[derive(Clone, Debug, PartialEq)]
pub struct SimState {
    /// Whether the document tick should advance this document.
    pub running: bool,
    /// Steps requested while paused; consumed by the next advance.
    pub pending_steps: u32,
    /// Speed factor applied to the wall-clock budget; positive and finite.
    pub speed: f32,
    /// Integration scheme asked for by the user; mirrors the core's `Scheme`.
    pub scheme: SimScheme,
    /// Last diagnostics of the document, most severe first.
    pub diagnostics: Vec<DiagnosticWire>,
    /// Last frame produced by the document, already sent or not.
    pub last_frame: Option<Frame>,
    /// Simulation time of the last accepted step.
    pub time: f64,
}

impl Default for SimState {
    fn default() -> SimState {
        SimState {
            running: false,
            pending_steps: 0,
            speed: 1.0,
            scheme: SimScheme::Trapezoidal,
            diagnostics: Vec::new(),
            last_frame: None,
            time: 0.0,
        }
    }
}

/// Applies one simulation command to one document.
///
/// The command is validated against the document and its runtime; a failure
/// leaves the document untouched. Running and pausing update the shared
/// [`DocumentStatus`] so that every session sees the phase change; a parameter
/// change (speed, scheme) only touches main-private state.
///
/// The command is carried by
/// [`WorkspaceCommand::Simulation`](ccineud_common::proto::c2s::WorkspaceCommand::Simulation)
/// inside a [`crate::connection::SessionIntent`] and applied by
/// `ServerWorkspace::tick` before the document tick, so the same tick sees the
/// new running flag. A phase change is queued as
/// [`DocumentDelta::Status`](ccineud_common::proto::s2c::DocumentDelta::Status).
pub fn apply_command(
    workspace: &mut ServerWorkspace,
    doc: DocId,
    command: SimCommand,
) -> Result<(), SimError> {
    let _ = (workspace, doc, command);
    todo!("validate the command, update SimState and the shared DocumentStatus")
}

/// Sets the shared phase of one document and the matching running flag.
///
/// Passing [`DocumentStatus::Running`] marks the document running;
/// [`DocumentStatus::Paused`] and [`DocumentStatus::Faulted`] stop it.
/// [`DocumentStatus::Loading`] is managed by the document loader and is rejected
/// here.
pub fn set_status(
    workspace: &mut ServerWorkspace,
    doc: DocId,
    status: DocumentStatus,
) -> Result<(), SimError> {
    let _ = (workspace, doc, status);
    todo!("update the running flag and the shared status atomically")
}

/// Builds and returns one frame for a document, even while it is paused.
///
/// This is the path behind `RequestFrame` and explicit stepping; it reads the
/// circuit's current output columns and maps circuit handles back to world
/// handles through the one-way bindings.
pub fn request_frame(workspace: &mut ServerWorkspace, doc: DocId) -> Result<Frame, SimError> {
    let _ = (workspace, doc);
    todo!("refresh the output columns and build a frame")
}

/// Converts core diagnostics into wire diagnostics with wire object references.
///
/// The reverse lookup (core handle to world handle) is a one-shot scan of the
/// one-way bindings; it is not cached, because the bindings are rebuilt whenever
/// the world changes. The world handle is then translated to the session's
/// [`ObjId`](ccineud_common::proto::ObjId) with the document's identity tables.
/// A diagnostic whose target no longer exists keeps only its message and code.
pub fn diagnostics_to_wire(
    diagnostics: &Diagnostics,
    bindings: &CircuitBindings,
    ids: &DocumentIds,
    time: f64,
) -> Vec<DiagnosticWire> {
    let _ = (diagnostics, bindings, ids, time);
    todo!("map every core diagnostic to a DiagnosticWire")
}

/// Maps the core's severity onto the protocol severity.
pub fn severity(severity: CoreSeverity) -> Severity {
    match severity {
        CoreSeverity::Error => Severity::Critical,
        CoreSeverity::Warning => Severity::Warning,
        CoreSeverity::Info => Severity::Normal,
    }
}
