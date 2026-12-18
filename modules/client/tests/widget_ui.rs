//! Derive expansion tests for path-bound click handlers.
//!
//! The real controls are still `todo!()`, so these tests use local stub widgets
//! with working hit tests and click state.

use ccineud_ui::input::InputEvent;
use ccineud_ui::{
    Align, Axis, Click, ClickEvent, Columns, Focus, HitTest, IndexedEvents, Input, Layout,
    LayoutCtx, Measure, MeasureCtx, Painter, Render, Size, TextMetrics, Theme,
};
use ccineud_ui_macros::Widget;
use ccineud_util::input::{Modifiers, PointerButton};
use ccineud_util::math::{Rect, Vec2};

#[derive(Clone, Debug, PartialEq)]
struct StubButton {
    rect: Rect,
    pressed: bool,
    clicks: usize,
    inputs: usize,
}

impl StubButton {
    fn new(rect: Rect) -> StubButton {
        StubButton {
            rect,
            pressed: false,
            clicks: 0,
            inputs: 0,
        }
    }
}

impl Measure for StubButton {
    fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
        Size {
            w: self.rect.max.x - self.rect.min.x,
            h: self.rect.max.y - self.rect.min.y,
        }
    }
}

impl Layout for StubButton {
    fn layout(&mut self, rect: Rect, _cx: &mut LayoutCtx) {
        self.rect = rect;
    }
}

impl<R: Painter, C: ?Sized> Render<R, C> for StubButton {
    fn render(&self, _theme: &Theme, _renderer: &mut R, _ctx: &C) {}
}

impl HitTest for StubButton {
    fn hit_test(&self, pos: Vec2<f32>) -> bool {
        self.rect.contains(pos)
    }
}

impl Focus for StubButton {
    fn clear_focus(&mut self) {}

    fn is_focused(&self) -> bool {
        false
    }
}

impl<C> Click<C> for StubButton {
    fn on_click(&mut self, _ctx: &mut C, _event: &ClickEvent) {
        self.pressed = true;
        self.clicks += 1;
    }
}

impl<C> Input<C> for StubButton {
    fn on_input(&mut self, _ctx: &mut C, _event: &InputEvent) {}
}

struct StubRow<T> {
    children: Vec<T>,
}

impl<T> StubRow<T> {
    fn new(children: Vec<T>) -> StubRow<T> {
        StubRow { children }
    }
}

impl<T: Measure> Measure for StubRow<T> {
    fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
        Size { w: 0.0, h: 0.0 }
    }
}

impl<T: Layout> Layout for StubRow<T> {
    fn layout(&mut self, rect: Rect, cx: &mut LayoutCtx) {
        for child in &mut self.children {
            child.layout(rect, &mut *cx);
        }
    }
}

impl<R: Painter, C: ?Sized, T: Render<R, C>> Render<R, C> for StubRow<T> {
    fn render(&self, theme: &Theme, renderer: &mut R, ctx: &C) {
        for child in &self.children {
            child.render(theme, renderer, ctx);
        }
    }
}

impl<T: HitTest> HitTest for StubRow<T> {
    fn hit_test(&self, pos: Vec2<f32>) -> bool {
        self.children.iter().any(|child| child.hit_test(pos))
    }
}

impl<T: Focus> Focus for StubRow<T> {
    fn clear_focus(&mut self) {
        for child in &mut self.children {
            child.clear_focus();
        }
    }

    fn is_focused(&self) -> bool {
        self.children.iter().any(|child| child.is_focused())
    }
}

impl<C, T: Click<C>> Click<C> for StubRow<T> {
    fn on_click(&mut self, ctx: &mut C, event: &ClickEvent) {
        for child in &mut self.children {
            child.on_click(&mut *ctx, event);
        }
    }
}

impl<C, T: Input<C>> Input<C> for StubRow<T> {
    fn on_input(&mut self, ctx: &mut C, event: &InputEvent) {
        for child in &mut self.children {
            child.on_input(&mut *ctx, event);
        }
    }
}

