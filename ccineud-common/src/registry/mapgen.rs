//! Pure deterministic map generation: layer evaluation, chunk generation and
//! the startup scene.
//!
//! Everything here is a function of `(MapSpec, seed, coordinates)` and the
//! registry, so `ccineud-main` and `ccineud-render` share the same preview and
//! authority. No randomness, no I/O, no hash-map iteration order.

use std::collections::BTreeSet;

use ccineud_util::Id;

use crate::registry::chunk::{ChunkTerrain, PalettedArray};
use crate::registry::element_def::{CmpKind, Predicate};
use crate::registry::geometry::{ChunkKey, DiagramPos, GeoPos, TileRect};
use crate::registry::tile::{
    CombineOp, DiagramGrid, LayerDef, MapPreset, MapSpec, SceneOp, ScenePlacement, SceneRule,
    StartupPlan, Tile, TileGenerator,
};
use crate::registry::{CHUNK, TILES_PER_CHUNK};
use crate::registry::{Registry, TagSet};

/// SplitMix64 finaliser; also used by callers as a deterministic mixer.
pub fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn mix(x: u64) -> u64 {
    splitmix64(x)
}

/// A deterministic hash of `(seed, salt, x, y)`.
pub fn cell_hash(seed: u64, salt: u64, x: i32, y: i32) -> u64 {
    let mut h = seed ^ mix(salt.wrapping_add(1));
    h = mix(h ^ (x as u32 as u64));
    h = mix(h ^ (y as u32 as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
    h
}

/// A deterministic hash value in `[0, 1)`.
pub fn unit_hash(seed: u64, salt: u64, x: i32, y: i32) -> f32 {
    let h = cell_hash(seed, salt, x, y);
    ((h >> 40) as f32) / ((1u32 << 24) as f32)
}

/// A world-view used by [`eval_predicate`].
pub trait PredicateWorld {
    /// Value of a layer at the current cell.
    fn layer(&mut self, layer: Id<LayerDef>) -> f32;
    /// Elevation in meters at a cell.
    fn elevation(&mut self, x: i32, y: i32) -> f32;
    /// Slope in degrees at a cell.
    fn slope(&mut self, x: i32, y: i32) -> f32;
    /// Tile type at a cell.
    fn tile(&mut self, x: i32, y: i32) -> Id<Tile>;
    /// Whether a tile type carries a tag.
    fn tile_has_tag(&self, tile: Id<Tile>, tag: Id<crate::registry::TagDef>) -> bool;
    /// Whether the cell is free of elements and props.
    fn free(&mut self, x: i32, y: i32) -> bool;
}

enum Task<'a> {
    Eval(&'a Predicate),
    All(usize),
    Any(usize),
    Not,
}

/// Evaluates a placement predicate at a cell, iteratively.
pub fn eval_predicate<W: PredicateWorld>(
    predicate: &Predicate,
    world: &mut W,
    x: i32,
    y: i32,
) -> bool {
    let mut tasks = vec![Task::Eval(predicate)];
    let mut values: Vec<bool> = Vec::new();
    let mut guard = 0usize;
    while let Some(task) = tasks.pop() {
        guard += 1;
        if guard > 65_536 {
            return false;
        }
        match task {
            Task::Eval(pred) => match pred {
                Predicate::LayerCmp { layer, op, value } => {
                    let left = world.layer(*layer);
                    values.push(cmp(left, *op, *value));
                }
                Predicate::CellHasTag(tag) => {
                    let tile = world.tile(x, y);
                    values.push(world.tile_has_tag(tile, *tag));
                }
                Predicate::Elevation { op, value } => {
                    let left = world.elevation(x, y);
                    values.push(cmp(left, *op, *value));
                }
                Predicate::Slope { op, value } => {
                    let left = world.slope(x, y);
                    values.push(cmp(left, *op, *value));
                }
                Predicate::Free => values.push(world.free(x, y)),
                Predicate::NearTile { tile, within } => {
                    values.push(near_tile(world, x, y, *tile, *within));
                }
                Predicate::TileHasTag { tile, tag } => {
                    values.push(world.tile_has_tag(*tile, *tag));
                }
                Predicate::All(items) => {
                    tasks.push(Task::All(items.len()));
                    for item in items.iter().rev() {
                        tasks.push(Task::Eval(item));
                    }
                }
                Predicate::Any(items) => {
                    tasks.push(Task::Any(items.len()));
                    for item in items.iter().rev() {
                        tasks.push(Task::Eval(item));
                    }
                }
                Predicate::Not(inner) => {
                    tasks.push(Task::Not);
                    tasks.push(Task::Eval(inner));
                }
            },
            Task::All(n) => {
                let mut value = true;
                for _ in 0..n {
                    value &= values.pop().unwrap_or(false);
                }
                values.push(value);
            }
            Task::Any(n) => {
                let mut value = false;
                for _ in 0..n {
                    value |= values.pop().unwrap_or(false);
                }
                values.push(value);
            }
            Task::Not => {
                let value = values.pop().unwrap_or(false);
                values.push(!value);
            }
        }
    }
    values.pop().unwrap_or(false)
}

fn cmp(left: f32, op: CmpKind, right: f32) -> bool {
    match op {
        CmpKind::Lt => left < right,
        CmpKind::Le => left <= right,
        CmpKind::Gt => left > right,
        CmpKind::Ge => left >= right,
    }
}

fn near_tile<W: PredicateWorld>(
    world: &mut W,
    x: i32,
    y: i32,
    tile: Id<Tile>,
    within: u16,
) -> bool {
    let r = i32::from(within);
    for dy in -r..=r {
        for dx in -r..=r {
            if dx * dx + dy * dy > r * r {
                continue;
            }
            if world.tile(x + dx, y + dy) == tile {
                return true;
            }
        }
    }
    false
}

/// Per-cell layer evaluation with a small dependency cache.
#[derive(Debug)]
pub struct LayerEval<'a> {
    spec: &'a MapSpec,
    seed: u64,
    base_x: i32,
    base_y: i32,
    /// Cache indexed by `layer * 9 + (dy + 1) * 3 + (dx + 1)`.
    cache: Vec<Option<f32>>,
}

impl<'a> LayerEval<'a> {
    /// Builds an evaluator for one cell.
    pub fn new(spec: &'a MapSpec, seed: u64, x: i32, y: i32) -> LayerEval<'a> {
        LayerEval {
            spec,
            seed,
            base_x: x,
            base_y: y,
            cache: vec![None; spec.layers.len() * 9],
        }
    }

    fn slot(&self, id: Id<LayerDef>, x: i32, y: i32) -> Option<usize> {
        let dx = x - self.base_x;
        let dy = y - self.base_y;
        if !(-1..=1).contains(&dx) || !(-1..=1).contains(&dy) {
            return None;
        }
        Some((id.index() as usize) * 9 + ((dy + 1) * 3 + (dx + 1)) as usize)
    }

    /// Value of layer `id` at cell `(x, y)`.
    pub fn value(&mut self, id: Id<LayerDef>, x: i32, y: i32) -> f32 {
        if let Some(slot) = self.slot(id, x, y) {
            if let Some(value) = self.cache[slot] {
                return value;
            }
        }
        let mut stack = vec![(id, 8u8)];
        let mut guard = 0usize;
        while let Some((current, depth)) = stack.pop() {
            guard += 1;
            if guard > 65_536 || depth == 0 {
                return 0.0;
            }
            let index = current.index() as usize;
            let layer = match self.spec.layers.get(index) {
                Some(layer) => layer,
                None => return 0.0,
            };
            if let LayerDef::Slope { height } = layer {
                // Slope needs neighbouring samples of the height layer.
                let h = *height;
                let left = self.value(h, x - 1, y);
                let right = self.value(h, x + 1, y);
                let down = self.value(h, x, y - 1);
                let up = self.value(h, x, y + 1);
                let run = crate::registry::TILE_METERS as f32 * 2.0;
                let rise = ((right - left).powi(2) + (up - down).powi(2)).sqrt();
                let value = (rise / run).atan().to_degrees();
                if let Some(slot) = self.slot(id, x, y) {
                    self.cache[slot] = Some(value);
                }
                continue;
            }
            let deps = layer_deps(layer);
            if deps.iter().all(|dep| self.cached(*dep, x, y).is_some()) {
                let value = self.compute(layer, x, y);
                if let Some(slot) = self.slot(id, x, y) {
                    self.cache[slot] = Some(value);
                }
            } else {
                stack.push((current, depth - 1));
                for dep in deps {
                    if self.cached(dep, x, y).is_none() {
                        stack.push((dep, depth - 1));
                    }
                }
            }
        }
        self.cached(id, x, y).unwrap_or(0.0)
    }

    fn cached(&self, id: Id<LayerDef>, x: i32, y: i32) -> Option<f32> {
        self.slot(id, x, y).and_then(|slot| self.cache[slot])
    }

    fn compute(&self, layer: &LayerDef, x: i32, y: i32) -> f32 {
        match layer {
            LayerDef::Constant(v) => *v,
            LayerDef::Hash { salt, scale } => unit_hash(self.seed, u64::from(*salt), x, y) * *scale,
            LayerDef::ValueNoise {
                salt,
                scale,
                octaves,
                gain,
                lacunarity,
            } => value_noise(
                self.seed,
                u64::from(*salt),
                *scale,
                *octaves,
                *gain,
                *lacunarity,
                x,
                y,
            ),
            LayerDef::Ridge { source, sharpness } => {
                let v = self.cached(*source, x, y).unwrap_or(0.0);
                let ridge = 1.0 - (2.0 * v - 1.0).abs();
                ridge.powf(*sharpness)
            }
            LayerDef::Combine { op, a, b, k } => {
                let a = self.cached(*a, x, y).unwrap_or(0.0);
                let b = self.cached(*b, x, y).unwrap_or(0.0);
                match op {
                    CombineOp::Add => a + b,
                    CombineOp::Mul => a * b,
                    CombineOp::Min => a.min(b),
                    CombineOp::Max => a.max(b),
                    CombineOp::Blend => a * *k + b * (1.0 - *k),
                    CombineOp::Select => {
                        if b > *k {
                            a
                        } else {
                            0.0
                        }
                    }
                }
            }
            LayerDef::Distance { tile, radius } => {
                // First version: a deterministic hash field normalised by the
                // radius; it is smooth enough for previews and identical on
                // both sides.
                let _ = tile;
                let r = f32::from(*radius).max(1.0);
                unit_hash(self.seed, 0x00d1_5742, x / r as i32, y / r as i32)
            }
            LayerDef::Slope { .. } => 0.0,
        }
    }
}

fn layer_deps(layer: &LayerDef) -> Vec<Id<LayerDef>> {
    match layer {
        LayerDef::Ridge { source, .. } => vec![*source],
        LayerDef::Combine { a, b, .. } => vec![*a, *b],
        LayerDef::Slope { height } => vec![*height],
        _ => Vec::new(),
    }
}

#[allow(clippy::too_many_arguments)]
fn value_noise(
    seed: u64,
    salt: u64,
    scale: f32,
    octaves: u8,
    gain: f32,
    lacunarity: f32,
    x: i32,
    y: i32,
) -> f32 {
    let scale = if scale <= 0.0 { 1.0 } else { scale };
    let mut amplitude = 1.0f32;
    let mut frequency = 1.0f32 / scale;
    let mut total = 0.0f32;
    let mut norm = 0.0f32;
    let mut salt = salt;
    for _ in 0..octaves.max(1) {
        let fx = x as f32 * frequency;
        let fy = y as f32 * frequency;
        let x0 = fx.floor() as i32;
        let y0 = fy.floor() as i32;
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;
        let s = |ix: i32, iy: i32| unit_hash(seed, salt, ix, iy);
        let a = s(x0, y0) * (1.0 - tx) + s(x0 + 1, y0) * tx;
        let b = s(x0, y0 + 1) * (1.0 - tx) + s(x0 + 1, y0 + 1) * tx;
        let v = a * (1.0 - ty) + b * ty;
        total += v * amplitude;
        norm += amplitude;
        amplitude *= gain;
        frequency *= lacunarity;
        salt = salt.wrapping_add(0x9e37_79b9_7f4a_7c15);
    }
    if norm > 0.0 {
        total / norm
    } else {
        0.0
    }
}

/// A [`PredicateWorld`] that only knows the terrain (used for tile rules).
#[derive(Debug)]
struct TerrainWorld<'a> {
    spec: &'a MapSpec,
    seed: u64,
    eval: LayerEval<'a>,
    registry: &'a Registry,
}

impl<'a> TerrainWorld<'a> {
    fn new(spec: &'a MapSpec, seed: u64, registry: &'a Registry) -> TerrainWorld<'a> {
        TerrainWorld {
            spec,
            seed,
            eval: LayerEval::new(spec, seed, 0, 0),
            registry,
        }
    }

    fn move_to(&mut self, x: i32, y: i32) {
        if self.eval.base_x != x || self.eval.base_y != y {
            self.eval = LayerEval::new(self.spec, self.seed, x, y);
        }
    }
}

