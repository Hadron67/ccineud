//! Behaviour tests of the leaf controls, sequences and containers.
//!
//! The tests use deterministic text metrics and a painter that records drawing
//! calls, so the assertions are about layout and dispatch rather than pixels.

use ccineud_ui::input::InputEvent;
use ccineud_ui::{
    Align, Axis, Button, Center, Click, ClickEvent, Columns, Focus, HitTest, IndexedEvents, Input,
    Label, Layout, LayoutCtx, Measure, MeasureCtx, Painter, Panel, Render, Row, Size, Stack,
    TextMetrics, Theme,
};
use ccineud_util::input::{Modifiers, PointerButton};
use ccineud_util::math::{Rect, Rgba, Vec2};

const FONT: f32 = 10.0;

struct TestMetrics;

impl TextMetrics for TestMetrics {
    fn measure(&self, text: &str, size: f32) -> Size {
        Size {
            w: text.chars().count() as f32 * size * 0.5,
            h: size,
        }
    }
}

#[derive(Default)]
struct RecordingPainter {
    rects: Vec<(Rect, Rgba)>,
    lines: usize,
    texts: Vec<(Vec2<f32>, String, f32, Rgba)>,
}

impl TextMetrics for RecordingPainter {
    fn measure(&self, text: &str, size: f32) -> Size {
        TestMetrics.measure(text, size)
    }
}

impl Painter for RecordingPainter {
    fn rect(&mut self, rect: Rect, color: Rgba) {
        self.rects.push((rect, color));
    }

    fn line(&mut self, _from: Vec2<f32>, _to: Vec2<f32>, _width: f32, _color: Rgba) {
        self.lines += 1;
    }

    fn text(&mut self, pos: Vec2<f32>, text: &str, size: f32, color: Rgba) {
        self.texts.push((pos, text.to_owned(), size, color));
    }
}

fn test_theme() -> Theme {
    Theme {
        font_size: FONT,
        ..Theme::default()
    }
}

fn rect(min_x: f32, min_y: f32, max_x: f32, max_y: f32) -> Rect {
    Rect::from_corners(Vec2::new(min_x, min_y), Vec2::new(max_x, max_y))
}

fn measure_cx<'a>(metrics: &'a TestMetrics) -> MeasureCtx<'a> {
    MeasureCtx {
        text: metrics,
        scale: 1.0,
        font_size: FONT,
    }
}

fn layout_cx<'a>(metrics: &'a TestMetrics) -> LayoutCtx<'a> {
    LayoutCtx {
        text: metrics,
        scale: 1.0,
        font_size: FONT,
        now_millis: 0,
    }
}

fn click(x: f32, y: f32) -> ClickEvent {
    ClickEvent {
        position: Vec2::new(x, y),
        button: PointerButton::Primary,
        modifiers: Modifiers::NONE,
    }
}

fn release(x: f32, y: f32) -> InputEvent {
    InputEvent::PointerButton {
        pos: Vec2::new(x, y),
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }
}

fn label(text: &str) -> Label {
    Label {
        rect: Rect::EMPTY,
        text: text.to_owned(),
    }
}

fn button(label: &str, enabled: bool, rect: Rect) -> Button {
    Button {
        rect,
        label: label.to_owned(),
        enabled,
        visible: true,
        pressed: false,
        padding: Vec2::new(6.0, 4.0),
    }
}

/// A leaf whose only interesting capability is focus; the shell-like panels
/// need a child that can report focus.
struct FocusLeaf {
    rect: Rect,
    focused: bool,
}

/// Leaf that records every input event it receives and whether a hit lands.
struct TraceLeaf {
    rect: Rect,
    hit: bool,
    events: Vec<&'static str>,
    clicks: usize,
}

impl TraceLeaf {
    fn new(rect: Rect, hit: bool) -> TraceLeaf {
        TraceLeaf {
            rect,
            hit,
            events: Vec::new(),
            clicks: 0,
        }
    }
}

impl Measure for TraceLeaf {
    fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
        Size {
            w: self.rect.max.x - self.rect.min.x,
            h: self.rect.max.y - self.rect.min.y,
        }
    }
}

