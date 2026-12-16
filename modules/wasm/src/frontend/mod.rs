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

use ccineud_client::gfx::{Mat4, Primitive, RenderApi, TextRun, Viewport};
use ccineud_client::host::{ClientEvent, ClientHost, CursorIcon};
use ccineud_client::input::InputEvent;
use ccineud_client::Client;
use ccineud_ui::paint::{Size, TextMetrics};
use ccineud_util::math::{Rect, Rgba, Vec2};

mod abi;
mod imports;
mod render;

use crate::frontend::render::Renderer;

/// Client host wrapper: drawing is delegated to the renderer and outbound
/// protocol bytes go to the page through the `post_stream` import.
struct FrontHost {
    renderer: Renderer,
}

impl FrontHost {
    /// Wraps one WebGL renderer.
    fn new(renderer: Renderer) -> FrontHost {
        FrontHost { renderer }
    }
}

impl RenderApi for FrontHost {
    fn clear(&mut self, color: Rgba) {
        self.renderer.clear(color);
    }

    fn set_transform(&mut self, transform: &Mat4) {
        self.renderer.set_transform(transform);
    }

    fn set_depth_test(&mut self, enabled: bool) {
        self.renderer.set_depth_test(enabled);
    }

    fn set_depth_write(&mut self, enabled: bool) {
        self.renderer.set_depth_write(enabled);
    }

    fn set_scissor(&mut self, rect: Option<Rect>) {
        self.renderer.set_scissor(rect);
    }

    fn draw(&mut self, primitive: Primitive, vertices: &[ccineud_client::gfx::Vertex]) {
        self.renderer.draw(primitive, vertices);
    }

    fn draw_text(&mut self, text: &TextRun<'_>) {
        self.renderer.draw_text(text);
    }
}

impl TextMetrics for FrontHost {
    fn measure(&self, text: &str, size: f32) -> Size {
        self.renderer.measure(text, size)
    }
}

impl ClientHost for FrontHost {
    fn begin_frame(&mut self, viewport: Viewport) {
        self.renderer.begin_frame(viewport);
    }

    fn end_frame(&mut self) {
        self.renderer.end_frame();
    }

    fn send(&mut self, frame: &[u8]) {
        imports::post_stream(frame);
    }

    fn set_cursor(&mut self, cursor: CursorIcon) {
        self.renderer.set_cursor(cursor);
    }
}

/// Everything one front-end instance owns.
struct Front {
    client: Client,
    host: FrontHost,
    /// Shared input buffer between `input_reserve` and `input_message`.
    input: Vec<u8>,
    pending_events: Vec<ClientEvent>,
}

static FRONT: OnceLock<Mutex<Option<Front>>> = OnceLock::new();

/// Staging buffer for the resource-pack archive supplied by the page.
static RESOURCE_STAGING: OnceLock<Mutex<Vec<u8>>> = OnceLock::new();

/// Reserves the resource staging buffer and returns its wasm memory pointer.
pub fn resource_reserve(len: u32) -> u32 {
    let slot = RESOURCE_STAGING.get_or_init(|| Mutex::new(Vec::new()));
    let mut guard = match slot.lock() {
        Ok(guard) => guard,
        Err(_) => return 0,
    };
    let len = len as usize;
    guard.clear();
    guard.resize(len, 0);
    if len == 0 {
        return 0;
    }
    guard.as_mut_ptr() as usize as u32
}

fn take_staged_resource() -> Option<Box<[u8]>> {
    let slot = RESOURCE_STAGING.get_or_init(|| Mutex::new(Vec::new()));
    let mut guard = slot.lock().ok()?;
    if guard.is_empty() {
        return None;
    }
    Some(core::mem::take(&mut *guard).into_boxed_slice())
}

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
    let renderer = match Renderer::new() {
        Ok(renderer) => renderer,
        Err(()) => return abi::RENDERER_FAILED,
    };
    let Some(resources) = take_staged_resource() else {
        return abi::RESOURCE_FAILED;
    };
    let client = match Client::from_archive(&resources) {
        Ok(client) => client,
        Err(_) => return abi::RESOURCE_FAILED,
    };
    let mut host = FrontHost::new(renderer);
    host.set_cursor(CursorIcon::Default);
    let front = Front {
        client,
        host,
        input: Vec::new(),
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

/// Replaces the resource pack with the staged archive bytes.
pub fn resource_replace() -> u32 {
    let Some(bytes) = take_staged_resource() else {
        return abi::RESOURCE_FAILED;
    };
    with_front(
        |front| match front.client.replace_resource_archive(&bytes) {
            Ok(()) => abi::OK,
            Err(_) => abi::RESOURCE_FAILED,
        },
    )
    .unwrap_or(abi::NOT_INITIALIZED)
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
        front.client.main_loop(&mut front.host, events);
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

/// Queues the connection-opened event for the next frame.
pub fn worker_connected() -> u32 {
    with_front(|front| {
        front.pending_events.push(ClientEvent::Connected);
        abi::OK
    })
    .unwrap_or(abi::NOT_INITIALIZED)
}

/// Queues the connection-closed event for the next frame.
pub fn worker_disconnected() -> u32 {
    with_front(|front| {
        front.pending_events.push(ClientEvent::Disconnected);
        abi::OK
    })
    .unwrap_or(abi::NOT_INITIALIZED)
}

/// Resizes the shared input buffer and returns its wasm memory pointer.
///
/// `0` means failure; `len == 0` is a valid request the page skips instead.
pub fn input_reserve(len: u32) -> u32 {
    with_front(|front| {
        let len = len as usize;
        front.input.clear();
        front.input.resize(len, 0);
        let ptr = front.input.as_mut_ptr();
        if len > 0 && ptr.is_null() {
            return 0;
        }
        ptr as usize as u32
    })
    .unwrap_or(0)
}

/// Copies the first `len` input bytes into one message event.
pub fn input_message(len: u32) -> u32 {
    with_front(|front| {
        let len = len as usize;
        if len > front.input.len() {
            return abi::INVALID;
        }
        let frame = front.input[..len].to_vec().into_boxed_slice();
        front.pending_events.push(ClientEvent::Message { frame });
        abi::OK
    })
    .unwrap_or(abi::NOT_INITIALIZED)
}