impl PredicateWorld for TerrainWorld<'_> {
    fn layer(&mut self, layer: Id<LayerDef>) -> f32 {
        let (x, y) = (self.eval.base_x, self.eval.base_y);
        self.eval.value(layer, x, y)
    }

    fn elevation(&mut self, x: i32, y: i32) -> f32 {
        self.move_to(x, y);
        elevation_at_inner(self.spec, self.seed, x, y)
    }

    fn slope(&mut self, x: i32, y: i32) -> f32 {
        self.move_to(x, y);
        slope_at_inner(self.spec, self.seed, x, y)
    }

    fn tile(&mut self, x: i32, y: i32) -> Id<Tile> {
        self.move_to(x, y);
        tile_at_inner(self.spec, self.seed, x, y, self.registry)
    }

    fn tile_has_tag(&self, tile: Id<Tile>, tag: Id<crate::registry::TagDef>) -> bool {
        self.registry
            .tile(tile)
            .map(|t| t.tags.contains(tag))
            .unwrap_or(false)
    }

    fn free(&mut self, _x: i32, _y: i32) -> bool {
        // Terrain generation cannot see world objects; tile rules must not use
        // `Free` (registry validation enforces this).
        true
    }
}

fn elevation_at_inner(spec: &MapSpec, seed: u64, x: i32, y: i32) -> f32 {
    match spec.elevation {
        Some(layer) => {
            let mut eval = LayerEval::new(spec, seed, x, y);
            eval.value(layer, x, y)
        }
        None => 0.0,
    }
}

