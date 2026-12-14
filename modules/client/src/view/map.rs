//! The orthographic 3D map view.
//!
//! The map draws terrain regions and tiles, element models (`Model3DDef`),
//! lines and their bends, ports, labels and the selection/hover overlay.
//! Geometry is drawn with the fixed map basis and the camera matrix; labels are
//! projected to the screen and drawn with the screen transform.

use ccineud_util::math::Rect;

use crate::gfx::{Mat4, RenderApi};
use crate::resources::Resources;
use crate::view::{ViewDocument, ViewState};

/// Fixed view basis of the map: 45° azimuth and about 30° pitch.
pub(crate) fn basis() -> Mat4 {
    todo!()
}

/// Draws the whole map view in `viewport`.
pub(crate) fn render(
    _host: &mut dyn RenderApi,
    _viewport: Rect,
    _view: &ViewState,
    _document: ViewDocument<'_>,
    _resources: &Resources,
) {
    todo!()
}