impl<C, T: HitTest + Click<C>> IndexedEvents<C> for StubRow<T> {
    fn hit_index(&self, pos: Vec2<f32>) -> Option<usize> {
        self.children.iter().rposition(|child| child.hit_test(pos))
    }

    fn on_click_at(&mut self, index: usize, ctx: &mut C, event: &ClickEvent) {
        self.children[index].on_click(ctx, event);
    }
}

#[derive(Default)]
struct TestCtx {
    calls: Vec<usize>,
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx, layout = row)]
struct Tabs {
    #[ui(widget)]
    #[ui(on_click = Self::on_tab, path = children[..])]
    tabs: StubRow<StubButton>,
}

impl Tabs {
    fn on_tab(&mut self, ctx: &mut TestCtx, index: usize, _event: &ClickEvent) {
        ctx.calls.push(index);
    }
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx, layout = row)]
struct NoChildTabs {
    #[ui(widget)]
    #[ui(on_click = Self::on_tab, path = children[..], no_child)]
    tabs: StubRow<StubButton>,
}

impl NoChildTabs {
    fn on_tab(&mut self, ctx: &mut TestCtx, index: usize, _event: &ClickEvent) {
        ctx.calls.push(index);
    }
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx, layout = row)]
struct Toolbar {
    #[ui(widget)]
    #[ui(on_click = Self::on_save)]
    save: StubButton,
}

impl Toolbar {
    fn on_save(&mut self, ctx: &mut TestCtx, _event: &ClickEvent) {
        ctx.calls.push(99);
    }
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx, layout = row, on_click_background = Self::on_background)]
struct WithBackground {
    #[ui(widget)]
    save: StubButton,
}

impl WithBackground {
    fn on_background(&mut self, ctx: &mut TestCtx, _event: &ClickEvent) {
        ctx.calls.push(7);
    }
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx, layout = stack)]
struct TwoRows {
    #[ui(widget)]
    #[ui(on_click = Self::on_first, path = children[..])]
    first: StubRow<StubButton>,
    #[ui(widget)]
    #[ui(on_click = Self::on_second, path = children[..])]
    second: StubRow<StubButton>,
}

impl TwoRows {
    fn on_first(&mut self, ctx: &mut TestCtx, _index: usize, _event: &ClickEvent) {
        ctx.calls.push(1);
    }

    fn on_second(&mut self, ctx: &mut TestCtx, _index: usize, _event: &ClickEvent) {
        ctx.calls.push(2);
    }
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx)]
enum Dialog {
    None,
    Button(StubButton),
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx)]
enum ComposedDialog {
    None,
    Form {
        #[ui(widget)]
        save: StubButton,
    },
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx)]
struct Generic<T> {
    #[ui(widget)]
    child: T,
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx)]
struct GenericList<T> {
    #[ui(widget)]
    #[ui(on_click = Self::on_item, path = children[..])]
    items: StubRow<T>,
}

impl<T> GenericList<T> {
    fn on_item(&mut self, ctx: &mut TestCtx, index: usize, _event: &ClickEvent) {
        ctx.calls.push(index);
    }
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx)]
struct InputForwarding {
    #[ui(widget)]
    first: CountingButton,
    #[ui(widget)]
    #[ui(on_input = Self::on_key)]
    second: CountingButton,
}

impl InputForwarding {
    fn on_key(&mut self, ctx: &mut TestCtx, _event: &InputEvent) {
        ctx.calls.push(5);
    }
}

#[derive(Default)]
struct CountingButton {
    inputs: usize,
}

impl Measure for CountingButton {
    fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
        Size { w: 0.0, h: 0.0 }
    }
}

impl Layout for CountingButton {
    fn layout(&mut self, _rect: Rect, _cx: &mut LayoutCtx<'_>) {}
}

impl<R: Painter, C: ?Sized> Render<R, C> for CountingButton {
    fn render(&self, _theme: &Theme, _renderer: &mut R, _ctx: &C) {}
}

impl HitTest for CountingButton {
    fn hit_test(&self, _pos: Vec2<f32>) -> bool {
        true
    }
}

impl Focus for CountingButton {
    fn clear_focus(&mut self) {}

