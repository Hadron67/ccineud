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
use ccineud_codec_macros::Encode as DeriveEncode;
use ccineud_resources::registry::RegistryContext;
use ccineud_util::str::Str;

use crate::expression::{Type, Value};
use crate::load::validate_identifier;
use crate::registry::{L10nKey, RegistryKey};

/// Declaration of one parameter of a content definition.
#[derive(Clone, Debug, PartialEq, DeriveEncode)]
pub struct ParamDef {
    pub name: Str,
    /// Displayed name.
    pub display_name: RegistryKey<L10nKey>,
    /// Value type.
    pub typ: Type,
    /// Default value of a freshly placed object.
    pub default: Value,
    /// Lower bound for numeric types (`None`: unbounded).
    pub min: Option<Value>,
    /// Upper bound for numeric types (`None`: unbounded).
    pub max: Option<Value>,
    /// Unit symbol, for example `"kV"`; presentation only.
    pub unit: Option<Str>,
}

impl<C: RegistryContext + ?Sized> Decode<C> for ParamDef {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        Decoder::begin_struct(decoder, "ParamDef")?;
        if !Decoder::field(decoder, "name")? {
            return Err(CodecError::invalid("missing field `name`"));
        }
        let name = decoder.decode::<Str, C>(ctx)?;
        validate_identifier(name.as_str(), true).map_err(|message| CodecError::invalid(message))?;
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
        let min = if Decoder::field(decoder, "min")? {
            decoder.decode::<Option<Value>, C>(ctx)?
        } else {
            None
        };
        let max = if Decoder::field(decoder, "max")? {
            decoder.decode::<Option<Value>, C>(ctx)?
        } else {
            None
        };
        let unit = if Decoder::field(decoder, "unit")? {
            decoder.decode::<Option<Str>, C>(ctx)?
        } else {
            None
        };
        Decoder::end_struct(decoder)?;
        if !typ.accepts(&default) {
            return Err(CodecError::invalid(
                "parameter default does not match the declared type",
            ));
        }
        if let Some(value) = &min {
            if !typ.accepts(value) {
                return Err(CodecError::invalid(
                    "parameter minimum does not match the declared type",
                ));
            }
        }
        if let Some(value) = &max {
            if !typ.accepts(value) {
                return Err(CodecError::invalid(
                    "parameter maximum does not match the declared type",
                ));
            }
        }
        Ok(ParamDef {
            name,
            display_name,
            typ,
            default,
            min,
            max,
            unit,
        })
    }
}