impl Layout for TraceLeaf {
    fn layout(&mut self, rect: Rect, _cx: &mut LayoutCtx<'_>) {
        self.rect = rect;
    }
}

impl<R: Painter, C: ?Sized> Render<R, C> for TraceLeaf {
    fn render(&self, _theme: &Theme, _renderer: &mut R, _ctx: &C) {}
}

impl HitTest for TraceLeaf {
    fn hit_test(&self, pos: Vec2<f32>) -> bool {
        self.hit && self.rect.contains(pos)
    }
}

impl Focus for TraceLeaf {
    fn clear_focus(&mut self) {}

    fn is_focused(&self) -> bool {
        false
    }
}

impl<C> Click<C> for TraceLeaf {
    fn on_click(&mut self, _ctx: &mut C, _event: &ClickEvent) {
        self.clicks += 1;
    }
}

impl<C> Input<C> for TraceLeaf {
    fn on_input(&mut self, _ctx: &mut C, event: &InputEvent) {
        let name = match event {
            InputEvent::PointerMoved { .. } => "move",
            InputEvent::PointerButton { pressed: true, .. } => "press",
            InputEvent::PointerButton { pressed: false, .. } => "release",
            InputEvent::Wheel { .. } => "wheel",
            InputEvent::PointerLeft => "left",
            InputEvent::Key { .. } => "key",
            InputEvent::Text { .. } => "text",
        };
        self.events.push(name);
    }
}

impl FocusLeaf {
    fn new(focused: bool) -> FocusLeaf {
        FocusLeaf {
            rect: Rect::EMPTY,
            focused,
        }
    }
}

impl Measure for FocusLeaf {
    fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
        Size {
            w: self.rect.max.x - self.rect.min.x,
            h: self.rect.max.y - self.rect.min.y,
        }
    }
}

impl Layout for FocusLeaf {
    fn layout(&mut self, rect: Rect, _cx: &mut LayoutCtx<'_>) {
        self.rect = rect;
    }
}

impl<R: Painter, C: ?Sized> Render<R, C> for FocusLeaf {
    fn render(&self, _theme: &Theme, _renderer: &mut R, _ctx: &C) {}
}

impl HitTest for FocusLeaf {
    fn hit_test(&self, pos: Vec2<f32>) -> bool {
        self.rect.contains(pos)
    }
}

impl Focus for FocusLeaf {
    fn clear_focus(&mut self) {
        self.focused = false;
    }

    fn is_focused(&self) -> bool {
        self.focused
    }
}

impl<C> Click<C> for FocusLeaf {
    fn on_click(&mut self, _ctx: &mut C, _event: &ClickEvent) {
        self.focused = true;
    }
}

impl<C> Input<C> for FocusLeaf {
    fn on_input(&mut self, _ctx: &mut C, _event: &InputEvent) {}
}

/// Leaf with an explicit size and per-axis stretchability.
struct FlexLeaf {
    rect: Rect,
    size: Size,
    horizontal: bool,
    vertical: bool,
}

impl FlexLeaf {
    /// A leaf that uses extra space on both axes.
    fn new(w: f32, h: f32) -> FlexLeaf {
        FlexLeaf {
            rect: Rect::EMPTY,
            size: Size { w, h },
            horizontal: true,
            vertical: true,
        }
    }

    /// A leaf that keeps its measured size on both axes.
    fn fixed(w: f32, h: f32) -> FlexLeaf {
        FlexLeaf {
            horizontal: false,
            vertical: false,
            ..FlexLeaf::new(w, h)
        }
    }
}

impl Measure for FlexLeaf {
    fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
        self.size
    }

    fn stretchable(&self, axis: Axis) -> bool {
        match axis {
            Axis::Row => self.horizontal,
            Axis::Column => self.vertical,
        }
    }
}

impl Layout for FlexLeaf {
    fn layout(&mut self, rect: Rect, _cx: &mut LayoutCtx<'_>) {
        self.rect = rect;
    }
}

impl<R: Painter, C: ?Sized> Render<R, C> for FlexLeaf {
    fn render(&self, _theme: &Theme, _renderer: &mut R, _ctx: &C) {}
}

impl HitTest for FlexLeaf {
    fn hit_test(&self, pos: Vec2<f32>) -> bool {
        self.rect.contains(pos)
    }
}