    fn is_focused(&self) -> bool {
        false
    }
}

impl<C> Click<C> for CountingButton {
    fn on_click(&mut self, _ctx: &mut C, _event: &ClickEvent) {}
}

impl<C> Input<C> for CountingButton {
    fn on_input(&mut self, _ctx: &mut C, _event: &InputEvent) {
        self.inputs += 1;
    }
}

fn button(x: f32) -> StubButton {
    StubButton::new(Rect::from_corners(
        Vec2::new(x, 0.0),
        Vec2::new(x + 10.0, 10.0),
    ))
}

fn click_at(x: f32, y: f32) -> ClickEvent {
    ClickEvent {
        position: Vec2::new(x, y),
        button: PointerButton::Primary,
        modifiers: Modifiers::NONE,
    }
}

fn key_event() -> InputEvent {
    InputEvent::Text { text: "a".into() }
}

#[test]
fn path_click_reaches_only_the_hit_child() {
    let mut tabs = Tabs {
        tabs: StubRow::new(vec![button(0.0), button(10.0), button(20.0)]),
    };
    let mut ctx = TestCtx::default();

    tabs.on_click(&mut ctx, &click_at(15.0, 5.0));

    assert_eq!(ctx.calls, vec![1]);
    assert_eq!(tabs.tabs.children[0].clicks, 0);
    assert_eq!(tabs.tabs.children[1].clicks, 1);
    assert_eq!(tabs.tabs.children[2].clicks, 0);
    assert!(!tabs.tabs.children[0].pressed);
    assert!(tabs.tabs.children[1].pressed);
}

#[test]
fn path_click_on_an_empty_collection_is_a_no_op() {
    let mut tabs = Tabs {
        tabs: StubRow::new(Vec::new()),
    };
    let mut ctx = TestCtx::default();

    tabs.on_click(&mut ctx, &click_at(5.0, 5.0));

    assert!(ctx.calls.is_empty());
}

#[test]
fn no_child_skips_the_child_handler() {
    let mut tabs = NoChildTabs {
        tabs: StubRow::new(vec![button(0.0), button(10.0)]),
    };
    let mut ctx = TestCtx::default();

    tabs.on_click(&mut ctx, &click_at(15.0, 5.0));

    assert_eq!(ctx.calls, vec![1]);
    assert_eq!(tabs.tabs.children[1].clicks, 0);
    assert!(!tabs.tabs.children[1].pressed);
}

#[test]
fn legacy_handler_still_works() {
    let mut toolbar = Toolbar { save: button(0.0) };
    let mut ctx = TestCtx::default();

    toolbar.on_click(&mut ctx, &click_at(5.0, 5.0));

    assert_eq!(ctx.calls, vec![99]);
    assert!(toolbar.save.pressed);

    let mut outside = TestCtx::default();
    toolbar.on_click(&mut outside, &click_at(50.0, 5.0));
    assert!(outside.calls.is_empty());
}

#[test]
fn background_runs_only_when_no_child_hit() {
    let mut ui = WithBackground { save: button(0.0) };
    let mut inside = TestCtx::default();

    ui.on_click(&mut inside, &click_at(5.0, 5.0));

    assert!(inside.calls.is_empty());
    assert!(ui.save.pressed);

    let mut outside = TestCtx::default();
    ui.on_click(&mut outside, &click_at(50.0, 5.0));
    assert_eq!(outside.calls, vec![7]);
}

#[test]
fn later_path_field_wins() {
    let mut rows = TwoRows {
        first: StubRow::new(vec![button(0.0)]),
        second: StubRow::new(vec![button(0.0)]),
    };
    let mut ctx = TestCtx::default();

    rows.on_click(&mut ctx, &click_at(5.0, 5.0));

    assert_eq!(ctx.calls, vec![2]);
    assert_eq!(rows.first.children[0].clicks, 0);
    assert_eq!(rows.second.children[0].clicks, 1);
}

#[test]
fn enum_forwards_the_click() {
    let mut none = Dialog::None;
    let mut ctx = TestCtx::default();
    none.on_click(&mut ctx, &click_at(5.0, 5.0));
    assert!(ctx.calls.is_empty());

    let mut open = Dialog::Button(button(0.0));
    open.on_click(&mut ctx, &click_at(5.0, 5.0));
    match open {
        Dialog::Button(button) => assert!(button.pressed),
        Dialog::None => panic!("the button variant must stay selected"),
    }
}

#[test]
fn enum_struct_variant_forwards_the_click() {
    let mut dialog = ComposedDialog::Form { save: button(0.0) };
    let mut ctx = TestCtx::default();

    dialog.on_click(&mut ctx, &click_at(5.0, 5.0));

    match dialog {
        ComposedDialog::Form { save } => assert!(save.pressed),
        ComposedDialog::None => panic!("the form variant must stay selected"),
    }
}

#[test]
fn generic_widget_dispatches_clicks() {
    let mut widget = Generic { child: button(0.0) };
    let mut ctx = TestCtx::default();

    widget.on_click(&mut ctx, &click_at(5.0, 5.0));

    assert!(widget.child.pressed);
}

#[test]
fn generic_list_dispatches_by_index() {
    let mut list = GenericList {
        items: StubRow::new(vec![button(0.0), button(10.0)]),
    };
    let mut ctx = TestCtx::default();

    list.on_click(&mut ctx, &click_at(15.0, 5.0));

    assert_eq!(ctx.calls, vec![1]);
    assert_eq!(list.items.children[0].clicks, 0);
    assert_eq!(list.items.children[1].clicks, 1);
}

#[test]
fn input_reaches_every_widget_field() {
    let mut ui = InputForwarding {
        first: CountingButton::default(),
        second: CountingButton::default(),
    };
    let mut ctx = TestCtx::default();

    ui.on_input(&mut ctx, &key_event());

    assert_eq!(ui.first.inputs, 1);
    assert_eq!(ui.second.inputs, 1);
    assert_eq!(ctx.calls, vec![5]);
}

struct FakeMetrics;

impl TextMetrics for FakeMetrics {
    fn measure(&self, _text: &str, size: f32) -> Size {
        Size { w: 0.0, h: size }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct SizeLeaf {
    size: Size,
    rect: Rect,
}

impl SizeLeaf {
    fn new(w: f32, h: f32) -> SizeLeaf {
        SizeLeaf {
            size: Size { w, h },
            rect: Rect::EMPTY,
        }
    }
}

impl Measure for SizeLeaf {
    fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
        self.size
    }

    /// The leaf fills whatever rectangle it is given.
    fn stretchable(&self, _axis: ccineud_ui::Axis) -> bool {
        true
    }
}

impl Layout for SizeLeaf {
    fn layout(&mut self, rect: Rect, _cx: &mut LayoutCtx) {
        self.rect = rect;
    }
}

impl<R: Painter, C: ?Sized> Render<R, C> for SizeLeaf {
    fn render(&self, _theme: &Theme, _renderer: &mut R, _ctx: &C) {}
}

impl HitTest for SizeLeaf {
    fn hit_test(&self, _pos: Vec2<f32>) -> bool {
        false
    }
}

impl Focus for SizeLeaf {
    fn clear_focus(&mut self) {}

