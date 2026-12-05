//! `ccineud-main`: the game rules.
//!
//! The crate owns the world of every open document, translates edits into core
//! netlist operations and reports display data. It never touches the platform:
//! time, messages and storage arrive through `ccineud-lib`, content arrives
//! through the registry, and electrical truth comes from `ccineud-core`.
//!
//! ## Implementation status
//!
//! Implemented: ids and arenas, the world model, parameter and state
//! validation, layout resolution, the expression compiler/evaluator, build
//! plans, line-group recognition, the registry validator, the assembler, the
//! composition root (`Game`/`AppMode`/`ContentSource`), the workspace and
//! document lifecycle, the new-file loading job, the file index and global
//! settings, and the protocol handshake / file-command routing.
//!
//! Still to come (see `progress.md`): editing and the undo stack, the
//! simulator (clock, advance, injections, scene table, alarms), the binary save
//! codec (`Open`/`Save`), the terrain cache and the `testkit` harness.

#![forbid(unsafe_code)]
#![warn(missing_debug_implementations)]

pub mod assemble;
pub mod edit;
pub mod error;
pub mod file;
pub mod game;
pub mod id;
pub mod loading;
pub mod model;
pub mod plan;
pub mod prim;
pub mod registry;
pub mod runtime;
pub mod session;
#[cfg(feature = "testkit")]
pub mod testkit;
pub mod wire;
pub mod workspace;

pub use error::{BootError, ContentError, ContentErrorItem, ErrorCode, SaveError};
