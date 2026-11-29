//! Thin public API layer.
//!
//! `ccineud-core` is consumed by the wasm binding crate; this module is the
//! curated surface it re-exports: the `World` and its reports, the netlist
//! construction types, the configuration, diagnostics, ids, layout and
//! snapshot. It adds no behaviour of its own — every entry point lives on
//! `World` or the data types.
//!
//! The binding layer is expected to do only parameter decoding, `Result`
//! splitting into return value plus diagnostics, and borrow-to-copy at the
//! wasm boundary.

pub use crate::compile::Layout;
pub use crate::config::{Config, HMode, InitTarget, InitialPlan, InitialValue, Segment};
pub use crate::diag::{Code, Diagnostic, Diagnostics, Severity};
pub use crate::ids::{ElementId, ElementTerminal, NodeId};
pub use crate::model::{
    Channel, Coefficients, Element, ElementData, ElementOp, ElementPlan, ElementSpec, Generator,
    Lcc, MeasureSpec, Netlist, Node, Remap, SourceColumn, SourceForm, TerminalSpec, Vsc, Waveform,
};
pub use crate::scheme::Scheme;
pub use crate::snapshot::{Snapshot, SnapshotMeta};
pub use crate::world::{
    DirtyLevel, EditReport, Event, ModelInfo, StateBlob, StateInfo, StepReport, World,
};

/// Crate version, for the binding layer's status line.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
