//! SCAFFOLDING ITEM
//!
//! Tile types and map layers: the terrain vocabulary used by map specifications
//! and by the chunk generator.
//!
//! A chunk stores terrain only: the tile type, the elevation and a visual
//! variant per tile. Buildings, equipment, decoration and the starting grid are
//! ordinary world objects, never terrain. Tile rules are pure expressions over
//! the tile coordinates and a deterministic noise field; they are evaluated by
//! [`crate::mapgen`] and never at render time.

use crate::math::Rgba;

use super::expression::Expr;
use super::L10nKey;
use super::{RegistryKey, Symbol};

/// SCAFFOLDING ITEM
///
/// Coarse classification of a tile; used by placement rules and by UI filters.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum TileCategory {
    /// Open grass.
    Grassland,
    /// Forest or shrub.
    Forest,
    /// Never buildable open water.
    Water,
    /// Dense urban fabric.
    Urban,
    /// Industrial zone.
    Industrial,
    /// Road surface.
    Road,
    /// Railway surface.
    Rail,
    /// Bare rock or cliff.
    Rock,
    /// Sand or beach.
    Sand,
    /// Snow or ice.
    Snow,
    /// Void: outside the playable map, hidden from placement.
    Void,
}

/// SCAFFOLDING ITEM
///
/// One terrain type.
#[derive(Clone, Debug, PartialEq)]
pub struct TileTypeDef {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
    /// Classification.
    pub category: TileCategory,
    /// Base elevation of the type, in metres above the map datum.
    pub elevation: f32,
    /// Whether map objects may be placed on this tile at all.
    pub buildable: bool,
    /// Number of visual variants; the generator picks one deterministically.
    pub variants: u16,
    /// Flat colour used by the terrain renderer.
    pub color: Rgba,
}

impl TileTypeDef {
    /// SCAFFOLDING ITEM
    ///
    /// The render-facing projection.
    pub fn visual(&self) -> TileVisual {
        TileVisual {
            name: self.name,
            category: self.category,
            variants: self.variants,
            color: self.color,
        }
    }
}

/// SCAFFOLDING ITEM
///
/// The part of a [`TileTypeDef`] that render is allowed to see.
#[derive(Clone, Debug, PartialEq)]
pub struct TileVisual {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Classification.
    pub category: TileCategory,
    /// Number of visual variants.
    pub variants: u16,
    /// Flat colour.
    pub color: Rgba,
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
    Fixed(RegistryKey<TileTypeDef>),
    /// Weighted choice among several types; weights must be positive and are
    /// normalized by the generator. The choice uses a deterministic hash of the
    /// tile coordinates, never a random number generator.
    Weighted(Vec<(RegistryKey<TileTypeDef>, f64)>),
}

/// SCAFFOLDING ITEM
///
/// One terrain rule of a map specification.
///
/// Rules are evaluated in declaration order for every tile; the first rule whose
/// `when` is non-zero decides. The expression scope exposes the tile
/// coordinates as the dimensions `x` and `z`, the candidate elevation as `elev`,
/// and the deterministic noise field as `noise`. A rule that references anything
/// else is a content error.
#[derive(Clone, Debug, PartialEq)]
pub struct TileRule {
    /// Predicate.
    pub when: Expr,
    /// Target layer index into [`super::MapSpec::layers`].
    pub layer: u16,
    /// Produced tile.
    pub target: TileRuleTarget,
    /// Optional elevation expression; `None` keeps the tile type's base
    /// elevation.
    pub elevation: Option<Expr>,
}
