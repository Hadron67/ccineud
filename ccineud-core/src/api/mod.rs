//! Thin public API layer.
//!
//! `ccineud-core` is consumed as a Rust crate by the platform-independent game
//! logic (`ccineud-main`) on every target, including web (where the whole Rust
//! tree compiles to wasm). This module is the curated surface it re-exports:
//! the `Circuit` and its reports, the netlist construction types, the
//! configuration, diagnostics, ids, layout and run state. It adds no behaviour
//! of its own — every entry point lives on `Circuit` or the data types.
//!
//! The consumer is expected to do only parameter decoding, `Result` splitting
//! into return value plus diagnostics, and borrow-to-copy where a frame buffer
//! crosses the rendering boundary.

pub use crate::compile::{InitChannels, Layout};
pub use crate::config::{Config, HMode, InitTarget, InitialPlan, InitialValue, Segment};
pub use crate::diag::{Code, Diagnostic, Diagnostics, Severity};
pub use crate::ids::{ElementId, ElementTerminal, NodeId};
pub use crate::model::{
    Channel, Coefficients, Element, ElementData, ElementOp, ElementPlan, ElementSpec, Generator,
    Lcc, MeasureSpec, Netlist, Node, Remap, SourceColumn, SourceForm, TerminalSpec, Vsc, Waveform,
};
pub use crate::run::{FreqSample, State};
pub use crate::scheme::Scheme;
pub use crate::world::{DirtyLevel, EditReport, ModelInfo, StateInfo, StepReport, Circuit};
pub use ccineud_util::io::{Decode, Encode, Error as CodecError};

/// Crate version, for the binding layer's status line.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
