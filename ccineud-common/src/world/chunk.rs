//! SCAFFOLDING ITEM
//!
//! Chunk cell storage for the infinite terrain.
//!
//! The map has no bounds; a chunk is a fixed square of tiles addressed by signed
//! chunk coordinates, so the address space extends in every direction. [`Chunk`]
//! is either [`Chunk::Clean`] (no cells stored; equals freshly generated terrain)
//! or [`Chunk::Dirty`] (the edited cells). Saving writes only the dirty chunks;
//! loading regenerates every chunk that is not in the save.
//!
//! The authoritative server-side store is
//! [`crate::world::terrain::ServerChunkMap`], the loaded client-side window is
//! [`crate::world::terrain::ClientChunkMap`]; this module only defines the shared
//! cell container and its addressing.
//!
//! Cell order inside a chunk is x-major: index `x * CHUNK_SIZE + y`, where `x` and
//! `y` are the local coordinates in `0 .. CHUNK_SIZE`. The same order is used for
//! the packed palette cells and for the save format, so two runs always agree.
//!
//! Chunks are generated from a [`TileSource`](crate::registry::tile::TileSource) and are therefore pure data: no
//! thread, no I/O and no random number generator is involved while querying.

use ccineud_util::palette::PalettedContainer;

use crate::math::Vec2;
use crate::registry::tile::TileStateId;

/// SCAFFOLDING ITEM
///
/// Number of tiles along one chunk edge.
///
/// Chunks are square; the value is part of the save format and is fixed for the
/// lifetime of a document.
pub const CHUNK_SIZE: u32 = 16;

/// SCAFFOLDING ITEM
///
/// Number of tiles in one chunk.
pub const CHUNK_CELLS: u32 = CHUNK_SIZE * CHUNK_SIZE;

/// SCAFFOLDING ITEM
///
/// Position of one chunk in the infinite chunk grid.
///
/// Signed: the grid has no origin corner and no bound.
pub type ChunkPos = Vec2<i32>;

/// SCAFFOLDING ITEM
///
/// Position of one tile in the infinite map.
///
/// Signed for the same reason as [`ChunkPos`]; `tile.rem_euclid(CHUNK_SIZE)`
/// selects the local coordinate inside its chunk.
pub type TilePos = Vec2<i32>;

/// SCAFFOLDING ITEM
///
/// One chunk of terrain.
#[derive(Clone, Debug, PartialEq)]
pub enum Chunk {
    /// The chunk equals freshly generated terrain and holds no cell data.
    ///
    /// A map may keep such an entry after an edit restored the generated content;
    /// it is skipped when saving.
    Clean,
    /// The chunk was edited; cells are stored x-major.
    Dirty(PalettedContainer<TileStateId>),
}
