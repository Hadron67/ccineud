//! Tile types and their visual states.
//!
//! Tile types are pure terrain: each one declares a flat colour and a number of
//! visual states. The registry numbers all states consecutively, so a terrain
//! region only stores one flat state id per tile.
//!
//! Tile display names still reference the client resource pack through stable
//! localization keys; the server does not resolve them.

use ccineud_util::math::Rgba;

use crate::registry::tag::TagSet;
use crate::registry::tile::{TileDef, TileRegistry, TileRegistryBuilder};
use crate::registry::RegistryKey;

use super::ContentError;

/// Builds the tile type table.
pub(super) fn build() -> Result<TileRegistry, ContentError> {
    let mut builder = TileRegistryBuilder::new();
    builder.add(
        "tile.grassland",
        TileDef {
            display_name: RegistryKey::from_lit("l10n.tile.grassland.name"),
            color: Rgba::rgb(96, 140, 72),
            tile_states: 1,
            tags: TagSet::new(),
        },
    );
    builder.add(
        "tile.water",
        TileDef {
            display_name: RegistryKey::from_lit("l10n.tile.water.name"),
            color: Rgba::rgb(64, 112, 176),
            tile_states: 1,
            tags: TagSet::new(),
        },
    );
    builder.finish().map_err(ContentError::from)
}
