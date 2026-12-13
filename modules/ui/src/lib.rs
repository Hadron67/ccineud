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

#![forbid(unsafe_code)]

pub mod container;
pub mod controls;
pub mod input;
pub mod paint;
pub mod seq;
pub mod widget;

pub use container::{Columns, Dialog, Region, Row, Stack};
pub use controls::{Button, Checkbox, Label, RadioGroup, Select, Slider, TextInput};
pub use input::{Click, ClickEvent, Input};
pub use paint::{Painter, Size, TextMetrics, Theme};
pub use seq::{IndexedEvents, WidgetSequence, WidgetSequenceEvents};
pub use widget::{
    Axis, Focus, HitTest, Layout, LayoutCtx, Measure, MeasureCtx, Render, RenderCtx, Widget,
    WidgetBase,
};

/// Types the derive macro has to name in generated code.
#[doc(hidden)]
pub mod __private {
    pub use ccineud_util::math::{Rect, Vec2};
}
