//! SCAFFOLDING ITEM
//!
//! Map specifications and scene presets.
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

use crate::math::{Transform, Vec3};

use super::element::ElementDef;
use super::line::LineDef;
use super::object::MapObjectDef;
use super::param::ParamSet;
use super::tile::{LayerDef, TileRule, TileTypeDef};
use super::{L10nKey, RegistryKey};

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
/// * every tile rule target and every palette entry is a tile type in
///   [`RegistryKey`] form of the same registry;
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
    pub palette: Vec<RegistryKey<TileTypeDef>>,
    /// Layers, in ascending height order.
    pub layers: Vec<LayerDef>,
    /// Terrain rules.
    pub rules: Vec<TileRule>,
    /// Base seed; the chunk seed is derived from it and the chunk coordinates.
    pub seed: u64,
    /// Upper bound on placed map objects, used to keep a sandbox bounded.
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
    /// Places one map object.
    PlaceProp {
        /// Definition.
        proto: RegistryKey<MapObjectDef>,
        /// Placement.
        transform: Transform,
    },
    /// Draws one line along an exact path.
    DrawLine {
        /// Definition.
        proto: RegistryKey<LineDef>,
        /// Path in world coordinates.
        path: Vec<Vec3>,
        /// Parameter values; the definition's defaults are used for parameters
        /// that are absent.
        params: ParamSet,
    },
    /// Connects two element terminals. Both must refer to earlier
    /// [`SceneOp::PlaceElement`] operations.
    Connect {
        /// First terminal.
        a: SceneTerminal,
        /// Second terminal.
        b: SceneTerminal,
    },
}

/// SCAFFOLDING ITEM
///
/// Reference to one terminal created by an earlier [`SceneOp::PlaceElement`].
///
/// `op` is the index of that operation in [`Scene::ops`], `port` is the external
/// port index of the placed element.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SceneTerminal {
    /// Index into [`Scene::ops`].
    pub op: u32,
    /// External port index.
    pub port: u16,
}

/// SCAFFOLDING ITEM
///
/// The authored starting scene of one map preset.
///
/// Invariant: `map` equals the map specification of the enclosing
/// [`MapPreset`]; every [`SceneTerminal`] refers to an earlier
/// [`SceneOp::PlaceElement`] and to a port its definition declares.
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
