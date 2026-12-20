//! Finite terrain regions inside the unbounded map.
//!
//! The map has no bounds, but terrain exists only in a finite set of finite
//! axis-aligned rectangular regions. Outside every region [`Terrain::state_at`]
//! returns `None`: the map renders as empty and objects may still be placed
//! there. Because the terrain is bounded it lives in
//! [`World`](crate::world::World) and is mirrored and saved with the rest of the
//! world; there is no chunk loading, streaming or storage layer.
//!
//! Regions are stored in a [`BTreeMap`] keyed by their origin, so iteration and
//! saving are deterministic. A region stores a palette-compressed container of
//! tile states, x-major: index `local_x * size.y + local_y`, with local
//! coordinates relative to `origin`. Regions never overlap, so a tile position
//! addresses at most one cell.
//!
//! `Terrain` only owns geometry and cell data. Whether a cell state belongs to
//! the document's tile registry is checked by `World`, which owns the immutable
//! behavior pack.

use std::collections::BTreeMap;
use std::fmt;

use ccineud_codec::binary::{BinaryDecoder, BinaryEncoder};
use ccineud_codec::bytes::{Read, Write};
use ccineud_codec::{Decode, Decoder, Encode, Encoder, Error as CodecError};
use ccineud_codec_macros::{Decode as DeriveDecode, Encode as DeriveEncode};
use ccineud_util::math::Vec2;
use ccineud_util::palette::{PalettedContainer, PalettedContainerElem};

use crate::registry::tile::TileStateId;

use super::WorldCodecContext;

/// Position of one tile in the infinite map.
///
/// Signed: the map has no origin corner and no bound.
pub type TilePos = Vec2<i32>;

/// One finite rectangular terrain region.
///
/// The key under which the region is stored in [`Terrain::regions`] equals
/// `origin`. Cells are x-major and the container length must be
/// `size.x * size.y`.
#[derive(Clone, Debug, PartialEq)]
pub struct TerrainRegion {
    /// Absolute map position of the region's `(0, 0)` cell.
    pub origin: TilePos,
    /// Width (`x`) and height (`y`) in tiles; both must be positive.
    pub size: Vec2<u32>,
    /// Cells in x-major order.
    pub tiles: PalettedContainer<TileStateId>,
}

impl TerrainRegion {
    /// Index of `pos` inside [`TerrainRegion::tiles`], or `None` when `pos` is
    /// outside the region.
    pub fn index_of(&self, pos: TilePos) -> Option<u32> {
        let local_x = i64::from(pos.x) - i64::from(self.origin.x);
        let local_y = i64::from(pos.y) - i64::from(self.origin.y);
        if local_x < 0
            || local_y < 0
            || local_x >= i64::from(self.size.x)
            || local_y >= i64::from(self.size.y)
        {
            return None;
        }
        let index = local_x as u64 * u64::from(self.size.y) + local_y as u64;
        u32::try_from(index).ok()
    }
}

/// All terrain of one document: a tile size and a finite set of regions.
///
/// The map itself is infinite; a position outside every region has no terrain.
/// The set is dynamic: regions can be added and removed while the document is
/// open, but regions never overlap and a region's key is its origin. Changing a
/// region's size is a removal followed by an insertion.
///
/// Invariants (checked by [`Terrain::check_invariants`]):
/// * `tile_size_m` is positive and finite;
/// * every key equals its region's `origin`;
/// * every region has positive size, its container length equals
///   `size.x * size.y`, and regions do not overlap.
#[derive(Clone, Debug, PartialEq)]
pub struct Terrain {
    /// Edge length of one map tile, in metres.
    pub tile_size_m: f32,
    /// Regions by origin.
    pub regions: BTreeMap<TilePos, TerrainRegion>,
}

impl Terrain {
    /// An empty terrain with the given tile size.
    pub fn new(tile_size_m: f32) -> Terrain {
        Terrain {
            tile_size_m,
            regions: BTreeMap::new(),
        }
    }

