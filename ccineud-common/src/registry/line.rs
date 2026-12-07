//! SCAFFOLDING ITEM
//!
//! Line (branch) definitions: the electrical parameters of a conductor.
//!
//! A line object in the world carries a definition key, the two element ports it
//! connects and the element waypoints its route passes through. The definition
//! does not carry geometry: the route is derived from the port anchors and the
//! waypoint anchors of the two endpoints and of every element it passes.

use crate::expression::{InstList, Symbol};

use super::param::{ParamDef, ParamSet};
use super::tag::TagSet;
use super::L10nKey;
use super::RegistryKey;

/// SCAFFOLDING ITEM
///
/// Per-length electrical characteristics of a line definition.
///
/// Both members are expression programs over the definition's parameters, so a
/// conductor family can share one definition while each instance keeps its own
/// length and ratings.
#[derive(Clone, Debug, PartialEq)]
pub struct Characteristics {
    /// Series resistance, in ohm per kilometre.
    pub resistance: InstList,
    /// Series inductance, in henry per kilometre.
    pub l_per_km: InstList,
}

/// SCAFFOLDING ITEM
///
/// One line definition.
#[derive(Clone, Debug, PartialEq)]
pub struct LineDef {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
    /// Tags for rule and UI dispatch.
    pub tags: TagSet,
    /// Parameters, per unit length where applicable.
    pub params: Vec<ParamDef>,
    /// Per-length electrical characteristics derived from `params`.
    pub characteristics: Characteristics,
}

impl LineDef {
    /// SCAFFOLDING ITEM
    ///
    /// Default parameter set of a freshly drawn line.
    pub fn default_params(&self) -> ParamSet {
        ParamSet::defaults(&self.params)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Parameter declaration by stable key.
    pub fn param(&self, key: &Symbol) -> Option<&ParamDef> {
        self.params.iter().find(|param| &param.key == key)
    }
}
