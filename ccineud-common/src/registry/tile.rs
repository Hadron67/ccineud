//! SCAFFOLDING ITEM
//!
//! Tile types, their flat state ranges, terrain sources and map presets.
//!
//! Terrain in an infinite world is never stored as one grid: it is generated
//! lazily per chunk (see [`crate::world::chunk`]). This module says *what a tile
//! looks like* and *how virgin terrain is chosen*, not where the terrain is.
//!
//! Tiles are registered into a [`TileRegistry`]: each [`TileDef`] gets a stable
//! [`TileId`] in ascending stable-key order, and its `tile_states` visual states
//! occupy one contiguous range of [`TileStateId`]s. A chunk therefore stores a
//! flat state id instead of a (type, variant) pair, and a saved document stays
//! independent of the tile type names once it carries the matching content hash.
//!
//! Determinism contract: the same registry and the same seed always produce the
//! same virgin terrain on every platform. A [`TileSource`] is the only place
//! terrain generation is configured, and a [`MapPreset`] bundles a named source
//! for the "new document" menu.

use ccineud_util::palette::PalettedContainerElem;

use crate::math::{Rgba, Vec2};
use crate::registry::tag::TagSet;

use super::{L10nKey, RegistryBuildError, RegistryKey};

/// SCAFFOLDING ITEM
///
/// One terrain type.
///
/// The stable key of the entry is its identifier (for example `tile.grassland`);
/// `tile_states` is the number of visual variants the generator may pick from for
/// one tile. A tile type with zero states is a content error.
#[derive(Clone, Debug, PartialEq)]
pub struct TileDef {
    /// Displayed name.
    pub display_name: RegistryKey<L10nKey>,
    /// Flat colour used by the terrain renderer.
    pub color: Rgba,
    /// Number of distinct visual states; must be positive.
    pub tile_states: u32,
    /// Tags used by placement rules and editor filters.
    pub tags: TagSet,
}

/// SCAFFOLDING ITEM
///
/// One tile type as registered in a [`TileRegistry`].
#[derive(Clone, Debug, PartialEq)]
pub struct RegisteredTile {
    /// Stable key of the tile type.
    pub key: Box<str>,
    /// Definition.
    pub def: TileDef,
    /// Handle of the entry, equal to its position in ascending key order.
    pub id: TileId,
    /// First [`TileStateId`] of the entry; its states are the contiguous range
    /// `first_state .. first_state + def.tile_states`.
    pub first_state: TileStateId,
}

/// SCAFFOLDING ITEM
///
/// Handle of one registered tile type.
///
/// The handle is a plain slot index and carries no generation. It addresses
/// exactly one [`TileRegistry`] instance; rebuilding content from the same source
/// reproduces the same indices, a different content source may reuse an index for
/// another tile.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileId(u32);

impl TileId {
    /// SCAFFOLDING ITEM
    ///
    /// Builds a handle from a raw slot index.
    pub const fn new(index: u32) -> TileId {
        TileId(index)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Raw slot index.
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// SCAFFOLDING ITEM
///
/// Flat identifier of one visual state of one tile type.
///
/// States of all tile types are numbered consecutively; [`TileRegistry::resolve`]
/// maps a state id back to its tile type and variant index.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileStateId(u32);

impl TileStateId {
    /// SCAFFOLDING ITEM
    ///
    /// Builds a state id from a raw index.
    pub const fn new(index: u32) -> TileStateId {
        TileStateId(index)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Raw index.
    pub const fn index(self) -> u32 {
        self.0
    }
}

impl PalettedContainerElem for TileStateId {
    /// SCAFFOLDING ITEM
    ///
    /// The flat state id as stored in a chunk palette.
    fn as_u32(self) -> u32 {
        self.0
    }

    /// SCAFFOLDING ITEM
    ///
    /// Rebuilds a state id from a chunk palette entry.
    fn from_u32(val: u32) -> Self {
        TileStateId(val)
    }
}

/// SCAFFOLDING ITEM
///
/// A state id resolved back to its tile type and variant.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct TileState {
    /// Tile type the state belongs to.
    pub tile: TileId,
    /// Variant index inside the tile type; below `TileDef::tile_states`.
    pub variant: u32,
}

/// SCAFFOLDING ITEM
///
/// The immutable, deterministic table of tile types and their state ranges.
///
/// Invariants: entries are sorted by stable key; `TileId(index)` is the entry at
/// that position; `first_state` values are strictly ascending and the state range
/// of an entry is exactly `def.tile_states` long.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TileRegistry {
    /// Entries in stable-key order.
    tiles: Vec<RegisteredTile>,
}

impl TileRegistry {
    /// SCAFFOLDING ITEM
    ///
    /// Number of registered tile types.
    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Entry of a handle, or `None` when the index is out of range.
    pub fn get(&self, id: TileId) -> Option<&RegisteredTile> {
        self.tiles.get(id.0 as usize)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Looks a tile type up by its stable key; `O(log n)`.
    pub fn find(&self, key: &str) -> Option<TileId> {
        self.tiles
            .binary_search_by(|tile| tile.key.as_ref().cmp(key))
            .ok()
            .map(|index| TileId::new(index as u32))
    }

    /// SCAFFOLDING ITEM
    ///
    /// Entries in slot order, paired with their handles.
    pub fn iter(&self) -> impl Iterator<Item = (TileId, &RegisteredTile)> + '_ {
        self.tiles
            .iter()
            .enumerate()
            .map(|(index, tile)| (TileId::new(index as u32), tile))
    }

