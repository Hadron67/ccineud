//! `ccineud-ui`: the static widget tree of the client.
//!
//! The crate knows nothing about the client, the protocol, the world or the
//! renderer; it only depends on [`ccineud_util`] for its shared geometry and
//! input vocabulary. Drawing is expressed through the [`paint::Painter`] trait
//! and text measurement through [`paint::TextMetrics`], both implemented by the
//! host.
//!
//! A widget tree is made of concrete types. The traits in [`widget`] describe
//! the capabilities of one node, [`controls`] and [`container`] provide the
//! leaf and container types, and [`seq`] makes tuples, `Vec`, `Box` and
//! `Option` compose. Event handlers live on the parent node and receive the
//! event context `C`; the crate never defines that context.
//!
//! Layout is a single measure pass and a single layout pass per frame. A child
//! only declares along which axes it can take extra space
//! ([`widget::Measure::stretchable`]); its parent decides the flex weight and the
//! cross-axis [`widget::Align`]. An overlapping [`container::Stack`] has one
//! alignment per axis; derived stack containers can set them per field with
//! `align_x` and `align_y`. Their children are rendered in declaration order
//! and hit-tested in reverse; positional pointer input goes to the topmost hit
//! child while the others receive a leave event. Rendering is
//! [`widget::Render`], generic over
//! the renderer and over a read-only render context: the controls draw through
//! a [`paint::Painter`] and ignore the context, while a page whose
//! content needs more than the primitive painter names its own renderer and
//! maps the context its children read. No global surface identity is involved,
//! so several tab hosts and view panes may render in one frame.
//!
//! [`tab`] is the generic tab host: it owns the strip, the active page and the
//! close requests, and knows nothing about documents.

#![forbid(unsafe_code)]

pub mod container;
pub mod controls;
pub mod input;
pub mod paint;
pub mod seq;
pub mod tab;
pub mod widget;

pub use container::{Center, Columns, Dialog, Panel, Row, Stack};
pub use controls::{
    Button, Checkbox, Label, RadioGroup, SeekBar, Select, Slider, Switch, TextInput,
};
pub use input::{Click, ClickEvent, Input};
pub use paint::{Painter, Size, TextMetrics, Theme};
pub use seq::IndexedEvents;
pub use widget::{
    Align, Axis, Focus, HitTest, Layout, LayoutCtx, Measure, MeasureCtx, Render, Widget, WidgetBase,
};

/// Types and helpers the derive macro has to name in generated code.
#[doc(hidden)]
pub mod __private {
    pub use ccineud_util::math::{Rect, Vec2};

    use crate::paint::Theme;
    use crate::widget::Render;

    /// Renders `widget` with a render context mapped by the caller.
    ///
    /// A direct method call would let the ambient `Render<R, C>` bounds of the
    /// enclosing impl unify `C` too early; going through a fresh generic
    /// function lets the mapped context decide it.
    pub fn render_with<R: ?Sized, C: ?Sized, T: Render<R, C>>(
        theme: &Theme,
        renderer: &mut R,
        widget: &T,
        ctx: &C,
    ) {
        widget.render(theme, renderer, ctx);
    }
}
