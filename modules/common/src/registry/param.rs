//! Parameter schemas and parameter values.
//!
//! A [`ParamDef`] declares one parameter of a content definition (an element or a
//! line): its stable key, its displayed name, its type, its default and its
//! bounds. The concrete values of one object instance live in the world as a
//! `Vec<Value>` in declaration order.
//!
//! The scalar type is `f64` for everything numeric, matching the simulation.
//! Integer and boolean parameters keep their own [`crate::expression::Value`]
//! variants so that a
//! form can render the right widget and a save can round-trip exactly.

use ccineud_codec::{Decode, Decoder, Encode, Encoder, Error as CodecError};
use ccineud_codec_macros::{Encode as DeriveEncode, SemanticHash as DeriveSemanticHash};
use ccineud_resources::archive::NodeCursor;
use ccineud_resources::error::PackError;
use ccineud_resources::registry::{RegistryCodec, RegistryId};
use ccineud_util::str::Str;

use crate::expression::{Type, Value};
use crate::registry::element::ElementDef;
use crate::registry::line::LineDef;
use crate::registry::{BehaviorPack, L10nKey, RegistryKey};

pub(crate) fn validate_identifier(name: &str, allow_length: bool) -> Result<(), Box<str>> {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return Err(Box::from("parameter name is empty"));
    };
    if !(first.is_ascii_alphabetic() || first == '_')
        || !chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return Err(format!("`{name}` is not an ASCII identifier").into_boxed_str());
    }
    let reserved = matches!(
        name,
        "true"
            | "false"
            | "merged"
            | "abs"
            | "sqrt"
            | "min"
            | "max"
            | "pow"
            | "sin"
            | "cos"
            | "atan2"
            | "floor"
            | "ceil"
            | "clamp"
            | "sign"
            | "f64"
            | "i32"
            | "u32"
            | "bool"
    ) || (!allow_length && name == "length");
    if reserved {
        return Err(format!("`{name}` is reserved in this position").into_boxed_str());
    }
    Ok(())
}

/// Declaration of one parameter of a content definition.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveSemanticHash)]
pub struct ParamDef {
    pub name: Str,
    /// Displayed name.
    pub display_name: RegistryKey<L10nKey>,
    /// Value type.
    pub typ: Type,
    /// Default value of a freshly placed object.
    pub default: Value,
    /// Lower bound for numeric types (`None`: unbounded).
    #[codec(default = None)]
    pub min: Option<Value>,
    /// Upper bound for numeric types (`None`: unbounded).
    #[codec(default = None)]
    pub max: Option<Value>,
    /// Unit symbol, for example `"kV"`; presentation only.
    #[codec(default = None)]
    pub unit: Option<Str>,
}

impl ParamDef {
    /// Loads one parameter declaration record and checks its name, default
    /// and bounds.
    pub fn load(node: &NodeCursor<'_>, path: &str) -> Result<ParamDef, PackError> {
        let (name, display_name, typ, default, min, max, unit) = record_fields!(
            node,
            path,
            required [name, display_name, typ, default],
            optional [min, max, unit]
        )?;
        let param = ParamDef {
            name: super::load_str(&name, &format!("{path}.name"))?,
            display_name: super::load_registry_key(&display_name, &format!("{path}.display_name"))?,
            typ: crate::expression::Type::load(&typ, &format!("{path}.typ"))?,
            default: crate::expression::Value::load(&default, &format!("{path}.default"))?,
            min: match min {
                Some(min) => crate::load_option(&min, &format!("{path}.min"), |node, path| {
                    crate::expression::Value::load(node, path)
                })?,
                None => None,
            },
            max: match max {
                Some(max) => crate::load_option(&max, &format!("{path}.max"), |node, path| {
                    crate::expression::Value::load(node, path)
                })?,
                None => None,
            },
            unit: match unit {
                Some(unit) => crate::load_option(&unit, &format!("{path}.unit"), |node, path| {
                    super::load_str(node, path)
                })?,
                None => None,
            },
        };
        param
            .finish()
            .map_err(|message| node.error(format!("{path}: {message}")))
    }

    /// Shared finish: constructs the value and runs the semantic check.
    pub(crate) fn finish(self) -> Result<ParamDef, Box<str>> {
        self.check_decode()?;
        Ok(self)
    }

