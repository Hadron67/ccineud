//! Terrain tickets, chunk-storage requests and per-session chunk streaming.
//!
//! Terrain is the only unbounded part of the world, so it is not mirrored as a
//! whole. Each session declares a square *view* around a center chunk; main
//! aggregates the views of all sessions into loading tickets on the document's
//! authoritative [`ccineud_common::world::terrain::ServerChunkMap`], turns the map's load and unload queues into
//! asynchronous [`Host`] requests, and streams the chunks each
//! session is allowed to see.
//!
//! ## Tickets
//!
//! A session view contributes one ticket at its center chunk with its radius.
//! When several sessions look at the same center, the largest radius wins, so the
//! aggregate is a map from center to ticket. The aggregate is compared with the
//! *applied* ticket table and only the difference is sent to the map:
//! [`ccineud_common::world::terrain::ServerChunkMap::add_ticket`] and [`ccineud_common::world::terrain::ServerChunkMap::remove_ticket`]. Moving a
//! view is "remove the old center, add the new one"; resizing is "replace the
//! ticket at the same center"; switching documents clears the old document's
//! tickets first. This table exists precisely because the map does not expose its
//! tickets; a ticket that is added twice is harmless, but a stale one keeps
//! chunks loaded for nobody.
//!
//! ## Streaming
//!
//! Streaming is per session and decoupled from the map's holder set:
//!
//! * a session's *sent* set records the chunks it holds; the target window is
//!   its view plus one retention ring ([`RETENTION_MARGIN`]);
//! * a chunk entering the target window whose data is loaded is queued as a
//!   snapshot; a chunk leaving the ring is unloaded for that session;
//! * whether the *map* drops a holder is decided by the ticket union alone: one
//!   session not looking at a chunk does not allow the map to unload it, another
//!   session may still be looking;
//! * a delta goes only to sessions whose sent set contains the chunk; a chunk
//!   whose data has not arrived is never sent as a snapshot and stays pending;
//! * the number of snapshots sent per flush is bounded, so a camera jump cannot
//!   consume the whole loop budget; the rest is sent on later ticks.
//!
//! Snapshots, deltas and unloads are sent in session order, carry no revision and
//! are never resent per chunk. A reconnect or a view reset converges through a
//! fresh whole-window snapshot.

use std::collections::BTreeMap;

use ccineud_common::world::chunk::ChunkPos;
use ccineud_common::world::DocId;

use crate::host::{ChunkRequestId, ChunkStoreId};

/// One chunk read request produced by the terrain phase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkRead {
    /// Document the chunk belongs to.
    pub doc: DocId,
    /// Chunk position.
    pub pos: ChunkPos,
    /// Store the chunk is read from.
    pub store: ChunkStoreId,
}

/// One chunk write request produced by the terrain phase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkWrite {
    /// Document the chunk belongs to.
    pub doc: DocId,
    /// Chunk position.
    pub pos: ChunkPos,
}

/// Request table of the asynchronous chunk-storage operations.
///
/// Chunk I/O goes through the host exactly like file I/O: a position that leaves
/// the claimed set becomes a write request, a position that enters it becomes a
/// read request, and the completion is matched back by request id. A completion
/// for a document or position that has meanwhile left the map is discarded.
#[derive(Debug, Default)]
pub struct ChunkIo {
    /// Next request id.
    next: u64,
    /// Pending reads by request id.
    reads: BTreeMap<ChunkRequestId, ChunkRead>,
    /// Pending writes by request id.
    writes: BTreeMap<ChunkRequestId, ChunkWrite>,
}
