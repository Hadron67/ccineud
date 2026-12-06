//! SCAFFOLDING ITEM
//!
//! Tile types and their palette entries.
//!
//! Tile types are pure terrain: they carry no placement behaviour beyond the
//! `buildable` flag and the category; object placement is a separate predicate
//! on the object definition.

use crate::math::Rgba;
use crate::registry::tile::{TileCategory, TileTypeDef};
use crate::registry::{L10nKey, Registry, RegistryBuilder};

use super::ContentError;

/// SCAFFOLDING ITEM
///
/// Builds the tile type table.
///
/// Expected contents: grassland, forest, water, urban, industrial, road, rail,
/// rock, sand, snow and void variants, each with a placeholder palette colour
/// that the art pass will replace.
pub(super) fn build(l10n: &Registry<L10nKey>) -> Result<Registry<TileTypeDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    // TODO: add one TileTypeDef per terrain type.
    builder.finish().map_err(ContentError::from)
}

/// SCAFFOLDING ITEM
///
/// Placeholder palette entry used while the real art is missing.
///
/// Keeping the helper here documents that palette colours are content, not
/// engine constants.
fn placeholder_color(r: u8, g: u8, b: u8) -> Rgba {
    Rgba::rgb(r, g, b)
}

/// SCAFFOLDING ITEM
///
/// Convenience category used by the builders while the real palette is authored.
fn default_category() -> TileCategory {
    TileCategory::Grassland
}
