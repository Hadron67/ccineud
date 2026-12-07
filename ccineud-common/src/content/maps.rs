//! SCAFFOLDING ITEM
//!
//! Terrain presets of the first content pack.
//!
//! A preset only names a terrain recipe; it carries no objects. Objects of a
//! starting scenario are not authored yet, and a document always starts with an
//! empty world on top of the preset's terrain.
//!
//! Presets are registry entries so that the "new document" menu is content-driven
//! and every terrain state id can be validated against the tile table.

use crate::registry::tile::{MapPreset, TileRegistry};
use crate::registry::{L10nKey, Registry, RegistryBuilder};

use super::ContentError;

/// SCAFFOLDING ITEM
///
/// Builds the terrain preset table.
///
/// Expected contents: the sandbox (empty, fixed void-like tile), the tutorial
/// valley and the region map used by the first campaign scenario. Each preset
/// resolves its states through `tiles`, so a tile rename is caught here by
/// [`ContentError::MissingReference`].
pub(super) fn presets(
    l10n: &Registry<L10nKey>,
    tiles: &TileRegistry,
) -> Result<Registry<MapPreset>, ContentError> {
    let mut builder = RegistryBuilder::new();
    let _ = (l10n, tiles);
    // TODO: add one MapPreset per terrain recipe, resolving state ids by tile key
    // and setting its tile size.
    builder.finish().map_err(ContentError::from)
}