    fn check_decode(&self) -> Result<(), Box<str>> {
        validate_identifier(self.name.as_str(), true)?;
        if !self.typ.accepts(&self.default) {
            return Err("parameter default does not match the declared type".into());
        }
        if let Some(value) = &self.min {
            if !self.typ.accepts(value) {
                return Err("parameter minimum does not match the declared type".into());
            }
        }
        if let Some(value) = &self.max {
            if !self.typ.accepts(value) {
                return Err("parameter maximum does not match the declared type".into());
            }
        }
        Ok(())
    }
}

impl<C: ?Sized + RegistryCodec<L10nKey>> Decode<C> for ParamDef {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        Decoder::begin_struct(decoder, "ParamDef")?;
        if !Decoder::field(decoder, "name")? {
            return Err(CodecError::invalid("missing field `name`"));
        }
        let name = decoder.decode::<Str, C>(ctx)?;
        if !Decoder::field(decoder, "display_name")? {
            return Err(CodecError::invalid("missing field `display_name`"));
        }
        let display_name = decoder.decode::<RegistryKey<L10nKey>, C>(ctx)?;
        if !Decoder::field(decoder, "typ")? {
            return Err(CodecError::invalid("missing field `typ`"));
        }
        let typ = decoder.decode::<Type, C>(ctx)?;
        if !Decoder::field(decoder, "default")? {
            return Err(CodecError::invalid("missing field `default`"));
        }
        let default = decoder.decode::<Value, C>(ctx)?;
        if !Decoder::field(decoder, "min")? {
            return Err(CodecError::invalid("missing field `min`"));
        }
        let min = decoder.decode::<Option<Value>, C>(ctx)?;
        if !Decoder::field(decoder, "max")? {
            return Err(CodecError::invalid("missing field `max`"));
        }
        let max = decoder.decode::<Option<Value>, C>(ctx)?;
        if !Decoder::field(decoder, "unit")? {
            return Err(CodecError::invalid("missing field `unit`"));
        }
        let unit = decoder.decode::<Option<Str>, C>(ctx)?;
        Decoder::end_struct(decoder)?;
        ParamDef::finish(ParamDef {
            name,
            display_name,
            typ,
            default,
            min,
            max,
            unit,
        })
        .map_err(CodecError::invalid)
    }
}

/// Per-context representation of element and line instance parameter values.
///
/// The default implementation writes the parameter values positionally. A
/// context carrying the definition tables writes the declared parameter names
/// and matches decoded values against the current definitions.
pub trait ParamCodec {
    /// Encodes the parameter values of one element instance.
    fn encode_element_params<E: Encoder>(
        &self,
        encoder: &mut E,
        _proto: RegistryId<ElementDef>,
        params: &[Value],
    ) -> Result<(), CodecError<E::Source>> {
        params.encode(encoder, &mut ())
    }

    /// Decodes the parameter values of one element instance.
    fn decode_element_params<D: Decoder>(
        &self,
        decoder: &mut D,
        _proto: RegistryId<ElementDef>,
    ) -> Result<Vec<Value>, CodecError<D::Source>> {
        decoder.decode::<Vec<Value>, ()>(&mut ())
    }

    /// Encodes the parameter values of one line instance.
    fn encode_line_params<E: Encoder>(
        &self,
        encoder: &mut E,
        _proto: RegistryId<LineDef>,
        params: &[Value],
    ) -> Result<(), CodecError<E::Source>> {
        params.encode(encoder, &mut ())
    }

    /// Decodes the parameter values of one line instance.
    fn decode_line_params<D: Decoder>(
        &self,
        decoder: &mut D,
        _proto: RegistryId<LineDef>,
    ) -> Result<Vec<Value>, CodecError<D::Source>> {
        decoder.decode::<Vec<Value>, ()>(&mut ())
    }
}

impl ParamCodec for () {}

/// A borrowed context keeps the representation of the context it borrows.
impl<C: ParamCodec + ?Sized> ParamCodec for &C {
    fn encode_element_params<E: Encoder>(
        &self,
        encoder: &mut E,
        proto: RegistryId<ElementDef>,
        params: &[Value],
    ) -> Result<(), CodecError<E::Source>> {
        <C as ParamCodec>::encode_element_params(*self, encoder, proto, params)
    }

    fn decode_element_params<D: Decoder>(
        &self,
        decoder: &mut D,
        proto: RegistryId<ElementDef>,
    ) -> Result<Vec<Value>, CodecError<D::Source>> {
        <C as ParamCodec>::decode_element_params(*self, decoder, proto)
    }

