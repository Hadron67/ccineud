//! Tile types, their flat state ranges, terrain sources and map presets.
//!
//! Terrain is stored as finite regions in [`crate::world::terrain`]. This module
//! says *what a tile looks like* and *how the virgin cells of a region are
//! chosen*, not where the terrain is.
//!
//! Tiles are registered into a [`TileRegistry`]: each [`TileDef`] gets a stable
//! [`TileId`] in ascending stable-key order, and its `tile_states` visual states
//! occupy one contiguous range of [`TileStateId`]s. A terrain region therefore
//! stores a flat state id instead of a (type, variant) pair, and a saved document
//! stays independent of the tile type names once it carries the matching content
//! hash.
//!
//! Determinism contract: the same registry and the same seed always produce the
//! same virgin terrain on every platform. A [`TileSource`] is the only place
//! terrain initialization is configured, and a [`MapPreset`] bundles a named set
//! of finite regions for the "new document" menu.

use ccineud_codec::{
    Decode, Decoder, Encode, Encoder, Error as CodecError, SemanticHash, SemanticHasher,
};
use ccineud_codec_macros::{
    Computed as DeriveComputed, Decode as DeriveDecode, Encode as DeriveEncode,
    SemanticHash as DeriveSemanticHash,
};
use ccineud_resources::registry::{Registry, RegistryBuilder, RegistryType};
use ccineud_util::math::{Rgba, Vec2};
use ccineud_util::palette::PalettedContainerElem;

use crate::registry::tag::TagSet;

use ccineud_resources::registry::RegistryBuildError;

use super::{BehaviorPack, L10nKey, RegistryKey};

/// One terrain type.
///
/// The stable key of the entry is its identifier (for example `tile.grassland`);
/// `tile_states` is the number of visual variants the generator may pick from for
/// one tile. A tile type with zero states is a content error.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode, DeriveSemanticHash)]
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

impl RegistryType for TileDef {
    const TYPE_NAME: &'static str = "TileDef";
}

/// One tile type as registered in a [`TileRegistry`].
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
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

/// Handle of one registered tile type.
///
/// The handle is a plain slot index and carries no generation. It addresses
/// exactly one [`TileRegistry`] instance; rebuilding content from the same source
/// reproduces the same indices, a different content source may reuse an index for
/// another tile.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, DeriveEncode, DeriveDecode)]
pub struct TileId(u32);

impl TileId {
    /// Builds a handle from a raw slot index.
    pub const fn new(index: u32) -> TileId {
        TileId(index)
    }

    /// Raw slot index.
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// Flat identifier of one visual state of one tile type.
///
/// States of all tile types are numbered consecutively; [`TileRegistry::resolve`]
/// maps a state id back to its tile type and variant index.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileStateId(u32);

impl TileStateId {
    /// Builds a state id from a raw index.
    pub const fn new(index: u32) -> TileStateId {
        TileStateId(index)
    }

    /// Raw index.
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// Per-context representation of one [`TileStateId`].
///
/// The default implementation is the flat state number used by the unit
/// context. A context carrying content tile tables writes a stable tile key and
/// variant instead and resolves them back through its table.
pub trait TileCodec {
    /// Encodes one tile state.
    fn encode_tile_state<E: Encoder>(
        &self,
        encoder: &mut E,
        state: TileStateId,
    ) -> Result<(), CodecError<E::Source>> {
        encoder.u32(state.index())
    }

    /// Decodes one tile state.
    fn decode_tile_state<D: Decoder>(
        &self,
        decoder: &mut D,
    ) -> Result<TileStateId, CodecError<D::Source>> {
        Ok(TileStateId::new(decoder.u32()?))
    }
}

impl TileCodec for () {}

impl<C: TileCodec + ?Sized> Encode<C> for TileStateId {
    fn encode<E: Encoder>(
        &self,
        encoder: &mut E,
        ctx: &mut C,
    ) -> Result<(), CodecError<E::Source>> {
        ctx.encode_tile_state(encoder, *self)
    }
}

impl<C: TileCodec + ?Sized> Decode<C> for TileStateId {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        ctx.decode_tile_state(decoder)
    }
}

impl TileCodec for BehaviorPack {
    fn encode_tile_state<E: Encoder>(
        &self,
        encoder: &mut E,
        state: TileStateId,
    ) -> Result<(), CodecError<E::Source>> {
        let (key, variant) = self.tiles.state_key_variant(state).ok_or_else(|| {
            CodecError::unsupported(format!(
                "tile state {} is not in the behavior pack",
                state.index()
            ))
        })?;
        encoder.begin_seq(2)?;
        encoder.str(key)?;
        encoder.u32(variant)?;
        encoder.end_seq()
    }

