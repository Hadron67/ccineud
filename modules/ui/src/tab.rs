//! Tab host: a title strip above the content of the active page.
//!
//! [`TabHost`] owns the tabs, the active index and the close requests; it does
//! not know what a tab means to the application. Content stays in its tab for
//! its whole life, so switching tabs never moves a page: only the active one is
//! laid out and rendered, and the others keep their state untouched.
//!
//! A click on the strip selects a tab of the next frame instead of this one:
//! [`TabHost::begin_frame`] applies it, so layout, hit testing and rendering of
//! one frame always agree on the active page. A click on the close control only
//! records a request; the application drains it with
//! [`TabHost::take_close_request`] and removes the tab once the authority
//! confirms the close.

use ccineud_util::math::{Rect, Vec2};

use crate::input::{Click, ClickEvent, Input, InputEvent};
use crate::paint::{Painter, Size, Theme};
use crate::widget::{Axis, Focus, HitTest, Layout, LayoutCtx, Measure, MeasureCtx, Render};

/// Height of the title strip in logical pixels.
const STRIP_HEIGHT: f32 = 26.0;
/// Inner space between a title and the tab border, per side.
const TAB_PADDING: f32 = 12.0;
/// Space between two adjacent tabs.
const TAB_GAP: f32 = 4.0;
/// Width of the close control at the right end of a closable tab.
const CLOSE_WIDTH: f32 = 20.0;
/// Width of the accent line marking the active tab.
const ACTIVE_LINE: f32 = 2.0;

/// One tab of a [`TabHost`].
pub struct Tab<T> {
    /// Title on the strip.
    pub title: String,
    /// Whether the strip shows a close control.
    pub closeable: bool,
    /// Page content.
    pub content: T,
    /// Rectangle of the tab on the strip, filled by `layout`.
    rect: Rect,
    /// Rectangle of the close control; empty when the tab is not closable.
    close_rect: Rect,
}

impl<T> Tab<T> {
    /// A tab with its strip geometry still unassigned.
    pub fn new(title: impl Into<String>, closeable: bool, content: T) -> Tab<T> {
        Tab {
            title: title.into(),
            closeable,
            content,
            rect: Rect::EMPTY,
            close_rect: Rect::EMPTY,
        }
    }
}

/// A strip of tabs over the content of the active one.
pub struct TabHost<T> {
    tabs: Vec<Tab<T>>,
    active: Option<usize>,
    /// Tab selected by the input pass; applied by the next `begin_frame`.
    pending_active: Option<usize>,
    /// Close control clicked by the input pass; drained by the application.
    close_requested: Option<usize>,
    /// Rectangle assigned by the parent.
    rect: Rect,
}

impl<T> TabHost<T> {
    /// An empty host.
    pub fn new() -> TabHost<T> {
        TabHost {
            tabs: Vec::new(),
            active: None,
            pending_active: None,
            close_requested: None,
            rect: Rect::EMPTY,
        }
    }

    /// The tabs in strip order.
    pub fn tabs(&self) -> &[Tab<T>] {
        &self.tabs
    }

    /// The tabs in strip order, for the application to update titles and
    /// closeability in place.
    pub fn tabs_mut(&mut self) -> &mut [Tab<T>] {
        &mut self.tabs
    }

    /// The tab at `index`, if any.
    pub fn tab(&self, index: usize) -> Option<&Tab<T>> {
        self.tabs.get(index)
    }

    /// The active tab, if any.
    pub fn active(&self) -> Option<&Tab<T>> {
        self.active.and_then(|index| self.tabs.get(index))
    }

    /// Content of the active tab, if any.
    pub fn active_content(&self) -> Option<&T> {
        self.active().map(|tab| &tab.content)
    }

    /// Appends `tab`, activating it when the host was empty; returns its index.
    pub fn push(&mut self, tab: Tab<T>) -> usize {
        let index = self.tabs.len();
        self.tabs.push(tab);
        if self.active.is_none() {
            self.active = Some(index);
        }
        index
    }

