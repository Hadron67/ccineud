//! The orthographic 3D map view.
//!
//! The map draws terrain regions and tiles, element models (`Model3DDef`),
//! lines and their bends, ports, labels and the selection/hover overlay.
//! Geometry is drawn with the fixed map basis and the camera matrix; labels are
//! projected to the screen and drawn with the screen transform.

use ccineud_common::world::World;
use ccineud_util::math::Rect;

use crate::document::ClientDocumentPart;
use crate::gfx::{Mat4, RenderApi};
use crate::resources::Resources;
use crate::view::ViewState;

/// Fixed view basis of the map: 45° azimuth and about 30° pitch.
pub(crate) fn basis() -> Mat4 {
    todo!()
}

/// Draws the whole map view in `viewport`.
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