    fn is_focused(&self) -> bool {
        false
    }
}

impl<C> Click<C> for SizeLeaf {
    fn on_click(&mut self, _ctx: &mut C, _event: &ClickEvent) {}
}

impl<C> Input<C> for SizeLeaf {
    fn on_input(&mut self, _ctx: &mut C, _event: &InputEvent) {}
}

fn fake_measure_cx<'a>(metrics: &'a FakeMetrics) -> MeasureCtx<'a> {
    MeasureCtx {
        text: metrics,
        scale: 1.0,
        font_size: 10.0,
    }
}

fn fake_layout_cx<'a>(metrics: &'a FakeMetrics) -> LayoutCtx<'a> {
    LayoutCtx {
        text: metrics,
        scale: 1.0,
        font_size: 10.0,
        now_millis: 0,
    }
}

fn boxed_rect(min_x: f32, min_y: f32, max_x: f32, max_y: f32) -> Rect {
    Rect::from_corners(Vec2::new(min_x, min_y), Vec2::new(max_x, max_y))
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx, layout = column, gap = 4.0)]
struct ColumnPanel {
    #[ui(widget)]
    top: SizeLeaf,
    #[ui(widget)]
    bottom: SizeLeaf,
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx, layout = row, gap = 5.0)]
struct RowPanel {
    #[ui(widget)]
    left: SizeLeaf,
    #[ui(widget)]
    right: SizeLeaf,
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx, layout = stack)]
struct StackPanel {
    #[ui(widget)]
    under: SizeLeaf,
    #[ui(widget)]
    over: SizeLeaf,
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx, layout = stack)]
struct AnchoredPanel {
    #[ui(widget)]
    fill: SizeLeaf,
    #[ui(widget, align_x = end, align_y = start)]
    corner: SizeLeaf,
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx, layout = column, gap = 4.0)]
struct OptionalPanel {
    #[ui(widget)]
    slot: Option<SizeLeaf>,
    #[ui(widget)]
    body: SizeLeaf,
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx, layout = column, gap = 4.0)]
struct MixedPanel {
    #[ui(widget)]
    header: SizeLeaf,
    #[ui(widget)]
    items: Vec<SizeLeaf>,
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx, layout = column, gap = 4.0)]
struct VisibilityColumn {
    #[ui(widget)]
    top: SizeLeaf,
    #[ui(widget, visible = self.show)]
    hidden: SizeLeaf,
    #[ui(widget)]
    bottom: SizeLeaf,
    show: bool,
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx)]
struct VisibilityButton {
    #[ui(widget, visible = self.show)]
    save: StubButton,
    show: bool,
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx, layout = stack)]
struct VisibilityStack {
    #[ui(widget)]
    under: StubButton,
    #[ui(widget, visible = self.show)]
    over: StubButton,
    show: bool,
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx)]
struct VisibilityInput {
    #[ui(widget, visible = self.show)]
    field: CountingButton,
    show: bool,
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx)]
struct VisibilityFocus {
    #[ui(widget, visible = self.show)]
    field: FocusLeaf,
    show: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct FocusLeaf {
    focused: bool,
    cleared: usize,
}

impl Measure for FocusLeaf {
    fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
        Size { w: 10.0, h: 10.0 }
    }
}

