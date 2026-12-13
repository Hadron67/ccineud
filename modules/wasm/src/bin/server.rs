//! Placeholder worker WebAssembly ABI.
//!
//! The worker only boots: it exports one entry point that returns `1` once the
//! placeholder started, which is enough to prove that a second wasm instance
//! with its own memory can run next to the front end.

#![deny(unsafe_code)]

fn main() {}

/// Boots the placeholder worker instance; `1` means started.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_server_boot() -> u32 {
    ccineud_wasm::server_boot()
}