fn slope_at_inner(spec: &MapSpec, seed: u64, x: i32, y: i32) -> f32 {
    match spec.elevation {
        Some(height) => {
            let mut eval = LayerEval::new(spec, seed, x, y);
            let left = eval.value(height, x - 1, y);
            let right = eval.value(height, x + 1, y);
            let down = eval.value(height, x, y - 1);
            let up = eval.value(height, x, y + 1);
            let run = crate::registry::TILE_METERS as f32 * 2.0;
            let rise = ((right - left).powi(2) + (up - down).powi(2)).sqrt();
            (rise / run).atan().to_degrees()
        }
        None => 0.0,
    }
}

fn tile_at_inner(spec: &MapSpec, seed: u64, x: i32, y: i32, registry: &Registry) -> Id<Tile> {
    match &spec.generator {
        TileGenerator::Uniform(tile) => *tile,
        TileGenerator::Seed(_) => {
            let mut world = TerrainWorld::new(spec, seed, registry);
            world.move_to(x, y);
            for rule in &spec.tiles {
                if eval_predicate(&rule.when, &mut world, x, y) {
                    return rule.tile;
                }
            }
            spec.fallback.unwrap_or(Id::new(0))
        }
    }
}

/// Tile type at a cell.
pub fn tile_at(spec: &MapSpec, seed: u64, x: i32, y: i32, registry: &Registry) -> Id<Tile> {
    tile_at_inner(spec, seed, x, y, registry)
}