    /// Activates the tab at `index` immediately; an out-of-range index is
    /// ignored.
    pub fn activate(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = Some(index);
        }
    }

    /// Removes the tab at `index`.
    ///
    /// Removing the active tab activates the next one at the same position, or
    /// the previous one when it was the last; removing a tab before the active
    /// one shifts the active index down. Pending selection and close request
    /// entries follow the same shift and disappear with their tab.
    pub fn remove(&mut self, index: usize) -> Option<Tab<T>> {
        if index >= self.tabs.len() {
            return None;
        }
        let tab = self.tabs.remove(index);
        self.active = match self.active {
            Some(active) if active == index => {
                if index < self.tabs.len() {
                    Some(index)
                } else if index > 0 {
                    Some(index - 1)
                } else {
                    None
                }
            }
            Some(active) if active > index => Some(active - 1),
            active => active,
        };
        let len = self.tabs.len();
        self.pending_active = shifted(self.pending_active, index, len);
        self.close_requested = shifted(self.close_requested, index, len);
        Some(tab)
    }

    /// Applies the tab selection of the previous input pass.
    pub fn begin_frame(&mut self) {
        if let Some(index) = self.pending_active.take() {
            if index < self.tabs.len() {
                self.active = Some(index);
            }
        }
    }

    /// Takes the close request of this frame; the host never removes a tab
    /// itself.
    pub fn take_close_request(&mut self) -> Option<usize> {
        self.close_requested.take()
    }

    /// Rectangle of the title strip.
    fn strip(&self) -> Rect {
        Rect {
            min: self.rect.min,
            max: Vec2::new(self.rect.max.x, self.rect.min.y + STRIP_HEIGHT),
        }
    }

    /// Rectangle of the page area below the strip.
    fn page(&self) -> Rect {
        Rect {
            min: Vec2::new(self.rect.min.x, self.rect.min.y + STRIP_HEIGHT),
            max: self.rect.max,
        }
    }

    /// Width of one tab with the given title width.
    fn tab_width(closeable: bool, text_width: f32) -> f32 {
        let close = if closeable { CLOSE_WIDTH } else { 0.0 };
        text_width + TAB_PADDING * 2.0 + close
    }
}

impl<T> Default for TabHost<T> {
    /// An empty host, like [`TabHost::new`].
    fn default() -> TabHost<T> {
        TabHost::new()
    }
}

/// Index after one tab removal: entries after it shift, the removed entry
/// disappears.
fn shifted(index: Option<usize>, removed: usize, len: usize) -> Option<usize> {
    match index {
        Some(index) if index > removed => Some(index - 1),
        Some(index) if index == removed => None,
        Some(index) if index < len => Some(index),
        _ => None,
    }
}

impl<T: Measure> Measure for TabHost<T> {
    /// The strip plus the active page; an empty host wants no space.
    fn measure(&self, cx: &mut MeasureCtx<'_>) -> Size {
        if self.tabs.is_empty() {
            return Size::default();
        }
        let mut size = Size {
            w: 0.0,
            h: STRIP_HEIGHT,
        };
        for (index, tab) in self.tabs.iter().enumerate() {
            if index > 0 {
                size.w += TAB_GAP;
            }
            let text = cx.text.measure(&tab.title, cx.font_size);
            size.w += TabHost::<T>::tab_width(tab.closeable, text.w);
        }
        if let Some(tab) = self.active() {
            let page = tab.content.measure(cx);
            size.w = size.w.max(page.w);
            size.h += page.h;
        }
        size
    }

    /// The host always takes the rectangle its parent gives it.
    fn stretchable(&self, _axis: Axis) -> bool {
        true
    }
}

impl<T: Measure + Layout> Layout for TabHost<T> {
    /// Places the strip, fills the tab rectangles and lays out the active page
    /// only; inactive pages keep the rectangle they had.
    fn layout(&mut self, rect: Rect, cx: &mut LayoutCtx<'_>) {
        self.rect = rect;
        let strip = self.strip();
        let mut cursor = strip.min.x;
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            if index > 0 {
                cursor += TAB_GAP;
            }
            let text = cx.text.measure(&tab.title, cx.font_size);
            let width = TabHost::<T>::tab_width(tab.closeable, text.w);
            tab.rect = Rect {
                min: Vec2::new(cursor, strip.min.y),
                max: Vec2::new(cursor + width, strip.max.y),
            };
            tab.close_rect = if tab.closeable {
                Rect {
                    min: Vec2::new(cursor + width - CLOSE_WIDTH, strip.min.y),
                    max: Vec2::new(cursor + width, strip.max.y),
                }
            } else {
                Rect::EMPTY
            };
            cursor += width;
        }
        let page = self.page();
        if let Some(index) = self.active {
            if let Some(tab) = self.tabs.get_mut(index) {
                tab.content.layout(page, cx);
            }
        }
    }
}