    /// Inserts a region keyed by its origin.
    ///
    /// Rejects a duplicate origin, a non-positive size, a container length that
    /// does not match the size, and a region overlapping an existing one. Tile
    /// state validity is checked by `World`, which owns the tile registry.
    pub fn add_region(&mut self, region: TerrainRegion) -> Result<(), TerrainError> {
        if region.size.x == 0 || region.size.y == 0 {
            return Err(TerrainError::Invariant("region size must be positive"));
        }
        let cells = u64::from(region.size.x) * u64::from(region.size.y);
        if cells != u64::from(region.tiles.len()) {
            return Err(TerrainError::Invariant(
                "region cell count does not match its size",
            ));
        }
        if self.regions.contains_key(&region.origin) {
            return Err(TerrainError::Invariant("region origin already exists"));
        }
        if self
            .regions
            .values()
            .any(|existing| regions_overlap(existing, &region))
        {
            return Err(TerrainError::Invariant(
                "region overlaps an existing region",
            ));
        }
        self.regions.insert(region.origin, region);
        Ok(())
    }

    /// Removes the region with the given origin.
    pub fn remove_region(&mut self, origin: TilePos) -> Option<TerrainRegion> {
        self.regions.remove(&origin)
    }

    /// The region containing `pos`, if any.
    ///
    /// Regions do not overlap, so there is at most one. The lookup walks the
    /// map backwards from `pos`; every containing region has an origin at or
    /// before `pos` in map order.
    pub fn region_at(&self, pos: TilePos) -> Option<&TerrainRegion> {
        self.regions
            .range(..=pos)
            .rev()
            .find(|(_, region)| region.index_of(pos).is_some())
            .map(|(_, region)| region)
    }

    /// State of one tile, or `None` when the position has no terrain.
    pub fn state_at(&self, pos: TilePos) -> Option<TileStateId> {
        let region = self.region_at(pos)?;
        let index = region.index_of(pos)?;
        Some(region.tiles.get(index))
    }

    /// Overwrites one tile inside an existing region.
    ///
    /// Rejects a position outside every region; it never creates a region.
    pub fn set_state(&mut self, pos: TilePos, state: TileStateId) -> Result<(), TerrainError> {
        let origin = self
            .region_at(pos)
            .map(|region| region.origin)
            .ok_or(TerrainError::NoTerrain)?;
        let region = self
            .regions
            .get_mut(&origin)
            .ok_or(TerrainError::NoTerrain)?;
        let index = region.index_of(pos).ok_or(TerrainError::NoTerrain)?;
        region.tiles.set(index, state);
        Ok(())
    }

    /// Checks the geometric invariants of this terrain.
    ///
    /// Tile state validity is checked by `World`, which owns the tile registry.
    pub fn check_invariants(&self) -> Result<(), TerrainError> {
        if !(self.tile_size_m.is_finite() && self.tile_size_m > 0.0) {
            return Err(TerrainError::Invariant(
                "tile size must be positive and finite",
            ));
        }
        // Regions are visited in key order, so origins are non-decreasing in
        // x. Keeping only the regions whose x range still reaches the current
        // origin leaves every possible overlap partner active.
        let mut active: Vec<&TerrainRegion> = Vec::new();
        for (key, region) in &self.regions {
            if *key != region.origin {
                return Err(TerrainError::Invariant(
                    "region key does not match its origin",
                ));
            }
            if region.size.x == 0 || region.size.y == 0 {
                return Err(TerrainError::Invariant("region size must be positive"));
            }
            let cells = u64::from(region.size.x) * u64::from(region.size.y);
            if cells != u64::from(region.tiles.len()) {
                return Err(TerrainError::Invariant(
                    "region cell count does not match its size",
                ));
            }
            let min_x = i64::from(region.origin.x);
            active.retain(|other| i64::from(other.origin.x) + i64::from(other.size.x) > min_x);
            let min_y = i64::from(region.origin.y);
            let max_y = min_y + i64::from(region.size.y);
            for other in &active {
                let other_min_y = i64::from(other.origin.y);
                let other_max_y = other_min_y + i64::from(other.size.y);
                if other_min_y < max_y && min_y < other_max_y {
                    return Err(TerrainError::Invariant("regions overlap"));
                }
            }
            active.push(region);
        }
        Ok(())
    }

