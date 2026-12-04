//! `ccineud-lib`: the platform layer between the game crates and the host.
//!
//! This implementation covers the **main side** of the library, which is what
//! `ccineud-main` needs: a tick loop (`MainLoop` / `MainCtx` / `MainHandler`),
//! an opaque message transport (`Message` / `Outbox`) and asynchronous
//! key/value storage (`Storage` / `StorageEvent`).
//!
//! The render-side services of the architecture document (window, GPU, text,
//! input, audio) are not part of this pass; they are only needed by
//! `ccineud-render`, which is outside the current implementation scope. The
//! `headless` feature provides the recording empty backend the integration-test
//! harness drives (virtual clock, in-memory storage, fault injection and
//! completion-order tracing).

#![forbid(unsafe_code)]
#![warn(missing_debug_implementations)]

pub mod error;
pub mod message;
pub mod runtime;
pub mod storage;

#[cfg(feature = "headless")]
pub mod headless;

pub use error::{MainError, StorageError};
pub use message::{Message, Outbox};
pub use runtime::main::{Flow, MainConfig, MainCtx, MainHandle, MainHandler, MainLoop};
pub use storage::{EntryInfo, OpId, Storage, StorageEvent, StorageOpKind};

/// Crate version.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
