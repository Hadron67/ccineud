//! SCAFFOLDING ITEM
//!
//! Per-frame simulation snapshot.
//!
//! The snapshot is the only high-frequency message. It is structure-of-arrays so
//! that the web build can hand the columns to typed arrays without re-encoding,
//! and it contains only what render draws: no object definitions, no netlist, no
//! matrices.
//!
//! The refresh rate follows the display, not the simulation step. When the
//! simulation runs faster than the display, main merges the steps in between
//! into one snapshot (last value wins for instant quantities, extremes are
//! carried explicitly) instead of sending every step.
//!
//! Column invariant: every column of [`ElementColumns`] has exactly
//! `handles.len()` entries, except `state_values`, which has
//! `state_offsets.last()` entries, and `state_offsets` itself, which has
//! `handles.len() + 1` entries starting at `0`. [`BranchColumns`] columns all
//! have `handles.len()` entries. Handles are arena slot indices and refer to the
//! last [`crate::proto::SceneGraph`] sent for the same document.

use crate::registry::rule::Severity;
use crate::registry::L10nKey;
use crate::registry::RegistryKey;

use super::wire::ObjectRef;
use super::DocId;

/// SCAFFOLDING ITEM
///
/// One merged simulation frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// Document the frame belongs to.
    pub doc: DocId,
    /// Monotone frame counter, used to drop stale frames.
    pub seq: u64,
    /// Simulation time at the end of the last merged step.
    pub sim_time: f64,
    /// Current step size.
    pub dt: f64,
    /// Structural version of the world the frame was computed against; render
    /// discards a frame whose epoch predates the latest scene graph.
    pub topo_epoch: u32,
    /// Per-element columns.
    pub elements: ElementColumns,
    /// Per-line columns.
    pub branches: BranchColumns,
    /// Raised alarms, already deduplicated by main.
    pub alarms: Vec<AlarmWire>,
}

/// SCAFFOLDING ITEM
///
/// Per-element columns.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ElementColumns {
    /// Element arena slot indices.
    pub handles: Vec<u32>,
    /// Terminal voltage magnitude, in volts.
    pub voltages: Vec<f32>,
    /// Terminal current magnitude, in amperes.
    pub currents: Vec<f32>,
    /// Active power, in watts; sign convention is content-defined.
    pub powers: Vec<f32>,
    /// 0 normal, 1 warning, 2 alarm, 3 critical; drives the symbol tint.
    pub severities: Vec<u8>,
    /// Offsets into `state_values`; `len == handles.len() + 1`.
    pub state_offsets: Vec<u32>,
    /// State variable values, flattened per element in definition order
    /// ([`super::super::registry::element::ElementDef::state`] order).
    pub state_values: Vec<f32>,
}

/// SCAFFOLDING ITEM
///
/// Per-line columns.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BranchColumns {
    /// Line arena slot indices.
    pub handles: Vec<u32>,
    /// Current magnitude, in amperes.
    pub currents: Vec<f32>,
    /// Active power, in watts.
    pub active_power: Vec<f32>,
    /// Reactive power, in var.
    pub reactive_power: Vec<f32>,
    /// 0 normal, 1 warning, 2 alarm, 3 critical.
    pub severities: Vec<u8>,
    /// Flow direction: `1` along the stored path, `-1` against it, `0` none; the
    /// flow animation reads this without re-evaluating signs.
    pub flow: Vec<i8>,
}

/// SCAFFOLDING ITEM
///
/// One raised alarm.
#[derive(Clone, Debug, PartialEq)]
pub struct AlarmWire {
    /// Object the alarm belongs to.
    pub target: ObjectRef,
    /// Severity.
    pub severity: Severity,
    /// Stable alarm code (the rule's registry index).
    pub code: u32,
    /// Localized message key; render resolves it in the presentation registry.
    pub message: RegistryKey<L10nKey>,
    /// Simulation time at which the alarm was raised.
    pub time: f64,
}
