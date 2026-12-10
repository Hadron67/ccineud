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

use ccineud_util::io::{Decode, Encode, Error as CodecError, Read, Write};
use ccineud_util::palette::PalettedContainer;

use crate::math::Vec2;
use crate::registry::tile::TileStateId;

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
        let _ = pos;
        todo!("compute the x-major index of a position inside this region")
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
        let _ = region;
        todo!("validate the region geometry and insert it by origin")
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
        let _ = pos;
        todo!("scan backwards from pos for a region that contains it")
    }

    /// State of one tile, or `None` when the position has no terrain.
    pub fn state_at(&self, pos: TilePos) -> Option<TileStateId> {
        let _ = pos;
        todo!("resolve the region and read its cell")
    }

    /// Overwrites one tile inside an existing region.
    ///
    /// Rejects a position outside every region; it never creates a region.
    pub fn set_state(&mut self, pos: TilePos, state: TileStateId) -> Result<(), TerrainError> {
        let _ = (pos, state);
        todo!("find the region and write the cell")
    }

    /// Checks the geometric invariants of this terrain.
    ///
    /// Tile state validity is checked by `World`, which owns the tile registry.
    pub fn check_invariants(&self) -> Result<(), TerrainError> {
        let _ = self;
        todo!("check the tile size, keys, sizes and overlaps")
    }

    /// Encodes the terrain.
    ///
    /// Layout: the `tile_size_m` bits, a `u32` region count, then every region
    /// in key order: its `i32` origin, its `u32` size, and its cells. The tile
    /// registry is not written here: `World`'s codec writes the document's
    /// behavior pack before the terrain, and tile state validity is a world
    /// check.
    pub fn save<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        let _ = sink;
        todo!("write the tile size and the regions in key order")
    }

    /// Decodes terrain written by [`Terrain::save`].
    ///
    /// This checks geometry only; the caller validates every state against its
    /// tile registry.
    pub fn load<R: Read + ?Sized>(source: &mut R) -> Result<Terrain, CodecError<R::Err>> {
        let _ = source;
        todo!("read the tile size and the regions")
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
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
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

/// Encoded in declaration order: `pos`, `state`.
impl Encode for TileEdit {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.pos.encode(sink)?;
        self.state.encode(sink)
    }
}

impl Decode for TileEdit {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Ok(TileEdit {
            pos: TilePos::decode(source)?,
            state: TileStateId::decode(source)?,
        })
    }
}

/// Encoded in declaration order: `origin`, `size`, `tiles`. The palette
/// container is written in its compacted form so equal cells produce equal
/// bytes.
impl Encode for TerrainRegion {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        let _ = (self, sink);
        todo!("write the region origin, size and compacted cells")
    }
}

impl Decode for TerrainRegion {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        let _ = source;
        todo!("read the region origin, size and cells, checking the cell count")
    }
}

/// Delegate of [`Terrain::save`], so a whole world or a `NewDocument` message can
/// encode the terrain through the generic codec traits.
impl Encode for Terrain {
    fn encode<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        self.save(sink)
    }
}

/// Delegate of [`Terrain::load`].
impl Decode for Terrain {
    fn decode<R: Read + ?Sized>(source: &mut R) -> Result<Self, CodecError<R::Err>> {
        Terrain::load(source)
    }
}
