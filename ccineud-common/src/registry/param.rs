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

use ccineud_util::str::Str;

use crate::expression::{Type, Value};
use crate::registry::{L10nKey, RegistryKey};

/// Declaration of one parameter of a content definition.
#[derive(Clone, Debug, PartialEq)]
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

/// Encoded in declaration order: `name`, `display_name`, `typ`, `default`,
/// `min`, `max`, `unit`.
impl ccineud_util::io::Encode for ParamDef {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let _ = (self, sink);
        todo!("write the parameter declaration in declaration order")
    }
}

impl ccineud_util::io::Decode for ParamDef {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let _ = source;
        todo!("read the parameter declaration in declaration order")
    }
}
