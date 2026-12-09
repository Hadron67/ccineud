//! Asynchronous chunk-storage requests of the authoritative terrain.
//!
//! Terrain is the only unbounded part of the world, so it is not mirrored as a
//! whole and is not kept in memory as a whole either. Each document's
//! [`ServerChunkMap`](crate::chunk::ServerChunkMap) decides which chunks must be
//! read or written; this module owns the global request table that turns those
//! decisions into host requests and matches the completions back.
//!
//! ## Why the table is global
//!
//! A completion event carries only a [`ChunkRequestId`], so the table must be able
//! to find the document, position and store of every outstanding request. Main
//! therefore keeps one [`ChunkIo`] on [`Game`](crate::game::Game) instead of one
//! per document. The map submits work through [`ChunkIo::begin_read`] and
//! [`ChunkIo::begin_write`] from its own tick; the completed data is collected per
//! document and consumed by the next `ServerChunkMap::tick` through
//! [`ChunkIo::take_completed`].
//!
//! ## Ordering
//!
//! [`ChunkIo::tick`] runs before `ServerWorkspace::tick` in the fixed tick order,
//! so the terrain tick reads this tick's completions. A completion whose request
//! was already discarded (document closed) is dropped; nothing in the map keeps a
//! request id.

use std::collections::BTreeMap;

use ccineud_common::world::chunk::{Chunk, ChunkPos};
use ccineud_common::world::DocId;

use crate::host::{ChunkRequestId, ChunkStoreId, Host, HostEvent};

/// One chunk read request produced by the terrain tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkRead {
    /// Document the chunk belongs to.
    pub doc: DocId,
    /// Chunk position.
    pub pos: ChunkPos,
    /// Store the chunk is read from.
    pub store: ChunkStoreId,
}

/// One chunk write request produced by the terrain tick.
#[derive(Clone, Debug, PartialEq)]
pub struct ChunkWrite {
    /// Document the chunk belongs to.
    pub doc: DocId,
    /// Chunk position.
    pub pos: ChunkPos,
    /// Store the chunk is written to.
    pub store: ChunkStoreId,
    /// Data to persist.
    pub chunk: Chunk,
}

/// Request table of the asynchronous chunk-storage operations.
///
/// Completions are matched by request id and grouped per document. A document
/// that is removed while requests are in flight is dropped with
/// [`ChunkIo::discard`], which removes both its pending requests and any
/// completion that has not been consumed yet.
///
/// Invariants:
/// * every pending request is in exactly one of `reads` or `writes`;
/// * a `completed` entry belongs to a document that still exists;
/// * ids are never reused.
#[derive(Debug, Default)]
pub struct ChunkIo {
    /// Next request id.
    next: u64,
    /// Pending reads by request id.
    reads: BTreeMap<ChunkRequestId, ChunkRead>,
    /// Pending writes by request id.
    writes: BTreeMap<ChunkRequestId, ChunkWrite>,
    /// Completed reads waiting for the terrain tick, grouped per document.
    completed: BTreeMap<DocId, Vec<(ChunkPos, Chunk)>>,
}

impl ChunkIo {
    /// An empty request table.
    pub fn new() -> ChunkIo {
        ChunkIo::default()
    }

    /// Applies the chunk-storage completion events of the tick.
    ///
    /// A read completion stores the data under its document; a write completion
    /// just drops the request. A completion for an unknown id (discarded document
    /// or cancelled request) is discarded.
    pub fn tick(&mut self, events: &[HostEvent]) {
        let _ = (self, events);
        todo!("route ChunkRead/ChunkWritten completions to the document queues")
    }

    /// Submits one host read for a chunk the map wants to load.
    ///
    /// Called by `ServerChunkMap::tick` while it drains its load requests. The
    /// request id is allocated here and is never reused.
    pub fn begin_read(
        &mut self,
        host: &mut dyn Host,
        doc: DocId,
        store: &ChunkStoreId,
        pos: ChunkPos,
    ) {
        let _ = (self, host, doc, store, pos);
        todo!("allocate a read request id and submit it to the host")
    }

    /// Submits one host write for a chunk the map dropped.
    ///
    /// Called by `ServerChunkMap::tick` while it drains its pending unloads. The
    /// data is moved into the request table until the completion arrives.
    pub fn begin_write(
        &mut self,
        host: &mut dyn Host,
        doc: DocId,
        store: &ChunkStoreId,
        pos: ChunkPos,
        chunk: Chunk,
    ) {
        let _ = (self, host, doc, store, pos, chunk);
        todo!("allocate a write request id and submit it to the host")
    }

    /// Takes the loaded chunks of one document, in completion order.
    ///
    /// The terrain tick installs them into its holders and streams them to the
    /// sessions whose view contains them.
    pub fn take_completed(&mut self, doc: DocId) -> Vec<(ChunkPos, Chunk)> {
        let _ = (self, doc);
        todo!("drain the completed reads of one document")
    }

    /// Forgets every request and completion of one document.
    ///
    /// Called by `ServerWorkspace::tick` when the document is removed, so the
    /// document's chunk store cannot receive work after its map is gone.
    pub fn discard(&mut self, doc: DocId) {
        let _ = (self, doc);
        todo!("drop the pending requests and completed reads of one document")
    }
}
