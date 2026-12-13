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
//! application context `C`; the crate never defines that context.
//!
//! Layout is a single measure pass and a single layout pass per frame. A child
//! only declares along which axes it can take extra space
//! ([`widget::Measure::stretchable`]); its parent decides the flex weight and the
//! cross-axis [`widget::Align`]. A widget whose content the primitive painter
//! cannot express publishes it through [`paint::Painter::surface`] with an
//! application-assigned [`paint::SurfaceId`], which the host resolves and draws
//! with its own renderer.

#![forbid(unsafe_code)]

pub mod container;
pub mod controls;
pub mod input;
pub mod paint;
pub mod seq;
pub mod widget;

pub use container::{Center, Columns, Dialog, Panel, Row, Stack};
pub use controls::{Button, Checkbox, Label, RadioGroup, Select, Slider, TextInput};
pub use input::{Click, ClickEvent, Input};
pub use paint::{Painter, Size, SurfaceId, TextMetrics, Theme};
pub use seq::IndexedEvents;
pub use widget::{
    Align, Axis, Focus, HitTest, Layout, LayoutCtx, Measure, MeasureCtx, Render, RenderCtx, Widget,
    WidgetBase,
};

/// Types the derive macro has to name in generated code.
#[doc(hidden)]
pub mod __private {
    pub use ccineud_util::math::{Rect, Vec2};
}
