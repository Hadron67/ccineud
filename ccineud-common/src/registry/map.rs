//! SCAFFOLDING ITEM
//!
//! Map specifications, tile definitions and scene presets.
//!
//! A [`MapSpec`] is the *terrain recipe*: size, chunk shape, tile palette, layers
//! and tile rules. It is deterministic — the same specification and seed always
//! generate the same terrain on every platform.
//!
//! A [`MapPreset`] pairs one map specification with a starting [`Scene`]: the
//! exact objects and connections a new document begins with. The scene is not
//! generated: it is a list of [`SceneOp`]s that main applies to the world in
//! order, so a starting grid can be authored precisely while the terrain beneath
//! it stays procedural.
//!
//! Tiles are registered into a [`TileRegistry`]: each [`TileDef`] gets a stable
//! [`TileId`] in ascending stable-key order, and its `tile_states` visual states
//! occupy one contiguous range of [`TileStateId`]s. Chunks therefore store a flat
//! state id instead of a (type, variant) pair, and the palette of a map is a list
//! of [`TileId`]s.

use crate::expression::{InstList, Symbol};
use crate::math::{Rgba, Transform};

use super::element::{ElementDef, ElementPort};
use super::line::LineDef;
use super::param::ParamSet;
use super::{L10nKey, RegistryBuildError, RegistryKey};

/// SCAFFOLDING ITEM
///
/// One terrain type.
///
/// The stable key of the entry is its identifier; `tile_states` is the number of
/// visual states the generator may pick from for one tile.
#[derive(Clone, Debug, PartialEq)]
pub struct TileDef {
    /// Displayed name.
    pub display_name: RegistryKey<L10nKey>,
    /// Flat colour used by the terrain renderer.
    pub color: Rgba,
    /// Number of distinct visual states; must be positive.
    pub tile_states: u32,
}

/// SCAFFOLDING ITEM
///
/// One tile type as registered in a [`TileRegistry`].
#[derive(Clone, Debug, PartialEq)]
pub struct RegisteredTile {
    /// Stable key of the tile type.
    pub key: Box<str>,
    /// Definition.
    pub def: TileDef,
    /// Handle of the entry, equal to its position in ascending key order.
    pub id: TileId,
    /// First [`TileStateId`] of the entry; its states are the contiguous range
    /// `first_state .. first_state + def.tile_states`.
    pub first_state: TileStateId,
}

/// SCAFFOLDING ITEM
///
/// Handle of one registered tile type.
///
/// The handle is a plain slot index and carries no generation. It addresses
/// exactly one [`TileRegistry`] instance; rebuilding content from the same source
/// reproduces the same indices, a different content source may reuse an index for
/// another tile.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileId(u32);

