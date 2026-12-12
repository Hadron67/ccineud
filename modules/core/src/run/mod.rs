//! Run layer: simulation state and the single-step kernel.
//!
//! `Circuit` drives the steps and the reference-frequency updates; this layer
//! owns the pure state and the single-attempt step kernel.
//!
//! The layer stores only what is needed to continue the integration: the two
//! channel solutions, the interface unknowns, the reference phase/frequency and
//! the countdown to the next frequency update. Absolute time, the step size, the
//! scheme and counters are owned by the caller. A step either commits all of its
//! writes or leaves the previous state untouched; there is no partial state on
//! the failure path.

pub mod scheme;
pub mod state;
pub mod stepper;

pub use scheme::Scheme;
pub use state::{
    frequency_samples, reported_frequency, validate_initial_plan, validate_initial_plan_lenient,
    weighted_frequency, FreqSample, State,
};
pub use stepper::{advance, RunError, RunWorkspace};
