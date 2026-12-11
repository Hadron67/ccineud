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
/// All values are totals, not per-length quantities. The series branch and the
/// π-model shunt capacitance belong to the first version; there is deliberately
/// no shunt conductance. Each endpoint's shunt capacitor has a reference
/// terminal that is a grounding point: main connects it through a grounding
/// resistor to the circuit-wide earth node, and the resistance value is part of
/// this schema, the content hash and validation.
///
/// An expression may declare a formal argument sourced from
/// [`crate::expression::ParamSource::LineLength`], which is the line length in
/// metres. It can then return `length * coefficient`, or a constant; the engine
/// does not require the result to be physically length-dependent.
#[derive(Clone, Debug, PartialEq)]
pub struct Characteristics {
    /// Total series resistance, in ohm.
    pub resistance: Function,
    /// Total series inductance, in henry.
    pub l: Function,
    /// Total shunt capacitance, in farad.
    pub shunt_capacitance: Function,
    /// Grounding resistance of each shunt-capacitor reference terminal, in ohm.
    ///
    /// Both endpoints use the same value.
    pub grounding_resistance: Function,
}

/// One line definition.
///
/// An expression in this definition may read the derived line length through a
/// formal argument with [`crate::expression::ParamSource::LineLength`]; the
/// other formal arguments are [`LineDef::params`] in order. Line length is not
/// writable through the parameter API.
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

/// Encoded in declaration order: `resistance`, `l`, `shunt_capacitance`,
/// `grounding_resistance`.
impl ccineud_util::io::Encode for Characteristics {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.resistance.encode(sink)?;
        self.l.encode(sink)?;
        self.shunt_capacitance.encode(sink)?;
        self.grounding_resistance.encode(sink)
    }
}

impl ccineud_util::io::Decode for Characteristics {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(Characteristics {
            resistance: Function::decode(source)?,
            l: Function::decode(source)?,
            shunt_capacitance: Function::decode(source)?,
            grounding_resistance: Function::decode(source)?,
        })
    }
}

/// Encoded in declaration order: `name`, `desc`, `tags`, `params`, `outputs`,
/// `characteristics`.
impl ccineud_util::io::Encode for LineDef {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.name.encode(sink)?;
        self.desc.encode(sink)?;
        self.tags.encode(sink)?;
        self.params.encode(sink)?;
        self.outputs.encode(sink)?;
        self.characteristics.encode(sink)
    }
}

impl ccineud_util::io::Decode for LineDef {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(LineDef {
            name: RegistryKey::<L10nKey>::decode(source)?,
            desc: RegistryKey::<L10nKey>::decode(source)?,
            tags: TagSet::decode(source)?,
            params: Vec::<ParamDef>::decode(source)?,
            outputs: Vec::<OutputDef>::decode(source)?,
            characteristics: Characteristics::decode(source)?,
        })
    }
}
