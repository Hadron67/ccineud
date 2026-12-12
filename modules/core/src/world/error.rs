//! Errors returned by the `Circuit` boundary.
//!
//! Only failures that cannot be checked without running the operation remain
//! here: structural checks need a compilation pass, the initial-value plan is
//! validated against that product, and a decoded state can only be compared
//! after both exist. Argument and lifecycle preconditions are programme errors
//! and panic instead (see the crate documentation).
//!
//! The boundary uses narrow error types:
//!
//! * [`CompileError`] — `load`, `finish_edits` and `compact`;
//! * [`InvalidInitialPlan`] — `reset` (and the plan branch of `CompileError`);
//! * [`RestoreError`] — `from_netlist_and_state`;
//! * [`crate::run::RunError`] — `advance`;
//! * [`crate::solve::NumericError`] and
//!   [`crate::interface::NewtonFailure`] — internal numeric/interface failures,
//!   converted into `RunError` at the step boundary;
//! * [`crate::config::ConfigError`] — `Config::validate`.
//!
//! Structural problems are [`crate::diag::Diagnostics`] (a list, not a
//! fail-fast error), because one pass reports every problem it can find and the
//! UI highlights each target handle. A failed operation never leaves a partial
//! product: the previous product, state and `topo_epoch` stay in place.

use crate::diag::Diagnostics;

/// The netlist or the initial-value plan failed the check pipeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompileError {
    /// The structural check reported at least one issue.
    InvalidNetlist(Diagnostics),
    /// The initial-value plan does not match the compiled product.
    InvalidInitialPlan(InvalidInitialPlan),
}

/// The initial-value plan cannot be applied to the compiled product.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidInitialPlan(pub Diagnostics);

/// Failure to build a circuit from saved parts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreError {
    /// The netlist failed the structural check.
    InvalidNetlist(Diagnostics),
    /// The initial-value plan does not match the compiled product.
    InvalidInitialPlan(InvalidInitialPlan),
    /// The run state does not match the compiled layout, or its scalars are
    /// not finite.
    StateMismatch,
}

impl std::fmt::Display for InvalidInitialPlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the initial-value plan has {} problem(s)", self.0.len())
    }
}

impl std::error::Error for InvalidInitialPlan {}

impl std::fmt::Display for CompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CompileError::InvalidNetlist(issues) => {
                write!(f, "the netlist has {} problem(s)", issues.len())
            }
            CompileError::InvalidInitialPlan(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for CompileError {}

impl std::fmt::Display for RestoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RestoreError::InvalidNetlist(issues) => {
                write!(f, "the netlist has {} problem(s)", issues.len())
            }
            RestoreError::InvalidInitialPlan(error) => error.fmt(f),
            RestoreError::StateMismatch => {
                f.write_str("the run state does not match the compiled layout")
            }
        }
    }
}

impl std::error::Error for RestoreError {}

impl From<InvalidInitialPlan> for CompileError {
    fn from(error: InvalidInitialPlan) -> CompileError {
        CompileError::InvalidInitialPlan(error)
    }
}

impl From<InvalidInitialPlan> for RestoreError {
    fn from(error: InvalidInitialPlan) -> RestoreError {
        RestoreError::InvalidInitialPlan(error)
    }
}
