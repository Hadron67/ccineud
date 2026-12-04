//! `ccineud-main`: the game rules.
//!
//! The crate owns the world of every open document, translates edits into core
//! netlist operations and reports display data. It never touches the platform:
//! time, messages and storage arrive through `ccineud-lib`, content arrives
//! through the registry, and electrical truth comes from `ccineud-core`.
//!
//! ## Implementation status
//!
//! This pass builds the foundation: ids and arenas, the world model, parameter
//! and state validation, layout resolution, the expression compiler/evaluator,
//! build plans, line-group recognition, the registry validator and the
//! assembler. The document lifecycle (`Game`/`Workspace`/`GameSession`), the
//! simulator, editing, the file store and the message runtime are the next
//! milestone; see `progress.md`.

#![forbid(unsafe_code)]
#![warn(missing_debug_implementations)]

pub mod assemble;
pub mod error;
pub mod id;
pub mod model;
pub mod plan;
pub mod prim;
pub mod registry;

pub use error::{BootError, ContentErrorItem, ErrorCode, SaveError};
