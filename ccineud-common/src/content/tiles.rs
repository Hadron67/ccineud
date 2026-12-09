//! Tile types and their visual states.
//!
//! Tile types are pure terrain: each one declares a flat colour and a number of
//! visual states. The registry numbers all states consecutively, so a terrain
//! region only stores one flat state id per tile.

use crate::math::Rgba;
use crate::registry::tag::TagSet;
use crate::registry::tile::{TileDef, TileRegistry, TileRegistryBuilder};
use crate::registry::{L10nKey, Registry};

use super::{lookup, ContentError};

/// Builds the tile type table.
pub(super) fn build(l10n: &Registry<L10nKey>) -> Result<TileRegistry, ContentError> {
    let mut builder = TileRegistryBuilder::new();
    builder.add(
        "tile.grassland",
        TileDef {
            display_name: lookup(l10n, "l10n.tile.grassland.name")?,
            color: Rgba::rgb(96, 140, 72),
            tile_states: 1,
            tags: TagSet::new(),
        },
    );
    builder.add(
        "tile.water",
        TileDef {
            display_name: lookup(l10n, "l10n.tile.water.name")?,
            color: Rgba::rgb(64, 112, 176),
            tile_states: 1,
            tags: TagSet::new(),
        },
    );
    builder.finish().map_err(ContentError::from)
}
