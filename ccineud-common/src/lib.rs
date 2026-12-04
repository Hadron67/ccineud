//! `ccineud-common`: the contract between `ccineud-main` and `ccineud-render`.
//!
//! The crate holds three things that share one schema:
//!
//! * [`proto`]: messages, wire-format world objects, stable error codes and the
//!   frame codec;
//! * [`registry`]: the registry data structures (element definitions, tiles,
//!   metrics, rules, symbols, map specifications, scene presets) plus the pure
//!   `mapgen` and `line_geometry` helpers both sides call;
//! * [`content`] (feature `content`): the first-version content pack that builds
//!   a registry. Only `ccineud-main` enables it.
//!
//! The crate depends only on `ccineud-util` and the standard library, is
//! platform independent and deterministic.

#![forbid(unsafe_code)]
#![warn(missing_debug_implementations)]

pub mod codec;
pub mod proto;
pub mod registry;

#[cfg(feature = "content")]
pub mod content;

/// Crate version, for the binding layer's status line.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub use codec::{Decode, Encode, Reader};
