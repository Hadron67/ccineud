//! Transparent implementations of `Box`, `Option`, `Vec` and tuples.
//!
//! A tuple or `Vec` is a widget like any other node: it measures, lays out,
//! renders, hit tests and dispatches events. Its elements are always placed
//! left to right with no gap and keep their measured width, so they cannot use
//! extra width; their height is stretched to the parent, so they can use extra
//! height when an element can. Use `Row`, `Columns` or `Stack` when another
//! arrangement is needed. `IndexedEvents` is the element-accurate click path of
//! a `Vec`, the form a parent handler uses when it has to know which child was
//! clicked.

use ccineud_util::math::{Rect, Vec2};

use crate::input::{Click, ClickEvent, Input, InputEvent};
use crate::paint::{Painter, Size, Theme};
use crate::widget::{Axis, Focus, HitTest, Layout, LayoutCtx, Measure, MeasureCtx, Render};

/// Click dispatch that resolves the clicked child of a dynamic collection.
pub trait IndexedEvents<C> {
    /// Index of the last child that hits `pos`; later children are drawn on
    /// top.
    fn hit_index(&self, pos: Vec2<f32>) -> Option<usize>;

    /// Dispatches a click to the child at `index`.
    fn on_click_at(&mut self, index: usize, ctx: &mut C, event: &ClickEvent);
}

impl<T: Measure> Measure for Vec<T> {
    /// Widths sum up, heights take the maximum; elements have no gap.
    fn measure(&self, cx: &mut MeasureCtx<'_>) -> Size {
        let mut width = 0.0f32;
        let mut height = 0.0f32;
        for child in self {
            let size = child.measure(&mut *cx);
            width += size.w;
            height = height.max(size.h);
        }
        Size {
            w: width,
            h: height,
        }
    }

    /// The elements keep their width but share the parent height.
    fn stretchable(&self, axis: Axis) -> bool {
        axis == Axis::Column && self.iter().any(|child| child.stretchable(axis))
    }
}

impl<T: Measure + Layout> Layout for Vec<T> {
    /// Places the measured elements left to right, stretched to the parent
    /// height.
    fn layout(&mut self, rect: Rect, cx: &mut LayoutCtx<'_>) {
        let mut cursor = rect.min.x;
        for child in self.iter_mut() {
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
            cursor += size.w;
        }
    }
}

impl<R: Painter, C: ?Sized, T: Render<R, C>> Render<R, C> for Vec<T> {
    /// Renders the elements in order.
    fn render(&self, theme: &Theme, renderer: &mut R, ctx: &C) {
        for child in self {
            child.render(theme, renderer, ctx);
        }
    }
}

impl<T: HitTest> HitTest for Vec<T> {
    /// Any element hits.
    fn hit_test(&self, pos: Vec2<f32>) -> bool {
        self.iter().any(|child| child.hit_test(pos))
    }
}

impl<T: Focus> Focus for Vec<T> {
    /// Clears the focus of every element.
    fn clear_focus(&mut self) {
        for child in self {
            child.clear_focus();
        }
    }

    /// Whether any element holds focus.
    fn is_focused(&self) -> bool {
        self.iter().any(|child| child.is_focused())
    }
}

impl<C, T: Click<C>> Click<C> for Vec<T> {
    /// Forwards the click to every element in order.
    fn on_click(&mut self, ctx: &mut C, event: &ClickEvent) {
        for child in self {
            child.on_click(&mut *ctx, event);
        }
    }
}

impl<C, T: Input<C>> Input<C> for Vec<T> {
    /// Forwards the event to every element in order.
    fn on_input(&mut self, ctx: &mut C, event: &InputEvent) {
        for child in self {
            child.on_input(&mut *ctx, event);
        }
    }
}

impl<C, T: HitTest + Click<C>> IndexedEvents<C> for Vec<T> {
    /// The last hitting element is on top.
    fn hit_index(&self, pos: Vec2<f32>) -> Option<usize> {
        self.iter().rposition(|child| child.hit_test(pos))
    }

    /// Forwards the click to the element at `index`; an out-of-range index is
    /// a silent no-op.
    fn on_click_at(&mut self, index: usize, ctx: &mut C, event: &ClickEvent) {
        if let Some(child) = self.get_mut(index) {
            child.on_click(ctx, event);
        }
    }
}

