//! Platform-neutral keyboard and pointer vocabulary shared by the client and
//! its widget crate.
//!
//! The platform layer translates its own events into [`InputEvent`] values; no
//! crate below it knows about a windowing toolkit. Positions are logical
//! pixels in the window, with the origin at the top-left corner and `y` growing
//! downwards.

use crate::math::Vec2;

/// Keyboard modifiers held while an event was produced.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    /// Shift is held.
    pub shift: bool,
    /// Control is held.
    pub ctrl: bool,
    /// Alt is held.
    pub alt: bool,
    /// The platform's command/super key is held.
    pub meta: bool,
}

impl Modifiers {
    /// No modifier held.
    pub const NONE: Modifiers = Modifiers {
        shift: false,
        ctrl: false,
        alt: false,
        meta: false,
    };
}

/// One mouse button.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum PointerButton {
    /// Left button.
    Primary,
    /// Right button.
    Secondary,
    /// Middle button.
    Middle,
}

/// One keyboard key.
///
/// Only keys the client can act on are named; printable text arrives through
/// [`InputEvent::Text`] instead of a per-character key variant.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// Escape.
    Escape,
    /// Enter/return.
    Enter,
    /// Tab.
    Tab,
    /// Backspace.
    Backspace,
    /// Delete.
    Delete,
    /// Space.
    Space,
    /// Left arrow.
    Left,
    /// Right arrow.
    Right,
    /// Up arrow.
    Up,
    /// Down arrow.
    Down,
    /// Home.
    Home,
    /// End.
    End,
    /// Page up.
    PageUp,
    /// Page down.
    PageDown,
}

/// One input event produced by the platform layer.
#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    /// The pointer moved to a new window position.
    PointerMoved {
        /// Window position in logical pixels.
        pos: Vec2<f32>,
    },
    /// A pointer button was pressed or released.
    PointerButton {
        /// Window position in logical pixels.
        pos: Vec2<f32>,
        /// Button that changed.
        button: PointerButton,
        /// `true` on press, `false` on release.
        pressed: bool,
        /// Modifiers held at the time of the event.
        modifiers: Modifiers,
    },
    /// The pointer left the window.
    PointerLeft,
    /// The wheel moved by `delta` logical pixels.
    Wheel {
        /// Window position in logical pixels.
        pos: Vec2<f32>,
        /// Scroll amount; positive `y` scrolls up.
        delta: Vec2<f32>,
        /// Modifiers held at the time of the event.
        modifiers: Modifiers,
    },
    /// A keyboard key was pressed or released.
    Key {
        /// Key that changed.
        key: Key,
        /// `true` on press, `false` on release.
        pressed: bool,
        /// Modifiers held at the time of the event.
        modifiers: Modifiers,
        /// Whether this press is an auto-repeat.
        repeat: bool,
    },
    /// Text was committed by the input method or keyboard.
    Text {
        /// Committed text; may contain several characters.
        text: Box<str>,
    },
}
