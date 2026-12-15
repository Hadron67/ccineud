//! Leaf controls.
//!
//! Every control owns its `rect` and its visible state. Interactive controls
//! update their own visual/focus state in their handlers; business actions
//! belong to the parent's handlers. Non-interactive controls accept every event
//! context and ignore the event.

use ccineud_util::math::{Rect, Vec2};

use crate::input::{Click, ClickEvent, Input, InputEvent};
use crate::paint::{Painter, Size, Theme};
use crate::widget::{Axis, Focus, HitTest, Layout, LayoutCtx, Measure, MeasureCtx, Render};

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
    /// Whether the button is laid out and drawn; a hidden button takes no
    /// space and accepts no hits.
    pub visible: bool,
    /// Whether the button is currently held down.
    pub pressed: bool,
    /// Inner space between the caption and the button border, per axis.
    pub padding: Vec2<f32>,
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

/// Baseline of a single line of text vertically centred in `rect`.
fn baseline_y(rect: Rect, font_size: f32) -> f32 {
    rect.center().y + font_size * 0.35
}

impl Measure for Label {
    /// Size of the text at the theme font size.
    fn measure(&self, cx: &mut MeasureCtx<'_>) -> Size {
        cx.text.measure(&self.text, cx.font_size)
    }

    /// Extra height moves the centred baseline; extra width is unused.
    fn stretchable(&self, axis: Axis) -> bool {
        axis == Axis::Column
    }
}

impl Layout for Label {
    /// Stores the rectangle assigned by the parent.
    fn layout(&mut self, rect: Rect, _cx: &mut LayoutCtx) {
        self.rect = rect;
    }
}

impl<R: Painter, C: ?Sized> Render<R, C> for Label {
    /// Draws the text left-aligned on the rectangle's baseline.
    fn render(&self, theme: &Theme, renderer: &mut R, _ctx: &C) {
        let pos = Vec2::new(self.rect.min.x, baseline_y(self.rect, theme.font_size));
        renderer.text(pos, &self.text, theme.font_size, theme.text);
    }
}

impl HitTest for Label {
    /// Labels never receive pointer hits.
    fn hit_test(&self, _pos: Vec2<f32>) -> bool {
        false
    }
}

impl Focus for Label {
    /// Labels never hold focus.
    fn clear_focus(&mut self) {}

    /// Labels never hold focus.
    fn is_focused(&self) -> bool {
        false
    }
}

impl<C> Click<C> for Label {
    /// Labels ignore clicks.
    fn on_click(&mut self, _ctx: &mut C, _event: &ClickEvent) {}
}

impl<C> Input<C> for Label {
    /// Labels ignore input events.
    fn on_input(&mut self, _ctx: &mut C, _event: &InputEvent) {}
}

impl Measure for Button {
    /// Size of the caption plus the button's own padding on both axes.
    fn measure(&self, cx: &mut MeasureCtx<'_>) -> Size {
        if !self.visible {
            return Size { w: 0.0, h: 0.0 };
        }
        let text = cx.text.measure(&self.label, cx.font_size);
        Size {
            w: text.w + self.padding.x * 2.0,
            h: text.h + self.padding.y * 2.0,
        }
    }

    /// A button fills its rectangle with its background on both axes.
    fn stretchable(&self, _axis: Axis) -> bool {
        true
    }
}

impl Layout for Button {
    /// Stores the rectangle assigned by the parent.
    fn layout(&mut self, rect: Rect, _cx: &mut LayoutCtx) {
        self.rect = rect;
    }
}

impl<R: Painter, C: ?Sized> Render<R, C> for Button {
    /// Fills the button in the accent colour while pressed and centres the
    /// caption on its baseline.
    fn render(&self, theme: &Theme, renderer: &mut R, _ctx: &C) {
        if !self.visible {
            return;
        }
        let fill = if self.pressed && self.enabled {
            theme.accent
        } else {
            theme.panel
        };
        renderer.rect(self.rect, fill);
        let text = renderer.measure(&self.label, theme.font_size);
        let x = self.rect.center().x - text.w * 0.5;
        let pos = Vec2::new(x, baseline_y(self.rect, theme.font_size));
        renderer.text(pos, &self.label, theme.font_size, theme.text);
    }
}

impl HitTest for Button {
    /// Only an enabled button accepts pointer hits inside its rectangle.
    fn hit_test(&self, pos: Vec2<f32>) -> bool {
        self.visible && self.enabled && self.rect.contains(pos)
    }
}

impl Focus for Button {
    /// Buttons never hold focus.
    fn clear_focus(&mut self) {}

    /// Buttons never hold focus.
    fn is_focused(&self) -> bool {
        false
    }
}

impl<C> Click<C> for Button {
    /// Presses the button; a disabled button ignores the click.
    fn on_click(&mut self, _ctx: &mut C, _event: &ClickEvent) {
        if self.visible && self.enabled {
            self.pressed = true;
        }
    }
}

impl<C> Input<C> for Button {
    /// Releases the pressed state on pointer release or pointer leave.
    fn on_input(&mut self, _ctx: &mut C, event: &InputEvent) {
        match event {
            InputEvent::PointerButton { pressed: false, .. } | InputEvent::PointerLeft => {
                self.pressed = false;
            }
            _ => {}
        }
    }
}

macro_rules! stub_leaf_widget {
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

            impl<R: Painter, C: ?Sized> Render<R, C> for $ty {
                fn render(&self, _theme: &Theme, _renderer: &mut R, _ctx: &C) {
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

stub_leaf_widget!(TextInput, Checkbox, Select, RadioGroup, Slider);