impl<T: Measure + ?Sized> Measure for Box<T> {
    /// Forwards to the boxed widget.
    fn measure(&self, cx: &mut MeasureCtx<'_>) -> Size {
        (**self).measure(cx)
    }

    /// Forwards to the boxed widget.
    fn stretchable(&self, axis: Axis) -> bool {
        (**self).stretchable(axis)
    }
}

impl<T: Layout + ?Sized> Layout for Box<T> {
    /// Forwards to the boxed widget.
    fn layout(&mut self, rect: Rect, cx: &mut LayoutCtx<'_>) {
        (**self).layout(rect, cx)
    }
}

impl<R: Painter, C: ?Sized, T: Render<R, C> + ?Sized> Render<R, C> for Box<T> {
    /// Forwards to the boxed widget.
    fn render(&self, theme: &Theme, renderer: &mut R, ctx: &C) {
        (**self).render(theme, renderer, ctx)
    }
}

impl<T: HitTest + ?Sized> HitTest for Box<T> {
    /// Forwards to the boxed widget.
    fn hit_test(&self, pos: Vec2<f32>) -> bool {
        (**self).hit_test(pos)
    }
}

impl<T: Focus + ?Sized> Focus for Box<T> {
    /// Forwards to the boxed widget.
    fn clear_focus(&mut self) {
        (**self).clear_focus()
    }

    /// Forwards to the boxed widget.
    fn is_focused(&self) -> bool {
        (**self).is_focused()
    }
}

impl<C, T: Click<C> + ?Sized> Click<C> for Box<T> {
    /// Forwards to the boxed widget.
    fn on_click(&mut self, ctx: &mut C, event: &ClickEvent) {
        (**self).on_click(ctx, event)
    }
}

impl<C, T: Input<C> + ?Sized> Input<C> for Box<T> {
    /// Forwards to the boxed widget.
    fn on_input(&mut self, ctx: &mut C, event: &InputEvent) {
        (**self).on_input(ctx, event)
    }
}

impl<C, T: IndexedEvents<C> + ?Sized> IndexedEvents<C> for Box<T> {
    /// Forwards to the boxed widget.
    fn hit_index(&self, pos: Vec2<f32>) -> Option<usize> {
        (**self).hit_index(pos)
    }

    /// Forwards to the boxed widget.
    fn on_click_at(&mut self, index: usize, ctx: &mut C, event: &ClickEvent) {
        (**self).on_click_at(index, ctx, event)
    }
}

impl<T: Measure> Measure for Option<T> {
    /// `None` takes no space; `Some` forwards.
    fn measure(&self, cx: &mut MeasureCtx<'_>) -> Size {
        match self {
            Some(inner) => inner.measure(cx),
            None => Size::default(),
        }
    }

    /// `None` stretches nowhere; `Some` forwards.
    fn stretchable(&self, axis: Axis) -> bool {
        match self {
            Some(inner) => inner.stretchable(axis),
            None => false,
        }
    }
}

impl<T: Layout> Layout for Option<T> {
    /// `None` ignores the rectangle; `Some` forwards.
    fn layout(&mut self, rect: Rect, cx: &mut LayoutCtx<'_>) {
        if let Some(inner) = self {
            inner.layout(rect, cx);
        }
    }
}

impl<R: Painter, C: ?Sized, T: Render<R, C>> Render<R, C> for Option<T> {
    /// Renders the child if present.
    fn render(&self, theme: &Theme, renderer: &mut R, ctx: &C) {
        if let Some(inner) = self {
            inner.render(theme, renderer, ctx);
        }
    }
}

impl<T: HitTest> HitTest for Option<T> {
    /// `None` never hits; `Some` forwards.
    fn hit_test(&self, pos: Vec2<f32>) -> bool {
        match self {
            Some(inner) => inner.hit_test(pos),
            None => false,
        }
    }
}

impl<T: Focus> Focus for Option<T> {
    /// Clears the focus of the child if present.
    fn clear_focus(&mut self) {
        if let Some(inner) = self {
            inner.clear_focus();
        }
    }

    /// `None` never holds focus; `Some` forwards.
    fn is_focused(&self) -> bool {
        match self {
            Some(inner) => inner.is_focused(),
            None => false,
        }
    }
}

impl<C, T: Click<C>> Click<C> for Option<T> {
    /// Forwards the click if the child is present.
    fn on_click(&mut self, ctx: &mut C, event: &ClickEvent) {
        if let Some(inner) = self {
            inner.on_click(ctx, event);
        }
    }
}