    fn decode_tile_state<D: Decoder>(
        &self,
        decoder: &mut D,
    ) -> Result<TileStateId, CodecError<D::Source>> {
        let len = decoder.begin_seq()?;
        if len != 2 {
            return Err(CodecError::invalid(
                "tile state entry must contain a key and a variant",
            ));
        }
        let key = decoder.str()?;
        let variant = decoder.u32()?;
        decoder.end_seq()?;
        self.tiles
            .state_by_key_variant(&key, variant)
            .ok_or_else(|| {
                CodecError::unsupported(format!(
                    "tile `{key}` variant {variant} is not in the behavior pack"
                ))
            })
    }
}

impl PalettedContainerElem for TileStateId {
    /// The flat state id as stored in a region palette.
    fn as_u32(self) -> u32 {
        self.0
    }

    /// Rebuilds a state id from a region palette entry.
    fn from_u32(val: u32) -> Self {
        TileStateId(val)
    }
}

impl SemanticHash for TileStateId {
    fn semantic_hash<H: SemanticHasher + ?Sized>(&self, state: &mut H) {
        self.0.semantic_hash(state);
    }
}

/// A state id resolved back to its tile type and variant.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct TileState {
    /// Tile type the state belongs to.
    pub tile: TileId,
    /// Variant index inside the tile type; below `TileDef::tile_states`.
    pub variant: u32,
}

/// The immutable, deterministic table of tile types and their state ranges.
///
/// Only `defs` is stored and encoded; `tiles` is derived from it in declaration
/// order and rebuilt after decoding. Invariants: entries are sorted by stable
/// key; `TileId(index)` is the entry at that position; `first_state` values are
/// strictly ascending and the state range of an entry is exactly
/// `def.tile_states` long.
#[derive(
    Clone, Debug, Default, PartialEq, DeriveEncode, DeriveDecode, DeriveComputed, DeriveSemanticHash,
)]
#[codec(check = self.check_decode())]
pub struct TileRegistry {
    /// Definitions in stable-key order.
    defs: Registry<TileDef>,
    /// Entries rebuilt from the definitions.
    #[codec(computed = tile_entries(&defs))]
    tiles: Vec<RegisteredTile>,
}

impl TileRegistry {
    /// Rebuilds the shared value from its definitions and runs the semantic
    /// check; handwritten loaders use this instead of reconstructing the
    /// derived entries themselves.
    pub(crate) fn finish(defs: Registry<TileDef>) -> Result<TileRegistry, RegistryBuildError> {
        let value = TileRegistry::compute_fields(defs).map_err(RegistryBuildError::Invalid)?;
        value
            .check_decode()
            .map_err(|message| RegistryBuildError::Invalid(Box::from(message)))?;
        Ok(value)
    }

    /// Number of registered tile types.
    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    /// Entry of a handle, or `None` when the index is out of range.
    pub fn get(&self, id: TileId) -> Option<&RegisteredTile> {
        self.tiles.get(id.0 as usize)
    }

    /// Looks a tile type up by its stable key; `O(log n)`.
    pub fn find(&self, key: &str) -> Option<TileId> {
        self.tiles
            .binary_search_by(|tile| tile.key.as_ref().cmp(key))
            .ok()
            .map(|index| TileId::new(index as u32))
    }

