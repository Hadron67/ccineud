//! The terrain cache: loaded chunks, the load queue and eviction.
//!
//! Terrain is generated from `(MapSpec, seed, chunk)` and patched with the
//! model's sparse `ChunkEdit` overrides; the cache itself is runtime state and
//! never entered into a save file. The cache is driven by `TerrainRequest`
//! messages: the requested chunks plus a one-chunk margin around the focus are
//! queued by distance to the focus, generated within the per-tick budget and
//! dropped after a delay once they stop being requested.
//!
//! Determinism: generation depends only on the world coordinates, the seed and
//! the `MapSpec`, so reloading a chunk after eviction reproduces it bit for bit.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use ccineud_common::registry::mapgen;
use ccineud_common::registry::{
    ChunkKey, ChunkTerrain, MapSpec, Registry, TILES_PER_CHUNK,
};

use super::ChunkEdit;

/// Chunks generated per tick (display budget, not a semantic limit).
pub const LOAD_BUDGET: usize = 2;

/// Ticks a chunk must stay unrequested before it is unloaded.
pub const UNLOAD_DELAY: u64 = 300;

/// Cache budget; eviction is by least-recent use.
pub const CACHE_BUDGET: usize = 4096;

/// Chunk margin around the focus that joins the load set.
pub const FOCUS_MARGIN: i32 = 1;

/// One loaded chunk.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadedChunk {
    /// Key.
    pub key: ChunkKey,
    /// Terrain.
    pub terrain: ChunkTerrain,
    /// `TileMap.edit_epoch` the terrain was generated with.
    pub edit_epoch: u64,
    /// Monotonic use stamp.
    pub last_used: u64,
    /// Tick of the last request that included the chunk.
    pub last_requested: u64,
}

/// One document's terrain cache.
#[derive(Clone, Debug, PartialEq)]
pub struct TerrainCache {
    seed: u64,
    map_hash: u64,
    loaded: BTreeMap<ChunkKey, LoadedChunk>,
    pending: VecDeque<(ChunkKey, u32)>,
    queued: BTreeSet<ChunkKey>,
    focus: ChunkKey,
    /// Chunks of the last request (the load set kept warm).
    view: BTreeSet<ChunkKey>,
    use_clock: u64,
    ticks: u64,
}

impl Default for TerrainCache {
    fn default() -> TerrainCache {
        TerrainCache {
            seed: 0,
            map_hash: 0,
            loaded: BTreeMap::new(),
            pending: VecDeque::new(),
            queued: BTreeSet::new(),
            focus: ChunkKey::new(0, 0),
            view: BTreeSet::new(),
            use_clock: 0,
            ticks: 0,
        }
    }
}

impl TerrainCache {
    /// Resets the cache when the world seed or the map specification changed.
    pub fn set_world(&mut self, seed: u64, map_hash: u64) {
        if self.seed == seed && self.map_hash == map_hash {
            return;
        }
        self.seed = seed;
        self.map_hash = map_hash;
        self.loaded.clear();
        self.pending.clear();
        self.queued.clear();
        self.view.clear();
        self.use_clock = 0;
        self.ticks = 0;
        self.focus = ChunkKey::new(0, 0);
    }

    /// The seed the cache belongs to.
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// The map hash the cache belongs to.
    pub fn map_hash(&self) -> u64 {
        self.map_hash
    }

    /// The focused chunk.
    pub fn focus(&self) -> ChunkKey {
        self.focus
    }

    /// The loaded chunk for a key.
    pub fn get(&self, key: ChunkKey) -> Option<&LoadedChunk> {
        self.loaded.get(&key)
    }

    /// Number of loaded chunks.
    pub fn loaded_len(&self) -> usize {
        self.loaded.len()
    }

    /// Number of queued chunks.
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// Whether a chunk sits in the load queue.
    pub fn is_queued(&self, key: ChunkKey) -> bool {
        self.queued.contains(&key)
    }