impl<C, T: Input<C>> Input<C> for Option<T> {
    /// Forwards the event if the child is present.
    fn on_input(&mut self, ctx: &mut C, event: &InputEvent) {
        if let Some(inner) = self {
            inner.on_input(ctx, event);
        }
    }
}

/// Tuples are fixed horizontal runs with no gap.
macro_rules! tuple_widget {
    ($($name:ident => $binding:ident),+) => {
        impl<$($name: Measure),+> Measure for ($($name,)+) {
            /// Widths sum up, heights take the maximum; elements have no gap.
            fn measure(&self, cx: &mut MeasureCtx<'_>) -> Size {
                let ($($binding,)+) = self;
                let mut width = 0.0f32;
                let mut height = 0.0f32;
                $(
                    let size = $binding.measure(&mut *cx);
                    width += size.w;
                    height = height.max(size.h);
                )+
                Size { w: width, h: height }
            }

            /// The elements keep their width but share the parent height.
            fn stretchable(&self, axis: Axis) -> bool {
                if axis != Axis::Column {
                    return false;
                }
                let ($($binding,)+) = self;
                false $(|| $binding.stretchable(axis))+
            }
        }

        impl<$($name: Measure + Layout),+> Layout for ($($name,)+) {
            /// Places the measured elements left to right, stretched to the
            /// parent height.
            fn layout(&mut self, rect: Rect, cx: &mut LayoutCtx<'_>) {
                let ($($binding,)+) = self;
                let mut cursor = rect.min.x;
                $(
                    let size = $binding.measure(&mut MeasureCtx {
                        text: cx.text,
                        scale: cx.scale,
                        font_size: cx.font_size,
                    });
                    let child_rect = Rect::from_corners(
                        Vec2::new(cursor, rect.min.y),
                        Vec2::new(cursor + size.w, rect.max.y),
                    );
                    $binding.layout(child_rect, &mut *cx);
                    cursor += size.w;
                )+
                let _ = cursor;
            }
        }

        impl<Router: Painter, Ctx: ?Sized, $($name: Render<Router, Ctx>),+> Render<Router, Ctx> for ($($name,)+) {
            /// Renders the elements in order.
            fn render(&self, theme: &Theme, renderer: &mut Router, ctx: &Ctx) {
                let ($($binding,)+) = self;
                $($binding.render(theme, renderer, ctx);)+
            }
        }

        impl<$($name: HitTest),+> HitTest for ($($name,)+) {
            /// Any element hits.
            fn hit_test(&self, pos: Vec2<f32>) -> bool {
                let ($($binding,)+) = self;
                false $(|| $binding.hit_test(pos))+
            }
        }

        impl<$($name: Focus),+> Focus for ($($name,)+) {
            /// Clears the focus of every element.
            fn clear_focus(&mut self) {
                let ($($binding,)+) = self;
                $($binding.clear_focus();)+
            }

            /// Whether any element holds focus.
            fn is_focused(&self) -> bool {
                let ($($binding,)+) = self;
                false $(|| $binding.is_focused())+
            }
        }

        impl<Ctx, $($name: Click<Ctx>),+> Click<Ctx> for ($($name,)+) {
            /// Forwards the click to every element in order.
            fn on_click(&mut self, ctx: &mut Ctx, event: &ClickEvent) {
                let ($($binding,)+) = self;
                $($binding.on_click(&mut *ctx, event);)+
            }
        }

        impl<Ctx, $($name: Input<Ctx>),+> Input<Ctx> for ($($name,)+) {
            /// Forwards the event to every element in order.
            fn on_input(&mut self, ctx: &mut Ctx, event: &InputEvent) {
                let ($($binding,)+) = self;
                $($binding.on_input(&mut *ctx, event);)+
            }
        }
    };
}

tuple_widget!(A => a);
tuple_widget!(A => a, B => b);
tuple_widget!(A => a, B => b, C => c);
tuple_widget!(A => a, B => b, C => c, D => d);
tuple_widget!(A => a, B => b, C => c, D => d, E => e);
tuple_widget!(A => a, B => b, C => c, D => d, E => e, F => f);
tuple_widget!(A => a, B => b, C => c, D => d, E => e, F => f, G => g);
tuple_widget!(A => a, B => b, C => c, D => d, E => e, F => f, G => g, H => h);
