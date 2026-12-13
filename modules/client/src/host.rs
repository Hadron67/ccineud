//! The platform seam of the client.
//!
//! The client never reads the clock, the file system or a socket and never
//! creates a thread. The host delivers input, connection changes and decoded
//! protocol frames as [`ClientEvent`] values, and implements the drawing calls
//! of [`crate::gfx::RenderApi`].

use ccineud_util::input::InputEvent;

use ccineud_ui::TextMetrics;

use crate::gfx::{RenderApi, Viewport};

/// One host notification delivered to [`crate::Client::main_loop`].
#[derive(Debug)]
pub enum ClientEvent {
    /// The connection to main is open; the client performs the handshake.
    Connected,
    /// The connection closed; the client becomes read-only.
    Disconnected,
    /// One encoded frame arrived on the connection.
    Message {
        /// Raw frame bytes, decoded by the session layer.
        frame: Box<[u8]>,
    },
    /// A clock notification used for animations.
    Clock {
        /// Monotonic wall-clock milliseconds as read by the host.
        now_millis: u64,
    },
    /// One input event from the platform.
    Input(InputEvent),
    /// The window changed size.
    Resized(Viewport),
}

/// Cursor shape requested by the client.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum CursorIcon {
    /// The platform default.
    #[default]
    Default,
    /// A clickable control is under the pointer.
    Pointer,
    /// The view can be dragged.
    Grab,
    /// The view is being dragged.
    Grabbing,
    /// A precise placement or connection is in progress.
    Crosshair,
    /// Text can be entered.
    Text,
    /// The action is unavailable.
    NotAllowed,
}

/// Platform interface the client is compiled against.
///
/// The host decides when a frame runs; the client never asks for another one.
pub trait ClientHost: RenderApi + TextMetrics {
    /// Starts one display frame for `viewport`.
    fn begin_frame(&mut self, viewport: Viewport);

    /// Ends the display frame.
    fn end_frame(&mut self);

    /// Sends one contiguous stream of encoded frames to main.
    fn send(&mut self, frame: &[u8]);

    /// Sets the cursor shape.
    fn set_cursor(&mut self, cursor: CursorIcon);
}
