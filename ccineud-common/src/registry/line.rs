//! SCAFFOLDING ITEM
//!
//! Line (branch) definitions: the electrical parameters of a conductor.
//!
//! A line object in the world carries a definition key, the two element ports it
//! connects and the element waypoints its route passes through. The definition
//! does not carry geometry: the route is derived from the port anchors and the
//! waypoint anchors of the two endpoints and of every element it passes.

use crate::expression::InstList;

use super::param::ParamDef;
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
///
/// The parametre list of [`InstList`] in this definition is [line length, ...params], i.e., the first parametre is the line length
#[derive(Clone, Debug, PartialEq)]
pub struct LineDef {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
    /// Tags for rule and UI dispatch.
    pub tags: TagSet,
    /// Parameters used by the [`InstList`] in this definition.
    pub params: Vec<ParamDef>,
    /// Per-length electrical characteristics derived from `params`.
    pub characteristics: Characteristics,
}
