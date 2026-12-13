//! Transparent implementations of `Box`, `Option`, `Vec` and tuples.
//!
//! A tuple or `Vec` is a widget like any other node: it measures, lays out,
//! renders, hit tests and dispatches events. Its elements are always placed
//! left to right with no gap; use `Row`, `Columns` or `Stack` when another
//! arrangement is needed. `IndexedEvents` is the element-accurate click path of
//! a `Vec`, the form a parent handler uses when it has to know which child was
//! clicked.

use ccineud_util::math::{Rect, Vec2};

use crate::input::{Click, ClickEvent, Input, InputEvent};
use crate::paint::Size;
use crate::widget::{Focus, HitTest, Layout, LayoutCtx, Measure, MeasureCtx, Render, RenderCtx};

/// Click dispatch that resolves the clicked child of a dynamic collection.
pub trait IndexedEvents<C> {
    /// Index of the last child that hits `pos`; later children are drawn on
    /// top.
    fn hit_index(&self, pos: Vec2<f32>) -> Option<usize>;

    /// Dispatches a click to the child at `index`.
    fn on_click_at(&mut self, index: usize, ctx: &mut C, event: &ClickEvent);
}

impl<T: Measure> Measure for Vec<T> {
    fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
        todo!()
    }
}

impl<T: Measure + Layout> Layout for Vec<T> {
    fn layout(&mut self, _rect: Rect, _cx: &mut LayoutCtx<'_>) {
        todo!()
    }
}

impl<T: Render> Render for Vec<T> {
    fn render(&self, _cx: &mut RenderCtx<'_>) {
        todo!()
    }
}

impl<T: HitTest> HitTest for Vec<T> {
    fn hit_test(&self, _pos: Vec2<f32>) -> bool {
        todo!()
    }
}

impl<T: Focus> Focus for Vec<T> {
    fn clear_focus(&mut self) {
        todo!()
    }

    fn is_focused(&self) -> bool {
        todo!()
    }
}

impl<C, T: Click<C>> Click<C> for Vec<T> {
    fn on_click(&mut self, _ctx: &mut C, _event: &ClickEvent) {
        todo!()
    }
}

impl<C, T: Input<C>> Input<C> for Vec<T> {
    fn on_input(&mut self, _ctx: &mut C, _event: &InputEvent) {
        todo!()
    }
}

impl<C, T: HitTest + Click<C>> IndexedEvents<C> for Vec<T> {
    fn hit_index(&self, _pos: Vec2<f32>) -> Option<usize> {
        todo!()
    }

    fn on_click_at(&mut self, _index: usize, _ctx: &mut C, _event: &ClickEvent) {
        todo!()
    }
}

impl<T: Measure + ?Sized> Measure for Box<T> {
    fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
        todo!()
    }
}

impl<T: Layout + ?Sized> Layout for Box<T> {
    fn layout(&mut self, _rect: Rect, _cx: &mut LayoutCtx<'_>) {
        todo!()
    }
}

impl<T: Render + ?Sized> Render for Box<T> {
    fn render(&self, _cx: &mut RenderCtx<'_>) {
        todo!()
    }
}

impl<T: HitTest + ?Sized> HitTest for Box<T> {
    fn hit_test(&self, _pos: Vec2<f32>) -> bool {
        todo!()
    }
}

impl<T: Focus + ?Sized> Focus for Box<T> {
    fn clear_focus(&mut self) {
        todo!()
    }

    fn is_focused(&self) -> bool {
        todo!()
    }
}

impl<C, T: Click<C> + ?Sized> Click<C> for Box<T> {
    fn on_click(&mut self, _ctx: &mut C, _event: &ClickEvent) {
        todo!()
    }
}

impl<C, T: Input<C> + ?Sized> Input<C> for Box<T> {
    fn on_input(&mut self, _ctx: &mut C, _event: &InputEvent) {
        todo!()
    }
}

impl<C, T: IndexedEvents<C> + ?Sized> IndexedEvents<C> for Box<T> {
    fn hit_index(&self, _pos: Vec2<f32>) -> Option<usize> {
        todo!()
    }

    fn on_click_at(&mut self, _index: usize, _ctx: &mut C, _event: &ClickEvent) {
        todo!()
    }
}

impl<T: Measure> Measure for Option<T> {
    fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
        todo!()
    }
}

impl<T: Layout> Layout for Option<T> {
    fn layout(&mut self, _rect: Rect, _cx: &mut LayoutCtx<'_>) {
        todo!()
    }
}

impl<T: Render> Render for Option<T> {
    fn render(&self, _cx: &mut RenderCtx<'_>) {
        todo!()
    }
}

impl<T: HitTest> HitTest for Option<T> {
    fn hit_test(&self, _pos: Vec2<f32>) -> bool {
        todo!()
    }
}

impl<T: Focus> Focus for Option<T> {
    fn clear_focus(&mut self) {
        todo!()
    }

    fn is_focused(&self) -> bool {
        todo!()
    }
}

impl<C, T: Click<C>> Click<C> for Option<T> {
    fn on_click(&mut self, _ctx: &mut C, _event: &ClickEvent) {
        todo!()
    }
}

impl<C, T: Input<C>> Input<C> for Option<T> {
    fn on_input(&mut self, _ctx: &mut C, _event: &InputEvent) {
        todo!()
    }
}

/// Tuples are fixed horizontal runs with no gap.
macro_rules! tuple_widget {
    ($($name:ident),+) => {
        impl<$($name: Measure),+> Measure for ($($name,)+) {
            fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
                todo!()
            }
        }

        impl<$($name: Measure + Layout),+> Layout for ($($name,)+) {
            fn layout(&mut self, _rect: Rect, _cx: &mut LayoutCtx<'_>) {
                todo!()
            }
        }

        impl<$($name: Render),+> Render for ($($name,)+) {
            fn render(&self, _cx: &mut RenderCtx<'_>) {
                todo!()
            }
        }

        impl<$($name: HitTest),+> HitTest for ($($name,)+) {
            fn hit_test(&self, _pos: Vec2<f32>) -> bool {
                todo!()
            }
        }

        impl<$($name: Focus),+> Focus for ($($name,)+) {
            fn clear_focus(&mut self) {
                todo!()
            }

            fn is_focused(&self) -> bool {
                todo!()
            }
        }

        impl<Ctx, $($name: Click<Ctx>),+> Click<Ctx> for ($($name,)+) {
            fn on_click(&mut self, _ctx: &mut Ctx, _event: &ClickEvent) {
                todo!()
            }
        }

        impl<Ctx, $($name: Input<Ctx>),+> Input<Ctx> for ($($name,)+) {
            fn on_input(&mut self, _ctx: &mut Ctx, _event: &InputEvent) {
                todo!()
            }
        }
    };
}

tuple_widget!(A);
tuple_widget!(A, B);
tuple_widget!(A, B, C);
tuple_widget!(A, B, C, D);
tuple_widget!(A, B, C, D, E);
tuple_widget!(A, B, C, D, E, F);
tuple_widget!(A, B, C, D, E, F, G);
tuple_widget!(A, B, C, D, E, F, G, H);
