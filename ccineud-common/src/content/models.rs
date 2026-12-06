//! SCAFFOLDING ITEM
//!
//! 3D models of the first content pack.
//!
//! Models are extruded vector art plus terminal anchors. The tower, conductor,
//! transformer, converter and building models share one format; the anchors are
//! what makes conductor routing exact instead of visual guesswork.

use crate::registry::model::ModelDef;
use crate::registry::{L10nKey, Registry, RegistryBuilder};

use super::ContentError;

/// SCAFFOLDING ITEM
///
/// Builds the model table.
///
/// Expected contents: substation, transformer, converter hall, generator,
/// breaker bay, tower, conductor and the map object models (buildings,
/// equipment, decoration). Every model that belongs to an element exposes one
/// terminal anchor per external port, in port order.
pub(super) fn build(l10n: &Registry<L10nKey>) -> Result<Registry<ModelDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    // TODO: add one ModelDef per model, with computed bounds and anchors.
    builder.finish().map_err(ContentError::from)
}
