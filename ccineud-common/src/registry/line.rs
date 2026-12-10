//! Line (branch) definitions: the electrical parameters of a conductor.
//!
//! A line object in the world carries a definition key, the two element ports it
//! connects and the element waypoints its route passes through. The definition
//! does not carry geometry: the route is derived from the port anchors and the
//! waypoint anchors of the two endpoints and of every element it passes.

use crate::expression::Function;

use super::output::OutputDef;
use super::param::ParamDef;
use super::tag::TagSet;
use super::L10nKey;
use super::RegistryKey;

/// Per-length electrical characteristics of a line definition.
#[derive(Clone, Debug, PartialEq)]
pub struct Characteristics {
    /// Series resistance, in ohm per kilometre.
    pub resistance: Function,
    /// Series inductance, in henry per kilometre.
    pub l_per_km: Function,
}

/// One line definition.
///
/// When an expression in this definition reads the derived line length, that
/// length is its first formal argument; the remaining arguments are
/// [`LineDef::params`] in order. Line length is not writable through the
/// parameter API.
#[derive(Clone, Debug, PartialEq)]
pub struct LineDef {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
    /// Tags for rule and UI dispatch.
    pub tags: TagSet,
    /// Parameters used by the [`Function`] in this definition.
    pub params: Vec<ParamDef>,
    /// Output columns in frame order.
    pub outputs: Vec<OutputDef>,
    /// Per-length electrical characteristics derived from the formal arguments.
    pub characteristics: Characteristics,
}
