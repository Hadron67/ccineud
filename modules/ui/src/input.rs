//! Event traits of the widget tree.
//!
//! Handlers receive the event context `C` chosen by the upper layer; the
//! crate puts no bound on it. A handler may therefore mutate application data
//! directly, and whether an action is queued or applied immediately is the
//! application's decision.
//!
//! The event vocabulary itself is [`ccineud_util::input`]; this module only
//! adds the click payload and re-exports the input event type.

pub use ccineud_util::input::InputEvent;

use ccineud_util::input::{Modifiers, PointerButton};
use ccineud_util::math::Vec2;

/// One pointer click delivered to a widget.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ClickEvent {
    /// Click position in window coordinates.
    pub position: Vec2<f32>,
    /// Button that was pressed.
    pub button: PointerButton,
    /// Modifiers held at the time of the click.
    pub modifiers: Modifiers,
}

/// Receives pointer clicks.
pub trait Click<C> {
    /// Handles a click. The event context is `ctx`.
    fn on_click(&mut self, ctx: &mut C, event: &ClickEvent);
}

/// Receives keyboard and text events.
pub trait Input<C> {
    /// Handles one input event. The event context is `ctx`.
    fn on_input(&mut self, ctx: &mut C, event: &InputEvent);
}

/// Position of a pointer event that selects the widget under the pointer.
///
/// Overlapping containers use this to choose the topmost child: movement,
/// button presses and releases, and the wheel all carry a position. An event
/// without one is delivered to every child.
pub fn pointer_position(event: &InputEvent) -> Option<Vec2<f32>> {
    match event {
        InputEvent::PointerMoved { pos }
        | InputEvent::PointerButton { pos, .. }
        | InputEvent::Wheel { pos, .. } => Some(*pos),
        InputEvent::PointerLeft | InputEvent::Key { .. } | InputEvent::Text { .. } => None,
    }
}

/// Whether `event` releases a pointer button.
///
/// A release reaches every child after the children that are not under the
/// pointer have received [`InputEvent::PointerLeft`], so a drag that ends
/// outside its widget still finishes.
pub fn is_pointer_release(event: &InputEvent) -> bool {
    matches!(event, InputEvent::PointerButton { pressed: false, .. })
}
