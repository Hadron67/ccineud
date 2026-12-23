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

use ccineud_codec::{Decode, Decoder, Error as CodecError};
use ccineud_codec_macros::{Encode as DeriveEncode, SemanticHash as DeriveSemanticHash};
use ccineud_resources::archive::NodeCursor;
use ccineud_resources::error::PackError;
use ccineud_util::str::Str;

use crate::expression::{Type, Value};
use crate::registry::{L10nKey, RegistryKey};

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

impl<C: ?Sized + ccineud_resources::registry::RegistryCodec<L10nKey>> Decode<C> for ParamDef {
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
