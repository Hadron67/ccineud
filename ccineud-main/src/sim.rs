//! Per-document simulation control, stepping, diagnostics and frame snapshots.
//!
//! Simulation is driven from the main loop, never from a thread: the loop
//! accumulates the wall-clock time the [`crate::host::Host`] reported, converts
//! it to a step budget with the document's speed factor, and calls the core for
//! the documents that are running. A paused document only works when it is
//! asked for explicit steps or a frame.
//!
//! This module owns no world object: it reads and edits the
//! [`crate::world::DocumentRuntime`] of one document, including its compiled
//! [`Circuit`](ccineud_core::world::Circuit) and the bindings between the
//! circuit and the shared world. The shared [`DocumentStatus`] mirrored to
//! render is updated through [`crate::world::ServerWorkspace`].
//!
//! Frames and diagnostics are transient: they are produced here, sent by the
//! sync flush, and never enter the workspace or the save file. Diagnostics
//! replace the previous list of their document; a frame carries only the results
//! of the step that produced it.

use std::collections::BTreeSet;

use ccineud_common::proto::c2s::{SimCommand, SimScheme};
use ccineud_common::proto::s2c::{DiagnosticWire, Frame, Severity};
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
    /// The document slot is vacant.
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
    /// Whether the loop should advance this document each tick.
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

/// Budget of one simulation phase of the main loop.
///
/// The budget is expressed in wall-clock milliseconds and in steps, so one
/// expensive document cannot starve the others inside one iteration. Whatever
/// is left over is carried by the loop into the next iteration.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SimBudget {
    /// Wall-clock milliseconds the phase may spend.
    pub wall_ms: f64,
    /// Maximum steps per document in one phase.
    pub max_steps_per_doc: u32,
}

impl Default for SimBudget {
    fn default() -> SimBudget {
        SimBudget {
            wall_ms: 8.0,
            max_steps_per_doc: 64,
        }
    }
}

/// Simulation subsystem of the main loop.
///
/// It is stateless apart from the budget and its scratch frame buffer; the
/// authoritative state of every document lives in that document's
/// [`SimState`](crate::world::DocumentRuntime).
#[derive(Debug, Default)]
pub struct SimSystem {
    /// Per-phase budget.
    pub budget: SimBudget,
}

impl SimSystem {
    /// Builds the subsystem with the default budget.
    pub fn new() -> SimSystem {
        SimSystem::default()
    }

    /// Applies one simulation command to one document.
    ///
    /// The command is validated against the document and its runtime; a failure
    /// leaves the document untouched. Running and pausing update the shared
    /// [`DocumentStatus`] so that every session sees the phase change; a
    /// parameter change (speed, scheme) only touches main-private state.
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
    /// [`DocumentStatus::Loading`] is managed by the document loader and is
    /// rejected here.
    pub fn set_status(
        workspace: &mut ServerWorkspace,
        doc: DocId,
        status: DocumentStatus,
    ) -> Result<(), SimError> {
        let _ = (workspace, doc, status);
        todo!("update the running flag and the shared status atomically")
    }

    /// Advances every running document within the budget and returns the frames
    /// that must be sent.
    ///
    /// Documents are visited in ascending document slot order, and `viewed`
    /// limits frame production to documents some session is looking at: a
    /// running document nobody watches still advances, but its frame is allowed
    /// to be discarded. A core error faults the document (it keeps its world and
    /// stays editable) and is reported as a diagnostic by the next sync flush.
    pub fn advance(
        &mut self,
        workspace: &mut ServerWorkspace,
        viewed: &BTreeSet<DocId>,
        wall_dt_ms: f64,
    ) -> Vec<(DocId, Frame)> {
        let _ = (workspace, viewed, wall_dt_ms);
        todo!("advance every running document in slot order and collect its frames")
    }

    /// Builds and returns one frame for a document, even while it is paused.
    ///
    /// This is the path behind `RequestFrame` and explicit stepping; it reads
    /// the circuit's current output columns and maps circuit handles back to
    /// world handles through the one-way bindings.
    pub fn request_frame(workspace: &mut ServerWorkspace, doc: DocId) -> Result<Frame, SimError> {
        let _ = (workspace, doc);
        todo!("refresh the output columns and build a frame")
    }

    /// Converts core diagnostics into wire diagnostics with world object
    /// references.
    ///
    /// The reverse lookup (core handle to world handle) is a one-shot scan of
    /// the one-way bindings; it is not cached, because the bindings are rebuilt
    /// whenever the world changes. A diagnostic whose target no longer exists
    /// keeps only its message and code.
    pub fn diagnostics_to_wire(
        diagnostics: &Diagnostics,
        bindings: &CircuitBindings,
        time: f64,
    ) -> Vec<DiagnosticWire> {
        let _ = (diagnostics, bindings, time);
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
}
