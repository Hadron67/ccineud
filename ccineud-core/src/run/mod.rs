//! Run layer: simulation state, step-size control and the single-step kernel.
//!
//! Events, reference-frequency updates and `advance`/`step` are driven by the
//! `World` (they need to edit the netlist), while this layer owns the pure
//! state and the accepted/rejected step mechanics.

pub mod controller;
pub mod scheme;
pub mod state;
pub mod stepper;

pub use controller::Controller;
pub use scheme::Scheme;
pub use state::{
    frequency_samples, reported_frequency, validate_initial_plan, validate_initial_plan_lenient,
    weighted_frequency, FreqSample, State,
};
pub use stepper::{tick, AcceptedStep, RunWorkspace};