    /// Entries in slot order, paired with their handles.
    pub fn iter(&self) -> impl Iterator<Item = (TileId, &RegisteredTile)> + '_ {
        self.tiles
            .iter()
            .enumerate()
            .map(|(index, tile)| (TileId::new(index as u32), tile))
    }

    /// Total number of flat states, i.e. one past the last valid
    /// [`TileStateId`] (`0` for an empty registry).
    pub fn state_count(&self) -> u32 {
        match self.tiles.last() {
            Some(tile) => tile.first_state.0 + tile.def.tile_states,
            None => 0,
        }
    }

    /// Resolves a flat state id back to its tile type and variant.
    ///
    /// Returns `None` for an id outside `0 .. state_count()`, which a save or a
    /// message from a peer with a different content hash can produce.
    pub fn resolve(&self, state: TileStateId) -> Option<TileState> {
        let upper = self
            .tiles
            .partition_point(|tile| tile.first_state.0 <= state.0);
        let tile = self.tiles.get(upper.checked_sub(1)?)?;
        let variant = state.0.checked_sub(tile.first_state.0)?;
        if variant < tile.def.tile_states {
            Some(TileState {
                tile: tile.id,
                variant,
            })
        } else {
            None
        }
    }

    /// Whether `state` belongs to this registry.
    pub fn contains_state(&self, state: TileStateId) -> bool {
        self.resolve(state).is_some()
    }

    /// Resolves one stable tile key and variant index to its flat state.
    pub fn state_by_key_variant(&self, key: &str, variant: u32) -> Option<TileStateId> {
        let id = self.find(key)?;
        let tile = self.get(id)?;
        if variant >= tile.def.tile_states {
            return None;
        }
        Some(TileStateId::new(tile.first_state.index() + variant))
    }

    /// Stable key and variant index of one flat state.
    pub fn state_key_variant(&self, state: TileStateId) -> Option<(&str, u32)> {
        let resolved = self.resolve(state)?;
        let tile = self.get(resolved.tile)?;
        Some((tile.key.as_ref(), resolved.variant))
    }
}

/// Rebuilds the entries, handles and contiguous state ranges of one
/// definitions table; keys are already sorted and unique in the registry.
fn tile_entries(defs: &Registry<TileDef>) -> Result<Vec<RegisteredTile>, Box<str>> {
    let mut tiles = Vec::with_capacity(defs.len());
    let mut first_state = 0u32;
    for (id, def) in defs.iter() {
        let key = defs
            .key_of(id)
            .ok_or_else(|| Box::from("tile table entry has no key"))?;
        if def.tile_states == 0 {
            return Err(Box::from("a tile type declares no visual states"));
        }
        let next = first_state
            .checked_add(def.tile_states)
            .ok_or_else(|| Box::from("the tile state count overflows u32"))?;
        tiles.push(RegisteredTile {
            key: Box::from(key),
            def: def.clone(),
            id: TileId::new(id.index()),
            first_state: TileStateId::new(first_state),
        });
        first_state = next;
    }
    Ok(tiles)
}

/// Collects tile types by stable key and seals them into a [`TileRegistry`].
///
/// Like the generic registry builder, handles only exist after `finish`: it sorts
/// the entries by key and assigns the contiguous state ranges in that order.
pub struct TileRegistryBuilder {
    /// Pending entries in insertion order.
    entries: Vec<(Box<str>, TileDef)>,
}

impl Default for TileRegistryBuilder {
    /// An empty builder.
    fn default() -> TileRegistryBuilder {
        TileRegistryBuilder::new()
    }
}

impl TileRegistryBuilder {
    /// An empty builder.
    pub fn new() -> TileRegistryBuilder {
        TileRegistryBuilder {
            entries: Vec::new(),
        }
    }

    /// An empty builder with room for `capacity` entries.
    pub fn with_capacity(capacity: usize) -> TileRegistryBuilder {
        TileRegistryBuilder {
            entries: Vec::with_capacity(capacity),
        }
    }

    /// Adds one tile type; duplicates are detected by
    /// [`TileRegistryBuilder::finish`].
    pub fn add(&mut self, key: &str, def: TileDef) -> &mut TileRegistryBuilder {
        self.entries.push((Box::from(key), def));
        self
    }

    /// Seals the table: sorts by stable key, rejects empty and duplicate keys and
    /// tile types without states, then assigns the contiguous state ranges.
    ///
    /// The state count must not overflow `u32`; a table that large is a content
    /// error rather than a wrapping range.
    pub fn finish(self) -> Result<TileRegistry, RegistryBuildError> {
        let mut builder = RegistryBuilder::with_capacity(self.entries.len());
        for (key, def) in self.entries {
            builder.add(&key, def);
        }
        TileRegistry::finish(builder.finish()?)
    }
}

/// How the terrain of a virgin (never edited) region is chosen.
///
/// The source belongs to content: a new document materializes its finite
/// regions once, and the generated cells are stored in the document's world, so
/// loading needs no content-side preset lookup.
#[derive(Clone, Debug, PartialEq)]
pub enum TileSource {
    /// Every cell of a virgin region has this state.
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
    /// State of one virgin cell.
    ///
    /// The registry is needed by the procedural source to map noise values onto
    /// registered states; `Fixed` ignores it. The result is a pure function of
    /// the source, the registry and the coordinate.
    pub fn state_at(&self, tiles: &TileRegistry, pos: Vec2<i32>) -> TileStateId {
        match self {
            TileSource::Fixed(state) => *state,
            TileSource::Procedural { seed } => {
                let count = tiles.state_count();
                if count == 0 {
                    return TileStateId::new(0);
                }
                let mixed = procedural_value(*seed, pos);
                TileStateId::new((mixed % u64::from(count)) as u32)
            }
        }
    }
}

