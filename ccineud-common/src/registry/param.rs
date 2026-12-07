//! SCAFFOLDING ITEM
//!
//! Parameter schemas and parameter values.
//!
//! A [`ParamDef`] declares one parameter of a content definition (an element or a
//! line): its stable key, its displayed name, its type, its default and its
//! bounds. A [`ParamSet`] is the concrete value list attached to one object
//! instance in the world.
//!
//! The scalar type is `f64` for everything numeric, matching the simulation.
//! Integer and boolean parameters keep their own [`crate::expression::Value`]
//! variants so that a
//! form can render the right widget and a save can round-trip exactly.

use ccineud_util::str::Str;

use crate::expression::{Symbol, Type, Value};
use crate::registry::{L10nKey, RegistryKey};

/// SCAFFOLDING ITEM
///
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