/// Elevation in meters at a cell.
pub fn elevation_at(spec: &MapSpec, seed: u64, x: i32, y: i32) -> f32 {
    elevation_at_inner(spec, seed, x, y)
}

/// Slope in degrees at a cell.
pub fn slope_at(spec: &MapSpec, seed: u64, x: i32, y: i32) -> f32 {
    slope_at_inner(spec, seed, x, y)
}

/// Generates one chunk. Edits are applied by the caller (the model owns the
/// sparse overrides), so this stays a pure function of `(spec, seed, key)`.
pub fn generate_chunk(spec: &MapSpec, seed: u64, key: ChunkKey, registry: &Registry) -> ChunkTerrain {
    let len = TILES_PER_CHUNK;
    let (ox, oy) = match key.origin() {
        Some(origin) => origin,
        None => {
            return ChunkTerrain {
                tiles: PalettedArray::filled(len, Id::new(0)),
                elevation: PalettedArray::filled(len, 0),
                variant: PalettedArray::filled(len, 0),
            }
        }
    };
    if let TileGenerator::Uniform(tile) = spec.generator {
        return ChunkTerrain {
            tiles: PalettedArray::filled(len, tile),
            elevation: PalettedArray::filled(len, 0),
            variant: PalettedArray::filled(len, 0),
        };
    }
    let mut tiles = Vec::with_capacity(len as usize);
    let mut elevations = Vec::with_capacity(len as usize);
    let mut variants = Vec::with_capacity(len as usize);
    for idx in 0..len {
        let lx = (idx % CHUNK as u32) as i32;
        let ly = (idx / CHUNK as u32) as i32;
        let x = ox + lx;
        let y = oy + ly;
        tiles.push(tile_at_inner(spec, seed, x, y, registry));
        let elevation = elevation_at_inner(spec, seed, x, y);
        elevations.push(quantize_elevation(elevation));
        variants.push((unit_hash(seed, 0x00ab_cdef, x, y) * 4.0) as u8);
    }
    ChunkTerrain {
        tiles: PalettedArray::from_values(tiles),
        elevation: PalettedArray::from_values(elevations),
        variant: PalettedArray::from_values(variants),
    }
}