impl TileId {
    /// SCAFFOLDING ITEM
    ///
    /// Builds a handle from a raw slot index.
    pub const fn new(index: u32) -> TileId {
        TileId(index)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Raw slot index.
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// SCAFFOLDING ITEM
///
/// Flat identifier of one visual state of one tile type.
///
/// States of all tile types are numbered consecutively; [`TileRegistry::state`]
/// resolves a state id back to its tile type and variant index.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileStateId(u32);

impl TileStateId {
    /// SCAFFOLDING ITEM
    ///
    /// Builds a state id from a raw index.
    pub const fn new(index: u32) -> TileStateId {
        TileStateId(index)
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
/// The immutable, deterministic table of tile types and their state ranges.
///
/// Invariants: entries are sorted by stable key; `TileId(index)` is the entry at
/// that position; `first_state` values are strictly ascending and the state range
/// of an entry is exactly `def.tile_states` long.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TileRegistry {
    /// Entries in stable-key order.
    tiles: Vec<RegisteredTile>,
}

impl TileRegistry {
    /// SCAFFOLDING ITEM
    ///
    /// Number of registered tile types.
    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Whether the table has no entries.
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Definition of a handle, or `None` when the index is out of range.
    pub fn get(&self, id: TileId) -> Option<&TileDef> {
        self.tiles.get(id.index() as usize).map(|tile| &tile.def)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Registered entry of a handle.
    pub fn registered(&self, id: TileId) -> Option<&RegisteredTile> {
        self.tiles.get(id.index() as usize)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Looks an entry up by its stable key; `O(log n)`.
    pub fn find(&self, key: &str) -> Option<TileId> {
        self.tiles
            .binary_search_by(|tile| tile.key.as_ref().cmp(key))
            .ok()
            .map(|index| TileId::new(index as u32))
    }

    /// SCAFFOLDING ITEM
    ///
    /// Stable key of an entry.
    pub fn key_of(&self, id: TileId) -> Option<&str> {
        self.tiles
            .get(id.index() as usize)
            .map(|tile| tile.key.as_ref())
    }

    /// SCAFFOLDING ITEM
    ///
    /// Entries in slot order, paired with their handles and stable keys.
    pub fn iter(&self) -> impl Iterator<Item = (TileId, &str, &TileDef)> + '_ {
        self.tiles
            .iter()
            .map(|tile| (tile.id, tile.key.as_ref(), &tile.def))
    }

    /// SCAFFOLDING ITEM
    ///
    /// First state id of a tile type.
    pub fn first_state(&self, id: TileId) -> Option<TileStateId> {
        self.tiles
            .get(id.index() as usize)
            .map(|tile| tile.first_state)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Resolves a flat state id to its tile type, definition and variant index.
    ///
    /// Returns `None` when the id falls outside every registered state range.
    pub fn state(&self, state: TileStateId) -> Option<(TileId, &TileDef, u32)> {
        let index = match self
            .tiles
            .binary_search_by_key(&state.index(), |tile| tile.first_state.index())
        {
            Ok(index) => index,
            Err(0) => return None,
            Err(index) => index - 1,
        };
        let tile = &self.tiles[index];
        let variant = state.index() - tile.first_state.index();
        if variant < tile.def.tile_states {
            Some((tile.id, &tile.def, variant))
        } else {
            None
        }
    }
}

/// SCAFFOLDING ITEM
///
/// Collects tile definitions by stable key and seals them into a
/// [`TileRegistry`].
///
/// Like [`super::RegistryBuilder`], the builder hands out no handles: indices and
/// state ranges are only defined once `finish` has sorted the entries.
#[derive(Clone, Debug, Default)]
pub struct TileRegistryBuilder {
    /// Pending entries in insertion order.
    entries: Vec<(Box<str>, TileDef)>,
}

impl TileRegistryBuilder {
    /// SCAFFOLDING ITEM
    ///
    /// An empty builder.
    pub fn new() -> TileRegistryBuilder {
        TileRegistryBuilder {
            entries: Vec::new(),
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// An empty builder with room for `capacity` entries.
    pub fn with_capacity(capacity: usize) -> TileRegistryBuilder {
        TileRegistryBuilder {
            entries: Vec::with_capacity(capacity),
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Adds one entry; duplicates are detected by [`TileRegistryBuilder::finish`].
    pub fn add(&mut self, key: &str, def: TileDef) -> &mut TileRegistryBuilder {
        self.entries.push((Box::from(key), def));
        self
    }

    /// SCAFFOLDING ITEM
    ///
    /// Seals the table: sorts by stable key, rejects empty and duplicate keys,
    /// rejects a tile without states, assigns consecutive ids and accumulates the
    /// state ranges.
    pub fn finish(self) -> Result<TileRegistry, RegistryBuildError> {
        let mut entries = self.entries;
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (key, def) in &entries {
            if key.is_empty() {
                return Err(RegistryBuildError::EmptyKey);
            }
            if def.tile_states == 0 {
                return Err(RegistryBuildError::Invalid("tile has no states"));
            }
        }
        for pair in entries.windows(2) {
            if pair[0].0 == pair[1].0 {
                return Err(RegistryBuildError::DuplicateKey(pair[0].0.clone()));
            }
        }
        let mut tiles = Vec::with_capacity(entries.len());
        let mut next_state: u32 = 0;
        for (index, (key, def)) in entries.into_iter().enumerate() {
            let id = u32::try_from(index)
                .map_err(|_| RegistryBuildError::Invalid("too many tile types"))?;
            let first_state = TileStateId::new(next_state);
            next_state = next_state
                .checked_add(def.tile_states)
                .ok_or(RegistryBuildError::Invalid("tile state range overflows"))?;
            tiles.push(RegisteredTile {
                key,
                def,
                id: TileId::new(id),
                first_state,
            });
        }
        Ok(TileRegistry { tiles })
    }
}

/// SCAFFOLDING ITEM
///
/// How a layer combines with the layers below it.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum LayerBlend {
    /// Higher layer fully replaces the lower one.
    Replace,
    /// Higher layer blends by its weight.
    Blend,
    /// Higher layer is added (decorative detail).
    Add,
}

/// SCAFFOLDING ITEM
///
/// One layer of a map specification: a named height band with a blend mode.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerDef {
    /// Stable key, also used by [`TileRule::layer`].
    pub key: Symbol,
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Height offset of the layer, in metres.
    pub height: f32,
    /// Blend mode against lower layers.
    pub blend: LayerBlend,
}

/// SCAFFOLDING ITEM
///
/// Which tile a rule produces.
#[derive(Clone, Debug, PartialEq)]
pub enum TileRuleTarget {
    /// Always this tile type.
    Fixed(TileId),
    /// Weighted choice among several types; weights must be positive and are
    /// normalized by the generator. The choice uses a deterministic hash of the
    /// tile coordinates, never a random number generator.
    Weighted(Vec<(TileId, f64)>),
}

/// SCAFFOLDING ITEM
///
/// One terrain rule of a map specification.
///
/// Rules are evaluated in declaration order for every tile; the first rule whose
/// `when` is true decides. The expression scope exposes the tile coordinates as
/// the dimensions `x` and `z`, the candidate elevation as `elev`, and the
/// deterministic noise field as `noise`. A rule that references anything else is
/// a content error.
#[derive(Clone, Debug, PartialEq)]
pub struct TileRule {
    /// Predicate.
    pub when: InstList,
    /// Target layer index into [`MapSpec::layers`].
    pub layer: u16,
    /// Produced tile.
    pub target: TileRuleTarget,
    /// Optional elevation expression; `None` keeps the elevation at zero.
    pub elevation: Option<InstList>,
}

/// SCAFFOLDING ITEM
///
/// Size of a map in tiles.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct MapSize {
    /// Extent along `x`, in tiles.
    pub width: u32,
    /// Extent along `y`, in tiles.
    pub height: u32,
}

/// SCAFFOLDING ITEM
///
/// Size of one chunk in tiles; both dimensions must be positive.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ChunkSize {
    /// Extent along `x`, in tiles.
    pub width: u16,
    /// Extent along `z`, in tiles.
    pub height: u16,
}

/// SCAFFOLDING ITEM
///
/// One map specification.
///
/// Invariants:
/// * `chunk.width` and `chunk.height` are positive and divide or tile the map
///   size without gaps;
/// * every palette entry and every rule target is a registered [`TileId`];
/// * rules are applied in declaration order, first match wins.
#[derive(Clone, Debug, PartialEq)]
pub struct MapSpec {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
    /// Map extent.
    pub size: MapSize,
    /// Chunk extent.
    pub chunk: ChunkSize,
    /// Tile types the generator may produce.
    pub palette: Vec<TileId>,
    /// Layers, in ascending height order.
    pub layers: Vec<LayerDef>,
    /// Terrain rules.
    pub rules: Vec<TileRule>,
    /// Base seed; the chunk seed is derived from it and the chunk coordinates.
    pub seed: u64,
    /// Upper bound on placed world objects, used to keep a sandbox bounded.
    pub max_objects: u32,
}

/// SCAFFOLDING ITEM
///
/// One scene operation. Applied in order by [`crate::mapgen::apply_scene`].
#[derive(Clone, Debug, PartialEq)]
pub enum SceneOp {
    /// Places one element with explicit parameters.
    PlaceElement {
        /// Definition.
        proto: RegistryKey<ElementDef>,
        /// Placement.
        transform: Transform,
        /// Parameter values; the definition's defaults are used for parameters
        /// that are absent.
        params: ParamSet,
    },
    /// Places one line between two element ports, through element waypoints.
    PlaceLine {
        /// Definition.
        proto: RegistryKey<LineDef>,
        /// Endpoint on the first side.
        from: SceneTerminal,
        /// Endpoint on the second side.
        to: SceneTerminal,
        /// Waypoints the route passes through, in order from `from` to `to`.
        waypoints: Vec<SceneWaypoint>,
        /// Parameter values; the definition's defaults are used for parameters
        /// that are absent.
        params: ParamSet,
    },
    /// Connects two element terminals into one ideal net. Both must refer to
    /// earlier [`SceneOp::PlaceElement`] operations.
    Connect {
        /// First terminal.
        a: SceneTerminal,
        /// Second terminal.
        b: SceneTerminal,
    },
}

/// SCAFFOLDING ITEM
///
/// Reference to one external port created by an earlier [`SceneOp::PlaceElement`].
///
/// `op` is the index of that operation in [`Scene::ops`]; `port` is the external
/// port index of the placed element.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SceneTerminal {
    /// Index into [`Scene::ops`]; must be strictly smaller than the referring
    /// operation.
    pub op: u32,
    /// External port index.
    pub port: ElementPort,
}

/// SCAFFOLDING ITEM
///
/// Reference to one waypoint of an element created by an earlier
/// [`SceneOp::PlaceElement`].
///
/// `waypoint` is the waypoint index, below the element definition's
/// `waypoint_count`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SceneWaypoint {
    /// Index into [`Scene::ops`]; must be strictly smaller than the referring
    /// operation.
    pub op: u32,
    /// Waypoint index on the placed element.
    pub waypoint: u32,
}

/// SCAFFOLDING ITEM
///
/// The authored starting scene of one map preset.
///
/// Invariant: `map` equals the map specification of the enclosing
/// [`MapPreset`]; every [`SceneTerminal`] and [`SceneWaypoint`] refers to a
/// strictly earlier [`SceneOp::PlaceElement`] and to a port or waypoint its
/// definition declares.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    /// Map specification the scene is built on.
    pub map: RegistryKey<MapSpec>,
    /// Operations in application order.
    pub ops: Vec<SceneOp>,
}

/// SCAFFOLDING ITEM
///
/// One map preset: terrain recipe plus starting scene.
#[derive(Clone, Debug, PartialEq)]
pub struct MapPreset {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
    /// Terrain recipe.
    pub map: RegistryKey<MapSpec>,
    /// Objects and connections a new document starts with.
    pub start: Scene,
}
