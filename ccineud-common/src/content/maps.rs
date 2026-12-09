//! Terrain presets of the first content pack.
//!
//! A preset only names finite terrain regions; it carries no objects. Starting
//! facilities and scenario templates are recorded in `doc/todo.md`.

use crate::math::Vec2;
use crate::registry::tile::{MapPreset, MapRegion, TileRegistry, TileSource, TileStateId};
use crate::registry::{L10nKey, Registry, RegistryBuilder};

use super::{lookup, ContentError};

/// Builds the terrain preset table.
pub(super) fn presets(
    l10n: &Registry<L10nKey>,
    _tiles: &TileRegistry,
) -> Result<Registry<MapPreset>, ContentError> {
    let mut builder = RegistryBuilder::new();
    builder.add(
        "preset.flat",
        MapPreset {
            name: lookup(l10n, "l10n.preset.flat.name")?,
            tile_size_m: 10.0,
            regions: vec![MapRegion {
                origin: Vec2::new(0, 0),
                size: Vec2::new(16, 16),
                source: TileSource::Fixed(TileStateId::new(0)),
            }],
        },
    );
    builder.finish().map_err(ContentError::from)
}
