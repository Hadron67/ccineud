//! Run layer: simulation state and the single-step kernel.
//!
//! `Circuit` drives the steps and the reference-frequency updates; this layer
//! owns the pure state and the accepted/rejected step mechanics.

pub mod scheme;
pub mod state;
pub mod stepper;

pub use scheme::Scheme;
pub use state::{
    frequency_samples, reported_frequency, validate_initial_plan, validate_initial_plan_lenient,
    weighted_frequency, FreqSample, State,
};
pub use stepper::{advance, AcceptedStep, RunError, RunWorkspace};
