//! Line (branch) definitions: the electrical parameters of a conductor.
//!
//! A line object in the world carries a definition key, the two element ports it
//! connects and the element waypoints its route passes through. The definition
//! does not carry geometry: the electrical length is derived from the element
//! transforms (first version: the ground projection of each endpoint and
//! waypoint element's origin), while the client's visual route uses the resource
//! pack's model anchors.

use ccineud_codec::{Decode, Decoder, Error as CodecError};
use ccineud_codec_macros::Encode as DeriveEncode;
use ccineud_resources::registry::RegistryContext;

use crate::expression::compile::Expected;
use crate::expression::{Function, FunctionContext};
use crate::load::ContentContext;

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
#[derive(Clone, Debug, PartialEq, DeriveEncode)]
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
#[derive(Clone, Debug, PartialEq, DeriveEncode)]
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

impl<C: FunctionContext + ?Sized> Decode<C> for Characteristics {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        Decoder::begin_struct(decoder, "Characteristics")?;
        if !Decoder::field(decoder, "resistance")? {
            return Err(CodecError::invalid("missing field `resistance`"));
        }
        let resistance =
            ctx.decode_function(decoder, Expected::Value(crate::expression::Type::F64))?;
        if !Decoder::field(decoder, "l")? {
            return Err(CodecError::invalid("missing field `l`"));
        }
        let l = ctx.decode_function(decoder, Expected::Value(crate::expression::Type::F64))?;
        if !Decoder::field(decoder, "shunt_capacitance")? {
            return Err(CodecError::invalid("missing field `shunt_capacitance`"));
        }
        let shunt_capacitance =
            ctx.decode_function(decoder, Expected::Value(crate::expression::Type::F64))?;
        if !Decoder::field(decoder, "grounding_resistance")? {
            return Err(CodecError::invalid("missing field `grounding_resistance`"));
        }
        let grounding_resistance =
            ctx.decode_function(decoder, Expected::Value(crate::expression::Type::F64))?;
        Decoder::end_struct(decoder)?;
        Ok(Characteristics {
            resistance,
            l,
            shunt_capacitance,
            grounding_resistance,
        })
    }
}

impl<C: FunctionContext + RegistryContext + ContentContext + ?Sized> Decode<C> for LineDef {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        Decoder::begin_struct(decoder, "LineDef")?;
        if !Decoder::field(decoder, "name")? {
            return Err(CodecError::invalid("missing field `name`"));
        }
        let name = decoder.decode::<RegistryKey<L10nKey>, C>(ctx)?;
        if !Decoder::field(decoder, "desc")? {
            return Err(CodecError::invalid("missing field `desc`"));
        }
        let desc = decoder.decode::<RegistryKey<L10nKey>, C>(ctx)?;
        if !Decoder::field(decoder, "tags")? {
            return Err(CodecError::invalid("missing field `tags`"));
        }
        let tags = decoder.decode::<TagSet, C>(ctx)?;
        if !Decoder::field(decoder, "params")? {
            return Err(CodecError::invalid("missing field `params`"));
        }
        let params = decoder.decode::<Vec<ParamDef>, C>(ctx)?;
        let saved = ctx.replace_params_scope(&params, true);
        let result = (|| -> Result<(Vec<OutputDef>, Characteristics), CodecError<D::Source>> {
            if !Decoder::field(decoder, "outputs")? {
                return Err(CodecError::invalid("missing field `outputs`"));
            }
            let outputs = decoder.decode::<Vec<OutputDef>, C>(ctx)?;
            if !Decoder::field(decoder, "characteristics")? {
                return Err(CodecError::invalid("missing field `characteristics`"));
            }
            let characteristics = decoder.decode::<Characteristics, C>(ctx)?;
            Ok((outputs, characteristics))
        })();
        ctx.restore_scope(saved);
        let (outputs, characteristics) = result?;
        Decoder::end_struct(decoder)?;
        Ok(LineDef {
            name,
            desc,
            tags,
            params,
            outputs,
            characteristics,
        })
    }
}