    /// Encodes the terrain.
    ///
    /// Layout: the `tile_size_m` bits, a `u32` region count, then every region
    /// in key order: its `i32` origin, its `u32` size, and its cells. The tile
    /// registry is not written here: `World`'s codec writes the document's
    /// behavior pack before the terrain, and tile state validity is a world
    /// check.
    pub fn save<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        let mut encoder = BinaryEncoder::new(sink);
        <Terrain as Encode<()>>::encode(self, &mut encoder, &mut ())
    }

    /// Decodes terrain written by [`Terrain::save`].
    ///
    /// This checks geometry only; the caller validates every state against its
    /// tile registry.
    pub fn load<R: Read + ?Sized>(source: &mut R) -> Result<Terrain, CodecError<R::Err>> {
        let mut decoder = BinaryDecoder::new(source);
        let terrain = <Terrain as Decode<()>>::decode(&mut decoder, &mut ())?;
        decoder.finish()?;
        Ok(terrain)
    }
}

impl<C: WorldCodecContext + ?Sized> Encode<C> for Terrain {
    fn encode<E: Encoder>(
        &self,
        encoder: &mut E,
        ctx: &mut C,
    ) -> Result<(), CodecError<E::Source>> {
        encoder.begin_struct("Terrain")?;
        encoder.field("tile_size_m")?;
        self.tile_size_m.encode(encoder, ctx)?;
        encoder.field("regions")?;
        encoder.begin_seq(self.regions.len())?;
        for region in self.regions.values() {
            region.encode(encoder, ctx)?;
        }
        encoder.end_seq()?;
        encoder.end_struct()
    }
}

impl<C: WorldCodecContext + ?Sized> Decode<C> for Terrain {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        decoder.begin_struct("Terrain")?;
        if !decoder.field("tile_size_m")? {
            return Err(CodecError::invalid("missing field `tile_size_m`"));
        }
        let tile_size_m = decoder.decode::<f32, C>(ctx)?;
        if !(tile_size_m.is_finite() && tile_size_m > 0.0) {
            return Err(CodecError::invalid(
                "terrain tile size must be positive and finite",
            ));
        }
        if !decoder.field("regions")? {
            return Err(CodecError::invalid("missing field `regions`"));
        }
        let count = decoder.begin_seq()?;
        let mut terrain = Terrain::new(tile_size_m);
        for _ in 0..count {
            let region = decoder.decode::<TerrainRegion, C>(ctx)?;
            terrain
                .add_region(region)
                .map_err(|error| CodecError::invalid(error.to_string()))?;
        }
        decoder.end_seq()?;
        decoder.end_struct()?;
        Ok(terrain)
    }
}

impl Default for Terrain {
    /// A placeholder empty terrain with a one-metre tile.
    ///
    /// A blank world starts with this value; a new document replaces it with the
    /// terrain generated from its map preset.
    fn default() -> Terrain {
        Terrain::new(1.0)
    }
}

/// One tile overwrite in the world protocol.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, DeriveEncode, DeriveDecode)]
pub struct TileEdit {
    /// Absolute map position.
    pub pos: TilePos,
    /// New state of the tile.
    pub state: TileStateId,
}

/// Failure of terrain geometry or of a tile state check.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TerrainError {
    /// The tile state does not belong to the document's tile registry.
    ///
    /// This is produced by `World` when it validates terrain against its
    /// immutable behavior pack.
    UnknownTile,
    /// No region contains the position or has the origin.
    NoTerrain,
    /// An invariant of the terrain was violated.
    Invariant(&'static str),
}

impl fmt::Display for TerrainError {
    /// Human-readable description for diagnostics.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TerrainError::UnknownTile => f.write_str("tile state is not in the registry"),
            TerrainError::NoTerrain => f.write_str("position has no terrain"),
            TerrainError::Invariant(message) => {
                write!(f, "terrain invariant violated: {message}")
            }
        }
    }
}

