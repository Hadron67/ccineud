//! SCAFFOLDING ITEM
//!
//! Terrain storage and the render-side terrain view.
//!
//! Terrain is the only part of the world that is not mirrored in full: the map is
//! infinite, so main keeps the authoritative [`Terrain`] (a generator plus the
//! dirty chunks), while render keeps a [`TerrainView`] holding only the chunks
//! around the current map camera. Electrical objects ([`crate::world::World`])
//! are mirrored in full and do not appear here.
//!
//! A chunk of a [`TerrainView`] is either [`Chunk::Clean`] (the cells can be
//! regenerated from [`TerrainInfo::source`]) or [`Chunk::Dirty`] (the full cell
//! container was received). Absence from the view means "not loaded", never
//! "generated terrain".
//!
//! Every chunk has an independent revision. A snapshot establishes a revision; a
//! delta is applied only when its base revision matches. A revision gap is not
//! repaired by guessing: the receiver asks for a fresh snapshot of that chunk.
//!
//! This module is pure data. It contains no I/O loop, no thread and no renderer;
//! the message loop owns the view ids and the batching.

use std::collections::BTreeMap;
use std::fmt;

use ccineud_util::io::{Error as CodecError, Read, Write};

use crate::registry::tile::{TileRegistry, TileSource, TileStateId};

use super::chunk::{Chunk, ChunkMap, ChunkPos, TilePos};

/// SCAFFOLDING ITEM
///
/// Metadata every replica needs to generate clean terrain chunks locally.
///
/// It travels with the document (inside
/// [`crate::world::SharedDocumentPart::terrain`]) and is not part of the chunk
/// stream. The source is the same value the saved document carries, so a clean
/// chunk is reproducible from the metadata alone.
#[derive(Clone, Debug, PartialEq)]
pub struct TerrainInfo {
    /// Generator of virgin terrain.
    pub source: TileSource,
    /// Edge length of one map tile, in metres.
    pub tile_size_m: f32,
}

/// SCAFFOLDING ITEM
///
/// Identity of one render-side terrain view.
///
/// Render allocates a fresh id whenever it starts showing another document or
/// another view; main echoes it in every terrain message so that late chunks of
/// a replaced view can be dropped instead of applied to the new one.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TerrainViewId(u32);

impl TerrainViewId {
    /// SCAFFOLDING ITEM
    ///
    /// Builds a view id from a raw index.
    pub const fn new(index: u32) -> TerrainViewId {
        TerrainViewId(index)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Raw index.
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// SCAFFOLDING ITEM
///
/// Structural failure of the authoritative terrain.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TerrainError {
    /// The state id does not belong to the world's tile registry.
    UnknownTile,
    /// An invariant of the terrain was violated.
    Invariant(&'static str),
}

impl fmt::Display for TerrainError {
    /// SCAFFOLDING ITEM
    ///
    /// Human-readable description for diagnostics.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TerrainError::UnknownTile => f.write_str("tile state is not in the registry"),
            TerrainError::Invariant(message) => {
                write!(f, "terrain invariant violated: {message}")
            }
        }
    }
}

/// SCAFFOLDING ITEM
///
/// One chunk snapshot: the authoritative state of one chunk at one revision.
///
/// `Clean` means the receiver may regenerate the chunk from [`TerrainInfo`]; a
/// `Dirty` container is shipped whole. Snapshots are used when a chunk enters a
/// view and when a revision gap is detected, never as a periodic resend.
#[derive(Clone, Debug, PartialEq)]
pub struct TerrainChunkSnapshot {
    /// Position in the infinite chunk grid.
    pub pos: ChunkPos,
    /// Revision this snapshot represents.
    pub revision: u64,
    /// Terrain of the chunk.
    pub chunk: Chunk,
}

/// SCAFFOLDING ITEM
///
/// One incremental terrain update of one loaded chunk.
///
/// The update is applied only when `base` equals the revision the receiver holds
/// for this chunk; otherwise the receiver requests a snapshot. Several painted
/// cells are merged into one delta, with the last state of each cell winning.
#[derive(Clone, Debug, PartialEq)]
pub struct TerrainChunkDelta {
    /// Revision the receiver must hold for the delta to apply.
    pub base: u64,
    /// Revision produced by applying the delta.
    pub revision: u64,
    /// Changed cells; positions may repeat only if the sender did not merge them.
    pub tiles: Vec<(TilePos, TileStateId)>,
}

