//! The capability traits of one widget node.
//!
//! `Measure` computes the desired size and declares along which axes the node
//! can take extra space, `Layout` assigns the final rectangles, `Render<R>`
//! draws with the renderer `R`, `HitTest` answers pointer queries and `Focus`
//! carries the keyboard focus. [`Widget`] combines them with the event traits of
//! [`crate::input`].
//!
//! The renderer is a parameter of the pass: ui's own controls only need a
//! [`Painter`], while a widget whose content the primitive painter cannot
//! express, such as the 3D view, names the richer renderer it draws with. The
//! theme and the renderer are the only inputs of `Render`; the application
//! context is not part of rendering, only of event dispatch.
//!
//! Layouting and rendering are separate passes: a widget never renders before
//! its parent laid it out. A container owns its layout parameters; the measure
//! and layout contexts only carry host data. [`Layout`] is the only mutable
//! pass of a frame, so widget animations advance there.
//!
//! Whether a node grows and where it sits on the cross axis is the parent's
//! decision: the parent gives each child a flex weight and one [`Align`], while
//! the child only answers [`Measure::stretchable`].

use ccineud_util::math::{Rect, Vec2};

use crate::input::{Click, Input};
use crate::paint::{Painter, Size, TextMetrics, Theme};

/// One direction of a layout.
///
/// `Row` is the horizontal axis and `Column` the vertical one; `RadioGroup`
/// uses it as the main axis of its option list.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Axis {
    /// Horizontal; children are placed left to right.
    Row,
    /// Vertical; children are placed top to bottom.
    Column,
}

/// Cross-axis alignment of the children of a sequence container.
///
/// The main axis is set by the container's arrangement; this type decides where
/// a child sits across it. A row aligns vertically, a column horizontally.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Align {
    /// At the low edge of the cross axis: top of a row, left of a column.
    Start,
    /// Centred on the cross axis at its measured size.
    Center,
    /// At the high edge of the cross axis: bottom of a row, right of a column.
    End,
    /// Across the whole cross axis, for the children that can stretch there.
    Stretch,
}

/// Inputs of the measure pass.
pub struct MeasureCtx<'a> {
    /// Host font metrics.
    pub text: &'a dyn TextMetrics,
    /// Display scale of the window.
    pub scale: f32,
    /// Font size of the control theme.
    pub font_size: f32,
}

/// Inputs of the layout pass.
pub struct LayoutCtx<'a> {
    /// Display scale of the window.
    pub scale: f32,
    /// Host font metrics; a container measures its children here.
    pub text: &'a dyn TextMetrics,
    /// Font size of the control theme.
    pub font_size: f32,
    /// Clock in milliseconds, used by widget animations.
    pub now_millis: u64,
}

/// Computes the desired size of a widget.
pub trait Measure {
    /// Size the widget wants inside its parent.
    fn measure(&self, cx: &mut MeasureCtx<'_>) -> Size;

    /// Whether the widget uses space beyond its measured size along `axis`.
    ///
    /// A flex parent only grows the children that return `true`, and only a
    /// cross-axis `Align::Stretch` stretches them; how much space a child gets
    /// is the parent's decision, not the widget's.
    fn stretchable(&self, _axis: Axis) -> bool {
        false
    }
}

/// Assigns final rectangles.
///
/// This is the only mutable pass of a frame: a widget advances its own
/// animation state here from `cx.now_millis`, and rendering only reads it.
pub trait Layout {
    /// Lays the widget out inside `rect`, already computed by its parent; a
    /// container computes the rectangles of its children here.
    fn layout(&mut self, rect: Rect, cx: &mut LayoutCtx<'_>);
}

/// Draws a laid-out widget with the renderer `R`.
///
/// `R` is `?Sized` so `dyn RenderApi` can be a renderer: a page pulls its view
/// out of the widget tree and draws it inline with the host renderer. The
/// renderer restores its own UI state after such a call; a widget never does.
pub trait Render<R: ?Sized> {
    /// Renders the widget with `renderer`.
    fn render(&self, theme: &Theme, renderer: &mut R);
}

/// Answers pointer queries in window coordinates.
pub trait HitTest {
    /// Whether `pos` hits the widget.
    fn hit_test(&self, pos: Vec2<f32>) -> bool;
}

/// Keyboard focus of a widget.
///
/// Focus is local state of the focused leaf; there is no global focus id.
pub trait Focus {
    /// Removes focus from the widget and its children.
    fn clear_focus(&mut self);

    /// Whether the widget currently holds focus.
    fn is_focused(&self) -> bool;
}

/// The capability set every widget node provides.
///
/// This is a trait alias and shouldn't be implemented directly
pub trait WidgetBase: Measure + Layout + HitTest + Focus {}

impl<T: Measure + Layout + HitTest + Focus> WidgetBase for T {}

/// A node of the static widget tree.
///
/// This is a trait alias and shouldn't be implemented directly
pub trait Widget<R: Painter, C>: WidgetBase + Render<R> + Click<C> + Input<C> {}

impl<R: Painter, C, T> Widget<R, C> for T where T: WidgetBase + Render<R> + Click<C> + Input<C> {}