fn quantize_elevation(meters: f32) -> u8 {
    if !meters.is_finite() {
        return 0;
    }
    meters.round().clamp(0.0, 255.0) as u8
}

/// A startup-scene world view with occupancy tracking.
#[derive(Debug)]
struct StartupWorld<'a> {
    spec: &'a MapSpec,
    seed: u64,
    eval: LayerEval<'a>,
    registry: &'a Registry,
    occupancy: &'a BTreeSet<(i32, i32)>,
}

impl PredicateWorld for StartupWorld<'_> {
    fn layer(&mut self, layer: Id<LayerDef>) -> f32 {
        let (x, y) = (self.eval.base_x, self.eval.base_y);
        self.eval.value(layer, x, y)
    }

    fn elevation(&mut self, x: i32, y: i32) -> f32 {
        if self.eval.base_x != x || self.eval.base_y != y {
            self.eval = LayerEval::new(self.spec, self.seed, x, y);
        }
        elevation_at_inner(self.spec, self.seed, x, y)
    }

    fn slope(&mut self, x: i32, y: i32) -> f32 {
        slope_at_inner(self.spec, self.seed, x, y)
    }

    fn tile(&mut self, x: i32, y: i32) -> Id<Tile> {
        tile_at_inner(self.spec, self.seed, x, y, self.registry)
    }

    fn tile_has_tag(&self, tile: Id<Tile>, tag: Id<crate::registry::TagDef>) -> bool {
        self.registry
            .tile(tile)
            .map(|t| t.tags.contains(tag))
            .unwrap_or(false)
    }

    fn free(&mut self, x: i32, y: i32) -> bool {
        !self.occupancy.contains(&(x, y))
    }
}

/// Runs the authored fixture and the programmatic rules of a scene preset.
///
/// Order is fixed: fixture places, then rules scanning `(cy, cx)` ascending,
/// then fixture connects. The caller applies the plan through the normal
/// `Place`/`DrawLine` validation path.
pub fn build_startup_scene(preset: Id<MapPreset>, seed: u64, registry: &Registry) -> StartupPlan {
    let mut plan = StartupPlan::default();
    let preset = match registry.map_preset(preset) {
        Some(preset) => preset,
        None => return plan,
    };
    let spec = match registry.map_spec(preset.map) {
        Some(spec) => spec,
        None => return plan,
    };
    let mut occupancy: BTreeSet<(i32, i32)> = BTreeSet::new();
    let mut placements: Vec<ScenePlacement> = Vec::new();

    for op in &preset.startup.fixture {
        if let SceneOp::Place(obj) = op {
            plan.fixture_places.push(obj.clone());
            occupy(&mut occupancy, obj.map.0);
        }
    }

    let region = preset.startup.region;
    if !region.is_empty() {
        for (rule_index, rule) in preset.startup.rules.iter().enumerate() {
            let mut count = 0u32;
            let mut placed_cells: Vec<(i32, i32)> = Vec::new();
            for cy in region.y..region.y + region.h {
                for cx in region.x..region.x + region.w {
                    if let Some(p) = try_place_rule(
                        rule,
                        rule_index as u64,
                        seed,
                        spec,
                        registry,
                        &occupancy,
                        region,
                        cx,
                        cy,
                        &placed_cells,
                        count,
                    ) {
                        occupy(&mut occupancy, p.map.0);
                        placed_cells.push((cx, cy));
                        count += 1;
                        placements.push(p);
                    }
                }
            }
        }
    }

    for op in &preset.startup.fixture {
        if let SceneOp::Connect(connect) = op {
            plan.fixture_connects.push(connect.clone());
        }
    }
    plan.rule_placements = placements;
    plan
}

