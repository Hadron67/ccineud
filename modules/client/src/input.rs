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
        InputState {
            pointer: Vec2::ZERO,
            modifiers: Modifiers::NONE,
            buttons: [false; 3],
            inside: false,
        }
    }

    /// Applies one event to the accumulated state.
    pub fn update(&mut self, event: &InputEvent) {
        match event {
            InputEvent::PointerMoved { pos } => {
                self.pointer = *pos;
                self.inside = true;
            }
            InputEvent::PointerButton {
                pos,
                button,
                pressed,
                modifiers,
            } => {
                self.pointer = *pos;
                self.inside = true;
                self.buttons[button_index(*button)] = *pressed;
                self.modifiers = *modifiers;
            }
            InputEvent::PointerLeft => self.inside = false,
            InputEvent::Wheel { pos, modifiers, .. } => {
                self.pointer = *pos;
                self.inside = true;
                self.modifiers = *modifiers;
            }
            InputEvent::Key { modifiers, .. } => self.modifiers = *modifiers,
            InputEvent::Text { .. } => {}
        }
    }

    /// Whether `button` is currently held.
    pub fn is_pressed(&self, button: PointerButton) -> bool {
        self.buttons[button_index(button)]
    }
}

/// Slot of one pointer button in `InputState::buttons`.
fn button_index(button: PointerButton) -> usize {
    match button {
        PointerButton::Primary => 0,
        PointerButton::Secondary => 1,
        PointerButton::Middle => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::{InputEvent, InputState, Modifiers, PointerButton};
    use ccineud_util::math::Vec2;

    const SHIFT: Modifiers = Modifiers {
        shift: true,
        ctrl: false,
        alt: false,
        meta: false,
    };

    #[test]
    fn a_new_state_holds_nothing() {
        let state = InputState::new();
        assert_eq!(state.pointer, Vec2::ZERO);
        assert_eq!(state.modifiers, Modifiers::NONE);
        assert!(!state.inside);
        assert!(!state.is_pressed(PointerButton::Primary));
        assert!(!state.is_pressed(PointerButton::Secondary));
        assert!(!state.is_pressed(PointerButton::Middle));
    }

    #[test]
    fn pointer_motion_enters_the_window() {
        let mut state = InputState::new();
        state.update(&InputEvent::PointerMoved {
            pos: Vec2::new(12.0, 34.0),
        });
        assert_eq!(state.pointer, Vec2::new(12.0, 34.0));
        assert!(state.inside);
    }

    #[test]
    fn buttons_are_tracked_per_variant() {
        let mut state = InputState::new();
        for button in [
            PointerButton::Primary,
            PointerButton::Secondary,
            PointerButton::Middle,
        ] {
            state.update(&InputEvent::PointerButton {
                pos: Vec2::new(1.0, 2.0),
                button,
                pressed: true,
                modifiers: Modifiers::NONE,
            });
            assert!(state.is_pressed(button));
        }
        state.update(&InputEvent::PointerButton {
            pos: Vec2::new(1.0, 2.0),
            button: PointerButton::Secondary,
            pressed: false,
            modifiers: Modifiers::NONE,
        });
        assert!(!state.is_pressed(PointerButton::Secondary));
        assert!(state.is_pressed(PointerButton::Primary));
        assert!(state.is_pressed(PointerButton::Middle));
    }

    #[test]
    fn leaving_keeps_the_last_position() {
        let mut state = InputState::new();
        state.update(&InputEvent::PointerMoved {
            pos: Vec2::new(5.0, 6.0),
        });
        state.update(&InputEvent::PointerLeft);
        assert!(!state.inside);
        assert_eq!(state.pointer, Vec2::new(5.0, 6.0));
    }

    #[test]
    fn modifiers_follow_pointer_and_key_events() {
        let mut state = InputState::new();
        state.update(&InputEvent::Wheel {
            pos: Vec2::new(3.0, 4.0),
            delta: Vec2::new(0.0, 1.0),
            modifiers: SHIFT,
        });
        assert_eq!(state.modifiers, SHIFT);
        assert!(state.inside);

        state.update(&InputEvent::Key {
            key: super::Key::Escape,
            pressed: true,
            modifiers: Modifiers::NONE,
            repeat: false,
        });
        assert_eq!(state.modifiers, Modifiers::NONE);
    }
}
