//! SCAFFOLDING ITEM
//!
//! 3D models of the first content pack.
//!
//! Models are extruded vector art plus terminal and waypoint anchors. The tower,
//! conductor, transformer, converter and building models share one format; the
//! anchors are what makes conductor routing exact instead of visual guesswork.

use crate::registry::model::Model3DDef;
use crate::registry::{L10nKey, Registry, RegistryBuilder};

use super::ContentError;

/// SCAFFOLDING ITEM
///
/// Builds the model table.
///
/// Expected contents: substation, transformer, converter hall, generator,
/// breaker bay, tower, conductor and the building and decoration models. Every
/// model that belongs to an element exposes one external port per declared port,
/// in port order, plus one input/output port pair per waypoint.
pub(super) fn build(l10n: &Registry<L10nKey>) -> Result<Registry<Model3DDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    // TODO: add one Model3DDef per model, with computed bounds and anchors.
    builder.finish().map_err(ContentError::from)
}
