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

use ccineud_codec_macros::Decode as DeriveDecode;
use ccineud_resources::registry::RegistryContext;
use ccineud_util::str::Str;

use crate::expression::{Type, Value};
use crate::load::validate_identifier;
use crate::registry::{L10nKey, RegistryKey};
use ccineud_codec_macros::Encode as DeriveEncode;

/// Declaration of one parameter of a content definition.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
#[codec(decode_where = C: RegistryContext)]
#[codec(check = self.check_decode())]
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
