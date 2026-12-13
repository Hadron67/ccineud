//! Screen-space hit testing and bounding boxes of both views.
//!
//! The map tests projected element bounds, ports and line segments; the
//! single-line view tests `SymbolVariant::bounds` and segment distance.
//! Selection, box selection and snap targets all go through this module. Hit
//! testing always uses the same camera matrix as drawing and must run after
//! layout of the viewport.

use ccineud_common::world::World;
use ccineud_util::math::{Rect, Vec2};

use crate::document::ClientDocumentPart;
use crate::resources::Resources;
use crate::view::{Hit, ViewState};

/// Object under the pointer, if any.
pub(crate) fn pick(
    _view: &ViewState,
    _viewport: Rect,
    _world: &World,
    _document: &ClientDocumentPart,
    _resources: &Resources,
    _pos: Vec2<f32>,
) -> Option<Hit> {
    todo!()
}