/// SCAFFOLDING ITEM
///
/// The authoritative terrain of one document on main.
///
/// Invariants:
/// * `info.source` is the generator of `chunks`;
/// * `info.tile_size_m` is positive and finite;
/// * `chunk_revs` only contains materialized or previously edited chunks whose
///   revision is positive;
/// * `take_changes` is the only way to clear the pending change set.
///
/// Revisions and pending changes are transport state: they are not saved and do
/// not participate in equality.
#[derive(Clone, Debug)]
pub struct Terrain {
    /// Metadata shared with the object workspace.
    info: TerrainInfo,
    /// Chunks that deviate from the generated terrain.
    chunks: ChunkMap,
    /// Latest revision of each chunk, defaulting to zero.
    chunk_revs: BTreeMap<ChunkPos, u64>,
    /// Pending painted cells, merged per chunk and per tile.
    #[allow(dead_code)]
    changes: BTreeMap<ChunkPos, BTreeMap<TilePos, TileStateId>>,
    /// Next revision to hand out.
    #[allow(dead_code)]
    next_rev: u64,
}

impl PartialEq for Terrain {
    /// SCAFFOLDING ITEM
    ///
    /// Compares the logical terrain only; revisions and pending changes are
    /// transport state and are ignored.
    fn eq(&self, other: &Terrain) -> bool {
        self.info == other.info && self.chunks == other.chunks
    }
}