/// A finite terrain region of a map preset.
///
/// `origin` and `size` describe an axis-aligned rectangle in absolute map
/// coordinates; `source` initializes its cells. The runtime world stores the
/// generated cells, not the source.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub struct MapRegion {
    /// Absolute map position of the region's `(0, 0)` cell.
    pub origin: Vec2<i32>,
    /// Width (`x`) and height (`y`) in tiles; both must be positive.
    pub size: Vec2<u32>,
    /// Initializer of the virgin cells.
    pub source: TileSource,
}

/// A named terrain recipe used when a new document is created.
///
/// A preset never carries objects: a new document starts with an empty world, and
/// only the finite terrain regions come from the preset. Presets are registry
/// entries so that the "new document" menu is content-driven and every region
/// source is validated against the tile table.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub struct MapPreset {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Edge length of one map tile, in metres; positive and finite.
    ///
    /// The value is copied into the generated terrain and is part of the content
    /// hash, because it defines the world-to-tile mapping.
    pub tile_size_m: f32,
    /// Finite terrain regions of a new document.
    pub regions: Vec<MapRegion>,
}

impl RegistryType for MapPreset {
    const TYPE_NAME: &'static str = "MapPreset";
}

/// Placeholder procedural rule: a deterministic integer mix of the seed and the
/// map coordinate. The content-side noise rules are not authored yet.
fn procedural_value(seed: u64, pos: Vec2<i32>) -> u64 {
    let mut value = seed;
    value ^= u64::from(pos.x as u32).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    value ^= u64::from(pos.y as u32).wrapping_mul(0xc2b2_ae3d_27d4_eb4f);
    mix64(value)
}

/// SplitMix64 finalizer: platform-independent bit mixing.
fn mix64(mut value: u64) -> u64 {
    value ^= value >> 30;
    value = value.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value ^= value >> 27;
    value = value.wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

impl TileRegistry {
    fn check_decode(&self) -> Result<(), &'static str> {
        let mut first_state = 0u32;
        let mut previous_key: Option<&str> = None;
        for (index, tile) in self.tiles.iter().enumerate() {
            let slot = u32::try_from(index).map_err(|_| "tile entry index exceeds u32")?;
            if tile.key.is_empty()
                || tile.def.tile_states == 0
                || tile.id != TileId::new(slot)
                || tile.first_state.index() != first_state
                || previous_key.is_some_and(|previous| previous >= tile.key.as_ref())
            {
                return Err("tile registry invariants are violated");
            }
            first_state = first_state
                .checked_add(tile.def.tile_states)
                .ok_or("tile state count overflows u32")?;
            previous_key = Some(tile.key.as_ref());
        }
        Ok(())
    }
}

impl<C: TileCodec + ?Sized> Encode<C> for TileSource {
    fn encode<E: Encoder>(
        &self,
        encoder: &mut E,
        ctx: &mut C,
    ) -> Result<(), CodecError<E::Source>> {
        encoder.begin_enum("TileSource")?;
        match self {
            TileSource::Fixed(state) => {
                encoder.variant(0, "fixed")?;
                state.encode(encoder, ctx)?;
            }
            TileSource::Procedural { seed } => {
                encoder.variant(1, "procedural")?;
                encoder.u64(*seed)?;
            }
        }
        encoder.end_enum()
    }
}

impl<C: TileCodec + ?Sized> Decode<C> for TileSource {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        Decoder::begin_enum(decoder, "TileSource")?;
        if Decoder::variant(decoder, "fixed")?.is_some() {
            let state = decoder.decode::<TileStateId, C>(ctx)?;
            Decoder::end_enum(decoder)?;
            return Ok(TileSource::Fixed(state));
        }
        if Decoder::variant(decoder, "procedural")?.is_some() {
            let seed = decoder.decode::<u64, C>(ctx)?;
            Decoder::end_enum(decoder)?;
            return Ok(TileSource::Procedural { seed });
        }
        Decoder::end_enum(decoder)?;
        Err(CodecError::invalid("unknown TileSource variant"))
    }
}