impl Focus for FlexLeaf {
    fn clear_focus(&mut self) {}

    fn is_focused(&self) -> bool {
        false
    }
}

impl<C> Click<C> for FlexLeaf {
    fn on_click(&mut self, _ctx: &mut C, _event: &ClickEvent) {}
}

impl<C> Input<C> for FlexLeaf {
    fn on_input(&mut self, _ctx: &mut C, _event: &InputEvent) {}
}

#[test]
fn label_measures_and_renders_its_text() {
    let metrics = TestMetrics;
    let mut label = label("hello");

    assert_eq!(
        label.measure(&mut measure_cx(&metrics)),
        Size { w: 25.0, h: 10.0 }
    );

    label.layout(rect(10.0, 20.0, 110.0, 40.0), &mut layout_cx(&metrics));
    assert_eq!(label.rect, rect(10.0, 20.0, 110.0, 40.0));

    let theme = test_theme();
    let mut painter = RecordingPainter::default();
    label.render(&theme, &mut painter, &());

    assert!(painter.rects.is_empty());
    assert_eq!(
        painter.texts,
        vec![(Vec2::new(10.0, 33.5), "hello".to_owned(), FONT, theme.text)]
    );
}

#[test]
fn label_ignores_pointer_and_focus() {
    let mut label = label("hello");
    let mut app = ();

    assert!(!label.hit_test(Vec2::new(30.0, 30.0)));
    assert!(!label.is_focused());
    label.clear_focus();
    label.on_click(&mut app, &click(30.0, 30.0));
    label.on_input(&mut app, &release(30.0, 30.0));
}

#[test]
fn button_measures_text_plus_its_padding() {
    let metrics = TestMetrics;
    let button = button("OK", true, Rect::EMPTY);

    assert_eq!(
        button.measure(&mut measure_cx(&metrics)),
        Size { w: 22.0, h: 18.0 }
    );
}

#[test]
fn button_hits_and_presses_only_when_enabled() {
    let metrics = TestMetrics;
    let mut app = ();

    let mut enabled = button("OK", true, rect(0.0, 0.0, 100.0, 40.0));
    enabled.layout(rect(0.0, 0.0, 100.0, 40.0), &mut layout_cx(&metrics));
    assert!(enabled.hit_test(Vec2::new(50.0, 20.0)));
    assert!(!enabled.hit_test(Vec2::new(150.0, 20.0)));

    enabled.on_click(&mut app, &click(50.0, 20.0));
    assert!(enabled.pressed);

    let mut disabled = button("OK", false, rect(0.0, 0.0, 100.0, 40.0));
    assert!(!disabled.hit_test(Vec2::new(50.0, 20.0)));
    disabled.on_click(&mut app, &click(50.0, 20.0));
    assert!(!disabled.pressed);
}

#[test]
fn button_releases_on_pointer_release_and_pointer_leave() {
    let mut app = ();
    let mut button = button("OK", true, rect(0.0, 0.0, 100.0, 40.0));

    button.on_click(&mut app, &click(50.0, 20.0));
    button.on_input(&mut app, &release(50.0, 20.0));
    assert!(!button.pressed);

    button.on_click(&mut app, &click(50.0, 20.0));
    button.on_input(&mut app, &InputEvent::PointerLeft);
    assert!(!button.pressed);

    button.on_click(&mut app, &click(50.0, 20.0));
    button.on_input(
        &mut app,
        &InputEvent::PointerMoved {
            pos: Vec2::new(0.0, 0.0),
        },
    );
    assert!(button.pressed);
}

#[test]
fn button_fills_accent_while_pressed_and_centres_its_caption() {
    let theme = test_theme();
    let mut button = button("abcd", true, rect(0.0, 0.0, 100.0, 40.0));

    let mut painter = RecordingPainter::default();
    button.render(&theme, &mut painter, &());
    assert_eq!(
        painter.rects,
        vec![(rect(0.0, 0.0, 100.0, 40.0), theme.panel)]
    );
    assert_eq!(
        painter.texts,
        vec![(Vec2::new(40.0, 23.5), "abcd".to_owned(), FONT, theme.text)]
    );

    button.pressed = true;
    let mut painter = RecordingPainter::default();
    button.render(&theme, &mut painter, &());
    assert_eq!(
        painter.rects,
        vec![(rect(0.0, 0.0, 100.0, 40.0), theme.accent)]
    );
}

