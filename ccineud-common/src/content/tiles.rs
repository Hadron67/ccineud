//! SCAFFOLDING ITEM
//!
//! Tile types and their visual states.
//!
//! Tile types are pure terrain: each one declares a flat colour and a number of
//! visual states. The registry numbers all states consecutively, so a chunk only
//! stores one flat state id per tile.

use crate::math::Rgba;
use crate::registry::tile::{TileRegistry, TileRegistryBuilder};
use crate::registry::{L10nKey, Registry};

use super::ContentError;

/// SCAFFOLDING ITEM
///
/// Builds the tile type table.
///
/// Expected contents: grassland, forest, water, urban, industrial, road, rail,
/// rock, sand, snow and void variants, each with a placeholder palette colour and
/// one or more states that the art pass will replace.
pub(super) fn build(l10n: &Registry<L10nKey>) -> Result<TileRegistry, ContentError> {
    let mut builder = TileRegistryBuilder::new();
    let _ = l10n;
    // TODO: add one [`crate::registry::tile::TileDef`] per terrain type, resolving
    // its name in `l10n`.
    builder.finish().map_err(ContentError::from)
}

/// SCAFFOLDING ITEM
///
/// Placeholder palette colour used while the real art is missing.
///
/// Keeping the helper here documents that palette colours are content, not
/// engine constants.
fn placeholder_color(r: u8, g: u8, b: u8) -> Rgba {
    Rgba::rgb(r, g, b)
}
