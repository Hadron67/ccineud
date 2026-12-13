//! Layout containers.
//!
//! `Row` and `Columns` own a vector of children and arrange it along one axis;
//! `Region` is the absolute-positioned cell the shell uses for its panels;
//! `Dialog` adds a title and chrome to one child; `Stack` gives every child the
//! same window rectangle.
//!
//! A container owns its arrangement and gap and iterates its children directly,
//! so the measure and layout contexts do not carry layout parameters.

use ccineud_util::math::{Rect, Rgba, Vec2};

use crate::input::{Click, ClickEvent, Input, InputEvent};
use crate::paint::Size;
use crate::seq::IndexedEvents;
use crate::widget::{Focus, HitTest, Layout, LayoutCtx, Measure, MeasureCtx, Render, RenderCtx};

/// Horizontal sequence.
#[derive(Clone, Debug, PartialEq)]
pub struct Row<T> {
    /// Children in drawing order.
    pub children: Vec<T>,
    /// Space between adjacent children in logical pixels.
    pub gap: f32,
}

/// Vertical sequence.
#[derive(Clone, Debug, PartialEq)]
pub struct Columns<T> {
    /// Children in drawing order.
    pub children: Vec<T>,
    /// Space between adjacent children in logical pixels.
    pub gap: f32,
}

/// Titled dialog around one child.
#[derive(Clone, Debug, PartialEq)]
pub struct Dialog<T> {
    /// Dialog title, owned by the container rather than the content.
    pub title: String,
    /// Dialog content.
    pub child: T,
    /// Position and size assigned by the shell.
    pub rect: Rect,
}

/// Absolutely positioned panel with an optional background.
///
/// The shell owns `rect` and updates it every frame; `Layout` ignores the
/// rectangle passed by the parent and lays the child out inside `self.rect`.
/// The region hit-tests and renders with its own rectangle.
#[derive(Clone, Debug, PartialEq)]
pub struct Region<T> {
    /// Position and size assigned by the shell.
    pub rect: Rect,
    /// Background fill, if any.
    pub background: Option<Rgba>,
    /// Panel content.
    pub child: T,
}

/// Overlay that passes the same rectangle to every child.
#[derive(Clone, Debug, PartialEq)]
pub struct Stack<T> {
    /// Children in drawing order.
    pub children: Vec<T>,
}

impl<T: Measure> Measure for Row<T> {
    /// Widths and gaps sum up, the height takes the maximum.
    fn measure(&self, cx: &mut MeasureCtx<'_>) -> Size {
        let mut width = 0.0f32;
        let mut height = 0.0f32;
        for (index, child) in self.children.iter().enumerate() {
            if index > 0 {
                width += self.gap;
            }
            let size = child.measure(&mut *cx);
            width += size.w;
            height = height.max(size.h);
        }
        Size {
            w: width,
            h: height,
        }
    }
}

impl<T: Measure + Layout> Layout for Row<T> {
    /// Places the measured children left to right, stretched to the parent
    /// height, separated by `gap`.
    fn layout(&mut self, rect: Rect, cx: &mut LayoutCtx<'_>) {
        let mut cursor = rect.min.x;
        for child in self.children.iter_mut() {
            let size = child.measure(&mut MeasureCtx {
                text: cx.text,
                scale: cx.scale,
                font_size: cx.font_size,
            });
            let child_rect = Rect::from_corners(
                Vec2::new(cursor, rect.min.y),
                Vec2::new(cursor + size.w, rect.max.y),
            );
            child.layout(child_rect, &mut *cx);
            cursor += size.w + self.gap;
        }
    }
}

impl<T: Measure> Measure for Columns<T> {
    /// Heights and gaps sum up, the width takes the maximum.
    fn measure(&self, cx: &mut MeasureCtx<'_>) -> Size {
        let mut width = 0.0f32;
        let mut height = 0.0f32;
        for (index, child) in self.children.iter().enumerate() {
            if index > 0 {
                height += self.gap;
            }
            let size = child.measure(&mut *cx);
            width = width.max(size.w);
            height += size.h;
        }
        Size {
            w: width,
            h: height,
        }
    }
}

impl<T: Measure + Layout> Layout for Columns<T> {
    /// Places the measured children top to bottom, stretched to the parent
    /// width, separated by `gap`.
    fn layout(&mut self, rect: Rect, cx: &mut LayoutCtx<'_>) {
        let mut cursor = rect.min.y;
        for child in self.children.iter_mut() {
            let size = child.measure(&mut MeasureCtx {
                text: cx.text,
                scale: cx.scale,
                font_size: cx.font_size,
            });
            let child_rect = Rect::from_corners(
                Vec2::new(rect.min.x, cursor),
                Vec2::new(rect.max.x, cursor + size.h),
            );
            child.layout(child_rect, &mut *cx);
            cursor += size.h + self.gap;
        }
    }
}