/// Encoded in declaration order: `origin`, `size`, `tiles`. The palette
/// container is written in its compacted form so equal cells produce equal
/// bytes.
impl<C: WorldCodecContext + ?Sized> Encode<C> for TerrainRegion {
    fn encode<E: Encoder>(
        &self,
        encoder: &mut E,
        ctx: &mut C,
    ) -> Result<(), CodecError<E::Source>> {
        let mut tiles = self.tiles.clone();
        tiles.compact();
        encoder.begin_struct("TerrainRegion")?;
        encoder.field("origin")?;
        self.origin.encode(encoder, ctx)?;
        encoder.field("size")?;
        self.size.encode(encoder, ctx)?;
        encoder.field("tiles")?;
        encode_tiles(&tiles, encoder, ctx)?;
        encoder.end_struct()
    }
}

impl<C: WorldCodecContext + ?Sized> Decode<C> for TerrainRegion {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        decoder.begin_struct("TerrainRegion")?;
        if !decoder.field("origin")? {
            return Err(CodecError::invalid("missing field `origin`"));
        }
        let origin = decoder.decode::<TilePos, C>(ctx)?;
        if !decoder.field("size")? {
            return Err(CodecError::invalid("missing field `size`"));
        }
        let size = decoder.decode::<Vec2<u32>, C>(ctx)?;
        if size.x == 0 || size.y == 0 {
            return Err(CodecError::invalid("region size must be positive"));
        }
        let cells = u64::from(size.x) * u64::from(size.y);
        let len = u32::try_from(cells)
            .map_err(|_| CodecError::invalid("region cell count exceeds u32"))?;
        if !decoder.field("tiles")? {
            return Err(CodecError::invalid("missing field `tiles`"));
        }
        let tiles = decode_tiles(decoder, len, ctx)?;
        decoder.end_struct()?;
        if tiles.len() != len {
            return Err(CodecError::invalid(
                "region cell count does not match its size",
            ));
        }
        Ok(TerrainRegion {
            origin,
            size,
            tiles,
        })
    }
}

/// Whether two region rectangles share at least one cell; touching edges do not
/// overlap.
fn regions_overlap(left: &TerrainRegion, right: &TerrainRegion) -> bool {
    let left_min_x = i64::from(left.origin.x);
    let left_max_x = left_min_x + i64::from(left.size.x);
    let left_min_y = i64::from(left.origin.y);
    let left_max_y = left_min_y + i64::from(left.size.y);
    let right_min_x = i64::from(right.origin.x);
    let right_max_x = right_min_x + i64::from(right.size.x);
    let right_min_y = i64::from(right.origin.y);
    let right_max_y = right_min_y + i64::from(right.size.y);
    left_min_x < right_max_x
        && right_min_x < left_max_x
        && left_min_y < right_max_y
        && right_min_y < left_max_y
}

/// Number of 64-bit words a packed array of `len` items at width `bits` needs.
fn packed_word_count(len: u32, bits: u8) -> usize {
    if bits == 0 || len == 0 {
        return 0;
    }
    (u64::from(len) * u64::from(bits)).div_ceil(64) as usize
}

/// Number of bits needed to index `len` palette entries.
fn palette_bits(len: usize) -> u8 {
    if len <= 1 {
        0
    } else {
        (usize::BITS - (len - 1).leading_zeros()) as u8
    }
}

/// Reads one item from a packed word stream, low bits first.
///
/// The caller guarantees `bits <= 32` and that the stream covers `len` items.
fn packed_value(words: &[u64], bits: u8, index: u32) -> u32 {
    if bits == 0 {
        return 0;
    }
    let bit = u64::from(index) * u64::from(bits);
    let word = (bit / 64) as usize;
    let shift = (bit % 64) as u32;
    let mask = if bits == 32 {
        u64::from(u32::MAX)
    } else {
        (1u64 << bits) - 1
    };
    let low = words[word] >> shift;
    let value = if shift + u32::from(bits) <= 64 {
        low & mask
    } else {
        (low | (words[word + 1] << (64 - shift))) & mask
    };
    value as u32
}

