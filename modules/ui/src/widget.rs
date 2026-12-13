//! The capability traits of one widget node.
//!
//! `Measure` computes the desired size, `Layout` assigns the final rectangles,
//! `Render` draws, `HitTest` answers pointer queries and `Focus` carries the
//! keyboard focus. [`Widget`] combines them with the event traits of
//! [`crate::input`].
//!
//! Layouting and rendering are separate passes: a widget never renders before
//! its parent laid it out. The measure and layout passes carry the arrangement
//! of the parent, so a tuple or `Vec` can lay its elements out the way its
//! parent asked for; [`Layout`] is the only mutable pass of a frame, so widget
//! animations advance there.

use ccineud_util::math::{Rect, Vec2};

use crate::input::{Click, Input};
use crate::paint::{Painter, Size, TextMetrics, Theme};

/// Main axis of a control that arranges options, such as `RadioGroup`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Axis {
    /// Children are placed left to right.
    Row,
    /// Children are placed top to bottom.
    Column,
}

/// How the parent arranges a run of widgets in one measure or layout pass.
///
/// The arrangement belongs to the pass, not to the widget: a tuple or `Vec`
/// arranges its elements the way its parent asked for, and `Row`, `Columns` and
/// `Stack` only set it.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Arrangement {
    /// Children are placed left to right.
    Row,
    /// Children are placed top to bottom.
    Column,
    /// Every child receives the same rectangle.
    Stack,
}

/// Inputs of the measure pass.
pub struct MeasureCtx<'a> {
    /// Host font metrics.
    pub text: &'a dyn TextMetrics,
    /// Display scale of the window.
    pub scale: f32,
    /// Font size of the control theme.
    pub font_size: f32,
    /// Arrangement the parent asked for.
    pub arrangement: Arrangement,
    /// Space between adjacent children unless the arrangement is `Stack`.
    pub gap: f32,
}

/// Inputs of the layout pass.
pub struct LayoutCtx<'a> {
    /// Display scale of the window.
    pub scale: f32,
    /// Host font metrics; a container measures its children here.
    pub text: &'a dyn TextMetrics,
    /// Font size of the control theme.
    pub font_size: f32,
    /// Arrangement the parent asked for.
    pub arrangement: Arrangement,
    /// Space between adjacent children unless the arrangement is `Stack`.
    pub gap: f32,
    /// Clock in milliseconds, used by widget animations.
    pub now_millis: u64,
}

/// Inputs of the render pass.
pub struct RenderCtx<'a> {
    /// Drawing target.
    pub painter: &'a mut dyn Painter,
    /// Control colours and font size.
    pub theme: &'a Theme,
}

/// Computes the desired size of a widget.
pub trait Measure {
    /// Size the widget wants inside its parent.
    fn measure(&self, cx: &mut MeasureCtx<'_>) -> Size;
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

/// Draws a laid-out widget.
pub trait Render {
    /// Renders the widget.
    fn render(&self, cx: &mut RenderCtx<'_>);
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
pub trait WidgetBase: Measure + Layout + Render + HitTest + Focus {}

impl<T: Measure + Layout + Render + HitTest + Focus> WidgetBase for T {}

/// A node of the static widget tree.
///
/// This is a trait alias and shouldn't be implemented directly
pub trait Widget<C>: WidgetBase + Click<C> + Input<C> {}

impl<T, C> Widget<C> for T where T: WidgetBase + Click<C> + Input<C> {}