#[test]
fn vec_lays_out_horizontally_without_gap() {
    let metrics = TestMetrics;
    let mut row: Vec<Label> = vec![label("AA"), label("BBBB")];

    assert_eq!(
        row.measure(&mut measure_cx(&metrics)),
        Size { w: 30.0, h: 10.0 }
    );

    row.layout(rect(5.0, 10.0, 105.0, 40.0), &mut layout_cx(&metrics));
    assert_eq!(row[0].rect, rect(5.0, 10.0, 15.0, 40.0));
    assert_eq!(row[1].rect, rect(15.0, 10.0, 35.0, 40.0));

    let theme = test_theme();
    let mut painter = RecordingPainter::default();
    row.render(&theme, &mut painter, &());
    assert_eq!(painter.texts[0].1, "AA");
    assert_eq!(painter.texts[1].1, "BBBB");
}

#[test]
fn tuples_are_fixed_horizontal_runs_without_gap() {
    let metrics = TestMetrics;
    let mut pair = (label("AA"), label("BBBB"));

    assert_eq!(
        pair.measure(&mut measure_cx(&metrics)),
        Size { w: 30.0, h: 10.0 }
    );

    pair.layout(rect(5.0, 10.0, 105.0, 40.0), &mut layout_cx(&metrics));
    assert_eq!(pair.0.rect, rect(5.0, 10.0, 15.0, 40.0));
    assert_eq!(pair.1.rect, rect(15.0, 10.0, 35.0, 40.0));
}

#[test]
fn option_none_takes_no_space_and_forwards_nothing() {
    let metrics = TestMetrics;
    let mut app = ();
    let mut slot: Option<Button> = None;

    assert_eq!(slot.measure(&mut measure_cx(&metrics)), Size::default());
    slot.layout(rect(0.0, 0.0, 100.0, 40.0), &mut layout_cx(&metrics));
    assert!(!slot.hit_test(Vec2::new(50.0, 20.0)));
    assert!(!slot.is_focused());
    slot.clear_focus();
    slot.on_click(&mut app, &click(50.0, 20.0));
    slot.on_input(&mut app, &release(50.0, 20.0));
}

#[test]
fn option_some_forwards_every_capability() {
    let metrics = TestMetrics;
    let mut app = ();
    let mut slot = Some(button("OK", true, Rect::EMPTY));

    assert_eq!(
        slot.measure(&mut measure_cx(&metrics)),
        Size { w: 22.0, h: 18.0 }
    );

    slot.layout(rect(0.0, 0.0, 100.0, 40.0), &mut layout_cx(&metrics));
    let Some(inner) = &slot else {
        panic!("the button must stay present");
    };
    assert_eq!(inner.rect, rect(0.0, 0.0, 100.0, 40.0));

    assert!(slot.hit_test(Vec2::new(50.0, 20.0)));
    slot.on_click(&mut app, &click(50.0, 20.0));
    assert!(slot.as_ref().expect("button present").pressed);
}

#[test]
fn row_uses_its_own_gap() {
    let metrics = TestMetrics;
    let mut row = Row {
        children: vec![label("AA"), label("BBBB")],
        gap: 5.0,
        align: Align::Stretch,
        flex: 0.0,
    };

    assert_eq!(
        row.measure(&mut measure_cx(&metrics)),
        Size { w: 35.0, h: 10.0 }
    );

    row.layout(rect(0.0, 0.0, 100.0, 40.0), &mut layout_cx(&metrics));
    assert_eq!(row.children[0].rect, rect(0.0, 0.0, 10.0, 40.0));
    assert_eq!(row.children[1].rect, rect(15.0, 0.0, 35.0, 40.0));
}

