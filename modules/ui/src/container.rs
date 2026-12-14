//! Layout containers.
//!
//! `Row` and `Columns` own a vector of children and arrange it along one axis;
//! `Panel` fills the rectangle its parent assigns and paints an optional
//! background; `Center` centres a box of a preferred size; `Dialog` adds a title
//! and chrome to one child; `Stack` gives every child the same window rectangle.
//!
//! A container owns its arrangement, gap, cross-axis alignment and flex weight
//! and iterates its children directly, so the measure and layout contexts do not
//! carry layout parameters. Layout is constraint-free: a sequence that does not
//! fit overflows its parent, because nothing clips.

use ccineud_util::math::{Rect, Rgba, Vec2};

use crate::input::{Click, ClickEvent, Input, InputEvent};
use crate::paint::{Painter, Size, Theme};
use crate::seq::IndexedEvents;
use crate::widget::{Align, Axis, Focus, HitTest, Layout, LayoutCtx, Measure, MeasureCtx, Render};

/// Horizontal sequence.
#[derive(Clone, Debug, PartialEq)]
pub struct Row<T> {
    /// Children in drawing order.
    pub children: Vec<T>,
    /// Space between adjacent children in logical pixels.
    pub gap: f32,
    /// Cross-axis alignment of every child.
    pub align: Align,
    /// Share of the leftover width the stretchable children take; zero keeps
    /// every child at its measured width.
    pub flex: f32,
}