    /// SCAFFOLDING ITEM
    ///
    /// Total number of flat states, i.e. one past the last valid
    /// [`TileStateId`] (`0` for an empty registry).
    pub fn state_count(&self) -> u32 {
        match self.tiles.last() {
            Some(tile) => tile.first_state.0 + tile.def.tile_states,
            None => 0,
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Resolves a flat state id back to its tile type and variant.
    ///
    /// Returns `None` for an id outside `0 .. state_count()`, which a save or a
    /// message from a peer with a different content hash can produce.
    pub fn resolve(&self, state: TileStateId) -> Option<TileState> {
        let _ = state;
        todo!("binary-search the state ranges and check the variant bound")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Whether `state` belongs to this registry.
    pub fn contains_state(&self, state: TileStateId) -> bool {
        self.resolve(state).is_some()
    }
}

/// SCAFFOLDING ITEM
///
/// Collects tile types by stable key and seals them into a [`TileRegistry`].
///
/// Like the generic registry builder, handles only exist after `finish`: it sorts
/// the entries by key and assigns the contiguous state ranges in that order.
pub struct TileRegistryBuilder {
    /// Pending entries in insertion order.
    entries: Vec<(Box<str>, TileDef)>,
}

impl Default for TileRegistryBuilder {
    /// SCAFFOLDING ITEM
    ///
    /// An empty builder.
    fn default() -> TileRegistryBuilder {
        TileRegistryBuilder::new()
    }
}

impl TileRegistryBuilder {
    /// SCAFFOLDING ITEM
    ///
    /// An empty builder.
    pub fn new() -> TileRegistryBuilder {
        TileRegistryBuilder {
            entries: Vec::new(),
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// An empty builder with room for `capacity` entries.
    pub fn with_capacity(capacity: usize) -> TileRegistryBuilder {
        TileRegistryBuilder {
            entries: Vec::with_capacity(capacity),
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Adds one tile type; duplicates are detected by
    /// [`TileRegistryBuilder::finish`].
    pub fn add(&mut self, key: &str, def: TileDef) -> &mut TileRegistryBuilder {
        self.entries.push((Box::from(key), def));
        self
    }

    /// SCAFFOLDING ITEM
    ///
    /// Seals the table: sorts by stable key, rejects empty and duplicate keys and
    /// tile types without states, then assigns the contiguous state ranges.
    ///
    /// The state count must not overflow `u32`; a table that large is a content
    /// error rather than a wrapping range.
    pub fn finish(self) -> Result<TileRegistry, RegistryBuildError> {
        let _ = self;
        todo!("sort by key, validate, and assign first_state ranges")
    }
}

/// SCAFFOLDING ITEM
///
/// How the terrain of a virgin (never edited) chunk is chosen.
///
/// A saved world stores the source verbatim together with the dirty chunks, so
/// loading needs no content-side preset lookup and a clean chunk is reproducible
/// from the save alone.
#[derive(Clone, Debug, PartialEq)]
pub enum TileSource {
    /// Every cell of a virgin chunk has this state.
    Fixed(TileStateId),
    /// Deterministic procedural terrain derived from `seed`.
    ///
    /// The rules that map a coordinate to a tile type are content-side and not
    /// authored yet; the seed is stored so that the produced terrain can be
    /// reproduced exactly once the rules exist.
    Procedural {
        /// Seed of the deterministic generator.
        seed: u64,
    },
}

impl TileSource {
    /// SCAFFOLDING ITEM
    ///
    /// State of one virgin cell.
    ///
    /// The registry is needed by the procedural source to map noise values onto
    /// registered states; `Fixed` ignores it. The result is a pure function of
    /// the source, the registry and the coordinate.
    pub fn state_at(&self, tiles: &TileRegistry, pos: Vec2<i32>) -> TileStateId {
        let _ = (tiles, pos);
        todo!("choose the state of one virgin cell")
    }
}

/// SCAFFOLDING ITEM
///
/// A named terrain recipe used when a new document is created.
///
/// A preset never carries objects: a new document starts with an empty world, and
/// only the terrain beneath it comes from the preset. Presets are registry entries
/// so that the "new document" menu is content-driven and the terrain source is
/// validated against the tile table.
#[derive(Clone, Debug, PartialEq)]
pub struct MapPreset {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Terrain of virgin chunks.
    pub terrain: TileSource,
    /// Edge length of one map tile, in metres; positive and finite.
    ///
    /// The value is copied into the document's terrain metadata and is part of
    /// the content hash, because it defines the world-to-tile mapping used by
    /// chunk streaming.
    pub tile_size_m: f32,
}
