//! Leaf controls.
//!
//! Every control owns its `rect` and its visible state. Interactive controls
//! update their own visual/focus state in their handlers; business actions
//! belong to the parent's handlers. Non-interactive controls accept every event
//! context and ignore the event.

use ccineud_util::input::PointerButton;
use ccineud_util::math::{Rect, Rgba, Vec2};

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

/// On/off switch.
///
/// The switch toggles on click and keeps the new value until the parent
/// replaces it. `changed` records that the user toggled it since the parent
/// last looked; the parent clears it after reading the value.
#[derive(Clone, Debug, PartialEq)]
pub struct Switch {
    /// Position and size assigned by the parent.
    pub rect: Rect,
    /// Current state.
    pub value: bool,
    /// Whether the switch accepts clicks.
    pub enabled: bool,
    /// Whether a click has toggled the value since the parent last read it.
    pub changed: bool,
}

/// Horizontal seek bar with an `f64` value.
///
/// Pressing the track and dragging move the value immediately. `commit` is
/// filled once, when the pointer is released, so a parent can send one edit
/// per completed drag without seeing every intermediate position.
#[derive(Clone, Debug, PartialEq)]
pub struct SeekBar {
    /// Position and size assigned by the parent.
    pub rect: Rect,
    /// Current value, including the local position while dragging.
    pub value: f64,
    /// Lower bound.
    pub min: f64,
    /// Upper bound.
    pub max: f64,
    /// Distance between selectable values; zero disables snapping.
    pub step: f64,
    /// Whether the bar accepts pointer input.
    pub enabled: bool,
    /// Whether the primary button is held after a press on the bar.
    pub dragging: bool,
    /// Value produced by the latest completed drag, until the parent takes it.
    pub commit: Option<f64>,
}

/// Baseline of a single line of text vertically centred in `rect`.
fn baseline_y(rect: Rect, font_size: f32) -> f32 {
    rect.center().y + font_size * 0.35
}

const SWITCH_WIDTH: f32 = 42.0;
const SWITCH_HEIGHT: f32 = 24.0;
const SWITCH_KNOB_PADDING: f32 = 2.0;
const SEEK_BAR_MIN_WIDTH: f32 = 120.0;
const SEEK_BAR_HEIGHT: f32 = 20.0;
const SEEK_BAR_TRACK_HEIGHT: f32 = 4.0;
const SEEK_BAR_KNOB_RADIUS: f32 = 7.0;
const TRACK_OFF: Rgba = Rgba {
    r: 74,
    g: 78,
    b: 86,
    a: 255,
};

/// Dims a colour when its control is disabled.
fn control_color(color: Rgba, enabled: bool) -> Rgba {
    if enabled {
        color
    } else {
        Rgba { a: 110, ..color }
    }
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

impl Measure for Switch {
    /// Switches have a fixed size sized for the pill and its knob.
    fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
        Size {
            w: SWITCH_WIDTH,
            h: SWITCH_HEIGHT,
        }
    }

    /// A switch keeps its fixed size.
    fn stretchable(&self, _axis: Axis) -> bool {
        false
    }
}

impl Layout for Switch {
    /// Stores the rectangle assigned by the parent.
    fn layout(&mut self, rect: Rect, _cx: &mut LayoutCtx) {
        self.rect = rect;
    }
}

impl<R: Painter, C: ?Sized> Render<R, C> for Switch {
    /// Draws a pill-shaped track and a round knob at the active end.
    fn render(&self, theme: &Theme, renderer: &mut R, _ctx: &C) {
        let track = if self.value { theme.accent } else { TRACK_OFF };
        let radius = (self.rect.max.y - self.rect.min.y) * 0.5;
        renderer.round_rect(self.rect, radius, control_color(track, self.enabled));
        let knob = radius - SWITCH_KNOB_PADDING;
        let center = if self.value {
            Vec2::new(self.rect.max.x - radius, self.rect.center().y)
        } else {
            Vec2::new(self.rect.min.x + radius, self.rect.center().y)
        };
        let knob_color = if self.enabled {
            Rgba {
                r: 250,
                g: 250,
                b: 250,
                a: 255,
            }
        } else {
            control_color(theme.text, false)
        };
        renderer.circle(center, knob, knob_color);
    }
}

impl HitTest for Switch {
    /// Only an enabled switch accepts pointer hits inside its rectangle.
    fn hit_test(&self, pos: Vec2<f32>) -> bool {
        self.enabled && self.rect.contains(pos)
    }
}

impl Focus for Switch {
    /// Switches never hold keyboard focus.
    fn clear_focus(&mut self) {}

    /// Switches never hold keyboard focus.
    fn is_focused(&self) -> bool {
        false
    }
}