macro_rules! sequence_container {
    ($ty:ident) => {
        impl<T: Render> Render for $ty<T> {
            /// Renders the children in order.
            fn render(&self, cx: &mut RenderCtx<'_>) {
                for child in &self.children {
                    child.render(&mut *cx);
                }
            }
        }

        impl<T: HitTest> HitTest for $ty<T> {
            /// Any child hits.
            fn hit_test(&self, pos: Vec2<f32>) -> bool {
                self.children.iter().any(|child| child.hit_test(pos))
            }
        }

        impl<T: Focus> Focus for $ty<T> {
            /// Clears the focus of every child.
            fn clear_focus(&mut self) {
                for child in &mut self.children {
                    child.clear_focus();
                }
            }

            /// Whether any child holds focus.
            fn is_focused(&self) -> bool {
                self.children.iter().any(|child| child.is_focused())
            }
        }

        impl<C, T: Click<C>> Click<C> for $ty<T> {
            /// Forwards the click to every child in order.
            fn on_click(&mut self, ctx: &mut C, event: &ClickEvent) {
                for child in &mut self.children {
                    child.on_click(&mut *ctx, event);
                }
            }
        }

        impl<C, T: Input<C>> Input<C> for $ty<T> {
            /// Forwards the event to every child in order.
            fn on_input(&mut self, ctx: &mut C, event: &InputEvent) {
                for child in &mut self.children {
                    child.on_input(&mut *ctx, event);
                }
            }
        }

        impl<C, T: HitTest + Click<C>> IndexedEvents<C> for $ty<T> {
            /// The last hitting child is on top.
            fn hit_index(&self, pos: Vec2<f32>) -> Option<usize> {
                self.children.iter().rposition(|child| child.hit_test(pos))
            }

            /// Forwards the click to the child at `index`; an out-of-range
            /// index is a silent no-op.
            fn on_click_at(&mut self, index: usize, ctx: &mut C, event: &ClickEvent) {
                if let Some(child) = self.children.get_mut(index) {
                    child.on_click(ctx, event);
                }
            }
        }
    };
}

sequence_container!(Row);
sequence_container!(Columns);

impl<T: Measure> Measure for Dialog<T> {
    fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
        todo!()
    }
}

impl<T: Layout> Layout for Dialog<T> {
    fn layout(&mut self, _rect: Rect, _cx: &mut LayoutCtx<'_>) {
        todo!()
    }
}

impl<T: Render> Render for Dialog<T> {
    fn render(&self, _cx: &mut RenderCtx<'_>) {
        todo!()
    }
}

impl<T: HitTest> HitTest for Dialog<T> {
    fn hit_test(&self, _pos: Vec2<f32>) -> bool {
        todo!()
    }
}

impl<T: Focus> Focus for Dialog<T> {
    fn clear_focus(&mut self) {
        todo!()
    }

    fn is_focused(&self) -> bool {
        todo!()
    }
}

impl<C, T: Click<C>> Click<C> for Dialog<T> {
    fn on_click(&mut self, _ctx: &mut C, _event: &ClickEvent) {
        todo!()
    }
}

impl<C, T: Input<C>> Input<C> for Dialog<T> {
    fn on_input(&mut self, _ctx: &mut C, _event: &InputEvent) {
        todo!()
    }
}

impl<C, T: IndexedEvents<C>> IndexedEvents<C> for Dialog<T> {
    fn hit_index(&self, _pos: Vec2<f32>) -> Option<usize> {
        todo!()
    }

    fn on_click_at(&mut self, _index: usize, _ctx: &mut C, _event: &ClickEvent) {
        todo!()
    }
}

impl<T: Measure> Measure for Region<T> {
    /// The region is as large as its child.
    fn measure(&self, cx: &mut MeasureCtx<'_>) -> Size {
        self.child.measure(cx)
    }
}

impl<T: Layout> Layout for Region<T> {
    /// Lays the child out inside the region's own rectangle; the parent's
    /// rectangle is ignored.
    fn layout(&mut self, _rect: Rect, cx: &mut LayoutCtx<'_>) {
        self.child.layout(self.rect, cx);
    }
}

impl<T: Render> Render for Region<T> {
    /// Fills the background, if any, and then renders the child.
    fn render(&self, cx: &mut RenderCtx<'_>) {
        if let Some(background) = self.background {
            cx.painter.rect(self.rect, background);
        }
        self.child.render(cx);
    }
}

impl<T> HitTest for Region<T> {
    /// The region hits anywhere inside its own rectangle.
    fn hit_test(&self, pos: Vec2<f32>) -> bool {
        self.rect.contains(pos)
    }
}

