//! Placement gates over the world model: footprint, tile gate and predicate.
//!
//! Placing or moving an element/prop evaluates, for every covered tile, the tile
//! type's placement gate against the definition's tags; when the gate passes,
//! the definition's own predicate is evaluated at the footprint origin. The
//! terrain is generated on demand from the map specification and the sparse
//! chunk overrides, so the result never depends on which chunks the renderer
//! happens to have requested.

use std::collections::BTreeSet;

use ccineud_common::registry::{
    mapgen::{self, LayerEval, PredicateWorld},
    ChunkKey, CmpKind, ElementDef, LayerDef, MapSpec, Predicate, Registry, TagDef, Tile, TileRect,
    CHUNK,
};
use ccineud_util::Id;

use crate::error::ErrorCode;
use crate::model::{ChunkEdit, WorldModel};

/// A placement world: tile lookups with chunk overrides plus occupancy.
struct PlacementWorld<'a> {
    spec: &'a MapSpec,
    seed: u64,
    registry: &'a Registry,
    edits: &'a std::collections::BTreeMap<ChunkKey, ChunkEdit>,
    occupied: &'a BTreeSet<(i32, i32)>,
    eval: LayerEval<'a>,
    origin: (i32, i32),
}

impl PredicateWorld for PlacementWorld<'_> {
    fn layer(&mut self, layer: Id<LayerDef>) -> f32 {
        let (x, y) = self.origin;
        self.eval.value(layer, x, y)
    }

    fn elevation(&mut self, x: i32, y: i32) -> f32 {
        mapgen::elevation_at(self.spec, self.seed, x, y)
    }

    fn slope(&mut self, x: i32, y: i32) -> f32 {
        mapgen::slope_at(self.spec, self.seed, x, y)
    }

    fn tile(&mut self, x: i32, y: i32) -> Id<Tile> {
        let key = ChunkKey::from_tile(x, y);
        if let Some(edit) = self.edits.get(&key) {
            let lx = x.rem_euclid(CHUNK);
            let ly = y.rem_euclid(CHUNK);
            let index = (ly * CHUNK + lx) as u32;
            if let Some(tile) = edit.tiles.get(&index) {
                return *tile;
            }
        }
        mapgen::tile_at(self.spec, self.seed, x, y, self.registry)
    }

    fn tile_has_tag(&self, tile: Id<Tile>, tag: Id<TagDef>) -> bool {
        self.registry
            .tile(tile)
            .map(|tile| tile.tags.contains(tag))
            .unwrap_or(false)
    }

    fn free(&mut self, x: i32, y: i32) -> bool {
        !self.occupied.contains(&(x, y))
    }
}

fn footprint_dims(def: &ElementDef, rotation: u8) -> (i32, i32) {
    let (w, h) = (i32::from(def.place.footprint.0), i32::from(def.place.footprint.1));
    if rotation % 2 == 1 {
        (h, w)
    } else {
        (w, h)
    }
}

fn check_rect(rect: TileRect) -> Result<(), ErrorCode> {
    if rect.w <= 0 || rect.h <= 0 {
        return Err(ErrorCode::FOOTPRINT_INVALID);
    }
    let right = rect.x.checked_add(rect.w);
    let bottom = rect.y.checked_add(rect.h);
    match (right, bottom) {
        (Some(_), Some(_)) => Ok(()),
        _ => Err(ErrorCode::COORDINATE_OUT_OF_RANGE),
    }
}

fn occupied_cells(model: &WorldModel, skip: Option<ccineud_common::proto::ObjId>) -> BTreeSet<(i32, i32)> {
    let mut cells = BTreeSet::new();
    for (handle, element) in model.elements() {
        if skip == model.element_id(handle) {
            continue;
        }
        let rect = element.placement.map.0;
        for y in rect.y..rect.y.saturating_add(rect.h) {
            for x in rect.x..rect.x.saturating_add(rect.w) {
                cells.insert((x, y));
            }
        }
    }
    for (handle, prop) in model.props() {
        if skip == model.prop_id(handle) {
            continue;
        }
        let rect = prop.placement.0;
        for y in rect.y..rect.y.saturating_add(rect.h) {
            for x in rect.x..rect.x.saturating_add(rect.w) {
                cells.insert((x, y));
            }
        }
    }
    cells
}

/// Checks one footprint against the tile gate and the definition predicate.
pub fn check_placement(
    model: &WorldModel,
    registry: &Registry,
    def: &ElementDef,
    rect: TileRect,
    rotation: u8,
    skip: Option<ccineud_common::proto::ObjId>,
) -> Result<(), ErrorCode> {
    check_rect(rect)?;
    let (w, h) = footprint_dims(def, rotation);
    if w <= 0 || h <= 0 {
        return Err(ErrorCode::FOOTPRINT_INVALID);
    }
    if rect.w != w || rect.h != h {
        return Err(ErrorCode::FOOTPRINT_INVALID);
    }
    if model.footprint_overlaps(rect, skip) {
        return Err(ErrorCode::FOOTPRINT_OVERLAP);
    }
    let occupied = occupied_cells(model, skip);
    let mut world = PlacementWorld {
        spec: &model.map.map,
        seed: model.seed,
        registry,
        edits: &model.map.edits,
        occupied: &occupied,
        eval: LayerEval::new(&model.map.map, model.seed, rect.x, rect.y),
        origin: (rect.x, rect.y),
    };
    // Tile gate first: `deny` wins, an `allow` list must overlap the tags.
    for y in rect.y..rect.y + rect.h {
        for x in rect.x..rect.x + rect.w {
            let tile = world.tile(x, y);
            let tile_def = registry.tile(tile).ok_or(ErrorCode::UNKNOWN_TILE)?;
            if !mapgen::tile_place_allows(&tile_def.place, &def.tags) {
                return Err(ErrorCode::TILE_DENIED);
            }
        }
    }
    if !mapgen::eval_predicate(&def.place.predicate, &mut world, rect.x, rect.y) {
        return Err(ErrorCode::TILE_DENIED);
    }
    Ok(())
}

/// Checks a plain tile patch: indices in range and tile types known.
pub fn check_tile_patch(
    registry: &Registry,
    set: &[(u32, Id<Tile>)],
    clear: &[u32],
) -> Result<(), ErrorCode> {
    let limit = u32::try_from(CHUNK * CHUNK).unwrap_or(u32::MAX);
    for (index, tile) in set {
        if *index >= limit {
            return Err(ErrorCode::MAP_EDIT_INDEX_OUT_OF_RANGE);
        }
        if registry.tile(*tile).is_none() {
            return Err(ErrorCode::UNKNOWN_TILE);
        }
    }
    for index in clear {
        if *index >= limit {
            return Err(ErrorCode::MAP_EDIT_INDEX_OUT_OF_RANGE);
        }
    }
    Ok(())
}

/// Keeps `CmpKind` and `Predicate` imports meaningful for doc readers.
#[allow(dead_code)]
fn _kinds(_: CmpKind, _: &Predicate) {}