    /// Records one `TerrainRequest`.
    ///
    /// Loaded chunks with a matching edit epoch are returned for an immediate
    /// resend (with the request id echoing the request); missing or stale
    /// chunks join the load queue.
    pub fn request(
        &mut self,
        req: u32,
        focus: ChunkKey,
        visible: &[ChunkKey],
        edit_epoch: u64,
    ) -> Vec<(ChunkKey, ChunkTerrain)> {
        self.focus = focus;
        self.ticks = self.ticks.saturating_add(1);
        let mut wanted = self.wanted(focus, visible);
        wanted.sort_by_key(|key| (key.chebyshev(focus), key.cy, key.cx));
        wanted.dedup();

        let mut resend = Vec::new();
        for key in &wanted {
            if let Some(chunk) = self.loaded.get_mut(key) {
                if chunk.edit_epoch == edit_epoch {
                    chunk.last_requested = self.ticks;
                    self.use_clock = self.use_clock.saturating_add(1);
                    chunk.last_used = self.use_clock;
                    resend.push((*key, chunk.terrain.clone()));
                    continue;
                }
                self.loaded.remove(key);
            }
            self.enqueue(*key, req);
        }
        self.view = wanted.into_iter().collect();
        resend
    }

    /// The requested chunks plus the focus margin.
    pub fn wanted(&self, focus: ChunkKey, visible: &[ChunkKey]) -> Vec<ChunkKey> {
        let mut wanted: Vec<ChunkKey> = visible
            .iter()
            .copied()
            .chain(std::iter::once(focus))
            .collect();
        for dy in -FOCUS_MARGIN..=FOCUS_MARGIN {
            for dx in -FOCUS_MARGIN..=FOCUS_MARGIN {
                if let (Some(cx), Some(cy)) =
                    (focus.cx.checked_add(dx), focus.cy.checked_add(dy))
                {
                    wanted.push(ChunkKey::new(cx, cy));
                }
            }
        }
        wanted
    }

    fn enqueue(&mut self, key: ChunkKey, req: u32) {
        if self.queued.insert(key) {
            self.pending.push_back((key, req));
        }
    }

    /// Pops up to `budget` chunks from the load queue.
    pub fn take_pending(&mut self, budget: usize) -> Vec<(ChunkKey, u32)> {
        let mut out = Vec::new();
        while out.len() < budget {
            let next = match self.pending.pop_front() {
                Some(next) => next,
                None => break,
            };
            self.queued.remove(&next.0);
            if self.loaded.contains_key(&next.0) {
                continue;
            }
            out.push(next);
        }
        out
    }

    /// Inserts a generated chunk.
    pub fn insert(&mut self, key: ChunkKey, terrain: ChunkTerrain, edit_epoch: u64) {
        self.use_clock = self.use_clock.saturating_add(1);
        self.loaded.insert(
            key,
            LoadedChunk {
                key,
                terrain,
                edit_epoch,
                last_used: self.use_clock,
                last_requested: self.ticks,
            },
        );
        self.queued.remove(&key);
    }

    /// Marks chunks stale after a `SetMapEdit`: drops and re-queues them.
    pub fn invalidate(&mut self, keys: &[ChunkKey]) {
        for key in keys {
            self.loaded.remove(key);
            self.enqueue(*key, 0);
        }
    }

    /// Advances the tick counter and evicts idle and over-budget chunks.
    pub fn maintain(&mut self) {
        self.ticks = self.ticks.saturating_add(1);
        let mut drop = Vec::new();
        for (key, chunk) in &self.loaded {
            let idle = self.ticks.saturating_sub(chunk.last_requested);
            let in_view = self.view.contains(key);
            if !in_view && idle > UNLOAD_DELAY {
                drop.push(*key);
            }
        }
        for key in drop {
            self.loaded.remove(&key);
        }
        while self.loaded.len() > CACHE_BUDGET {
            let oldest = self
                .loaded
                .iter()
                .min_by_key(|(_, chunk)| chunk.last_used)
                .map(|(key, _)| *key);
            match oldest {
                Some(key) => {
                    self.loaded.remove(&key);
                }
                None => break,
            }
        }
    }

    /// Generates one chunk with the model's overrides applied.
    pub fn generate(
        spec: &MapSpec,
        seed: u64,
        key: ChunkKey,
        edits: Option<&ChunkEdit>,
        registry: &Registry,
    ) -> ChunkTerrain {
        let mut terrain = mapgen::generate_chunk(spec, seed, key, registry);
        if let Some(edit) = edits {
            for (index, tile) in edit.tiles.iter() {
                if *index < TILES_PER_CHUNK {
                    terrain.tiles.set(*index, *tile);
                }
            }
        }
        terrain
    }
}

/// A stable hash of a map specification, used only for cache invalidation.
pub fn map_hash(spec: &MapSpec) -> u64 {
    use ccineud_common::codec::Encode;
    let mut bytes = Vec::new();
    spec.encode(&mut bytes);
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}