impl<C> Click<C> for Switch {
    /// Toggles the switch and records the change for its parent.
    fn on_click(&mut self, _ctx: &mut C, event: &ClickEvent) {
        if self.hit_test(event.position) {
            self.value = !self.value;
            self.changed = true;
        }
    }
}

impl<C> Input<C> for Switch {
    /// Switches react to clicks only.
    fn on_input(&mut self, _ctx: &mut C, _event: &InputEvent) {}
}

impl Measure for SeekBar {
    /// The bar has a minimum width and a fixed height.
    fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
        Size {
            w: SEEK_BAR_MIN_WIDTH,
            h: SEEK_BAR_HEIGHT,
        }
    }

    /// The bar fills the width of its parent.
    fn stretchable(&self, axis: Axis) -> bool {
        axis == Axis::Row
    }
}

impl Layout for SeekBar {
    /// Stores the rectangle assigned by the parent.
    fn layout(&mut self, rect: Rect, _cx: &mut LayoutCtx) {
        self.rect = rect;
    }
}

impl SeekBar {
    /// Fraction of the range at which the current value sits, clamped for
    /// drawing; a bar without a usable range sits at the start.
    fn ratio(&self) -> f32 {
        if self.value.is_finite()
            && self.min.is_finite()
            && self.max.is_finite()
            && self.max > self.min
        {
            (((self.value - self.min) / (self.max - self.min)).clamp(0.0, 1.0)) as f32
        } else {
            0.0
        }
    }

    /// Moves the value to the position under `x`, snapping to `step` when it is
    /// positive and finite.
    fn set_from_x(&mut self, x: f32) {
        if !(self.min.is_finite() && self.max.is_finite() && self.max > self.min) {
            return;
        }
        let width = self.rect.max.x - self.rect.min.x;
        if width <= 0.0 {
            return;
        }
        let ratio = ((x - self.rect.min.x) / width).clamp(0.0, 1.0);
        let raw = self.min + f64::from(ratio) * (self.max - self.min);
        let value = if self.step.is_finite() && self.step > 0.0 {
            self.min + ((raw - self.min) / self.step).round() * self.step
        } else {
            raw
        };
        self.value = value.clamp(self.min, self.max);
    }
}

impl<R: Painter, C: ?Sized> Render<R, C> for SeekBar {
    /// Draws the track, the filled portion and the round knob.
    fn render(&self, theme: &Theme, renderer: &mut R, _ctx: &C) {
        let track = Rect::from_corners(
            Vec2::new(
                self.rect.min.x,
                self.rect.center().y - SEEK_BAR_TRACK_HEIGHT * 0.5,
            ),
            Vec2::new(
                self.rect.max.x,
                self.rect.center().y + SEEK_BAR_TRACK_HEIGHT * 0.5,
            ),
        );
        renderer.round_rect(
            track,
            SEEK_BAR_TRACK_HEIGHT * 0.5,
            control_color(TRACK_OFF, self.enabled),
        );
        let ratio = self.ratio();
        if ratio > 0.0 {
            let filled = Rect::from_corners(
                track.min,
                Vec2::new(
                    track.min.x + (track.max.x - track.min.x) * ratio,
                    track.max.y,
                ),
            );
            renderer.round_rect(
                filled,
                SEEK_BAR_TRACK_HEIGHT * 0.5,
                control_color(theme.accent, self.enabled),
            );
        }
        let center = Vec2::new(
            self.rect.min.x + (self.rect.max.x - self.rect.min.x) * ratio,
            self.rect.center().y,
        );
        let knob = if self.enabled {
            theme.accent
        } else {
            TRACK_OFF
        };
        renderer.circle(
            center,
            SEEK_BAR_KNOB_RADIUS,
            control_color(knob, self.enabled),
        );
    }
}

impl HitTest for SeekBar {
    /// An enabled seek bar accepts hits anywhere in its rectangle.
    fn hit_test(&self, pos: Vec2<f32>) -> bool {
        self.enabled && self.rect.contains(pos)
    }
}

impl Focus for SeekBar {
    /// Seek bars never hold keyboard focus.
    fn clear_focus(&mut self) {}

    /// Seek bars never hold keyboard focus.
    fn is_focused(&self) -> bool {
        false
    }
}

impl<C> Click<C> for SeekBar {
    /// Pressing the bar is handled as pointer input so a drag can continue.
    fn on_click(&mut self, _ctx: &mut C, _event: &ClickEvent) {}
}

