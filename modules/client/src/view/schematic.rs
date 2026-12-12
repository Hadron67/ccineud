//! The single-line diagram view.
//!
//! The view selects a symbol variant from the element parameters and the last
//! frame, replays its `DrawInst` list, draws the line routes, the connector
//! segments between element ports and line ends, the node dots, labels and the
//! selection overlay. It is orthographic and top-down; only pan and zoom are
//! available.

use ccineud_common::world::World;
use ccineud_util::math::Rect;

use crate::document::ClientDocumentPart;
use crate::gfx::{Mat4, RenderApi};
use crate::resources::Resources;
use crate::view::ViewState;

/// Fixed view basis of the single-line diagram: top-down.
pub(crate) fn basis() -> Mat4 {
    todo!()
}

/// Draws the whole single-line view in `viewport`.
pub(crate) fn render<H: RenderApi>(
    _host: &mut H,
    _viewport: Rect,
    _view: &ViewState,
    _world: &World,
    _document: &ClientDocumentPart,
    _resources: &Resources,
) {
    todo!()
}
