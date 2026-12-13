//! Leaf controls.
//!
//! Every control owns its `rect` and its visible state. Interactive controls
//! update their own visual/focus state in their handlers; business actions
//! belong to the parent's handlers. Non-interactive controls accept every
//! application context and ignore the event.

use ccineud_util::math::{Rect, Vec2};

use crate::input::{Click, ClickEvent, Input, InputEvent};
use crate::paint::Size;
use crate::widget::{
    Axis, Focus, HitTest, Layout, LayoutCtx, Measure, MeasureCtx, Render, RenderCtx,
};

/// Static text.
#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    /// Position and size assigned by the parent.
    pub rect: Rect,
    /// Text to draw.
    pub text: String,
}

/// Push button.
#[derive(Clone, Debug, PartialEq)]
pub struct Button {
    /// Position and size assigned by the parent.
    pub rect: Rect,
    /// Button caption.
    pub label: String,
    /// Whether the button accepts clicks.
    pub enabled: bool,
    /// Whether the button is currently held down.
    pub pressed: bool,
}

/// Single-line text field.
#[derive(Clone, Debug, PartialEq)]
pub struct TextInput {
    /// Position and size assigned by the parent.
    pub rect: Rect,
    /// Current contents.
    pub text: String,
    /// Byte offset of the caret.
    pub cursor: usize,
    /// Whether the field owns the keyboard focus.
    pub focused: bool,
}

/// Checkbox with a caption.
#[derive(Clone, Debug, PartialEq)]
pub struct Checkbox {
    /// Position and size assigned by the parent.
    pub rect: Rect,
    /// Caption.
    pub label: String,
    /// Whether the box is checked.
    pub checked: bool,
}

/// Drop-down selection.
///
/// While `open`, the option list takes layout space below `rect`, so it never
/// overlaps the siblings that follow it.
#[derive(Clone, Debug, PartialEq)]
pub struct Select {
    /// Position and size assigned by the parent.
    pub rect: Rect,
    /// Options in display order.
    pub options: Vec<Box<str>>,
    /// Index of the selected option.
    pub selected: usize,
    /// Whether the option list is expanded below `rect`.
    pub open: bool,
    /// Option list rectangle, computed by `layout` inside the space the open
    /// list occupies; only meaningful while `open`.
    pub popup: Rect,
}

/// Mutually exclusive list of options.
#[derive(Clone, Debug, PartialEq)]
pub struct RadioGroup {
    /// Position and size assigned by the parent.
    pub rect: Rect,
    /// Main axis of the option list.
    pub axis: Axis,
    /// Options in display order.
    pub options: Vec<Box<str>>,
    /// Index of the selected option.
    pub selected: usize,
}

/// Continuous numeric slider.
#[derive(Clone, Debug, PartialEq)]
pub struct Slider {
    /// Position and size assigned by the parent.
    pub rect: Rect,
    /// Caption.
    pub label: String,
    /// Current value.
    pub value: f32,
    /// Lower bound.
    pub min: f32,
    /// Upper bound.
    pub max: f32,
    /// Smallest accepted increment.
    pub step: f32,
    /// Whether the pointer was pressed on the track and has not been released
    /// yet.
    pub dragging: bool,
}

macro_rules! leaf_widget {
    ($($ty:ty),* $(,)?) => {
        $(
            impl Measure for $ty {
                fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
                    todo!()
                }
            }

            impl Layout for $ty {
                fn layout(&mut self, _rect: Rect, _cx: &mut LayoutCtx) {
                    todo!()
                }
            }

            impl Render for $ty {
                fn render(&self, _cx: &mut RenderCtx<'_>) {
                    todo!()
                }
            }

            impl HitTest for $ty {
                fn hit_test(&self, _pos: Vec2<f32>) -> bool {
                    todo!()
                }
            }

            impl Focus for $ty {
                fn clear_focus(&mut self) {
                    todo!()
                }

                fn is_focused(&self) -> bool {
                    todo!()
                }
            }

            impl<C> Click<C> for $ty {
                fn on_click(&mut self, _ctx: &mut C, _event: &ClickEvent) {
                    todo!()
                }
            }

            impl<C> Input<C> for $ty {
                fn on_input(&mut self, _ctx: &mut C, _event: &InputEvent) {
                    todo!()
                }
            }
        )*
    };
}

leaf_widget!(Label, Button, TextInput, Checkbox, Select, RadioGroup, Slider);
