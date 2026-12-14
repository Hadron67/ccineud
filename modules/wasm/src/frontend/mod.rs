//! The front-end state machine behind the `ccineud-front` exports.
//!
//! The page creates the client once, then feeds it resizes, pointer events and
//! one clock event per animation frame. Events are queued here and drained by
//! [`frame`], so a browser callback never runs the client directly; the client
//! and the renderer stay behind one global lock and the JavaScript imports never
//! call back into wasm, which rules out re-entrancy.
//!
//! Every entry point returns a status code from [`abi`]: `0` OK, `1` not
//! initialized, `2` invalid argument, `3` renderer initialization failure.

use std::sync::{Mutex, OnceLock};

use ccineud_client::gfx::Viewport;
use ccineud_client::host::{ClientEvent, ClientHost, CursorIcon};
use ccineud_client::input::InputEvent;
use ccineud_client::resources::builtin_pack;
use ccineud_client::Client;
use ccineud_util::math::Vec2;

mod abi;
mod imports;
mod render;

use crate::frontend::render::Renderer;

/// Everything one front-end instance owns.
struct Front {
    client: Client,
    renderer: Renderer,
    pending_events: Vec<ClientEvent>,
}

static FRONT: OnceLock<Mutex<Option<Front>>> = OnceLock::new();

/// Runs `f` on the live front end, if there is one and the lock is healthy.
fn with_front<R>(f: impl FnOnce(&mut Front) -> R) -> Option<R> {
    let slot = FRONT.get_or_init(|| Mutex::new(None));
    let mut guard = slot.lock().ok()?;
    guard.as_mut().map(f)
}

/// A logical size and scale the renderer can work with.
fn valid_viewport(width: f32, height: f32, scale: f32) -> bool {
    width.is_finite()
        && height.is_finite()
        && scale.is_finite()
        && width >= 0.0
        && height >= 0.0
        && scale > 0.0
}

/// Creates the client and its renderer, replacing any previous instance.
///
/// The initial size is queued as a resize event because [`Client::new`] starts
/// with a zero-sized viewport and an empty first frame would draw nothing.
pub fn init(width: f32, height: f32, scale: f32) -> u32 {
    if !valid_viewport(width, height, scale) {
        return abi::INVALID;
    }
    let mut renderer = match Renderer::new() {
        Ok(renderer) => renderer,
        Err(()) => return abi::RENDERER_FAILED,
    };
    renderer.set_cursor(CursorIcon::Default);
    let front = Front {
        client: Client::new(builtin_pack()),
        renderer,
        pending_events: vec![ClientEvent::Resized(Viewport {
            width,
            height,
            scale,
        })],
    };
    let slot = FRONT.get_or_init(|| Mutex::new(None));
    let mut guard = match slot.lock() {
        Ok(guard) => guard,
        Err(_) => return abi::INVALID,
    };
    *guard = Some(front);
    abi::OK
}

/// Queues a new logical window size and display scale.
pub fn resize(width: f32, height: f32, scale: f32) -> u32 {
    with_front(|front| {
        if !valid_viewport(width, height, scale) {
            return abi::INVALID;
        }
        front.pending_events.push(ClientEvent::Resized(Viewport {
            width,
            height,
            scale,
        }));
        abi::OK
    })
    .unwrap_or(abi::NOT_INITIALIZED)
}

/// Runs one display frame with the given wall-clock reading.
///
/// Only one clock event is kept: a frame is the only time the client reads the
/// clock, and stale readings from earlier frames carry no information.
pub fn frame(now_millis: f64) -> u32 {
    with_front(|front| {
        front
            .pending_events
            .retain(|event| !matches!(event, ClientEvent::Clock { .. }));
        front.pending_events.push(ClientEvent::Clock {
            now_millis: now_millis as u64,
        });
        let events = core::mem::take(&mut front.pending_events);
        front.client.main_loop(&mut front.renderer, events);
        abi::OK
    })
    .unwrap_or(abi::NOT_INITIALIZED)
}

/// Queues a pointer move in logical window coordinates.
pub fn pointer_move(x: f32, y: f32) -> u32 {
    with_front(|front| {
        if !x.is_finite() || !y.is_finite() {
            return abi::INVALID;
        }
        front
            .pending_events
            .push(ClientEvent::Input(InputEvent::PointerMoved {
                pos: Vec2::new(x, y),
            }));
        abi::OK
    })
    .unwrap_or(abi::NOT_INITIALIZED)
}

/// Queues a pointer button press or release.
///
/// `button` is `0` primary, `1` secondary and `2` middle; `pressed` is non-zero
/// on press; `modifiers` uses bit `1` shift, `2` control, `4` alt and `8` meta.
pub fn pointer_button(x: f32, y: f32, button: u32, pressed: u32, modifiers: u32) -> u32 {
    with_front(|front| {
        if !x.is_finite() || !y.is_finite() {
            return abi::INVALID;
        }
        let Some(button) = abi::pointer_button(button) else {
            return abi::INVALID;
        };
        front
            .pending_events
            .push(ClientEvent::Input(InputEvent::PointerButton {
                pos: Vec2::new(x, y),
                button,
                pressed: pressed != 0,
                modifiers: abi::modifiers(modifiers),
            }));
        abi::OK
    })
    .unwrap_or(abi::NOT_INITIALIZED)
}

/// Queues the pointer leaving the window.
pub fn pointer_leave() -> u32 {
    with_front(|front| {
        front
            .pending_events
            .push(ClientEvent::Input(InputEvent::PointerLeft));
        abi::OK
    })
    .unwrap_or(abi::NOT_INITIALIZED)
}

/// Queues one wheel event in logical window coordinates.
///
/// `delta_x`/`delta_y` are the DOM wheel deltas; the client turns them into a
/// zoom around the pointer. `modifiers` uses the same bits as the pointer
/// entry.
pub fn wheel(x: f32, y: f32, delta_x: f32, delta_y: f32, modifiers: u32) -> u32 {
    with_front(|front| {
        if !x.is_finite() || !y.is_finite() || !delta_x.is_finite() || !delta_y.is_finite() {
            return abi::INVALID;
        }
        front
            .pending_events
            .push(ClientEvent::Input(InputEvent::Wheel {
                pos: Vec2::new(x, y),
                delta: Vec2::new(delta_x, delta_y),
                modifiers: abi::modifiers(modifiers),
            }));
        abi::OK
    })
    .unwrap_or(abi::NOT_INITIALIZED)
}
