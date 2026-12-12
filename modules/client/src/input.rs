//! Current input state and the shared input vocabulary.
//!
//! The platform-neutral event, key and button types live in
//! [`ccineud_util::input`]; this module only re-exports them and keeps the
//! state the views read: pointer position, held buttons, modifiers and whether
//! the pointer is inside the window.

pub use ccineud_util::input::{InputEvent, Key, Modifiers, PointerButton};

use ccineud_util::math::Vec2;

/// Input state accumulated from the event stream of one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct InputState {
    /// Pointer position in window coordinates; the last known position while
    /// the pointer is outside.
    pub pointer: Vec2<f32>,
    /// Keyboard modifiers currently held.
    pub modifiers: Modifiers,
    /// Held pointer buttons.
    buttons: [bool; 3],
    /// Whether the pointer is inside the window.
    pub inside: bool,
}

impl InputState {
    /// No pointer, no button and no modifier held.
    pub fn new() -> InputState {
        todo!()
    }

    /// Applies one event to the accumulated state.
    pub fn update(&mut self, event: &InputEvent) {
        todo!()
    }

    /// Whether `button` is currently held.
    pub fn is_pressed(&self, button: PointerButton) -> bool {
        todo!()
    }
}
