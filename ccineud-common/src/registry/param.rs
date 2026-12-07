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

use crate::expression::{Symbol, Type, Value};
use crate::registry::{L10nKey, RegistryKey};

/// SCAFFOLDING ITEM
///
/// Declaration of one parameter of a content definition.
///
/// Invariants: `key` is unique inside its definition; `default` matches `typ`
/// and satisfies `min`/`max` when they are set. The key is what expressions,
/// saves and edit commands use; the displayed name is a localization key.
#[derive(Clone, Debug, PartialEq)]
pub struct ParamDef {
    /// Stable key used by expressions, saves and edit commands.
    pub key: Symbol,
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Value type.
    pub typ: Type,
    /// Default value of a freshly placed object.
    pub default: Value,
    /// Lower bound for numeric types (`None`: unbounded).
    pub min: Option<Value>,
    /// Upper bound for numeric types (`None`: unbounded).
    pub max: Option<Value>,
    /// Unit symbol, for example `"kV"`; presentation only.
    pub unit: Option<Box<str>>,
}

/// SCAFFOLDING ITEM
///
/// The concrete values of one object instance, keyed by [`ParamDef::key`].
///
/// Invariants: created from a definition's defaults, so it contains exactly one
/// entry per declared parameter; editing a parameter never adds or removes keys.
/// Order follows the definition order, which keeps saves deterministic.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParamSet {
    /// Values in definition order.
    values: Vec<(Symbol, Value)>,
}

impl ParamSet {
    /// SCAFFOLDING ITEM
    ///
    /// An empty set, used by definitions without parameters.
    pub fn new() -> ParamSet {
        ParamSet { values: Vec::new() }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Builds the default value set of a definition, in declaration order.
    pub fn defaults(defs: &[ParamDef]) -> ParamSet {
        ParamSet {
            values: defs
                .iter()
                .map(|def| (def.key.clone(), def.default.clone()))
                .collect(),
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Value of one parameter, or `None` when the key is not part of the set.
    pub fn get(&self, key: &Symbol) -> Option<&Value> {
        self.values
            .iter()
            .find(|(existing, _)| existing == key)
            .map(|(_, value)| value)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Replaces the value of one parameter and returns the previous value.
    ///
    /// Returns `None` when the key is not part of the set; the type and bounds are
    /// the caller's responsibility, because they depend on the definition.
    pub fn set(&mut self, key: Symbol, value: Value) -> Option<Value> {
        let slot = self
            .values
            .iter_mut()
            .find(|(existing, _)| *existing == key)?;
        Some(core::mem::replace(&mut slot.1, value))
    }

    /// SCAFFOLDING ITEM
    ///
    /// Values in definition order.
    pub fn iter(&self) -> impl Iterator<Item = (&Symbol, &Value)> + '_ {
        self.values.iter().map(|(key, value)| (key, value))
    }

    /// SCAFFOLDING ITEM
    ///
    /// Number of values.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Whether the set has no values.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}