#[test]
fn columns_uses_its_own_gap() {
    let metrics = TestMetrics;
    let mut columns = Columns {
        children: vec![label("AA"), label("BBBB")],
        gap: 5.0,
        align: Align::Stretch,
        flex: 0.0,
    };

    assert_eq!(
        columns.measure(&mut measure_cx(&metrics)),
        Size { w: 20.0, h: 25.0 }
    );

    columns.layout(rect(0.0, 0.0, 100.0, 40.0), &mut layout_cx(&metrics));
    // Labels do not use extra width, so `Stretch` keeps their measured width.
    assert_eq!(columns.children[0].rect, rect(0.0, 0.0, 10.0, 10.0));
    assert_eq!(columns.children[1].rect, rect(0.0, 15.0, 20.0, 25.0));
}

#[test]
fn stack_gives_every_child_the_same_rect() {
    let metrics = TestMetrics;
    let mut stack = Stack {
        children: vec![
            button("AA", true, Rect::EMPTY),
            button("BBBB", true, Rect::EMPTY),
        ],
        align_x: Align::Stretch,
        align_y: Align::Stretch,
    };

    assert_eq!(
        stack.measure(&mut measure_cx(&metrics)),
        Size { w: 32.0, h: 18.0 }
    );

    stack.layout(rect(0.0, 0.0, 100.0, 40.0), &mut layout_cx(&metrics));
    assert_eq!(stack.children[0].rect, rect(0.0, 0.0, 100.0, 40.0));
    assert_eq!(stack.children[1].rect, rect(0.0, 0.0, 100.0, 40.0));
    assert!(stack.hit_test(Vec2::new(50.0, 20.0)));
}

#[test]
fn stack_positions_each_child_with_its_two_alignments() {
    let metrics = TestMetrics;
    let mut stack = Stack {
        children: vec![FlexLeaf::fixed(10.0, 20.0), FlexLeaf::fixed(20.0, 10.0)],
        align_x: Align::End,
        align_y: Align::Center,
    };

    stack.layout(rect(0.0, 0.0, 100.0, 40.0), &mut layout_cx(&metrics));
    assert_eq!(stack.children[0].rect, rect(90.0, 10.0, 100.0, 30.0));
    assert_eq!(stack.children[1].rect, rect(80.0, 15.0, 100.0, 25.0));

    let mut stretched = Stack {
        children: vec![FlexLeaf::new(10.0, 20.0), FlexLeaf::fixed(20.0, 10.0)],
        align_x: Align::Stretch,
        align_y: Align::Stretch,
    };
    stretched.layout(rect(0.0, 0.0, 100.0, 40.0), &mut layout_cx(&metrics));
    assert_eq!(stretched.children[0].rect, rect(0.0, 0.0, 100.0, 40.0));
    assert_eq!(stretched.children[1].rect, rect(0.0, 0.0, 20.0, 10.0));
    assert!(stretched.stretchable(Axis::Row));
    assert!(stretched.stretchable(Axis::Column));

    stretched.align_x = Align::Start;
    assert!(!stretched.stretchable(Axis::Row));
    stretched.align_x = Align::Stretch;
    stretched.align_y = Align::Start;
    assert!(!stretched.stretchable(Axis::Column));
}

#[test]
fn stack_renders_forward_and_hits_in_reverse() {
    let theme = test_theme();
    let mut painter = RecordingPainter::default();
    let stack = Stack {
        children: vec![label("AA"), label("BBBB")],
        align_x: Align::Start,
        align_y: Align::Start,
    };
    stack.render(&theme, &mut painter, &());
    assert_eq!(
        painter
            .texts
            .iter()
            .map(|(_, text, _, _)| text.as_str())
            .collect::<Vec<_>>(),
        vec!["AA", "BBBB"]
    );

    let mut app = ();
    let mut stack = Stack {
        children: vec![
            TraceLeaf::new(rect(0.0, 0.0, 100.0, 40.0), true),
            TraceLeaf::new(rect(0.0, 0.0, 100.0, 40.0), true),
        ],
        align_x: Align::Stretch,
        align_y: Align::Stretch,
    };
    stack.on_click(&mut app, &click(20.0, 20.0));
    assert_eq!(stack.children[0].clicks, 0);
    assert_eq!(stack.children[1].clicks, 1);
}