impl<R: Painter, C: ?Sized, T: Render<R, C>> Render<R, C> for TabHost<T> {
    /// Draws the strip and then the active page.
    fn render(&self, theme: &Theme, renderer: &mut R, ctx: &C) {
        if self.tabs.is_empty() {
            return;
        }
        let strip = self.strip();
        renderer.rect(strip, theme.panel);
        for (index, tab) in self.tabs.iter().enumerate() {
            let baseline = tab.rect.center().y + theme.font_size * 0.35;
            let pos = Vec2::new(tab.rect.min.x + TAB_PADDING, baseline);
            renderer.text(pos, &tab.title, theme.font_size, theme.text);
            if tab.closeable {
                renderer.rect(tab.close_rect, theme.panel);
                let size = renderer.measure("\u{d7}", theme.font_size);
                let pos = Vec2::new(
                    tab.close_rect.center().x - size.w * 0.5,
                    tab.close_rect.center().y + theme.font_size * 0.35,
                );
                renderer.text(pos, "\u{d7}", theme.font_size, theme.text);
            }
            if Some(index) == self.active {
                renderer.line(
                    Vec2::new(tab.rect.min.x, strip.max.y - ACTIVE_LINE * 0.5),
                    Vec2::new(tab.rect.max.x, strip.max.y - ACTIVE_LINE * 0.5),
                    ACTIVE_LINE,
                    theme.accent,
                );
            }
        }
        if let Some(index) = self.active {
            if let Some(tab) = self.tabs.get(index) {
                tab.content.render(theme, renderer, ctx);
            }
        }
    }
}

impl<T> HitTest for TabHost<T> {
    /// The whole host takes pointer hits; the click handler separates the strip
    /// from the page area.
    fn hit_test(&self, pos: Vec2<f32>) -> bool {
        self.rect.contains(pos)
    }
}

impl<T: Focus> Focus for TabHost<T> {
    /// Clears the focus of every page.
    fn clear_focus(&mut self) {
        for tab in &mut self.tabs {
            tab.content.clear_focus();
        }
    }

    /// Whether any page holds focus.
    fn is_focused(&self) -> bool {
        self.tabs.iter().any(|tab| tab.content.is_focused())
    }
}

impl<C, T: Click<C>> Click<C> for TabHost<T> {
    /// Selects or closes the clicked tab; a click below the strip goes to the
    /// active page.
    fn on_click(&mut self, ctx: &mut C, event: &ClickEvent) {
        let pos = event.position;
        if !self.rect.contains(pos) {
            return;
        }
        if self.strip().contains(pos) {
            for (index, tab) in self.tabs.iter().enumerate() {
                if !tab.rect.contains(pos) {
                    continue;
                }
                if tab.closeable && tab.close_rect.contains(pos) {
                    self.close_requested = Some(index);
                } else {
                    self.pending_active = Some(index);
                }
                return;
            }
            return;
        }
        if let Some(index) = self.active {
            if let Some(tab) = self.tabs.get_mut(index) {
                tab.content.on_click(ctx, event);
            }
        }
    }
}

impl<C, T: Input<C>> Input<C> for TabHost<T> {
    /// Forwards keyboard and text input to the active page.
    fn on_input(&mut self, ctx: &mut C, event: &InputEvent) {
        if let Some(index) = self.active {
            if let Some(tab) = self.tabs.get_mut(index) {
                tab.content.on_input(ctx, event);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Tab, TabHost, STRIP_HEIGHT};
    use crate::input::{Click, ClickEvent, Input, InputEvent};
    use crate::paint::{Painter, Size, TextMetrics, Theme};
    use crate::widget::{Focus, HitTest, Layout, LayoutCtx, Measure, MeasureCtx, Render};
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
        rects: Vec<Rect>,
        lines: usize,
        texts: Vec<String>,
    }

    impl TextMetrics for RecordingPainter {
        fn measure(&self, text: &str, size: f32) -> Size {
            TestMetrics.measure(text, size)
        }
    }

    impl Painter for RecordingPainter {
        fn rect(&mut self, rect: Rect, _color: Rgba) {
            self.rects.push(rect);
        }

        fn line(&mut self, _from: Vec2<f32>, _to: Vec2<f32>, _width: f32, _color: Rgba) {
            self.lines += 1;
        }

        fn text(&mut self, _pos: Vec2<f32>, text: &str, _size: f32, _color: Rgba) {
            self.texts.push(text.to_owned());
        }
    }

    #[derive(Clone, Debug, PartialEq)]
    struct Page {
        color: Rgba,
        rect: Rect,
        layouts: usize,
        clicks: usize,
        inputs: usize,
    }

    impl Page {
        fn new(color: u8) -> Page {
            Page {
                color: Rgba::rgb(color, 0, 0),
                rect: Rect::EMPTY,
                layouts: 0,
                clicks: 0,
                inputs: 0,
            }
        }
    }

    impl Measure for Page {
        fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
            Size { w: 40.0, h: 20.0 }
        }
    }