impl Layout for FocusLeaf {
    fn layout(&mut self, _rect: Rect, _cx: &mut LayoutCtx) {}
}

impl<R: Painter, C: ?Sized> Render<R, C> for FocusLeaf {
    fn render(&self, _theme: &Theme, _renderer: &mut R, _ctx: &C) {}
}

impl HitTest for FocusLeaf {
    fn hit_test(&self, _pos: Vec2<f32>) -> bool {
        false
    }
}

impl Focus for FocusLeaf {
    fn clear_focus(&mut self) {
        self.focused = false;
        self.cleared += 1;
    }

    fn is_focused(&self) -> bool {
        self.focused
    }
}

impl<C> Click<C> for FocusLeaf {
    fn on_click(&mut self, _ctx: &mut C, _event: &ClickEvent) {}
}

impl<C> Input<C> for FocusLeaf {
    fn on_input(&mut self, _ctx: &mut C, _event: &InputEvent) {}
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx, layout = row, gap = 3.0)]
struct ExplicitColumn {
    #[ui(widget)]
    label: SizeLeaf,
    #[ui(widget)]
    column: Columns<SizeLeaf>,
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx)]
enum Slot {
    None,
    One(SizeLeaf),
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx, layout = column, gap = 4.0)]
struct FlexColumn {
    /// Not stretchable, so its weight is ignored even though the parent set one.
    #[ui(widget, flex = 1.0)]
    top: StubButton,
    #[ui(widget, flex = 1.0)]
    bottom: SizeLeaf,
}

