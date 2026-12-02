//! Simulation configuration: pure data, so the compiled product is a function
//! of `(netlist, config)` and the whole configuration can be stored in an
//! archive and enter its digest.
//!
//! It lives at the crate root (rather than inside `world`) because both `run`
//! and `world` consume it and it must stay below both.

use crate::diag::Diagnostics;
use crate::field::Complex64;
use crate::ids::{ElementId, NodeId};
use crate::model::Channel;

/// How the sensitivity matrix is stored.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum HMode {
    /// Store only the measurement rows (`H_y`), the default.
    ///
    /// The step then needs the second triangular solve
    /// `x = K^{-1}(b0 + B z)`.
    #[default]
    MeasurementRows,
    /// Also store the full sensitivity `H = K^{-1} B` over every `x` row.
    ///
    /// The step then commits `x = x0 + H z` without a second triangular solve,
    /// at `O(n_x * n_z)` memory. The interface still reads the measurement
    /// rows, which are the same in both modes.
    Full,
}

/// One initial value.
///
/// `index` is the real slot index inside the segment; a complex quantity is
/// given by two entries with adjacent indices (real part first). This keeps
/// the document's single-`f64` record while staying unambiguous.
#[derive(Clone, Debug, PartialEq)]
pub struct InitialValue {
    /// Channel of an `x` value; `None` only for interface unknowns.
    pub channel: Option<Channel>,
    /// Node or element the value belongs to.
    pub target: InitTarget,
    /// Which kind of slot.
    pub segment: Segment,
    /// Slot index inside the segment.
    pub index: u32,
    /// Value (real part for a complex quantity).
    pub value: f64,
}

/// Target of an initial value.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum InitTarget {
    /// A node.
    Node(NodeId),
    /// An element.
    Element(ElementId),
}

/// Segment of an initial value.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Segment {
    /// Node voltage (index must be 0).
    NodeVoltage,
    /// Group current; the index is the terminal index.
    GroupCurrent,
    /// Extra unknown; the index is the slot inside the element's extra range.
    ExtraUnknown,
    /// Interface unknown; the index is the real slot inside the element's `u`.
    InterfaceUnknown,
}

/// Initial-value plan.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InitialPlan {
    /// Per channel: whether the channel may carry a non-zero initial value.
    /// The block-skip criterion reads this.
    pub channels: [bool; Channel::COUNT],
    /// Values; an empty table means "all defaults".
    pub values: Vec<InitialValue>,
}

/// Simulation configuration.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// Allowed step sizes in seconds. They are sorted internally; they must be
    /// positive.
    pub step_levels: Vec<f64>,
    /// Newton absolute tolerance.
    pub atol: f64,
    /// Newton relative tolerance.
    pub rtol: f64,
    /// Newton iteration limit.
    pub max_iter: u32,
    /// Step attempts before the step is rejected.
    pub max_attempts: u32,
    /// Duration of the implicit-Euler window after an event.
    pub implicit_euler_window: f64,
    /// Reference-frequency update interval (simulation time).
    pub omega_update_interval: f64,
    /// Rated reference angular frequency.
    pub omega_ref: f64,
    /// Sensitivity storage mode.
    pub h_mode: HMode,
    /// Initial-value plan.
    pub init: InitialPlan,
    /// Event-table capacity.
    pub event_capacity: usize,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            step_levels: vec![0.01, 0.005, 0.0025, 0.00125],
            atol: 1e-9,
            rtol: 1e-9,
            max_iter: 20,
            max_attempts: 8,
            implicit_euler_window: 0.02,
            omega_update_interval: 0.1,
            omega_ref: std::f64::consts::TAU * 50.0,
            h_mode: HMode::MeasurementRows,
            init: InitialPlan::default(),
            event_capacity: 1024,
        }
    }
}

impl Config {
    /// Validates the configuration; returns all problems found.
    pub fn validate(&self) -> Diagnostics {
        let mut diagnostics = Diagnostics::new();
        if self.step_levels.is_empty() {
            diagnostics.push(crate::diag::Diagnostic::error(
                crate::diag::Code::ParamOutOfRange,
            ));
        }
        if self
            .step_levels
            .iter()
            .any(|level| !level.is_finite() || *level <= 0.0)
        {
            diagnostics.push(crate::diag::Diagnostic::error(
                crate::diag::Code::ParamOutOfRange,
            ));
        }
        if !(self.atol >= 0.0) || !self.rtol.is_finite() || self.rtol < 0.0 {
            diagnostics.push(crate::diag::Diagnostic::error(
                crate::diag::Code::ParamOutOfRange,
            ));
        }
        if self.max_iter == 0 || self.max_attempts == 0 {
            diagnostics.push(crate::diag::Diagnostic::error(
                crate::diag::Code::ParamOutOfRange,
            ));
        }
        if !self.implicit_euler_window.is_finite() || self.implicit_euler_window < 0.0 {
            diagnostics.push(crate::diag::Diagnostic::error(
                crate::diag::Code::ParamOutOfRange,
            ));
        }
        if !self.omega_update_interval.is_finite() || self.omega_update_interval <= 0.0 {
            diagnostics.push(crate::diag::Diagnostic::error(
                crate::diag::Code::ParamOutOfRange,
            ));
        }
        if !self.omega_ref.is_finite() {
            diagnostics.push(crate::diag::Diagnostic::error(
                crate::diag::Code::ParamOutOfRange,
            ));
        }
        if self.event_capacity == 0 {
            diagnostics.push(crate::diag::Diagnostic::error(
                crate::diag::Code::ParamOutOfRange,
            ));
        }
        diagnostics
    }

    /// Whether the configuration is usable.
    pub fn is_valid(&self) -> bool {
        !crate::diag::has_error(&self.validate())
    }

    /// Step levels sorted ascending.
    pub fn sorted_levels(&self) -> Vec<f64> {
        let mut levels = self.step_levels.clone();
        levels.sort_by(f64::total_cmp);
        levels
    }
}

/// Convenience: interface value of a complex initial value as two entries.
pub fn complex_value(value: Complex64) -> [f64; 2] {
    [value.re, value.im]
}