impl<C> Input<C> for SeekBar {
    /// Tracks the primary button from press to release and publishes one
    /// committed value when the drag ends.
    fn on_input(&mut self, _ctx: &mut C, event: &InputEvent) {
        match event {
            InputEvent::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                ..
            } if self.enabled && !self.dragging && self.rect.contains(*pos) => {
                self.dragging = true;
                self.commit = None;
                self.set_from_x(pos.x);
            }
            InputEvent::PointerMoved { pos } if self.dragging => {
                self.set_from_x(pos.x);
            }
            InputEvent::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                ..
            } if self.dragging => {
                self.set_from_x(pos.x);
                self.dragging = false;
                self.commit = Some(self.value);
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

#[cfg(test)]
mod tests {
    use ccineud_util::input::Modifiers;

    use crate::paint::{Painter, TextMetrics, Theme};
    use crate::widget::Render;

    use super::*;

    #[derive(Default)]
    struct ShapePainter {
        round_rects: usize,
        circles: usize,
    }

    impl TextMetrics for ShapePainter {
        fn measure(&self, _text: &str, _size: f32) -> Size {
            Size { w: 0.0, h: 0.0 }
        }
    }

    impl Painter for ShapePainter {
        fn rect(&mut self, _rect: Rect, _color: Rgba) {}

        fn round_rect(&mut self, _rect: Rect, _radius: f32, _color: Rgba) {
            self.round_rects += 1;
        }

        fn circle(&mut self, _center: Vec2<f32>, _radius: f32, _color: Rgba) {
            self.circles += 1;
        }

        fn line(&mut self, _from: Vec2<f32>, _to: Vec2<f32>, _width: f32, _color: Rgba) {}

        fn text(&mut self, _pos: Vec2<f32>, _text: &str, _size: f32, _color: Rgba) {}
    }

    fn rect() -> Rect {
        Rect::from_corners(Vec2::new(10.0, 20.0), Vec2::new(110.0, 40.0))
    }

    fn click_at(x: f32) -> ClickEvent {
        ClickEvent {
            position: Vec2::new(x, 30.0),
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        }
    }

    fn pointer_at(x: f32, pressed: bool) -> InputEvent {
        InputEvent::PointerButton {
            pos: Vec2::new(x, 30.0),
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    fn new_switch() -> Switch {
        Switch {
            rect: rect(),
            value: false,
            enabled: true,
            changed: false,
        }
    }

    fn new_seek_bar() -> SeekBar {
        SeekBar {
            rect: rect(),
            value: 0.0,
            min: 0.0,
            max: 10.0,
            step: 1.0,
            enabled: true,
            dragging: false,
            commit: None,
        }
    }

    #[test]
    fn a_switch_toggles_once_per_click_and_ignores_disabled_clicks() {
        let mut switch = new_switch();
        switch.on_click(&mut (), &click_at(20.0));
        assert!(switch.value);
        assert!(switch.changed);
        switch.changed = false;

        switch.on_click(&mut (), &click_at(20.0));
        assert!(!switch.value);
        assert!(switch.changed);

        let mut disabled = new_switch();
        disabled.enabled = false;
        disabled.changed = false;
        disabled.on_click(&mut (), &click_at(20.0));
        assert!(!disabled.value);
        assert!(!disabled.changed);
    }

    #[test]
    fn a_seek_bar_previews_while_dragging_and_commits_once_on_release() {
        let mut bar = new_seek_bar();
        bar.on_input(&mut (), &pointer_at(30.0, true));
        assert!(bar.dragging);
        assert_eq!(bar.value, 2.0);
        assert_eq!(bar.commit, None);

        bar.on_input(
            &mut (),
            &InputEvent::PointerMoved {
                pos: Vec2::new(200.0, 30.0),
            },
        );
        assert_eq!(bar.value, 10.0);
        assert_eq!(bar.commit, None);

        bar.on_input(&mut (), &pointer_at(100.0, false));
        assert!(!bar.dragging);
        assert_eq!(bar.commit, Some(9.0));
    }

    #[test]
    fn a_disabled_seek_bar_ignores_drags() {
        let mut bar = new_seek_bar();
        bar.enabled = false;
        bar.on_input(&mut (), &pointer_at(60.0, true));
        assert!(!bar.dragging);
        assert_eq!(bar.value, 0.0);
        assert_eq!(bar.commit, None);
    }

    #[test]
    fn switches_and_seek_bars_draw_rounded_shapes() {
        let mut painter = ShapePainter::default();
        let theme = Theme::default();
        new_switch().render(&theme, &mut painter, &());
        assert_eq!(painter.round_rects, 1);
        assert_eq!(painter.circles, 1);

        let mut bar = new_seek_bar();
        bar.value = 5.0;
        bar.render(&theme, &mut painter, &());
        assert_eq!(painter.round_rects, 3, "track and filled portion");
        assert_eq!(painter.circles, 2);
    }
}