#[derive(Widget)]
#[ui(event_ctx = TestCtx, layout = row, align = center)]
struct CenteredRow {
    #[ui(widget)]
    left: SizeLeaf,
    #[ui(widget)]
    right: SizeLeaf,
}

#[test]
fn derived_column_sums_heights_and_stretches_width() {
    let metrics = FakeMetrics;
    let mut panel = ColumnPanel {
        top: SizeLeaf::new(30.0, 10.0),
        bottom: SizeLeaf::new(50.0, 20.0),
    };

    assert_eq!(
        panel.measure(&mut fake_measure_cx(&metrics)),
        Size { w: 50.0, h: 34.0 }
    );

    panel.layout(
        boxed_rect(0.0, 0.0, 100.0, 100.0),
        &mut fake_layout_cx(&metrics),
    );
    assert_eq!(panel.top.rect, boxed_rect(0.0, 0.0, 100.0, 10.0));
    assert_eq!(panel.bottom.rect, boxed_rect(0.0, 14.0, 100.0, 34.0));
}

#[test]
fn derived_row_sums_widths_and_stretches_height() {
    let metrics = FakeMetrics;
    let mut panel = RowPanel {
        left: SizeLeaf::new(10.0, 30.0),
        right: SizeLeaf::new(20.0, 50.0),
    };

    assert_eq!(
        panel.measure(&mut fake_measure_cx(&metrics)),
        Size { w: 35.0, h: 50.0 }
    );

    panel.layout(
        boxed_rect(0.0, 0.0, 100.0, 100.0),
        &mut fake_layout_cx(&metrics),
    );
    assert_eq!(panel.left.rect, boxed_rect(0.0, 0.0, 10.0, 100.0));
    assert_eq!(panel.right.rect, boxed_rect(15.0, 0.0, 35.0, 100.0));
}

#[test]
fn derived_stack_gives_every_field_the_same_rect() {
    let metrics = FakeMetrics;
    let mut panel = StackPanel {
        under: SizeLeaf::new(10.0, 20.0),
        over: SizeLeaf::new(30.0, 40.0),
    };

    assert_eq!(
        panel.measure(&mut fake_measure_cx(&metrics)),
        Size { w: 30.0, h: 40.0 }
    );

    let rect = boxed_rect(5.0, 5.0, 105.0, 105.0);
    panel.layout(rect, &mut fake_layout_cx(&metrics));
    assert_eq!(panel.under.rect, rect);
    assert_eq!(panel.over.rect, rect);
}

#[test]
fn derived_stack_aligns_each_field_on_both_axes() {
    let metrics = FakeMetrics;
    let mut panel = AnchoredPanel {
        fill: SizeLeaf::new(10.0, 20.0),
        corner: SizeLeaf::new(20.0, 10.0),
    };

    let rect = boxed_rect(5.0, 5.0, 105.0, 105.0);
    panel.layout(rect, &mut fake_layout_cx(&metrics));
    assert_eq!(panel.fill.rect, rect);
    assert_eq!(panel.corner.rect, boxed_rect(85.0, 5.0, 105.0, 15.0));
    assert!(panel.stretchable(Axis::Row));
    assert!(panel.stretchable(Axis::Column));
}

#[test]
fn derived_option_none_is_still_one_layout_slot() {
    let metrics = FakeMetrics;
    let mut panel = OptionalPanel {
        slot: None,
        body: SizeLeaf::new(10.0, 20.0),
    };

    assert_eq!(
        panel.measure(&mut fake_measure_cx(&metrics)),
        Size { w: 10.0, h: 24.0 }
    );

    panel.layout(
        boxed_rect(0.0, 0.0, 100.0, 100.0),
        &mut fake_layout_cx(&metrics),
    );
    assert_eq!(panel.body.rect, boxed_rect(0.0, 4.0, 100.0, 24.0));
}

