//! Main-thread WebAssembly ABI of the ccineud client.
//!
//! Every export forwards to [`ccineud_wasm::frontend`] and returns a status
//! code: `0` OK, `1` not initialized, `2` invalid argument, `3` renderer
//! initialization failure. The entry points exist on `wasm32` only; the
//! native `main` is a placeholder.

#![deny(unsafe_code)]

fn main() {}

/// Initializes the client and its WebGL2 renderer.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_init(width: f32, height: f32, scale: f32) -> u32 {
    ccineud_wasm::frontend::init(width, height, scale)
}

/// Reserves the resource-pack staging buffer and returns its memory pointer.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_resource_reserve(len: u32) -> u32 {
    ccineud_wasm::frontend::resource_reserve(len)
}

/// Replaces the active resource pack with the staged archive.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_resource_replace() -> u32 {
    ccineud_wasm::frontend::resource_replace()
}

/// Replaces the logical window size and display scale.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_resize(width: f32, height: f32, scale: f32) -> u32 {
    ccineud_wasm::frontend::resize(width, height, scale)
}

/// Runs one display frame with the given clock reading.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_frame(now_millis: f64) -> u32 {
    ccineud_wasm::frontend::frame(now_millis)
}

/// Delivers a pointer move.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_pointer_move(x: f32, y: f32) -> u32 {
    ccineud_wasm::frontend::pointer_move(x, y)
}

/// Delivers a pointer button press or release.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_pointer_button(
    x: f32,
    y: f32,
    button: u32,
    pressed: u32,
    modifiers: u32,
) -> u32 {
    ccineud_wasm::frontend::pointer_button(x, y, button, pressed, modifiers)
}

/// Delivers the pointer leaving the window.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_pointer_leave() -> u32 {
    ccineud_wasm::frontend::pointer_leave()
}

/// Delivers one wheel event with its DOM deltas.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_wheel(x: f32, y: f32, delta_x: f32, delta_y: f32, modifiers: u32) -> u32 {
    ccineud_wasm::frontend::wheel(x, y, delta_x, delta_y, modifiers)
}

/// Reports that the worker connection opened.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_worker_connected() -> u32 {
    ccineud_wasm::frontend::worker_connected()
}

/// Reports that the worker connection closed.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_worker_disconnected() -> u32 {
    ccineud_wasm::frontend::worker_disconnected()
}

/// Reserves the shared input buffer and returns its wasm memory pointer.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_input_reserve(len: u32) -> u32 {
    ccineud_wasm::frontend::input_reserve(len)
}

/// Turns the reserved bytes into one inbound message.
#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn ccineud_input_message(len: u32) -> u32 {
    ccineud_wasm::frontend::input_message(len)
}
