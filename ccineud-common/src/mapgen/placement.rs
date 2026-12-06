//! SCAFFOLDING ITEM
//!
//! Pure placement predicates: may this map object stand on this tile?
//!
//! The same predicate runs in three places — the ghost preview while dragging,
//! the edit commit in main, and the starting-scene placement in
//! [`crate::mapgen::scene`] — so it must be a pure function of the definition and
//! the tile context, with no I/O and no state.
//!
//! Check order (documented so that the ghost preview can explain the first
//! failure): tile membership, elevation bounds, slope bound, occupancy, then the
//! optional predicate expression.

use crate::registry::expression::{EvalError, EvalScope};
use crate::registry::object::MapObjectDef;
use crate::registry::tile::TileTypeDef;

/// SCAFFOLDING ITEM
///
/// Everything the predicate needs to know about the candidate tile.
#[derive(Clone, Copy)]
pub struct PlacementCtx<'a> {
    /// Tile type under the object origin.
    pub tile: &'a TileTypeDef,
    /// Elevation of the origin, in metres.
    pub elevation: f32,
    /// Terrain slope under the footprint, as a tangent.
    pub slope: f32,
    /// Whether another object already overlaps the footprint.
    pub occupied: bool,
    /// Scope for the optional predicate expression.
    pub scope: &'a dyn EvalScope,
}

/// SCAFFOLDING ITEM
///
/// Placement failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlacementError {
    /// The predicate expression could not be evaluated.
    Predicate(EvalError),
    /// The rule references a tile type that does not exist.
    UnknownTile,
}

/// SCAFFOLDING ITEM
///
/// Evaluates the placement rule of one object against one tile.
///
/// Never mutates anything; `Ok(false)` is a normal rejection, `Err` is a content
/// or runtime problem that the caller reports as a diagnostic.
pub fn check_placement(def: &MapObjectDef, ctx: &PlacementCtx<'_>) -> Result<bool, PlacementError> {
    let _ = (def, ctx);
    todo!("apply the checks in the documented order")
}
