//! SCAFFOLDING ITEM
//!
//! Map object definitions of the first content pack.
//!
//! Map objects are buildings, equipment and decoration. Their footprint and
//! placement rule are what the ghost preview checks; their parameters are what
//! the property panel edits.

use crate::registry::model::ModelDef;
use crate::registry::object::MapObjectDef;
use crate::registry::tile::TileTypeDef;
use crate::registry::{L10nKey, Registry, RegistryBuilder};

use super::ContentError;

/// SCAFFOLDING ITEM
///
/// Builds the map object table.
///
/// Expected contents: substation building, control house, workshop, warehouse,
/// cooling tower, workshop equipment, trees and rocks. Buildings and equipment
/// declare their placement rule; decoration only requires a buildable tile.
pub(super) fn build(
    l10n: &Registry<L10nKey>,
    tiles: &Registry<TileTypeDef>,
    models: &Registry<ModelDef>,
) -> Result<Registry<MapObjectDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    // TODO: add one MapObjectDef per placeable object.
    builder.finish().map_err(ContentError::from)
}