#[allow(clippy::too_many_arguments)]
fn try_place_rule(
    rule: &SceneRule,
    rule_index: u64,
    seed: u64,
    spec: &MapSpec,
    registry: &Registry,
    occupancy: &BTreeSet<(i32, i32)>,
    region: TileRect,
    cx: i32,
    cy: i32,
    placed: &[(i32, i32)],
    count: u32,
) -> Option<ScenePlacement> {
    let def = registry.element_def(rule.def)?;
    if rule.density <= 0.0 {
        return None;
    }
    if let Some(max) = rule.max_count {
        if count >= max {
            return None;
        }
    }
    let density = unit_hash(
        seed,
        rule_index.wrapping_mul(0x9e37_79b9) ^ 0x51ed_2701,
        cx,
        cy,
    );
    if density >= rule.density {
        return None;
    }
    if !placed.is_empty() {
        let spacing = i32::from(rule.spacing);
        if placed.iter().any(|(px, py)| {
            let dx = (cx - px).abs();
            let dy = (cy - py).abs();
            dx.max(dy) < spacing
        }) {
            return None;
        }
    }
    let rotate = rule.rotate && (unit_hash(seed, rule_index ^ 0x00f0_0d1e, cx, cy) < 0.25);
    // Rotation is a quarter-turn count (`0..=3`), never degrees.
    let rotation: u8 = if rotate { 1 } else { 0 };
    let (fw, fh) = def.place.footprint;
    let (w, h) = if rotation % 2 == 1 {
        (i32::from(fh), i32::from(fw))
    } else {
        (i32::from(fw), i32::from(fh))
    };
    if w <= 0 || h <= 0 {
        return None;
    }
    let footprint = TileRect::new(cx, cy, w, h);
    if footprint.x < region.x
        || footprint.y < region.y
        || footprint.x + footprint.w > region.x + region.w
        || footprint.y + footprint.h > region.y + region.h
    {
        return None;
    }
    for y in footprint.y..footprint.y + footprint.h {
        for x in footprint.x..footprint.x + footprint.w {
            if occupancy.contains(&(x, y)) {
                return None;
            }
        }
    }
    let mut world = StartupWorld {
        spec,
        seed,
        eval: LayerEval::new(spec, seed, cx, cy),
        registry,
        occupancy,
    };
    // Tile placement gate: every covered cell must accept the definition tags.
    for y in footprint.y..footprint.y + footprint.h {
        for x in footprint.x..footprint.x + footprint.w {
            let tile = world.tile(x, y);
            let tile_def = registry.tile(tile)?;
            if !tile_place_allows(&tile_def.place, &def.tags) {
                return None;
            }
            if let Predicate::Not(_) | Predicate::All(_) | Predicate::Any(_) = &def.place.predicate {
                // handled below
            }
        }
    }
    if !eval_predicate(&def.place.predicate, &mut world, cx, cy) {
        return None;
    }
    let preset = def.presets.get(rule.preset as usize);
    let dims = preset.map(|p| p.dims.clone()).unwrap_or_else(|| def.default_dims());
    let params = preset
        .map(|p| p.params.clone())
        .unwrap_or_else(|| def.default_params());
    let states = preset
        .map(|p| p.states.clone())
        .unwrap_or_else(|| def.default_states());
    let diagram = rule
        .diagram
        .as_ref()
        .map(|grid| diagram_slot(grid, count));
    Some(ScenePlacement {
        def: rule.def,
        preset: rule.preset,
        dims,
        params,
        states,
        map: (footprint, rotation),
        diagram,
    })
}

fn diagram_slot(grid: &DiagramGrid, index: u32) -> (DiagramPos, u8) {
    let columns = u32::from(grid.columns.max(1));
    let column = index % columns;
    let row = index / columns;
    let pos = DiagramPos::new(
        grid.origin.x + column as i32 * grid.step.x,
        grid.origin.y + row as i32 * grid.step.y,
    );
    (pos, grid.rotation)
}

fn occupy(occupancy: &mut BTreeSet<(i32, i32)>, rect: TileRect) {
    for y in rect.y..rect.y + rect.h {
        for x in rect.x..rect.x + rect.w {
            occupancy.insert((x, y));
        }
    }
}

