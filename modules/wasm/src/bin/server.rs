//! Worker WebAssembly ABI of the ccineud server.
//!
//! Every export forwards to [`ccineud_wasm::server`] and returns a status code:
//! `0` OK, `1` not started, `2` invalid argument, `3` startup failure. The
//! entry points exist on `wasm32` only; the native `main` is a placeholder.

#![deny(unsafe_code)]

fn main() {}

/// Reserves the behavior-pack staging buffer and returns its memory pointer.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_server_content_reserve(len: u32) -> u32 {
    ccineud_wasm::server::content_reserve(len)
}

/// Creates the game from the staged behavior-pack archive.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_server_start() -> u32 {
    ccineud_wasm::server::start()
}

/// Feeds the pending events and the current clock reading to the game loop.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_server_tick(now_millis: f64) -> u32 {
    ccineud_wasm::server::tick(now_millis)
}

/// Reports that a connection opened.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_server_connect(connection: u32) -> u32 {
    ccineud_wasm::server::connect(connection)
}

/// Reports that a connection closed.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_server_disconnect(connection: u32) -> u32 {
    ccineud_wasm::server::disconnect(connection)
}

/// Reserves the shared input buffer and returns its wasm memory pointer.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_server_input_reserve(len: u32) -> u32 {
    ccineud_wasm::server::input_reserve(len)
}

/// Turns the first `len` bytes of the buffer into an inbound message.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_server_input_message(connection: u32, len: u32) -> u32 {
    ccineud_wasm::server::input_message(connection, len)
}

/// Completes one file read.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_server_file_read(request: u64, status: u32, len: u32) -> u32 {
    ccineud_wasm::server::file_read(request, status, len)
}

/// Completes one file write.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_server_file_written(request: u64, status: u32) -> u32 {
    ccineud_wasm::server::file_written(request, status)
}

/// Completes one directory listing.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_server_files_listed(request: u64, status: u32, len: u32) -> u32 {
    ccineud_wasm::server::files_listed(request, status, len)
}

/// Completes one file existence query.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_server_file_exists(request: u64, status: u32, exists: u32) -> u32 {
    ccineud_wasm::server::file_exists(request, status, exists)
}