    fn encode_line_params<E: Encoder>(
        &self,
        encoder: &mut E,
        proto: RegistryId<LineDef>,
        params: &[Value],
    ) -> Result<(), CodecError<E::Source>> {
        <C as ParamCodec>::encode_line_params(*self, encoder, proto, params)
    }

    fn decode_line_params<D: Decoder>(
        &self,
        decoder: &mut D,
        proto: RegistryId<LineDef>,
    ) -> Result<Vec<Value>, CodecError<D::Source>> {
        <C as ParamCodec>::decode_line_params(*self, decoder, proto)
    }
}

impl ParamCodec for BehaviorPack {
    fn encode_element_params<E: Encoder>(
        &self,
        encoder: &mut E,
        proto: RegistryId<ElementDef>,
        params: &[Value],
    ) -> Result<(), CodecError<E::Source>> {
        let definition = self.element_def.get(proto).ok_or_else(|| {
            CodecError::unsupported("element definition is not in the behavior pack")
        })?;
        encode_named_params(encoder, &definition.params, params)
    }

    fn decode_element_params<D: Decoder>(
        &self,
        decoder: &mut D,
        proto: RegistryId<ElementDef>,
    ) -> Result<Vec<Value>, CodecError<D::Source>> {
        let definition = self.element_def.get(proto).ok_or_else(|| {
            CodecError::unsupported("element definition is not in the behavior pack")
        })?;
        decode_named_params(decoder, &definition.params)
    }

    fn encode_line_params<E: Encoder>(
        &self,
        encoder: &mut E,
        proto: RegistryId<LineDef>,
        params: &[Value],
    ) -> Result<(), CodecError<E::Source>> {
        let definition = self.line_def.get(proto).ok_or_else(|| {
            CodecError::unsupported("line definition is not in the behavior pack")
        })?;
        encode_named_params(encoder, &definition.params, params)
    }

    fn decode_line_params<D: Decoder>(
        &self,
        decoder: &mut D,
        proto: RegistryId<LineDef>,
    ) -> Result<Vec<Value>, CodecError<D::Source>> {
        let definition = self.line_def.get(proto).ok_or_else(|| {
            CodecError::unsupported("line definition is not in the behavior pack")
        })?;
        decode_named_params(decoder, &definition.params)
    }
}

fn encode_named_params<E: Encoder>(
    encoder: &mut E,
    defs: &[ParamDef],
    values: &[Value],
) -> Result<(), CodecError<E::Source>> {
    if defs.len() != values.len() {
        return Err(CodecError::unsupported(format!(
            "parameter count {} does not match the definition's {}",
            values.len(),
            defs.len()
        )));
    }
    encoder.begin_seq(defs.len())?;
    for (param, value) in defs.iter().zip(values) {
        encoder.begin_seq(2)?;
        encoder.str(param.name.as_str())?;
        value.encode(encoder, &mut ())?;
        encoder.end_seq()?;
    }
    encoder.end_seq()
}

fn decode_named_params<D: Decoder>(
    decoder: &mut D,
    defs: &[ParamDef],
) -> Result<Vec<Value>, CodecError<D::Source>> {
    let count = decoder.begin_seq()?;
    let mut values: Vec<Option<Value>> = vec![None; defs.len()];
    for _ in 0..count {
        let entry_len = decoder.begin_seq()?;
        if entry_len != 2 {
            return Err(CodecError::invalid(
                "parameter entry must contain a name and a value",
            ));
        }
        let name = decoder.str()?;
        let value = decoder.decode::<Value, ()>(&mut ())?;
        decoder.end_seq()?;
        let Some(index) = defs
            .iter()
            .position(|param| param.name.as_str() == name.as_str())
        else {
            return Err(CodecError::unsupported(format!(
                "parameter `{name}` is not declared by the current definition"
            )));
        };
        if values[index].is_some() {
            return Err(CodecError::unsupported(format!(
                "parameter `{name}` is stored more than once"
            )));
        }
        if !defs[index].typ.accepts(&value) {
            return Err(CodecError::unsupported(format!(
                "parameter `{name}` has a value of the wrong type"
            )));
        }
        values[index] = Some(value);
    }
    decoder.end_seq()?;
    let mut params = Vec::with_capacity(defs.len());
    for (index, param) in defs.iter().enumerate() {
        match values[index].take() {
            Some(value) => params.push(value),
            None => params.push(param.default.clone()),
        }
    }
    Ok(params)
}