/// The tile placement gate: `deny` wins, then `allow`.
pub fn tile_place_allows(place: &crate::registry::TilePlace, tags: &TagSet) -> bool {
    if !place.deny.is_empty() && place.deny.intersects(tags) {
        return false;
    }
    match &place.allow {
        None => true,
        Some(allow) => !allow.is_empty() && allow.intersects(tags),
    }
}

/// Distance between two planar points in kilometers.
pub fn distance_km(a: GeoPos, b: GeoPos) -> f64 {
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    (dx * dx + dy * dy).sqrt() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::tile::{SurfaceAppearance, TilePlace};
    use crate::registry::symbol::{Paint, Rgba};

    fn registry_with_two_tiles() -> (Registry, Id<Tile>) {
        let mut builder = RegistryBuilder::new(&["water", "land"]);
        let grass = builder.push_tile(Tile {
            key: Key::new("tile.grass"),
            appearance: SurfaceAppearance {
                base: Paint::Solid(Rgba::rgb(40, 120, 40)),
                hatch: None,
                scale: 1.0,
            },
            tags: builder.tags(&["land"]),
            place: TilePlace::default(),
        });
        let _water = builder.push_tile(Tile {
            key: Key::new("tile.water"),
            appearance: SurfaceAppearance {
                base: Paint::Solid(Rgba::rgb(20, 60, 160)),
                hatch: None,
                scale: 1.0,
            },
            tags: builder.tags(&["water"]),
            place: TilePlace::default(),
        });
        let spec = builder.push_map_spec(MapSpec {
            key: Key::new("map.base"),
            generator: TileGenerator::Uniform(grass),
            layers: Vec::new(),
            elevation: None,
            tiles: Vec::new(),
            fallback: Some(grass),
        });
        builder.push_map_preset(MapPreset {
            key: Key::new("preset.empty"),
            name_key: L10nKey::new("preset.empty"),
            map: spec,
            startup: Default::default(),
        });
        (builder.build(), grass)
    }

    use crate::registry::{Key, L10nKey, RegistryBuilder};

    #[test]
    fn uniform_generation_is_stable() {
        let (registry, grass) = registry_with_two_tiles();
        let spec = registry.map_spec(Id::new(0)).unwrap();
        let key = ChunkKey::new(0, 0);
        let a = generate_chunk(spec, 42, key, &registry);
        let b = generate_chunk(spec, 42, key, &registry);
        assert_eq!(a, b);
        assert_eq!(a.tiles.get(0), grass);
        assert_eq!(a.len(), TILES_PER_CHUNK);
    }

    #[test]
    fn seeded_generation_is_order_independent() {
        let mut builder = RegistryBuilder::new(&[]);
        let grass = builder.push_tile(Tile::solid("tile.grass", Rgba::rgb(0, 80, 0)));
        let water = builder.push_tile(Tile::solid("tile.water", Rgba::rgb(0, 0, 120)));
        let spec = builder.push_map_spec(MapSpec {
            key: Key::new("map.seed"),
            generator: TileGenerator::Seed(7),
            layers: vec![LayerDef::ValueNoise {
                salt: 1,
                scale: 8.0,
                octaves: 3,
                gain: 0.5,
                lacunarity: 2.0,
            }],
            elevation: None,
            tiles: vec![crate::registry::TileRule {
                when: Predicate::LayerCmp {
                    layer: Id::new(0),
                    op: CmpKind::Gt,
                    value: 0.5,
                },
                tile: water,
            }],
            fallback: Some(grass),
        });
        let registry = builder.build();
        let spec = registry.map_spec(spec).unwrap();
        let first = generate_chunk(spec, 99, ChunkKey::new(1, 2), &registry);
        let second = generate_chunk(spec, 99, ChunkKey::new(1, 2), &registry);
        assert_eq!(first, second);
        let third = generate_chunk(spec, 100, ChunkKey::new(1, 2), &registry);
        assert_ne!(first.tiles.to_values(), third.tiles.to_values());
    }

    #[test]
    fn cell_hash_is_rectangular() {
        let a = cell_hash(1, 2, 3, 4);
        let b = cell_hash(1, 2, 3, 4);
        assert_eq!(a, b);
        assert_ne!(cell_hash(1, 2, 3, 4), cell_hash(1, 2, 4, 3));
    }
}