/// Writes a palette container in its compacted form: the palette, the packed
/// cell width and the packed words. Palette entries go through the codec
/// context so the stable representation uses `(tile key, variant)` pairs.
fn encode_tiles<C: WorldCodecContext + ?Sized, E: Encoder>(
    tiles: &PalettedContainer<TileStateId>,
    encoder: &mut E,
    ctx: &mut C,
) -> Result<(), CodecError<E::Source>> {
    let palette: Vec<TileStateId> = tiles
        .palette()
        .values()
        .iter()
        .map(|value| TileStateId::from_u32(*value))
        .collect();
    encoder.begin_struct("PalettedContainer")?;
    encoder.field("palette")?;
    encoder.begin_seq(palette.len())?;
    for value in &palette {
        ctx.encode_tile_state(encoder, *value)?;
    }
    encoder.end_seq()?;
    encoder.field("bits")?;
    tiles.bits().encode(encoder, ctx)?;
    encoder.field("words")?;
    let words = tiles.data().words();
    encoder.begin_seq(words.len())?;
    for word in words {
        word.encode(encoder, ctx)?;
    }
    encoder.end_seq()?;
    encoder.end_struct()
}

/// Reads a palette container written by [`encode_tiles`] for `len` cells.
fn decode_tiles<C: WorldCodecContext + ?Sized, D: Decoder>(
    decoder: &mut D,
    len: u32,
    ctx: &mut C,
) -> Result<PalettedContainer<TileStateId>, CodecError<D::Source>> {
    decoder.begin_struct("PalettedContainer")?;
    if !decoder.field("palette")? {
        return Err(CodecError::invalid("missing field `palette`"));
    }
    let palette_len = decoder.begin_seq()?;
    if palette_len > len as usize {
        return Err(CodecError::invalid(
            "palette has more entries than region cells",
        ));
    }
    let mut palette: Vec<TileStateId> = Vec::with_capacity(palette_len);
    for _ in 0..palette_len {
        palette.push(ctx.decode_tile_state(decoder)?);
    }
    decoder.end_seq()?;
    if !decoder.field("bits")? {
        return Err(CodecError::invalid("missing field `bits`"));
    }
    let bits = decoder.decode::<u8, C>(ctx)?;
    if bits > 32 {
        return Err(CodecError::invalid("invalid packed cell width"));
    }
    if bits != palette_bits(palette_len) {
        return Err(CodecError::invalid(
            "packed cell width does not match the palette size",
        ));
    }
    if len > 0 && palette.is_empty() {
        return Err(CodecError::invalid(
            "a non-empty region palette must not be empty",
        ));
    }
    if len == 0 && palette_len != 0 {
        return Err(CodecError::invalid(
            "an empty region must not carry palette entries",
        ));
    }
    if !decoder.field("words")? {
        return Err(CodecError::invalid("missing field `words`"));
    }
    let word_count = decoder.begin_seq()?;
    if word_count != packed_word_count(len, bits) {
        return Err(CodecError::invalid(
            "packed cell word count does not match the region size",
        ));
    }
    let mut words = Vec::with_capacity(word_count.min(4096));
    for _ in 0..word_count {
        words.push(decoder.decode::<u64, C>(ctx)?);
    }
    decoder.end_seq()?;
    decoder.end_struct()?;

    if len == 0 {
        return Ok(PalettedContainer::new(0, TileStateId::new(0)));
    }
    let mut sorted: Vec<u32> = palette.iter().map(|state| state.index()).collect();
    sorted.sort_unstable();
    for pair in sorted.windows(2) {
        if pair[0] == pair[1] {
            return Err(CodecError::invalid("palette contains a duplicate entry"));
        }
    }
    if bits == 0 {
        let mut tiles = PalettedContainer::<TileStateId>::new(len, palette[0]);
        tiles.compact();
        return Ok(tiles);
    }

    for index in 0..len {
        if packed_value(&words, bits, index) as usize >= palette.len() {
            return Err(ctx.content_error("palette index is out of range"));
        }
    }
    let mut tiles = PalettedContainer::<TileStateId>::from_fn(len, |index| {
        palette[packed_value(&words, bits, index) as usize]
    });
    tiles.compact();
    Ok(tiles)
}
