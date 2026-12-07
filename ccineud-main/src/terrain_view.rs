use std::collections::{BTreeSet, VecDeque};

use ccineud_common::world::chunk::ChunkPos;
use ccineud_common::world::DocId;

/// SCAFFOLDING ITEM
///
/// Maximum half-extent of a terrain window, in chunks.
///
/// A larger request is clamped; the renderer uses LOD beyond this radius instead
/// of asking for the whole visible map.
pub const MAX_TERRAIN_VIEW_RADIUS_CHUNKS: u32 = 16;

/// SCAFFOLDING ITEM
///
/// Extra ring of chunks kept after the requested radius.
///
/// Small camera movements reuse the loaded ring instead of unloading and
/// reloading the same chunks; chunks leave only beyond `radius + margin + 1`.
pub const TERRAIN_KEEP_MARGIN_CHUNKS: u32 = 1;

/// SCAFFOLDING ITEM
///
/// Maximum number of chunk snapshots loaded per game tick.
///
/// Keeps a large camera jump from blocking the simulation and the message loop.
pub const TERRAIN_CHUNKS_PER_TICK: usize = 8;

/// SCAFFOLDING ITEM
///
/// Maximum number of chunk snapshots in one [`crate::game::Game`] output batch.
pub const TERRAIN_CHUNKS_PER_MESSAGE: usize = 16;

/// SCAFFOLDING ITEM
///
/// The chunk window currently streamed to render for one document.
///
/// Main keeps the set of chunks it has already sent and not yet unloaded, so a
/// later tile edit can be sent as a delta instead of a snapshot. The state is
/// transport-only: it is not saved, carries no chunk version, and does not affect
/// the object workspace.
///
/// Invariants:
/// * `doc` is `None` iff no window is active;
/// * `loaded` contains only chunks in the current document;
/// * `pending_load` contains chunks not yet in `loaded`, ordered by priority.
#[derive(Debug)]
pub struct TerrainViewState {
    /// Document whose terrain is shown, if any.
    pub doc: Option<DocId>,
    /// Center chunk of the requested window.
    pub center: ChunkPos,
    /// Requested half-extent, already clamped to
    /// [`MAX_TERRAIN_VIEW_RADIUS_CHUNKS`].
    pub radius: u32,
    /// Chunks main has sent to render and not yet unloaded.
    pub loaded: BTreeSet<ChunkPos>,
    /// Chunks still to send, nearest to the center first.
    pub pending_load: VecDeque<ChunkPos>,
}

/// SCAFFOLDING ITEM
///
/// One diff of the terrain window against what render already holds.
#[derive(Debug, Default)]
pub struct TerrainViewPlan {
    /// Chunks to send as snapshots, nearest first and at most
    /// `TERRAIN_CHUNKS_PER_TICK` long.
    pub load: Vec<ChunkPos>,
    /// Chunks that left the keep radius and must be dropped.
    pub unload: Vec<ChunkPos>,
}

impl TerrainViewState {
    /// SCAFFOLDING ITEM
    ///
    /// An inactive window before render asks for terrain.
    pub fn new() -> TerrainViewState {
        TerrainViewState {
            doc: None,
            center: ChunkPos::default(),
            radius: 0,
            loaded: BTreeSet::new(),
            pending_load: VecDeque::new(),
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Starts or updates the terrain window for one document.
    ///
    /// A new document clears the sent set and the pending queue, because messages
    /// of the old document no longer apply. A changed center or radius keeps
    /// hysteresis: chunks still inside the keep ring stay loaded.
    pub fn set(&mut self, doc: DocId, center: ChunkPos, radius: u32) {
        let _ = (doc, center, radius);
        todo!("reset on a new document, clamp the radius and rebuild the pending queue")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Ends the current window, dropping every sent chunk.
    pub fn clear(&mut self) {
        let _ = self;
        todo!("reset the document and drop sent/pending chunks")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Computes the next load/unload diff.
    ///
    /// The requested window is a square around `center`; chunks inside the
    /// requested radius plus [`TERRAIN_KEEP_MARGIN_CHUNKS`] are kept, and chunks
    /// outside radius plus margin plus one are unloaded. At most
    /// [`TERRAIN_CHUNKS_PER_TICK`] chunks are returned in `load`.
    pub fn plan(&mut self) -> TerrainViewPlan {
        let _ = self;
        todo!("diff the desired window against loaded and pending chunks")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Records that a chunk snapshot was sent to render.
    pub fn on_chunk_sent(&mut self, pos: ChunkPos) {
        let _ = pos;
        todo!("move the chunk from pending to loaded")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Records that render was told to drop one chunk.
    pub fn on_chunk_unloaded(&mut self, pos: ChunkPos) {
        let _ = pos;
        todo!("remove the chunk from loaded")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Whether render currently holds one chunk.
    pub fn is_loaded(&self, pos: ChunkPos) -> bool {
        self.loaded.contains(&pos)
    }
}