impl<T: Focus> Focus for Region<T> {
    /// Forwards to the child.
    fn clear_focus(&mut self) {
        self.child.clear_focus();
    }

    /// Forwards to the child.
    fn is_focused(&self) -> bool {
        self.child.is_focused()
    }
}

impl<C, T: Click<C>> Click<C> for Region<T> {
    /// Forwards the click to the child only when it lands inside the region.
    fn on_click(&mut self, ctx: &mut C, event: &ClickEvent) {
        if self.rect.contains(event.position) {
            self.child.on_click(ctx, event);
        }
    }
}

impl<C, T: Input<C>> Input<C> for Region<T> {
    /// Forwards the event to the child.
    fn on_input(&mut self, ctx: &mut C, event: &InputEvent) {
        self.child.on_input(ctx, event);
    }
}

impl<C, T: IndexedEvents<C>> IndexedEvents<C> for Region<T> {
    /// Forwards to the child.
    fn hit_index(&self, pos: Vec2<f32>) -> Option<usize> {
        self.child.hit_index(pos)
    }

    /// Forwards to the child.
    fn on_click_at(&mut self, index: usize, ctx: &mut C, event: &ClickEvent) {
        self.child.on_click_at(index, ctx, event);
    }
}

impl<T: Measure> Measure for Stack<T> {
    /// Width and height take the maximum over the children.
    fn measure(&self, cx: &mut MeasureCtx<'_>) -> Size {
        let mut width = 0.0f32;
        let mut height = 0.0f32;
        for child in &self.children {
            let size = child.measure(&mut *cx);
            width = width.max(size.w);
            height = height.max(size.h);
        }
        Size {
            w: width,
            h: height,
        }
    }
}

impl<T: Layout> Layout for Stack<T> {
    /// Gives every child the same rectangle.
    fn layout(&mut self, rect: Rect, cx: &mut LayoutCtx<'_>) {
        for child in &mut self.children {
            child.layout(rect, &mut *cx);
        }
    }
}

impl<T: Render> Render for Stack<T> {
    /// Renders the children in order, the last one on top.
    fn render(&self, cx: &mut RenderCtx<'_>) {
        for child in &self.children {
            child.render(&mut *cx);
        }
    }
}

impl<T: HitTest> HitTest for Stack<T> {
    /// Any child hits; later children are drawn on top.
    fn hit_test(&self, pos: Vec2<f32>) -> bool {
        self.children.iter().any(|child| child.hit_test(pos))
    }
}

impl<T: Focus> Focus for Stack<T> {
    /// Clears the focus of every child.
    fn clear_focus(&mut self) {
        for child in &mut self.children {
            child.clear_focus();
        }
    }

    /// Whether any child holds focus.
    fn is_focused(&self) -> bool {
        self.children.iter().any(|child| child.is_focused())
    }
}

impl<C, T: Click<C>> Click<C> for Stack<T> {
    /// Forwards the click to every child in order.
    fn on_click(&mut self, ctx: &mut C, event: &ClickEvent) {
        for child in &mut self.children {
            child.on_click(&mut *ctx, event);
        }
    }
}

impl<C, T: Input<C>> Input<C> for Stack<T> {
    /// Forwards the event to every child in order.
    fn on_input(&mut self, ctx: &mut C, event: &InputEvent) {
        for child in &mut self.children {
            child.on_input(&mut *ctx, event);
        }
    }
}

impl<C, T: HitTest + Click<C>> IndexedEvents<C> for Stack<T> {
    /// The last hitting child is on top.
    fn hit_index(&self, pos: Vec2<f32>) -> Option<usize> {
        self.children.iter().rposition(|child| child.hit_test(pos))
    }

    /// Forwards the click to the child at `index`; an out-of-range index is a
    /// silent no-op.
    fn on_click_at(&mut self, index: usize, ctx: &mut C, event: &ClickEvent) {
        if let Some(child) = self.children.get_mut(index) {
            child.on_click(ctx, event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Columns, Row, Stack};
    use crate::controls::Label;
    use crate::seq::IndexedEvents;
    use crate::widget::Widget;

    fn assert_widget<C, T: Widget<C>>() {}

    fn assert_indexed<C, T: IndexedEvents<C>>() {}

    #[test]
    fn collections_and_containers_are_widgets() {
        assert_widget::<(), Vec<Label>>();
        assert_widget::<(), (Label, Label)>();
        assert_widget::<(), Row<Label>>();
        assert_widget::<(), Columns<Label>>();
        assert_widget::<(), Stack<Label>>();
        assert_indexed::<(), Row<Label>>();
        assert_indexed::<(), Columns<Label>>();
        assert_indexed::<(), Stack<Label>>();
    }
}