#[test]
fn a_hidden_field_takes_no_space_or_gap() {
    let metrics = FakeMetrics;
    let mut panel = VisibilityColumn {
        top: SizeLeaf::new(30.0, 10.0),
        hidden: SizeLeaf::new(50.0, 40.0),
        bottom: SizeLeaf::new(20.0, 20.0),
        show: false,
    };

    assert_eq!(
        panel.measure(&mut fake_measure_cx(&metrics)),
        Size { w: 30.0, h: 34.0 }
    );
    panel.layout(
        boxed_rect(0.0, 0.0, 100.0, 100.0),
        &mut fake_layout_cx(&metrics),
    );
    assert_eq!(panel.top.rect, boxed_rect(0.0, 0.0, 100.0, 10.0));
    assert_eq!(panel.bottom.rect, boxed_rect(0.0, 14.0, 100.0, 34.0));
    assert_eq!(panel.hidden.rect, Rect::EMPTY);

    panel.show = true;
    assert_eq!(
        panel.measure(&mut fake_measure_cx(&metrics)),
        Size { w: 50.0, h: 78.0 }
    );
}

#[test]
fn a_hidden_button_neither_hits_nor_receives_events() {
    let mut panel = VisibilityButton {
        save: button(0.0),
        show: false,
    };
    let mut ctx = TestCtx::default();

    assert!(!panel.hit_test(Vec2::new(5.0, 5.0)));
    panel.on_click(&mut ctx, &click_at(5.0, 5.0));
    assert_eq!(panel.save.clicks, 0);

    panel.show = true;
    assert!(panel.hit_test(Vec2::new(5.0, 5.0)));
    panel.on_click(&mut ctx, &click_at(5.0, 5.0));
    assert_eq!(panel.save.clicks, 1);
}

#[test]
fn a_hidden_field_receives_no_input() {
    let mut panel = VisibilityInput {
        field: CountingButton::default(),
        show: false,
    };
    let mut ctx = TestCtx::default();

    panel.on_input(&mut ctx, &key_event());
    assert_eq!(panel.field.inputs, 0);

    panel.show = true;
    panel.on_input(&mut ctx, &key_event());
    assert_eq!(panel.field.inputs, 1);
}

#[test]
fn a_stack_ignores_hidden_fields_when_dispatching_clicks() {
    let mut panel = VisibilityStack {
        under: button(0.0),
        over: button(0.0),
        show: false,
    };
    let mut ctx = TestCtx::default();

    assert!(panel.hit_test(Vec2::new(5.0, 5.0)));
    panel.on_click(&mut ctx, &click_at(5.0, 5.0));
    assert_eq!(panel.under.clicks, 1);
    assert_eq!(panel.over.clicks, 0);

    panel.show = true;
    panel.on_click(&mut ctx, &click_at(5.0, 5.0));
    assert_eq!(panel.under.clicks, 1);
    assert_eq!(panel.over.clicks, 1);
}

#[test]
fn a_hidden_field_reports_no_focus_and_loses_it() {
    let metrics = FakeMetrics;
    let mut panel = VisibilityFocus {
        field: FocusLeaf {
            focused: true,
            cleared: 0,
        },
        show: false,
    };

    assert!(!panel.is_focused());
    panel.layout(
        boxed_rect(0.0, 0.0, 100.0, 100.0),
        &mut fake_layout_cx(&metrics),
    );
    assert_eq!(panel.field.cleared, 1);
    assert!(!panel.field.focused);

    panel.field.focused = true;
    panel.clear_focus();
    assert_eq!(panel.field.cleared, 2);
    assert!(!panel.field.focused);
}

#[test]
fn a_vec_field_keeps_its_fixed_horizontal_run() {
    let metrics = FakeMetrics;
    let mut panel = MixedPanel {
        header: SizeLeaf::new(50.0, 20.0),
        items: vec![SizeLeaf::new(10.0, 30.0), SizeLeaf::new(20.0, 30.0)],
    };

    assert_eq!(
        panel.measure(&mut fake_measure_cx(&metrics)),
        Size { w: 50.0, h: 54.0 }
    );

    panel.layout(
        boxed_rect(0.0, 0.0, 100.0, 100.0),
        &mut fake_layout_cx(&metrics),
    );
    assert_eq!(panel.header.rect, boxed_rect(0.0, 0.0, 100.0, 20.0));
    assert_eq!(panel.items[0].rect, boxed_rect(0.0, 24.0, 10.0, 54.0));
    assert_eq!(panel.items[1].rect, boxed_rect(10.0, 24.0, 30.0, 54.0));
}

