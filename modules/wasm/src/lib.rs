//! `ccineud-wasm`: the WebAssembly platform layer of ccineud.
//!
//! Two binaries share this crate:
//!
//! - `ccineud-front` runs [`ccineud_client::Client`] on the page's main thread
//!   and draws it through the WebGL2 [`frontend::render`] backend;
//! - `ccineud-server` is a placeholder worker binary that proves the second
//!   wasm instance architecture works.
//!
//! The browser is the only platform: [`frontend`] exists on `wasm32` only, and
//! native builds only check that the shared implementation compiles. The
//! `#[no_mangle]` ABI wrappers live in the binaries, not here, so the worker
//! never exports the front-end hooks.

#![deny(unsafe_code)]

#[cfg(target_arch = "wasm32")]
pub mod frontend;

/// The value the placeholder worker boot entry returns.
pub fn server_boot() -> u32 {
    1
}
