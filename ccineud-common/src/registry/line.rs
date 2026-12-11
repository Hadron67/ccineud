//! Line (branch) definitions: the electrical parameters of a conductor.
//!
//! A line object in the world carries a definition key, the two element ports it
//! connects and the element waypoints its route passes through. The definition
//! does not carry geometry: the electrical length is derived from the element
//! transforms (first version: the ground projection of each endpoint and
//! waypoint element's origin), while the client's visual route uses the resource
//! pack's model anchors.

use crate::expression::Function;

use super::output::OutputDef;
use super::param::ParamDef;
use super::tag::TagSet;
use super::L10nKey;
use super::RegistryKey;

/// Electrical characteristics of a line definition.
///
/// The series branch and the π-model shunt capacitance belong to the first
/// version; there is deliberately no shunt conductance. Each endpoint's shunt
/// capacitor has a reference terminal that is a grounding point: main connects
/// it through a grounding resistor to the circuit-wide earth node, and the
/// resistance value is part of this schema, the content hash and validation.
#[derive(Clone, Debug, PartialEq)]
pub struct Characteristics {
    /// Series resistance, in ohm per kilometre.
    pub resistance: Function,
    /// Series inductance, in henry per kilometre.
    pub l_per_km: Function,
    /// Shunt capacitance, in farad per kilometre.
    pub shunt_capacitance: Function,
    /// Grounding resistance of each shunt-capacitor reference terminal, in ohm.
    ///
    /// Both endpoints use the same value. This is a resistance, not a
    /// per-kilometre quantity.
    pub grounding_resistance: Function,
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
    /// Output columns declared by the definition; content metadata in the first
    /// version, not part of frame evaluation.
    pub outputs: Vec<OutputDef>,
    /// Per-length electrical characteristics derived from the formal arguments.
    pub characteristics: Characteristics,
}

/// Encoded in declaration order: `resistance`, `l_per_km`,
/// `shunt_capacitance`, `grounding_resistance`.
impl ccineud_util::io::Encode for Characteristics {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let _ = (self, sink);
        todo!("write the line characteristics in declaration order")
    }
}

impl ccineud_util::io::Decode for Characteristics {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let _ = source;
        todo!("read the line characteristics in declaration order")
    }
}

/// Encoded in declaration order: `name`, `desc`, `tags`, `params`, `outputs`,
/// `characteristics`.
impl ccineud_util::io::Encode for LineDef {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let _ = (self, sink);
        todo!("write the line definition in declaration order")
    }
}

impl ccineud_util::io::Decode for LineDef {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let _ = source;
        todo!("read the line definition in declaration order")
    }
}
