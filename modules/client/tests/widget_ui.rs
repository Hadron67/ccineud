//! Derive expansion tests for path-bound click handlers.
//!
//! The real controls are still `todo!()`, so these tests use local stub widgets
//! with working hit tests and click state.

use ccineud_ui::input::InputEvent;
use ccineud_ui::{
    Click, ClickEvent, Focus, HitTest, IndexedEvents, Input, Layout, LayoutCtx, Measure,
    MeasureCtx, Render, RenderCtx, Size,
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

impl Render for StubButton {
    fn render(&self, _cx: &mut RenderCtx<'_>) {}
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

impl<T: Render> Render for StubRow<T> {
    fn render(&self, cx: &mut RenderCtx<'_>) {
        for child in &self.children {
            child.render(&mut *cx);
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
#[ui(ctx = TestCtx, layout = row)]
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
#[ui(ctx = TestCtx, layout = row)]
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
#[ui(ctx = TestCtx, layout = row)]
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
#[ui(ctx = TestCtx, layout = row, on_click_background = Self::on_background)]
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
#[ui(ctx = TestCtx, layout = stack)]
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
#[ui(ctx = TestCtx)]
enum Dialog {
    None,
    Button(StubButton),
}

#[derive(Widget)]
#[ui(ctx = TestCtx)]
enum ComposedDialog {
    None,
    Form {
        #[ui(widget)]
        save: StubButton,
    },
}

#[derive(Widget)]
#[ui(ctx = TestCtx)]
struct Generic<T> {
    #[ui(widget)]
    child: T,
}

#[derive(Widget)]
#[ui(ctx = TestCtx)]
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
#[ui(ctx = TestCtx)]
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

impl Render for CountingButton {
    fn render(&self, _cx: &mut RenderCtx<'_>) {}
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