/// Vertical sequence.
#[derive(Clone, Debug, PartialEq)]
pub struct Columns<T> {
    /// Children in drawing order.
    pub children: Vec<T>,
    /// Space between adjacent children in logical pixels.
    pub gap: f32,
    /// Cross-axis alignment of every child.
    pub align: Align,
    /// Share of the leftover height the stretchable children take; zero keeps
    /// every child at its measured height.
    pub flex: f32,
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

/// Panel that fills the rectangle assigned by its parent.
///
/// Layout stores the rectangle and lays the child out inside it, so the panel
/// follows whatever space the parent gives it. The panel paints its background,
/// hit tests and gates clicks with that rectangle.
#[derive(Clone, Debug, PartialEq)]
pub struct Panel<T> {
    /// Rectangle assigned by `layout`.
    pub rect: Rect,
    /// Background fill, if any.
    pub background: Option<Rgba>,
    /// Panel content.
    pub child: T,
}

/// Box of a preferred size centred in the rectangle assigned by the parent.
///
/// The box is clamped to the parent rectangle and the child is laid out inside
/// the box, so a child fills the box instead of the parent. Measuring reports
/// the preferred size without measuring the child.
#[derive(Clone, Debug, PartialEq)]
pub struct Center<T> {
    /// Preferred size of the box in logical pixels.
    pub size: Vec2<f32>,
    /// Content of the box.
    pub child: T,
}

/// Overlay that passes the same rectangle to every child.
#[derive(Clone, Debug, PartialEq)]
pub struct Stack<T> {
    /// Children in drawing order.
    pub children: Vec<T>,
}

/// Main-axis extents of the children of a flex sequence.
///
/// Every child keeps its base extent; the space left in `available` after the
/// bases and the gaps is shared by the children with a positive weight in
/// proportion to it. A negative leftover gives nothing: a sequence that does not
/// fit keeps its bases and overflows, because layout never shrinks a child below
/// its measured size.
pub fn flex_sizes(available: f32, bases: &[f32], weights: &[f32], gap: f32) -> Vec<f32> {
    debug_assert_eq!(bases.len(), weights.len());
    let fixed: f32 = bases.iter().sum::<f32>() + gap * bases.len().saturating_sub(1) as f32;
    let free = (available - fixed).max(0.0);
    let total: f32 = weights.iter().sum();
    let mut sizes = bases.to_vec();
    if total > 0.0 {
        for (size, weight) in sizes.iter_mut().zip(weights.iter()) {
            *size += free * weight / total;
        }
    }
    sizes
}

/// Cross-axis range of one child of a row or column.
///
/// The child takes `extent` logical pixels placed by `align` between `min` and
/// `max`. `Align::Stretch` takes the whole range only when the child is
/// stretchable on that axis; otherwise the child is placed at the start.
pub fn align_cross(align: Align, min: f32, max: f32, extent: f32, stretchable: bool) -> (f32, f32) {
    match align {
        Align::Start => (min, min + extent),
        Align::Center => {
            let center = (min + max) * 0.5;
            (center - extent * 0.5, center + extent * 0.5)
        }
        Align::End => (max - extent, max),
        Align::Stretch if stretchable => (min, max),
        Align::Stretch => (min, min + extent),
    }
}

/// Whether a sequence container puts extra space along `axis` to use.
///
/// Along the main axis the space reaches the stretchable children only when the
/// container gives them a positive weight. On the cross axis the alignment
/// decides: `Start` leaves the space unused, `Center` and `End` position the
/// children in it, and `Stretch` hands it to the stretchable children.
fn sequence_stretchable<T: Measure>(
    main: Axis,
    align: Align,
    flex: f32,
    axis: Axis,
    children: &[T],
) -> bool {
    if axis == main {
        flex > 0.0 && children.iter().any(|child| child.stretchable(axis))
    } else if children.is_empty() {
        false
    } else {
        match align {
            Align::Start => false,
            Align::Center | Align::End => true,
            Align::Stretch => children.iter().any(|child| child.stretchable(axis)),
        }
    }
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

    /// See [`sequence_stretchable`].
    fn stretchable(&self, axis: Axis) -> bool {
        sequence_stretchable(Axis::Row, self.align, self.flex, axis, &self.children)
    }
}

impl<T: Measure + Layout> Layout for Row<T> {
    /// Places the children left to right, gives the leftover width to the
    /// stretchable children in proportion to their weight, and aligns them
    /// across the parent height.
    fn layout(&mut self, rect: Rect, cx: &mut LayoutCtx<'_>) {
        let measured: Vec<Size> = self
            .children
            .iter()
            .map(|child| {
                child.measure(&mut MeasureCtx {
                    text: cx.text,
                    scale: cx.scale,
                    font_size: cx.font_size,
                })
            })
            .collect();
        let bases: Vec<f32> = measured.iter().map(|size| size.w).collect();
        let weights: Vec<f32> = self
            .children
            .iter()
            .map(|child| {
                if child.stretchable(Axis::Row) {
                    self.flex
                } else {
                    0.0
                }
            })
            .collect();
        let extents = flex_sizes(rect.max.x - rect.min.x, &bases, &weights, self.gap);
        let mut cursor = rect.min.x;
        for ((child, size), extent) in self.children.iter_mut().zip(measured).zip(extents) {
            let (top, bottom) = align_cross(
                self.align,
                rect.min.y,
                rect.max.y,
                size.h,
                child.stretchable(Axis::Column),
            );
            let child_rect = Rect {
                min: Vec2::new(cursor, top),
                max: Vec2::new(cursor + extent, bottom),
            };
            child.layout(child_rect, &mut *cx);
            cursor += extent + self.gap;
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

    /// See [`sequence_stretchable`].
    fn stretchable(&self, axis: Axis) -> bool {
        sequence_stretchable(Axis::Column, self.align, self.flex, axis, &self.children)
    }
}

impl<T: Measure + Layout> Layout for Columns<T> {
    /// Places the children top to bottom, gives the leftover height to the
    /// stretchable children in proportion to their weight, and aligns them
    /// across the parent width.
    fn layout(&mut self, rect: Rect, cx: &mut LayoutCtx<'_>) {
        let measured: Vec<Size> = self
            .children
            .iter()
            .map(|child| {
                child.measure(&mut MeasureCtx {
                    text: cx.text,
                    scale: cx.scale,
                    font_size: cx.font_size,
                })
            })
            .collect();
        let bases: Vec<f32> = measured.iter().map(|size| size.h).collect();
        let weights: Vec<f32> = self
            .children
            .iter()
            .map(|child| {
                if child.stretchable(Axis::Column) {
                    self.flex
                } else {
                    0.0
                }
            })
            .collect();
        let extents = flex_sizes(rect.max.y - rect.min.y, &bases, &weights, self.gap);
        let mut cursor = rect.min.y;
        for ((child, size), extent) in self.children.iter_mut().zip(measured).zip(extents) {
            let (left, right) = align_cross(
                self.align,
                rect.min.x,
                rect.max.x,
                size.w,
                child.stretchable(Axis::Row),
            );
            let child_rect = Rect {
                min: Vec2::new(left, cursor),
                max: Vec2::new(right, cursor + extent),
            };
            child.layout(child_rect, &mut *cx);
            cursor += extent + self.gap;
        }
    }
}

macro_rules! sequence_container {
    ($ty:ident) => {
        impl<R: Painter, C: ?Sized, T: Render<R, C>> Render<R, C> for $ty<T> {
            /// Renders the children in order.
            fn render(&self, theme: &Theme, renderer: &mut R, ctx: &C) {
                for child in &self.children {
                    child.render(theme, renderer, ctx);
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

impl<R: Painter, C: ?Sized, T: Render<R, C>> Render<R, C> for Dialog<T> {
    fn render(&self, _theme: &Theme, _renderer: &mut R, _ctx: &C) {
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

impl<T: Measure> Measure for Panel<T> {
    /// The panel is as large as its child.
    fn measure(&self, cx: &mut MeasureCtx<'_>) -> Size {
        self.child.measure(cx)
    }

    /// A panel paints and gates its whole rectangle.
    fn stretchable(&self, _axis: Axis) -> bool {
        true
    }
}

impl<T: Layout> Layout for Panel<T> {
    /// Stores the rectangle assigned by the parent and lays the child out
    /// inside it.
    fn layout(&mut self, rect: Rect, cx: &mut LayoutCtx<'_>) {
        self.rect = rect;
        self.child.layout(rect, cx);
    }
}

impl<R: Painter, C: ?Sized, T: Render<R, C>> Render<R, C> for Panel<T> {
    /// Fills the background, if any, and then renders the child.
    fn render(&self, theme: &Theme, renderer: &mut R, ctx: &C) {
        if let Some(background) = self.background {
            renderer.rect(self.rect, background);
        }
        self.child.render(theme, renderer, ctx);
    }
}

impl<T> HitTest for Panel<T> {
    /// The panel hits anywhere inside its rectangle.
    fn hit_test(&self, pos: Vec2<f32>) -> bool {
        self.rect.contains(pos)
    }
}

impl<T: Focus> Focus for Panel<T> {
    /// Forwards to the child.
    fn clear_focus(&mut self) {
        self.child.clear_focus();
    }

    /// Forwards to the child.
    fn is_focused(&self) -> bool {
        self.child.is_focused()
    }
}

impl<C, T: Click<C>> Click<C> for Panel<T> {
    /// Forwards the click to the child only when it lands inside the panel.
    fn on_click(&mut self, ctx: &mut C, event: &ClickEvent) {
        if self.rect.contains(event.position) {
            self.child.on_click(ctx, event);
        }
    }
}

impl<C, T: Input<C>> Input<C> for Panel<T> {
    /// Forwards the event to the child.
    fn on_input(&mut self, ctx: &mut C, event: &InputEvent) {
        self.child.on_input(ctx, event);
    }
}

impl<C, T: IndexedEvents<C>> IndexedEvents<C> for Panel<T> {
    /// Forwards to the child.
    fn hit_index(&self, pos: Vec2<f32>) -> Option<usize> {
        self.child.hit_index(pos)
    }

    /// Forwards to the child.
    fn on_click_at(&mut self, index: usize, ctx: &mut C, event: &ClickEvent) {
        self.child.on_click_at(index, ctx, event);
    }
}

impl<T: Measure> Measure for Center<T> {
    /// The preferred size; the child does not take part.
    fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
        Size {
            w: self.size.x,
            h: self.size.y,
        }
    }

    /// A centre box uses extra space to stay centred.
    fn stretchable(&self, _axis: Axis) -> bool {
        true
    }
}

impl<T: Layout> Layout for Center<T> {
    /// Centres the box in `rect` and lays the child out inside it.
    fn layout(&mut self, rect: Rect, cx: &mut LayoutCtx<'_>) {
        let available = Size {
            w: (rect.max.x - rect.min.x).max(0.0),
            h: (rect.max.y - rect.min.y).max(0.0),
        };
        let size = Size {
            w: self.size.x.max(0.0).min(available.w),
            h: self.size.y.max(0.0).min(available.h),
        };
        let min = Vec2::new(
            rect.min.x + (available.w - size.w) * 0.5,
            rect.min.y + (available.h - size.h) * 0.5,
        );
        let max = Vec2::new(min.x + size.w, min.y + size.h);
        self.child.layout(Rect { min, max }, cx);
    }
}

impl<R: Painter, C: ?Sized, T: Render<R, C>> Render<R, C> for Center<T> {
    /// Renders the child.
    fn render(&self, theme: &Theme, renderer: &mut R, ctx: &C) {
        self.child.render(theme, renderer, ctx);
    }
}

impl<T: HitTest> HitTest for Center<T> {
    /// Only the child hits; an empty child does not swallow pointer input.
    fn hit_test(&self, pos: Vec2<f32>) -> bool {
        self.child.hit_test(pos)
    }
}

impl<T: Focus> Focus for Center<T> {
    /// Forwards to the child.
    fn clear_focus(&mut self) {
        self.child.clear_focus();
    }

    /// Forwards to the child.
    fn is_focused(&self) -> bool {
        self.child.is_focused()
    }
}

impl<C, T: Click<C>> Click<C> for Center<T> {
    /// Forwards the click to the child, which gates it with its own rectangle.
    fn on_click(&mut self, ctx: &mut C, event: &ClickEvent) {
        self.child.on_click(ctx, event);
    }
}

impl<C, T: Input<C>> Input<C> for Center<T> {
    /// Forwards the event to the child.
    fn on_input(&mut self, ctx: &mut C, event: &InputEvent) {
        self.child.on_input(ctx, event);
    }
}

impl<C, T: IndexedEvents<C>> IndexedEvents<C> for Center<T> {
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

    /// Every child gets the whole rectangle, so any of them may use it.
    fn stretchable(&self, axis: Axis) -> bool {
        self.children.iter().any(|child| child.stretchable(axis))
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

impl<R: Painter, C: ?Sized, T: Render<R, C>> Render<R, C> for Stack<T> {
    /// Renders the children in order, the last one on top.
    fn render(&self, theme: &Theme, renderer: &mut R, ctx: &C) {
        for child in &self.children {
            child.render(theme, renderer, ctx);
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
    use super::{Center, Columns, Panel, Row, Stack};
    use crate::controls::Label;
    use crate::paint::{Painter, Size, TextMetrics};
    use crate::seq::IndexedEvents;
    use crate::widget::Widget;
    use ccineud_util::math::{Rect, Rgba, Vec2};

    struct TestPainter;

    impl TextMetrics for TestPainter {
        fn measure(&self, text: &str, size: f32) -> Size {
            Size {
                w: text.chars().count() as f32 * size * 0.5,
                h: size,
            }
        }
    }

    impl Painter for TestPainter {
        fn rect(&mut self, _rect: Rect, _color: Rgba) {}

        fn line(&mut self, _from: Vec2<f32>, _to: Vec2<f32>, _width: f32, _color: Rgba) {}

        fn text(&mut self, _pos: Vec2<f32>, _text: &str, _size: f32, _color: Rgba) {}
    }

    fn assert_widget<R: Painter, RC: ?Sized, EC, T: Widget<R, RC, EC>>() {}

    fn assert_indexed<C, T: IndexedEvents<C>>() {}

    #[test]
    fn collections_and_containers_are_widgets() {
        assert_widget::<TestPainter, (), (), Vec<Label>>();
        assert_widget::<TestPainter, (), (), (Label, Label)>();
        assert_widget::<TestPainter, (), (), Row<Label>>();
        assert_widget::<TestPainter, (), (), Columns<Label>>();
        assert_widget::<TestPainter, (), (), Stack<Label>>();
        assert_widget::<TestPainter, (), (), Panel<Label>>();
        assert_widget::<TestPainter, (), (), Center<Label>>();
        assert_indexed::<(), Row<Label>>();
        assert_indexed::<(), Columns<Label>>();
        assert_indexed::<(), Stack<Label>>();
        assert_indexed::<(), Panel<Vec<Label>>>();
        assert_indexed::<(), Center<Vec<Label>>>();
    }
}
