//! Line (branch) definitions: the electrical parameters of a conductor.
//!
//! A line object in the world carries a definition key, the two element ports it
//! connects and the element waypoints its route passes through. The definition
//! does not carry geometry: the electrical length is derived from the element
//! transforms (first version: the ground projection of each endpoint and
//! waypoint element's origin), while the client's visual route uses the resource
//! pack's model anchors.

use ccineud_codec::{Decode, Decoder, Error as CodecError};
use ccineud_codec_macros::{
    Decode as DeriveDecode, Encode as DeriveEncode, SemanticHash as DeriveSemanticHash,
};
use ccineud_resources::archive::NodeCursor;
use ccineud_resources::error::PackError;
use ccineud_resources::registry::{Registry, RegistryCodec, RegistryType};

use crate::expression::{parameter_variables, Expected, Function, Type, Variable};

use super::output::OutputDef;
use super::param::ParamDef;
use super::tag::{TagDef, TagSet};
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
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode, DeriveSemanticHash)]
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

impl Characteristics {
    /// Loads one characteristics record.
    pub fn load(
        node: &NodeCursor<'_>,
        path: &str,
        variables: &[Variable],
        line_length: bool,
    ) -> Result<Characteristics, PackError> {
        let (resistance, l, shunt_capacitance, grounding_resistance) = record_fields!(
            node,
            path,
            required [resistance, l, shunt_capacitance, grounding_resistance],
            optional []
        )?;
        let field = |node: &NodeCursor<'_>, name: &str| {
            Function::load(
                node,
                &format!("{path}.{name}"),
                variables,
                line_length,
                false,
                Expected::Value(Type::F64),
            )
        };
        Ok(Characteristics {
            resistance: field(&resistance, "resistance")?,
            l: field(&l, "l")?,
            shunt_capacitance: field(&shunt_capacitance, "shunt_capacitance")?,
            grounding_resistance: field(&grounding_resistance, "grounding_resistance")?,
        })
    }
}

/// One line definition.
///
/// An expression in this definition may read the derived line length through a
/// formal argument with [`crate::expression::ParamSource::LineLength`]; the
/// other formal arguments are [`LineDef::params`] in order. Line length is not
/// writable through the parameter API.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveSemanticHash)]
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

impl LineDef {
    /// Loads one line definition record. Expressions see the definition's
    /// parameters and the derived line length.
    pub fn load(
        node: &NodeCursor<'_>,
        path: &str,
        tags: Option<&Registry<TagDef>>,
    ) -> Result<LineDef, PackError> {
        let (name, desc, tag_set, params, outputs, characteristics) = record_fields!(
            node,
            path,
            required [name, desc, tags, params, outputs, characteristics],
            optional []
        )?;
        let name = super::load_registry_key(&name, &format!("{path}.name"))?;
        let desc = super::load_registry_key(&desc, &format!("{path}.desc"))?;
        let tags = super::tag::load_tag_set(&tag_set, &format!("{path}.tags"), tags)?;
        let param_nodes = crate::read_at(&params, &format!("{path}.params"), params.sequence())?;
        let mut loaded_params = Vec::with_capacity(param_nodes.len());
        for (index, item) in param_nodes.iter().enumerate() {
            loaded_params.push(ParamDef::load(item, &format!("{path}.params[{index}]"))?);
        }
        let variables = parameter_variables(
            loaded_params
                .iter()
                .map(|param| (param.name.as_str(), param.typ)),
        );
        let output_nodes =
            crate::read_at(&outputs, &format!("{path}.outputs"), outputs.sequence())?;
        let mut loaded_outputs = Vec::with_capacity(output_nodes.len());
        for (index, item) in output_nodes.iter().enumerate() {
            loaded_outputs.push(OutputDef::load(
                item,
                &format!("{path}.outputs[{index}]"),
                &variables,
                true,
            )?);
        }
        let characteristics = Characteristics::load(
            &characteristics,
            &format!("{path}.characteristics"),
            &variables,
            true,
        )?;
        Ok(LineDef::finish(
            name,
            desc,
            tags,
            loaded_params,
            loaded_outputs,
            characteristics,
        ))
    }

    /// Shared construction of the handwritten loader and the binary decoder.
    pub(crate) fn finish(
        name: RegistryKey<L10nKey>,
        desc: RegistryKey<L10nKey>,
        tags: TagSet,
        params: Vec<ParamDef>,
        outputs: Vec<OutputDef>,
        characteristics: Characteristics,
    ) -> LineDef {
        LineDef {
            name,
            desc,
            tags,
            params,
            outputs,
            characteristics,
        }
    }
}

impl RegistryType for LineDef {
    const TYPE_NAME: &'static str = "LineDef";
}

impl<C: RegistryCodec<TagDef> + RegistryCodec<L10nKey> + ?Sized> Decode<C> for LineDef {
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
        if !Decoder::field(decoder, "outputs")? {
            return Err(CodecError::invalid("missing field `outputs`"));
        }
        let outputs = decoder.decode::<Vec<OutputDef>, C>(ctx)?;
        if !Decoder::field(decoder, "characteristics")? {
            return Err(CodecError::invalid("missing field `characteristics`"));
        }
        let characteristics = decoder.decode::<Characteristics, C>(ctx)?;
        Decoder::end_struct(decoder)?;
        Ok(LineDef::finish(
            name,
            desc,
            tags,
            params,
            outputs,
            characteristics,
        ))
    }
}