#[test]
fn stack_routes_pointer_input_to_the_topmost_hit_child() {
    let mut app = ();
    let mut stack = Stack {
        children: vec![
            TraceLeaf::new(rect(0.0, 0.0, 100.0, 40.0), true),
            TraceLeaf::new(rect(0.0, 0.0, 50.0, 40.0), true),
        ],
        align_x: Align::Stretch,
        align_y: Align::Stretch,
    };

    stack.on_input(
        &mut app,
        &InputEvent::PointerMoved {
            pos: Vec2::new(10.0, 10.0),
        },
    );
    assert_eq!(stack.children[0].events, vec!["left"]);
    assert_eq!(stack.children[1].events, vec!["move"]);

    for leaf in &mut stack.children {
        leaf.events.clear();
    }
    stack.on_input(
        &mut app,
        &InputEvent::PointerMoved {
            pos: Vec2::new(80.0, 10.0),
        },
    );
    assert_eq!(stack.children[0].events, vec!["move"]);
    assert_eq!(stack.children[1].events, vec!["left"]);

    for leaf in &mut stack.children {
        leaf.events.clear();
    }
    stack.on_input(
        &mut app,
        &InputEvent::PointerButton {
            pos: Vec2::new(10.0, 10.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        },
    );
    assert_eq!(stack.children[0].events, vec!["left", "release"]);
    assert_eq!(stack.children[1].events, vec!["release"]);

    for leaf in &mut stack.children {
        leaf.events.clear();
    }
    stack.on_input(
        &mut app,
        &InputEvent::Wheel {
            pos: Vec2::new(150.0, 150.0),
            delta: Vec2::new(0.0, 1.0),
            modifiers: Modifiers::NONE,
        },
    );
    assert_eq!(stack.children[0].events, vec!["left"]);
    assert_eq!(stack.children[1].events, vec!["left"]);

    for leaf in &mut stack.children {
        leaf.events.clear();
    }
    stack.on_input(&mut app, &InputEvent::PointerLeft);
    assert_eq!(stack.children[0].events, vec!["left"]);
    assert_eq!(stack.children[1].events, vec!["left"]);

    for leaf in &mut stack.children {
        leaf.events.clear();
    }
    stack.on_input(&mut app, &InputEvent::Text { text: "a".into() });
    assert_eq!(stack.children[0].events, vec!["text"]);
    assert_eq!(stack.children[1].events, vec!["text"]);
}

#[test]
fn panel_fills_the_assigned_rect_and_gates_clicks() {
    let metrics = TestMetrics;
    let theme = test_theme();
    let mut app = ();
    let background = Rgba::rgb(1, 2, 3);
    let mut panel = Panel {
        rect: Rect::EMPTY,
        background: Some(background),
        child: button("OK", true, Rect::EMPTY),
    };

    assert_eq!(
        panel.measure(&mut measure_cx(&metrics)),
        Size { w: 22.0, h: 18.0 }
    );

    panel.layout(rect(100.0, 100.0, 200.0, 200.0), &mut layout_cx(&metrics));
    assert_eq!(panel.rect, rect(100.0, 100.0, 200.0, 200.0));
    assert_eq!(panel.child.rect, panel.rect);
    assert!(panel.hit_test(Vec2::new(120.0, 120.0)));
    assert!(!panel.hit_test(Vec2::new(20.0, 20.0)));

    let mut painter = RecordingPainter::default();
    panel.render(&theme, &mut painter, &());
    assert_eq!(painter.rects[0], (panel.rect, background));
    assert_eq!(painter.rects[1], (panel.rect, theme.panel));

    panel.on_click(&mut app, &click(20.0, 20.0));
    assert!(!panel.child.pressed);
    panel.on_click(&mut app, &click(120.0, 120.0));
    assert!(panel.child.pressed);

    panel.child.pressed = false;
    panel.background = None;
    let mut painter = RecordingPainter::default();
    panel.render(&theme, &mut painter, &());
    assert_eq!(painter.rects, vec![(panel.rect, theme.panel)]);
}

#[test]
fn label_stretches_only_vertically() {
    let leaf = label("hello");

    assert!(!leaf.stretchable(Axis::Row));
    assert!(leaf.stretchable(Axis::Column));
}

#[test]
fn row_shares_the_leftover_with_its_stretchable_children() {
    let metrics = TestMetrics;
    let mut row = Row {
        children: vec![FlexLeaf::new(10.0, 10.0), FlexLeaf::new(10.0, 10.0)],
        gap: 5.0,
        align: Align::Stretch,
        flex: 1.0,
    };

    row.layout(rect(0.0, 0.0, 100.0, 40.0), &mut layout_cx(&metrics));
    assert_eq!(row.children[0].rect, rect(0.0, 0.0, 47.5, 40.0));
    assert_eq!(row.children[1].rect, rect(52.5, 0.0, 100.0, 40.0));
}

#[test]
fn a_flex_weight_does_not_grow_unstretchable_children() {
    let metrics = TestMetrics;
    let mut row = Row {
        children: vec![FlexLeaf::fixed(10.0, 10.0), FlexLeaf::new(10.0, 10.0)],
        gap: 0.0,
        align: Align::Stretch,
        flex: 1.0,
    };

    row.layout(rect(0.0, 0.0, 100.0, 20.0), &mut layout_cx(&metrics));
    assert_eq!(row.children[0].rect, rect(0.0, 0.0, 10.0, 10.0));
    assert_eq!(row.children[1].rect, rect(10.0, 0.0, 100.0, 20.0));
}

#[test]
fn columns_share_the_leftover_with_their_stretchable_children() {
    let metrics = TestMetrics;
    let mut columns = Columns {
        children: vec![FlexLeaf::new(100.0, 10.0), FlexLeaf::new(100.0, 10.0)],
        gap: 0.0,
        align: Align::Stretch,
        flex: 2.0,
    };

    columns.layout(rect(0.0, 0.0, 100.0, 100.0), &mut layout_cx(&metrics));
    assert_eq!(columns.children[0].rect, rect(0.0, 0.0, 100.0, 50.0));
    assert_eq!(columns.children[1].rect, rect(0.0, 50.0, 100.0, 100.0));
}

fn aligned_row(align: Align) -> Row<FlexLeaf> {
    Row {
        children: vec![FlexLeaf::fixed(10.0, 10.0), FlexLeaf::fixed(10.0, 20.0)],
        gap: 0.0,
        align,
        flex: 0.0,
    }
}

#[test]
fn align_places_children_across_the_cross_axis() {
    let metrics = TestMetrics;
    let bounds = rect(0.0, 0.0, 40.0, 40.0);

    let mut start = aligned_row(Align::Start);
    start.layout(bounds, &mut layout_cx(&metrics));
    assert_eq!(start.children[0].rect, rect(0.0, 0.0, 10.0, 10.0));
    assert_eq!(start.children[1].rect, rect(10.0, 0.0, 20.0, 20.0));

    let mut center = aligned_row(Align::Center);
    center.layout(bounds, &mut layout_cx(&metrics));
    assert_eq!(center.children[0].rect, rect(0.0, 15.0, 10.0, 25.0));
    assert_eq!(center.children[1].rect, rect(10.0, 10.0, 20.0, 30.0));

    let mut end = aligned_row(Align::End);
    end.layout(bounds, &mut layout_cx(&metrics));
    assert_eq!(end.children[0].rect, rect(0.0, 30.0, 10.0, 40.0));
    assert_eq!(end.children[1].rect, rect(10.0, 20.0, 20.0, 40.0));

    let mut stretch = aligned_row(Align::Stretch);
    stretch.layout(bounds, &mut layout_cx(&metrics));
    assert_eq!(stretch.children[0].rect, rect(0.0, 0.0, 10.0, 10.0));
    assert_eq!(stretch.children[1].rect, rect(10.0, 0.0, 20.0, 20.0));
}

#[test]
fn stretchability_follows_the_children_and_the_alignment() {
    let mut row = Row {
        children: vec![FlexLeaf::new(10.0, 10.0)],
        gap: 0.0,
        align: Align::Stretch,
        flex: 1.0,
    };

    assert!(row.stretchable(Axis::Row));
    assert!(row.stretchable(Axis::Column));

    row.flex = 0.0;
    assert!(!row.stretchable(Axis::Row));

    row.align = Align::Start;
    assert!(!row.stretchable(Axis::Column));
    row.align = Align::Center;
    assert!(row.stretchable(Axis::Column));
}

#[test]
fn center_centres_a_preferred_box_and_clamps_it() {
    let metrics = TestMetrics;
    let mut center = Center {
        size: Vec2::new(360.0, 200.0),
        child: FlexLeaf::fixed(50.0, 40.0),
    };

    assert_eq!(
        center.measure(&mut measure_cx(&metrics)),
        Size { w: 360.0, h: 200.0 }
    );

    center.layout(rect(0.0, 0.0, 800.0, 600.0), &mut layout_cx(&metrics));
    assert_eq!(center.child.rect, rect(220.0, 200.0, 580.0, 400.0));

    center.layout(rect(0.0, 0.0, 100.0, 100.0), &mut layout_cx(&metrics));
    assert_eq!(center.child.rect, rect(0.0, 0.0, 100.0, 100.0));
}

#[test]
fn indexed_events_hit_the_last_child_and_ignore_out_of_range_indices() {
    let mut app = ();
    let mut children: Vec<Button> = vec![
        button("A", true, rect(0.0, 0.0, 100.0, 40.0)),
        button("B", true, rect(0.0, 0.0, 100.0, 40.0)),
    ];

    assert_eq!(
        IndexedEvents::<()>::hit_index(&children, Vec2::new(20.0, 20.0)),
        Some(1)
    );
    assert_eq!(
        IndexedEvents::<()>::hit_index(&children, Vec2::new(150.0, 20.0)),
        None
    );

    children.on_click_at(99, &mut app, &click(20.0, 20.0));
    assert!(!children[0].pressed);
    assert!(!children[1].pressed);

    children.on_click_at(0, &mut app, &click(20.0, 20.0));
    assert!(children[0].pressed);
    assert!(!children[1].pressed);
}

#[test]
fn stack_indexed_events_are_reverse_and_bounds_checked() {
    let mut app = ();
    let mut stack = Stack {
        children: vec![
            button("A", true, rect(0.0, 0.0, 100.0, 40.0)),
            button("B", true, rect(0.0, 0.0, 100.0, 40.0)),
        ],
        align_x: Align::Stretch,
        align_y: Align::Stretch,
    };

    assert_eq!(
        IndexedEvents::<()>::hit_index(&stack, Vec2::new(20.0, 20.0)),
        Some(1)
    );

    stack.on_click_at(99, &mut app, &click(20.0, 20.0));
    assert!(!stack.children[0].pressed);
    assert!(!stack.children[1].pressed);

    stack.on_click_at(1, &mut app, &click(20.0, 20.0));
    assert!(!stack.children[0].pressed);
    assert!(stack.children[1].pressed);
}

#[test]
fn containers_aggregate_focus() {
    let mut row = Row {
        children: vec![FocusLeaf::new(false), FocusLeaf::new(true)],
        gap: 0.0,
        align: Align::Stretch,
        flex: 0.0,
    };

    assert!(row.is_focused());
    row.clear_focus();
    assert!(!row.is_focused());
    assert!(row.children.iter().all(|child| !child.focused));

    let mut pair = (FocusLeaf::new(false), FocusLeaf::new(true));
    assert!(pair.is_focused());
    pair.clear_focus();
    assert!(!pair.is_focused());
}

#[test]
fn columns_can_directly_hold_rows() {
    let metrics = TestMetrics;
    let mut columns = Columns {
        children: vec![
            Row {
                children: vec![label("A"), label("BB")],
                gap: 0.0,
                align: Align::Stretch,
                flex: 0.0,
            },
            Row {
                children: vec![label("CCC")],
                gap: 0.0,
                align: Align::Stretch,
                flex: 0.0,
            },
        ],
        gap: 4.0,
        align: Align::Stretch,
        flex: 0.0,
    };

    assert_eq!(
        columns.measure(&mut measure_cx(&metrics)),
        Size { w: 15.0, h: 24.0 }
    );

    columns.layout(rect(0.0, 0.0, 60.0, 60.0), &mut layout_cx(&metrics));
    assert_eq!(
        columns.children[0].children[0].rect,
        rect(0.0, 0.0, 5.0, 10.0)
    );
    assert_eq!(
        columns.children[0].children[1].rect,
        rect(5.0, 0.0, 15.0, 10.0)
    );
    assert_eq!(
        columns.children[1].children[0].rect,
        rect(0.0, 14.0, 15.0, 24.0)
    );
}
