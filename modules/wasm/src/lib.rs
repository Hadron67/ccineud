//! `ccineud-wasm`: the WebAssembly platform layer of ccineud.
//!
//! Two binaries share this crate, built from two mutually exclusive features so
//! the two products never share a dependency graph:
//!
//! - `front` (default) builds `ccineud-front`, which runs
//!   [`ccineud_client::Client`] on the page's main thread and draws it through
//!   the WebGL2 [`frontend::render`] backend;
//! - `server` builds `ccineud-server`, which runs `ccineud-main`'s `Game` in a
//!   worker and implements the platform host through the browser's file
//!   storage and `post_stream` bridge.
//!
//! The browser is the only platform: both modules exist on `wasm32` only, and
//! native builds only check that the shared implementation compiles. The
//! `#[no_mangle]` ABI wrappers live in the binaries, not here, so each worker
//! never exports the other side's hooks.

#![deny(unsafe_code)]

#[cfg(all(target_arch = "wasm32", feature = "front"))]
pub mod frontend;

#[cfg(all(target_arch = "wasm32", feature = "server"))]
pub mod server;