#[test]
fn an_explicit_columns_wraps_a_vertical_collection() {
    let metrics = FakeMetrics;
    let mut panel = ExplicitColumn {
        label: SizeLeaf::new(10.0, 10.0),
        column: Columns {
            children: vec![SizeLeaf::new(20.0, 10.0), SizeLeaf::new(30.0, 20.0)],
            gap: 2.0,
            align: Align::Stretch,
            flex: 0.0,
        },
    };

    assert_eq!(
        panel.measure(&mut fake_measure_cx(&metrics)),
        Size { w: 43.0, h: 32.0 }
    );

    panel.layout(
        boxed_rect(0.0, 0.0, 100.0, 100.0),
        &mut fake_layout_cx(&metrics),
    );
    assert_eq!(panel.label.rect, boxed_rect(0.0, 0.0, 10.0, 100.0));
    assert_eq!(
        panel.column.children[0].rect,
        boxed_rect(13.0, 0.0, 43.0, 10.0)
    );
    assert_eq!(
        panel.column.children[1].rect,
        boxed_rect(13.0, 12.0, 43.0, 32.0)
    );
}

#[test]
fn derived_enum_forwards_unit_and_single_field_variants() {
    let metrics = FakeMetrics;
    let mut ctx = TestCtx::default();

    let mut none = Slot::None;
    assert_eq!(
        none.measure(&mut fake_measure_cx(&metrics)),
        Size::default()
    );
    none.layout(
        boxed_rect(0.0, 0.0, 100.0, 100.0),
        &mut fake_layout_cx(&metrics),
    );
    assert!(!none.hit_test(Vec2::new(50.0, 50.0)));
    assert!(!none.is_focused());

    let mut one = Slot::One(SizeLeaf::new(20.0, 10.0));
    assert_eq!(
        one.measure(&mut fake_measure_cx(&metrics)),
        Size { w: 20.0, h: 10.0 }
    );

    let rect = boxed_rect(0.0, 0.0, 100.0, 100.0);
    one.layout(rect, &mut fake_layout_cx(&metrics));
    match &one {
        Slot::One(leaf) => assert_eq!(leaf.rect, rect),
        Slot::None => panic!("the single-field variant must stay selected"),
    }

    one.on_click(&mut ctx, &click_at(5.0, 5.0));
    assert!(ctx.calls.is_empty());
}

#[test]
fn derived_layout_shares_the_leftover_with_the_stretchable_field() {
    let metrics = FakeMetrics;
    let mut panel = FlexColumn {
        top: StubButton::new(boxed_rect(0.0, 0.0, 10.0, 10.0)),
        bottom: SizeLeaf::new(10.0, 10.0),
    };

    panel.layout(
        boxed_rect(0.0, 0.0, 100.0, 100.0),
        &mut fake_layout_cx(&metrics),
    );
    assert_eq!(panel.top.rect, boxed_rect(0.0, 0.0, 10.0, 10.0));
    assert_eq!(panel.bottom.rect, boxed_rect(0.0, 14.0, 100.0, 100.0));
}

#[test]
fn derived_alignment_places_fields_on_the_cross_axis() {
    let metrics = FakeMetrics;
    let mut panel = CenteredRow {
        left: SizeLeaf::new(10.0, 10.0),
        right: SizeLeaf::new(20.0, 20.0),
    };

    panel.layout(
        boxed_rect(0.0, 0.0, 100.0, 40.0),
        &mut fake_layout_cx(&metrics),
    );
    assert_eq!(panel.left.rect, boxed_rect(0.0, 15.0, 10.0, 25.0));
    assert_eq!(panel.right.rect, boxed_rect(10.0, 10.0, 30.0, 30.0));
}
