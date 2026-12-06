//! SCAFFOLDING ITEM
//!
//! Map object definitions: buildings, equipment and decoration placed on the
//! terrain.
//!
//! A map object is a world object like any other; it has no electrical role
//! unless its definition also declares parameters that a rule reads. Its
//! footprint and placement rule are logic data (used by
//! [`crate::mapgen::placement`]), its model is presentation data.

use crate::math::Vec2;

use super::expression::{Expr, Symbol};
use super::model::ModelDef;
use super::param::ParamDef;
use super::tile::TileTypeDef;
use super::{L10nKey, RegistryKey};

/// SCAFFOLDING ITEM
///
/// Coarse role of a map object.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ObjectKind {
    /// Building the player can construct and upgrade.
    Building,
    /// Placeable device with parameters.
    Equipment,
    /// Purely decorative prop.
    Decoration,
}

/// SCAFFOLDING ITEM
///
/// Where a map object may be placed.
///
/// The checks are applied by [`crate::mapgen::placement::check_placement`] in
/// this order: tile type membership, elevation, slope, overlap, then the extra
/// predicate. A predicate expression sees the same scope as a tile rule plus the
/// object's own parameters.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacementRule {
    /// Allowed tile types; empty means "any buildable tile".
    pub tiles: Vec<RegistryKey<TileTypeDef>>,
    /// Lower elevation bound, in metres.
    pub min_elevation: Option<f32>,
    /// Upper elevation bound, in metres.
    pub max_elevation: Option<f32>,
    /// Largest terrain slope under the footprint, as a tangent.
    pub max_slope: Option<f32>,
    /// Whether the footprint must be free of other objects.
    pub require_free: bool,
    /// Extra predicate; `None` means no extra condition.
    pub predicate: Option<Expr>,
}

/// SCAFFOLDING ITEM
///
/// One map object definition.
#[derive(Clone, Debug, PartialEq)]
pub struct MapObjectDef {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
    /// Role.
    pub kind: ObjectKind,
    /// Parameters (may be empty).
    pub params: Vec<ParamDef>,
    /// 3D model.
    pub model: RegistryKey<ModelDef>,
    /// Footprint polygon in object-local metres, counter-clockwise.
    pub footprint: Vec<Vec2>,
    /// Placement constraints.
    pub placement: PlacementRule,
}

impl MapObjectDef {
    /// SCAFFOLDING ITEM
    ///
    /// Parameter declaration by stable key.
    pub fn param(&self, key: &Symbol) -> Option<&ParamDef> {
        self.params.iter().find(|param| &param.key == key)
    }

    /// SCAFFOLDING ITEM
    ///
    /// The render-facing projection.
    pub fn visual(&self) -> ObjectVisual {
        ObjectVisual {
            name: self.name,
            desc: self.desc,
            kind: self.kind,
            model: self.model,
            footprint: self.footprint.clone(),
        }
    }
}

/// SCAFFOLDING ITEM
///
/// The part of a [`MapObjectDef`] that render is allowed to see.
///
/// Built in lockstep with [`crate::registry::Registries::object_def`].
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectVisual {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
    /// Role.
    pub kind: ObjectKind,
    /// 3D model.
    pub model: RegistryKey<ModelDef>,
    /// Footprint polygon, used for selection highlighting.
    pub footprint: Vec<Vec2>,
}
