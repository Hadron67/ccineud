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

macro_rules! sequence_container {
    ($ty:ident) => {
        impl<T: Measure> Measure for $ty<T> {
            fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
                todo!()
            }
        }

        impl<T: Measure + Layout> Layout for $ty<T> {
            fn layout(&mut self, _rect: Rect, _cx: &mut LayoutCtx<'_>) {
                todo!()
            }
        }

        impl<T: Render> Render for $ty<T> {
            fn render(&self, _cx: &mut RenderCtx<'_>) {
                todo!()
            }
        }

        impl<T: HitTest> HitTest for $ty<T> {
            fn hit_test(&self, _pos: Vec2<f32>) -> bool {
                todo!()
            }
        }

        impl<T: Focus> Focus for $ty<T> {
            fn clear_focus(&mut self) {
                todo!()
            }

            fn is_focused(&self) -> bool {
                todo!()
            }
        }

        impl<C, T: Click<C>> Click<C> for $ty<T> {
            fn on_click(&mut self, _ctx: &mut C, _event: &ClickEvent) {
                todo!()
            }
        }

        impl<C, T: Input<C>> Input<C> for $ty<T> {
            fn on_input(&mut self, _ctx: &mut C, _event: &InputEvent) {
                todo!()
            }
        }

        impl<C, T: HitTest + Click<C>> IndexedEvents<C> for $ty<T> {
            fn hit_index(&self, _pos: Vec2<f32>) -> Option<usize> {
                todo!()
            }

            fn on_click_at(&mut self, _index: usize, _ctx: &mut C, _event: &ClickEvent) {
                todo!()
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
    fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
        todo!()
    }
}

impl<T: Layout> Layout for Region<T> {
    fn layout(&mut self, _rect: Rect, _cx: &mut LayoutCtx<'_>) {
        todo!()
    }
}

impl<T: Render> Render for Region<T> {
    fn render(&self, _cx: &mut RenderCtx<'_>) {
        todo!()
    }
}

impl<T> HitTest for Region<T> {
    fn hit_test(&self, _pos: Vec2<f32>) -> bool {
        todo!()
    }
}

impl<T: Focus> Focus for Region<T> {
    fn clear_focus(&mut self) {
        todo!()
    }

    fn is_focused(&self) -> bool {
        todo!()
    }
}

impl<C, T: Click<C>> Click<C> for Region<T> {
    fn on_click(&mut self, _ctx: &mut C, _event: &ClickEvent) {
        todo!()
    }
}

impl<C, T: Input<C>> Input<C> for Region<T> {
    fn on_input(&mut self, _ctx: &mut C, _event: &InputEvent) {
        todo!()
    }
}

impl<C, T: IndexedEvents<C>> IndexedEvents<C> for Region<T> {
    fn hit_index(&self, _pos: Vec2<f32>) -> Option<usize> {
        todo!()
    }

    fn on_click_at(&mut self, _index: usize, _ctx: &mut C, _event: &ClickEvent) {
        todo!()
    }
}

impl<T: Measure> Measure for Stack<T> {
    fn measure(&self, _cx: &mut MeasureCtx<'_>) -> Size {
        todo!()
    }
}

impl<T: Layout> Layout for Stack<T> {
    fn layout(&mut self, _rect: Rect, _cx: &mut LayoutCtx<'_>) {
        todo!()
    }
}

impl<T: Render> Render for Stack<T> {
    fn render(&self, _cx: &mut RenderCtx<'_>) {
        todo!()
    }
}

impl<T: HitTest> HitTest for Stack<T> {
    fn hit_test(&self, _pos: Vec2<f32>) -> bool {
        todo!()
    }
}

impl<T: Focus> Focus for Stack<T> {
    fn clear_focus(&mut self) {
        todo!()
    }

    fn is_focused(&self) -> bool {
        todo!()
    }
}

impl<C, T: Click<C>> Click<C> for Stack<T> {
    fn on_click(&mut self, _ctx: &mut C, _event: &ClickEvent) {
        todo!()
    }
}

impl<C, T: Input<C>> Input<C> for Stack<T> {
    fn on_input(&mut self, _ctx: &mut C, _event: &InputEvent) {
        todo!()
    }
}

impl<C, T: HitTest + Click<C>> IndexedEvents<C> for Stack<T> {
    fn hit_index(&self, _pos: Vec2<f32>) -> Option<usize> {
        todo!()
    }

    fn on_click_at(&mut self, _index: usize, _ctx: &mut C, _event: &ClickEvent) {
        todo!()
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