impl Terrain {
    /// SCAFFOLDING ITEM
    ///
    /// A terrain with no edited chunk.
    ///
    /// The source in `info` becomes the generator of the underlying
    /// [`ChunkMap`]. `info.tile_size_m` must be positive and finite; main
    /// validates the preset before calling this.
    pub fn new(info: TerrainInfo) -> Terrain {
        Terrain {
            chunks: ChunkMap::new(info.source.clone()),
            info,
            chunk_revs: BTreeMap::new(),
            changes: BTreeMap::new(),
            next_rev: 0,
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Metadata shared with the object workspace.
    pub fn info(&self) -> &TerrainInfo {
        &self.info
    }

    /// SCAFFOLDING ITEM
    ///
    /// State of one tile.
    ///
    /// Reads the materialized chunk when present and generates the cell
    /// otherwise. This never materializes a chunk.
    pub fn state_at(&self, tiles: &TileRegistry, pos: TilePos) -> TileStateId {
        let _ = (tiles, pos);
        todo!("read the materialized chunk or generate the cell")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Overwrites one tile of the authoritative terrain.
    ///
    /// The containing chunk is materialized on the first write, the edit is
    /// recorded for the next view flush and the chunk revision advances. Rejects
    /// a state id the registry does not know.
    pub fn set_state(
        &mut self,
        tiles: &TileRegistry,
        pos: TilePos,
        state: TileStateId,
    ) -> Result<(), TerrainError> {
        let _ = (tiles, pos, state);
        todo!("validate the state, materialize the chunk, record the change and bump the revision")
    }

    /// SCAFFOLDING ITEM
    ///
    /// The stored chunk, or `None` when it still equals the generated terrain.
    pub fn chunk(&self, pos: ChunkPos) -> Option<&Chunk> {
        self.chunks.chunk(pos)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Latest revision of one chunk; zero when the chunk was never edited.
    pub fn chunk_revision(&self, pos: ChunkPos) -> u64 {
        self.chunk_revs.get(&pos).copied().unwrap_or(0)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Drains the pending painted cells, merged per chunk and per tile.
    ///
    /// The caller must drain every tick, even when no view is open, so that the
    /// change set never grows without bound.
    pub fn take_changes(&mut self) -> BTreeMap<ChunkPos, Vec<(TilePos, TileStateId)>> {
        let _ = self;
        todo!("drain the pending change map into a per-chunk vector")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Checks that every stored tile state resolves in `tiles`.
    pub fn check_invariants(&self, tiles: &TileRegistry) -> Result<(), TerrainError> {
        let _ = (self, tiles);
        todo!("walk the materialized chunks and validate every state")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Encodes the authoritative terrain.
    ///
    /// Layout: the `tile_size_m` bits followed by the [`ChunkMap`] encoding
    /// (source and dirty chunks). Revisions and pending changes are not saved.
    pub fn save<W: Write + ?Sized>(&self, sink: &mut W) -> Result<(), CodecError<W::Err>> {
        let _ = (sink, self);
        todo!("write the tile size and the chunk map")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Decodes terrain written by [`Terrain::save`].
    ///
    /// The tile registry rejects state ids outside the content the document
    /// header declares; malformed input is [`CodecError::Malformed`], never a
    /// panic.
    pub fn load<R: Read + ?Sized>(
        source: &mut R,
        tiles: &TileRegistry,
    ) -> Result<Terrain, CodecError<R::Err>> {
        let _ = (source, tiles);
        todo!("read the tile size and the chunk map")
    }
}

/// SCAFFOLDING ITEM
///
/// One loaded chunk on the render side.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadedTerrainChunk {
    /// Revision the replica holds.
    pub revision: u64,
    /// Clean or dirty cell data.
    pub chunk: Chunk,
}

/// SCAFFOLDING ITEM
///
/// Render-side terrain: the chunks currently loaded around the map camera.
///
/// This is render's per-document extra data: it is stored as
/// [`crate::world::Document::extra`], derived from the document's shared terrain
/// metadata and never sent back to main. Presence in [`TerrainView::chunks`]
/// means "loaded"; absence means "not loaded", not "generated". Clean chunks are
/// stored as [`Chunk::Clean`] and their cells are generated on demand from
/// [`TerrainInfo::source`].
#[derive(Clone, Debug, PartialEq)]
pub struct TerrainView {
    /// Metadata used to generate clean chunks and to interpret tile positions.
    pub info: TerrainInfo,
    /// View identity echoed by main in every message.
    pub view: TerrainViewId,
    /// Loaded chunks by position.
    pub chunks: BTreeMap<ChunkPos, LoadedTerrainChunk>,
}

impl TerrainView {
    /// SCAFFOLDING ITEM
    ///
    /// An empty view over one document's terrain.
    pub fn new(info: TerrainInfo, view: TerrainViewId) -> TerrainView {
        TerrainView {
            info,
            view,
            chunks: BTreeMap::new(),
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Whether one chunk is loaded.
    pub fn is_loaded(&self, pos: ChunkPos) -> bool {
        self.chunks.contains_key(&pos)
    }

    /// SCAFFOLDING ITEM
    ///
    /// One loaded chunk, or `None` when it is not loaded.
    pub fn chunk(&self, pos: ChunkPos) -> Option<&LoadedTerrainChunk> {
        self.chunks.get(&pos)
    }

    /// SCAFFOLDING ITEM
    ///
    /// State of one tile, or `None` when its chunk is not loaded.
    ///
    /// A clean chunk generates the cell; a dirty chunk reads its container.
    pub fn tile(&self, tiles: &TileRegistry, pos: TilePos) -> Option<TileStateId> {
        let _ = (tiles, pos);
        todo!("resolve the loaded chunk and read or generate the cell")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Replaces one loaded chunk with an authoritative snapshot.
    ///
    /// An older snapshot than the stored revision is ignored. A snapshot of the
    /// current or a newer revision replaces the chunk wholesale.
    pub fn apply_snapshot(
        &mut self,
        snapshot: TerrainChunkSnapshot,
    ) -> Result<(), TerrainViewError> {
        let _ = snapshot;
        todo!("ignore stale snapshots and replace the loaded chunk")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Applies one incremental update to a loaded chunk.
    ///
    /// `base` must equal the stored revision; a clean chunk is first generated
    /// with `tiles`. A mismatch is [`TerrainViewError::RevisionGap`] and the
    /// caller asks for a snapshot instead of guessing.
    pub fn apply_delta(
        &mut self,
        pos: ChunkPos,
        delta: TerrainChunkDelta,
        tiles: &TileRegistry,
    ) -> Result<(), TerrainViewError> {
        let _ = (pos, delta, tiles);
        todo!("check the base revision, materialize a clean chunk and paint the cells")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Drops one loaded chunk; returns whether it was loaded.
    pub fn unload(&mut self, pos: ChunkPos) -> bool {
        self.chunks.remove(&pos).is_some()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Drops every loaded chunk.
    pub fn clear(&mut self) {
        self.chunks.clear();
    }

    /// SCAFFOLDING ITEM
    ///
    /// Deterministic fingerprint of the loaded view.
    ///
    /// Folds positions, revisions, clean/dirty state and packed cells in
    /// ascending chunk order. Used by tests and debug builds to compare main's
    /// projection with the replica; it never travels over the wire.
    pub fn hash(&self) -> TerrainViewHash {
        let _ = self;
        todo!("fold the loaded chunks into a terrain view digest")
    }
}

/// SCAFFOLDING ITEM
///
/// Deterministic digest of one [`TerrainView`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct TerrainViewHash([u8; 32]);

/// SCAFFOLDING ITEM
///
/// Failure applying a terrain message to a [`TerrainView`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TerrainViewError {
    /// The message belongs to a view the replica no longer shows.
    NotCurrentView,
    /// The chunk is not loaded, so a delta cannot be applied.
    NotLoaded,
    /// The delta's base revision differs from the stored revision.
    RevisionGap {
        /// Revision the replica holds.
        expected: u64,
        /// Base the delta was built against.
        got: u64,
    },
}

impl fmt::Display for TerrainViewError {
    /// SCAFFOLDING ITEM
    ///
    /// Human-readable description for diagnostics.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TerrainViewError::NotCurrentView => {
                f.write_str("terrain message belongs to an old view")
            }
            TerrainViewError::NotLoaded => f.write_str("terrain chunk is not loaded"),
            TerrainViewError::RevisionGap { expected, got } => {
                write!(f, "terrain revision gap: expected {expected}, got {got}")
            }
        }
    }
}
