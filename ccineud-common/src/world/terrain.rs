//! Terrain storage and the client-side chunk map.
//!
//! Terrain is the only part of the world that is not mirrored in full: the map is
//! infinite, so main keeps the authoritative [`ServerChunkMap`], while render
//! keeps a [`ClientChunkMap`] holding only the chunks around the current map
//! camera. Electrical objects ([`crate::world::World`]) are mirrored in full and
//! do not appear here.
//!
//! A chunk of a [`ClientChunkMap`] is either [`Chunk::Clean`] (the cells can be
//! regenerated from [`TerrainInfo::source`]) or [`Chunk::Dirty`] (the full cell
//! container was received). Absence from the client map means "not loaded",
//! never "generated terrain".
//!
//! The server map is loaded by chunk around chunk tickets. A ticket is the
//! radius of one player terrain window; the ticket map is keyed by the center
//! chunk, so there is at most one ticket per position and moving a ticket means
//! removing the old position and adding the new one. Every tick the map
//! recomputes the union of the ticket windows. A chunk entering the union
//! immediately gets a [`ServerChunkHolder`] without data, and a load request is
//! queued so the server can start an asynchronous storage read which later
//! installs the data with [`ServerChunkMap::on_chunk_loaded`]. A chunk leaving
//! the union loses its holder immediately and its data, when present, is moved
//! to the pending unload list for the server to persist. The map itself performs
//! no I/O.
//!
//! Terrain messages carry no revisions. A snapshot replaces a client chunk
//! wholesale and a delta paints changed tiles in order; the stream is ordered and
//! every message is sent once, so there is nothing to compare or repair. Each
//! document is independent, so terrain messages are addressed by document id
//! alone and need no additional view identity.
//!
//! This module is pure data. It contains no I/O loop and no thread; the message
//! loop owns the batching.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;

use ccineud_util::io::{Error as CodecError, Read, Write};

use crate::registry::tile::{TileRegistry, TileSource, TileStateId};

use super::chunk::{Chunk, ChunkPos, TilePos};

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

/// Structural failure of the authoritative terrain.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TerrainError {
    /// The state id does not belong to the world's tile registry.
    UnknownTile,
    /// The addressed chunk is not loaded, or its data has not arrived yet.
    NotLoaded,
    /// An invariant of the terrain was violated.
    Invariant(&'static str),
}

impl fmt::Display for TerrainError {
    /// Human-readable description for diagnostics.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TerrainError::UnknownTile => f.write_str("tile state is not in the registry"),
            TerrainError::NotLoaded => f.write_str("terrain chunk is not loaded"),
            TerrainError::Invariant(message) => {
                write!(f, "terrain invariant violated: {message}")
            }
        }
    }
}

/// Client-side terrain: the chunks currently loaded around the map camera.
///
/// This is render's per-document extra data: it is stored as
/// [`crate::world::Document::extra`], derived from the document's shared terrain
/// metadata and never sent back to main. Presence in [`ClientChunkMap::chunks`]
/// means "loaded"; absence means "not loaded", not "generated". Clean chunks are
/// stored as [`Chunk::Clean`] and their cells are generated on demand from
/// [`TerrainInfo::source`].
///
/// Unlike the server map there is no loading state: a chunk appears when its
/// snapshot arrives.
#[derive(Clone, Debug, PartialEq)]
pub struct ClientChunkMap {
    /// Metadata used to generate clean chunks and to interpret tile positions.
    pub info: TerrainInfo,
    /// Loaded chunks by position.
    pub chunks: BTreeMap<ChunkPos, Chunk>,
}

impl ClientChunkMap {
    /// An empty map over one document's terrain.
    pub fn new(info: TerrainInfo) -> ClientChunkMap {
        ClientChunkMap {
            info,
            chunks: BTreeMap::new(),
        }
    }

    /// Whether one chunk is loaded.
    pub fn is_loaded(&self, pos: ChunkPos) -> bool {
        self.chunks.contains_key(&pos)
    }

    /// One loaded chunk, or `None` when it is not loaded.
    pub fn chunk(&self, pos: ChunkPos) -> Option<&Chunk> {
        self.chunks.get(&pos)
    }

    /// State of one tile, or `None` when its chunk is not loaded.
    ///
    /// A clean chunk generates the cell; a dirty chunk reads its container.
    pub fn tile(&self, tiles: &TileRegistry, pos: TilePos) -> Option<TileStateId> {
        let _ = (tiles, pos);
        todo!("resolve the loaded chunk and read or generate the cell")
    }

    /// Replaces one loaded chunk with an authoritative snapshot.
    ///
    /// A snapshot is authoritative, so it is applied wholesale without any
    /// version check; a snapshot of a chunk that is already loaded replaces it.
    pub fn apply_snapshot(&mut self, snapshot: TerrainChunkSnapshot) {
        let _ = (self, snapshot);
        todo!("store the snapshot's chunk under its position")
    }

    /// Applies one incremental update to a loaded chunk.
    ///
    /// A clean chunk is first materialized with `tiles`. An unloaded chunk is
    /// [`ClientChunkMapError::NotLoaded`]: a delta is never guessed into a chunk
    /// the replica does not hold. The last state of a repeated tile wins.
    pub fn apply_delta(
        &mut self,
        pos: ChunkPos,
        delta: TerrainChunkDelta,
        tiles: &TileRegistry,
    ) -> Result<(), ClientChunkMapError> {
        let _ = (pos, delta, tiles);
        todo!("materialize a clean chunk and paint the changed cells")
    }

    /// Drops one loaded chunk; returns whether it was loaded.
    pub fn unload(&mut self, pos: ChunkPos) -> bool {
        self.chunks.remove(&pos).is_some()
    }

    /// Drops every loaded chunk.
    pub fn clear(&mut self) {
        self.chunks.clear();
    }

    /// Deterministic fingerprint of the loaded window.
    ///
    /// Folds positions, clean/dirty state and packed cells in ascending chunk
    /// order. Used by tests and debug builds to compare two replicas of the same
    /// window; it never travels over the wire.
    pub fn hash(&self) -> ClientChunkMapHash {
        let _ = self;
        todo!("fold the loaded chunks into a client chunk map digest")
    }
}

/// Deterministic digest of one [`ClientChunkMap`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct ClientChunkMapHash([u8; 32]);

/// Failure applying a terrain message to a [`ClientChunkMap`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ClientChunkMapError {
    /// The chunk is not loaded, so a delta cannot be applied.
    NotLoaded,
}

impl fmt::Display for ClientChunkMapError {
    /// Human-readable description for diagnostics.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClientChunkMapError::NotLoaded => f.write_str("terrain chunk is not loaded"),
        }
    }
}