    impl Layout for Page {
        fn layout(&mut self, rect: Rect, _cx: &mut LayoutCtx<'_>) {
            self.rect = rect;
            self.layouts += 1;
        }
    }

    impl<R: Painter, C: ?Sized> Render<R, C> for Page {
        fn render(&self, _theme: &Theme, renderer: &mut R, _ctx: &C) {
            renderer.rect(self.rect, self.color);
        }
    }

    impl HitTest for Page {
        fn hit_test(&self, pos: Vec2<f32>) -> bool {
            self.rect.contains(pos)
        }
    }

    impl Focus for Page {
        fn clear_focus(&mut self) {}

        fn is_focused(&self) -> bool {
            false
        }
    }

    impl Click<()> for Page {
        fn on_click(&mut self, _ctx: &mut (), _event: &ClickEvent) {
            self.clicks += 1;
        }
    }

    impl Input<()> for Page {
        fn on_input(&mut self, _ctx: &mut (), _event: &InputEvent) {
            self.inputs += 1;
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

    fn host(pages: &[u8]) -> TabHost<Page> {
        let mut host = TabHost::new();
        for color in pages {
            host.push(Tab::new(format!("tab{color}"), true, Page::new(*color)));
        }
        host
    }

    #[test]
    fn an_empty_host_wants_no_space_and_has_no_active_page() {
        let host: TabHost<Page> = TabHost::new();
        let metrics = TestMetrics;

        assert_eq!(
            host.measure(&mut measure_cx(&metrics)),
            Size { w: 0.0, h: 0.0 }
        );
        assert!(host.active().is_none());
        assert!(host.active_content().is_none());
    }

    #[test]
    fn the_first_pushed_tab_becomes_active() {
        let host = host(&[1, 2]);

        assert_eq!(host.active_content().map(|page| page.color), {
            Some(Rgba::rgb(1, 0, 0))
        });
    }

    #[test]
    fn measure_adds_the_strip_and_the_active_page() {
        let host = host(&[1, 2]);
        let metrics = TestMetrics;
        let size = host.measure(&mut measure_cx(&metrics));

        assert_eq!(size.h, STRIP_HEIGHT + 20.0);
        assert!(size.w > 0.0, "the strip is never zero wide");
    }

    #[test]
    fn a_tab_click_is_applied_on_the_next_frame() {
        let metrics = TestMetrics;
        let mut host = host(&[1, 2]);
        host.layout(rect(0.0, 0.0, 400.0, 300.0), &mut layout_cx(&metrics));

        let second = host.tabs()[1].rect;
        host.on_click(&mut (), &click(second.center().x, second.center().y));
        assert_eq!(
            host.active_content().map(|page| page.color),
            Some(Rgba::rgb(1, 0, 0)),
            "the selection is not applied during the input pass"
        );

        host.begin_frame();
        assert_eq!(host.active_content().map(|page| page.color), {
            Some(Rgba::rgb(2, 0, 0))
        });
    }

    #[test]
    fn a_pending_selection_of_a_removed_tab_is_discarded() {
        let metrics = TestMetrics;
        let mut host = host(&[1, 2, 3]);
        host.layout(rect(0.0, 0.0, 400.0, 300.0), &mut layout_cx(&metrics));

        let last = host.tabs()[2].rect;
        host.on_click(&mut (), &click(last.center().x, last.center().y));
        host.remove(2);
        host.begin_frame();

        assert_eq!(
            host.active_content().map(|page| page.color),
            Some(Rgba::rgb(1, 0, 0)),
            "the active page is kept when the pending index is gone"
        );
    }

    #[test]
    fn a_close_click_requests_removal_and_keeps_the_tab() {
        let metrics = TestMetrics;
        let mut host = host(&[1, 2]);
        host.layout(rect(0.0, 0.0, 400.0, 300.0), &mut layout_cx(&metrics));

        let close = host.tabs()[1].close_rect;
        host.on_click(&mut (), &click(close.center().x, close.center().y));

        assert_eq!(host.tabs().len(), 2);
        assert_eq!(host.take_close_request(), Some(1));
        assert_eq!(host.take_close_request(), None);
        assert_eq!(
            host.active_content().map(|page| page.color),
            Some(Rgba::rgb(1, 0, 0))
        );
    }

    #[test]
    fn removing_the_active_tab_falls_back_to_the_next_or_the_previous() {
        let mut host = host(&[1, 2, 3]);
        host.activate(1);

        host.remove(1);
        assert_eq!(
            host.active_content().map(|page| page.color),
            Some(Rgba::rgb(3, 0, 0)),
            "the tab at the same position follows"
        );

        host.remove(1);
        assert_eq!(
            host.active_content().map(|page| page.color),
            Some(Rgba::rgb(1, 0, 0)),
            "the previous tab is the last resort"
        );

        host.remove(0);
        assert!(host.active().is_none());
    }

    #[test]
    fn removing_a_tab_before_the_active_one_shifts_the_index() {
        let mut host = host(&[1, 2, 3]);
        host.activate(2);

        host.remove(0);
        assert_eq!(
            host.active_content().map(|page| page.color),
            Some(Rgba::rgb(3, 0, 0))
        );
    }

    #[test]
    fn a_strip_click_is_not_forwarded_and_a_page_click_is() {
        let metrics = TestMetrics;
        let mut host = host(&[1, 2]);
        host.layout(rect(0.0, 0.0, 400.0, 300.0), &mut layout_cx(&metrics));

        let first = host.tabs()[0].rect;
        host.on_click(&mut (), &click(first.center().x, first.center().y));
        assert_eq!(host.tabs()[0].content.clicks, 0);
        assert_eq!(host.tabs()[1].content.clicks, 0);

        host.on_click(&mut (), &click(200.0, 200.0));
        assert_eq!(host.tabs()[0].content.clicks, 1);
        assert_eq!(host.tabs()[1].content.clicks, 0);
    }

    #[test]
    fn input_reaches_only_the_active_page() {
        let mut host = host(&[1, 2]);
        host.on_input(&mut (), &InputEvent::PointerLeft);

        assert_eq!(host.tabs()[0].content.inputs, 1);
        assert_eq!(host.tabs()[1].content.inputs, 0);
    }

    #[test]
    fn only_the_active_page_is_laid_out_and_rendered() {
        let metrics = TestMetrics;
        let mut host = host(&[1, 2]);
        host.layout(rect(0.0, 0.0, 400.0, 300.0), &mut layout_cx(&metrics));

        assert_eq!(host.tabs()[0].content.layouts, 1);
        assert_eq!(host.tabs()[1].content.layouts, 0);

        let theme = Theme {
            font_size: FONT,
            ..Theme::default()
        };
        let mut painter = RecordingPainter::default();
        host.render(&theme, &mut painter, &());

        assert!(
            painter.rects.contains(&rect(0.0, 0.0, 400.0, STRIP_HEIGHT)),
            "the strip background is drawn first: {:?}",
            painter.rects
        );
        assert!(painter.rects.contains(&host.tabs()[0].content.rect));
        assert!(
            !painter.rects.contains(&host.tabs()[1].content.rect),
            "the inactive page is not rendered: {:?}",
            painter.rects
        );
        assert_eq!(
            painter.texts,
            vec![
                "tab1".to_owned(),
                "\u{d7}".to_owned(),
                "tab2".to_owned(),
                "\u{d7}".to_owned()
            ]
        );
    }

    #[test]
    fn the_page_takes_the_area_below_the_strip() {
        let metrics = TestMetrics;
        let mut host = host(&[1]);
        host.layout(rect(0.0, 0.0, 400.0, 300.0), &mut layout_cx(&metrics));

        assert_eq!(
            host.tabs()[0].content.rect,
            rect(0.0, STRIP_HEIGHT, 400.0, 300.0)
        );
        assert_eq!(
            host.tabs()[0].rect,
            rect(0.0, 0.0, 4.0 * FONT * 0.5 + 24.0 + 20.0, STRIP_HEIGHT),
            "the tab is wide enough for its title, padding and close control"
        );
    }

    #[test]
    fn switching_tabs_keeps_the_inactive_page_state() {
        let metrics = TestMetrics;
        let mut host = host(&[1, 2]);
        host.layout(rect(0.0, 0.0, 400.0, 300.0), &mut layout_cx(&metrics));
        let first_rect = host.tabs()[0].content.rect;

        host.activate(1);
        host.layout(rect(0.0, 0.0, 400.0, 300.0), &mut layout_cx(&metrics));

        assert_eq!(host.tabs()[0].content.rect, first_rect);
        assert_eq!(host.tabs()[0].content.layouts, 1);
        assert_eq!(host.tabs()[1].content.layouts, 1);
    }
}
