//! SCAFFOLDING ITEM
//!
//! Parameter schemas and parameter values.
//!
//! A [`ParamDef`] declares one parameter of a content definition (an element,
//! a line or a map object): its stable key, its displayed name, its type, its
//! default and its bounds. A [`ParamSet`] is the concrete value list attached to
//! one object instance in the world.
//!
//! The scalar type is `f64` for everything numeric, matching the simulation.
//! Integer and boolean parameters keep their own [`Value`] variants so that a
//! form can render the right widget and a save can round-trip exactly.

use std::fmt;

use crate::registry::expression::Symbol;
use crate::registry::{L10nKey, RegistryKey};

/// SCAFFOLDING ITEM
///
/// Type of a parameter, a table column or a state variable.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ParamType {
    /// Real scalar.
    Real,
    /// Integer scalar.
    Integer,
    /// Boolean.
    Bool,
    /// Text (names, catalog codes).
    Text,
    /// Dense real matrix, row-major.
    Matrix,
}

/// SCAFFOLDING ITEM
///
/// One concrete parameter value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// Real scalar.
    Real(f64),
    /// Integer scalar.
    Integer(i64),
    /// Boolean.
    Bool(bool),
    /// Text.
    Text(Box<str>),
    /// Dense real matrix, row-major, `rows * cols == data.len()`.
    Matrix {
        /// Row count.
        rows: u16,
        /// Column count.
        cols: u16,
        /// Entries in row-major order.
        data: Vec<f64>,
    },
}

impl Value {
    /// SCAFFOLDING ITEM
    ///
    /// Numeric reading used by expressions: reals pass through, integers and
    /// booleans widen, everything else yields `None`.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Real(value) => Some(*value),
            Value::Integer(value) => Some(*value as f64),
            Value::Bool(value) => Some(u8::from(*value) as f64),
            Value::Text(_) | Value::Matrix { .. } => None,
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Whether the value is representable as `ty`.
    pub fn matches_type(&self, ty: ParamType) -> bool {
        match ty {
            ParamType::Real => matches!(self, Value::Real(_) | Value::Integer(_)),
            ParamType::Integer => matches!(self, Value::Integer(_)),
            ParamType::Bool => matches!(self, Value::Bool(_)),
            ParamType::Text => matches!(self, Value::Text(_)),
            ParamType::Matrix => matches!(self, Value::Matrix { .. }),
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// The neutral value of a type: `0`, `0`, `false`, empty text, empty matrix.
    pub fn zero(ty: ParamType) -> Value {
        match ty {
            ParamType::Real => Value::Real(0.0),
            ParamType::Integer => Value::Integer(0),
            ParamType::Bool => Value::Bool(false),
            ParamType::Text => Value::Text(Box::from("")),
            ParamType::Matrix => Value::Matrix {
                rows: 0,
                cols: 0,
                data: Vec::new(),
            },
        }
    }
}

/// SCAFFOLDING ITEM
///
/// Declaration of one parameter of a content definition.
///
/// Invariants: `key` is unique inside its definition; `default` matches `ty`
/// and satisfies `min`/`max` when they are set. The key is what expressions,
/// saves and edit commands use; the displayed name is a localization key.
#[derive(Clone, Debug, PartialEq)]
pub struct ParamDef {
    /// Stable key used by expressions, saves and edit commands.
    pub key: Symbol,
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Value type.
    pub ty: ParamType,
    /// Default value of a freshly placed object.
    pub default: Value,
    /// Lower bound for numeric types (`None`: unbounded).
    pub min: Option<f64>,
    /// Upper bound for numeric types (`None`: unbounded).
    pub max: Option<f64>,
    /// Unit symbol, for example `"kV"`; presentation only.
    pub unit: Option<Box<str>>,
}

impl ParamDef {
    /// SCAFFOLDING ITEM
    ///
    /// Checks the default against the declared type and bounds.
    ///
    /// Returns `None` when the definition is consistent, otherwise a
    /// human-readable reason. This is the check that fills
    /// [`crate::registry::ContentIssueCode::BadDefault`].
    pub fn check_default(&self) -> Option<String> {
        todo!()
    }
}

/// SCAFFOLDING ITEM
///
/// The concrete values of one object instance, keyed by [`ParamDef::key`].
///
/// Invariants: created from a definition's defaults, so it contains exactly one
/// entry per declared parameter; editing a parameter never adds or removes
/// keys. Order follows the definition order, which keeps saves deterministic.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParamSet {
    /// Values in definition order.
    values: Vec<(Symbol, Value)>,
}

impl ParamSet {
    /// SCAFFOLDING ITEM
    ///
    /// An empty set (used by definitions without parameters).
    pub fn new() -> ParamSet {
        ParamSet { values: Vec::new() }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Builds the default value set of a definition.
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
    /// Builds a set from explicit pairs; the caller guarantees that they cover
    /// exactly the definition's keys.
    pub fn from_pairs(values: Vec<(Symbol, Value)>) -> ParamSet {
        ParamSet { values }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Value of one parameter.
    pub fn get(&self, key: &Symbol) -> Option<&Value> {
        self.values
            .iter()
            .find(|(candidate, _)| candidate == key)
            .map(|(_, value)| value)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Replaces one parameter value; returns the previous value.
    pub fn set(&mut self, key: Symbol, value: Value) -> Option<Value> {
        self.values
            .iter_mut()
            .find(|(candidate, _)| *candidate == key)
            .map(|(_, slot)| std::mem::replace(slot, value))
    }

    /// SCAFFOLDING ITEM
    ///
    /// Numeric reading of one parameter, for expression evaluation.
    pub fn get_f64(&self, key: &Symbol) -> Option<f64> {
        self.get(key).and_then(Value::as_f64)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Values in definition order.
    pub fn iter(&self) -> impl Iterator<Item = (&Symbol, &Value)> + '_ {
        self.values.iter().map(|(key, value)| (key, value))
    }

    /// SCAFFOLDING ITEM
    ///
    /// Number of parameters.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Whether the set has no parameters.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

impl fmt::Display for Value {
    /// SCAFFOLDING ITEM
    ///
    /// Compact form used in logs and diagnostics.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Real(value) => write!(f, "{value}"),
            Value::Integer(value) => write!(f, "{value}"),
            Value::Bool(value) => write!(f, "{value}"),
            Value::Text(value) => f.write_str(value),
            Value::Matrix { rows, cols, .. } => write!(f, "matrix({rows}x{cols})"),
        }
    }
}
