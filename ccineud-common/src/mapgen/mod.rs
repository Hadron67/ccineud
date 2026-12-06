//! SCAFFOLDING ITEM
//!
//! Pure, deterministic map generation.
//!
//! `mapgen` is a library of functions, not a service: it owns no state, does no
//! I/O and never consults a clock or an RNG. Main calls it to stream chunks and
//! to build the starting scene of a document; the integration harness calls it
//! directly to assert determinism.
//!
//! Layout:
//! * [`chunk`]: tile rules, noise and chunk generation;
//! * [`scene`]: applying an authored starting scene to a world;
//! * [`placement`]: the placement predicate shared by the ghost preview and by
//!   the edit commit.
//!
//! Error policy: a content problem (unknown key, unbound symbol, bad port) is
//! reported as an error; a *design* rejection (this object may not stand here) is
//! a normal `Ok(false)` from the predicate and never an error.

pub mod chunk;
pub mod placement;
pub mod scene;

pub use crate::registry::expression::EvalError;
pub use chunk::{
    generate_chunk, generate_tile, noise, resolve_target, Chunk, ChunkPos, Tile, TilePos,
    TileRuleScope,
};
pub use placement::{check_placement, PlacementCtx, PlacementError};
pub use scene::{apply_scene, build_start_scene, resolve_terminal, validate_scene, SceneError};

/// SCAFFOLDING ITEM
///
/// Map generation failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MapGenError {
    /// The map specification key is not in the registry.
    UnknownMap,
    /// The requested chunk or tile is outside the map.
    OutOfBounds,
    /// A rule produced a tile type that is not in the map palette.
    UnknownTile,
    /// A rule references a layer index that does not exist.
    UnknownLayer,
    /// A rule expression could not be evaluated.
    Rule(EvalError),
}
