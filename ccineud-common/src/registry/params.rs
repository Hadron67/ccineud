//! Parameters, states, dimensions and the value tables the model stores.

use crate::codec::{Decode, Encode, Reader};
use crate::registry::{Key, L10nKey};
use crate::wire_struct;
use ccineud_util::Id;

/// Schema type of a build parameter.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ParamType {
    /// Real scalar.
    Real,
    /// Integer scalar.
    Int,
    /// Boolean.
    Bool,
    /// Enumerated value (tag stored in the model).
    Enum,
    /// Row number of a data table.
    Table,
    /// Text; never participates in expressions.
    Text,
}

impl Encode for ParamType {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            ParamType::Real => 0,
            ParamType::Int => 1,
            ParamType::Bool => 2,
            ParamType::Enum => 3,
            ParamType::Table => 4,
            ParamType::Text => 5,
        });
    }
}

impl Decode for ParamType {
    fn decode(r: &mut Reader<'_>) -> Result<Self, crate::codec::DecodeError> {
        Ok(match r.tag()? {
            0 => ParamType::Real,
            1 => ParamType::Int,
            2 => ParamType::Bool,
            3 => ParamType::Enum,
            4 => ParamType::Table,
            5 => ParamType::Text,
            _ => {
                return Err(crate::codec::DecodeError {
                    offset: r.offset() - 1,
                    kind: crate::codec::DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// Schema type of a runtime state slot.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum StateType {
    /// Boolean.
    Bool,
    /// Integer.
    Int,
    /// Enumerated value.
    Enum,
    /// Real scalar.
    Real,
}

impl Encode for StateType {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            StateType::Bool => 0,
            StateType::Int => 1,
            StateType::Enum => 2,
            StateType::Real => 3,
        });
    }
}

impl Decode for StateType {
    fn decode(r: &mut Reader<'_>) -> Result<Self, crate::codec::DecodeError> {
        Ok(match r.tag()? {
            0 => StateType::Bool,
            1 => StateType::Int,
            2 => StateType::Enum,
            3 => StateType::Real,
            _ => {
                return Err(crate::codec::DecodeError {
                    offset: r.offset() - 1,
                    kind: crate::codec::DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// A build parameter value as stored in a model.
#[derive(Clone, Debug, PartialEq)]
pub enum ParamValue {
    /// Real scalar.
    Real(f64),
    /// Integer.
    Int(i32),
    /// Boolean.
    Bool(bool),
    /// Enumeration tag.
    Enum(u16),
    /// Data-table row.
    Table(u16),
    /// Text.
    Text(String),
}

impl Encode for ParamValue {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            ParamValue::Real(v) => {
                out.push(0);
                v.encode(out);
            }
            ParamValue::Int(v) => {
                out.push(1);
                v.encode(out);
            }
            ParamValue::Bool(v) => {
                out.push(2);
                v.encode(out);
            }
            ParamValue::Enum(v) => {
                out.push(3);
                v.encode(out);
            }
            ParamValue::Table(v) => {
                out.push(4);
                v.encode(out);
            }
            ParamValue::Text(v) => {
                out.push(5);
                v.encode(out);
            }
        }
    }
}

impl Decode for ParamValue {
    fn decode(r: &mut Reader<'_>) -> Result<Self, crate::codec::DecodeError> {
        Ok(match r.tag()? {
            0 => ParamValue::Real(f64::decode(r)?),
            1 => ParamValue::Int(i32::decode(r)?),
            2 => ParamValue::Bool(bool::decode(r)?),
            3 => ParamValue::Enum(u16::decode(r)?),
            4 => ParamValue::Table(u16::decode(r)?),
            5 => ParamValue::Text(String::decode(r)?),
            _ => {
                return Err(crate::codec::DecodeError {
                    offset: r.offset() - 1,
                    kind: crate::codec::DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// A runtime state value.
#[derive(Clone, Debug, PartialEq)]
pub enum StateValue {
    /// Boolean.
    Bool(bool),
    /// Integer.
    Int(i32),
    /// Enumeration tag.
    Enum(u16),
    /// Real scalar.
    Real(f64),
}

impl StateValue {
    /// Numeric interpretation used by metric accessors: booleans become 0/1.
    pub fn as_f64(&self) -> f64 {
        match self {
            StateValue::Bool(v) => f64::from(u8::from(*v)),
            StateValue::Int(v) => f64::from(*v),
            StateValue::Enum(v) => f64::from(*v),
            StateValue::Real(v) => *v,
        }
    }

    /// Whether two values are equal, comparing reals by bit pattern.
    pub fn same(&self, other: &StateValue) -> bool {
        match (self, other) {
            (StateValue::Bool(a), StateValue::Bool(b)) => a == b,
            (StateValue::Int(a), StateValue::Int(b)) => a == b,
            (StateValue::Enum(a), StateValue::Enum(b)) => a == b,
            (StateValue::Real(a), StateValue::Real(b)) => a.to_bits() == b.to_bits(),
            _ => false,
        }
    }
}

impl Encode for StateValue {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            StateValue::Bool(v) => {
                out.push(0);
                v.encode(out);
            }
            StateValue::Int(v) => {
                out.push(1);
                v.encode(out);
            }
            StateValue::Enum(v) => {
                out.push(2);
                v.encode(out);
            }
            StateValue::Real(v) => {
                out.push(3);
                v.encode(out);
            }
        }
    }
}

impl Decode for StateValue {
    fn decode(r: &mut Reader<'_>) -> Result<Self, crate::codec::DecodeError> {
        Ok(match r.tag()? {
            0 => StateValue::Bool(bool::decode(r)?),
            1 => StateValue::Int(i32::decode(r)?),
            2 => StateValue::Enum(u16::decode(r)?),
            3 => StateValue::Real(f64::decode(r)?),
            _ => {
                return Err(crate::codec::DecodeError {
                    offset: r.offset() - 1,
                    kind: crate::codec::DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// Build parameters in schema order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParamSet {
    /// Values in the element definition's parameter order.
    pub values: Vec<ParamValue>,
}

impl ParamSet {
    /// Empty set.
    pub fn new() -> Self {
        ParamSet::default()
    }

    /// Builds a set from values.
    pub fn from_values(values: Vec<ParamValue>) -> Self {
        ParamSet { values }
    }

    /// Number of values.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether the set is empty.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

wire_struct!(ParamSet { values: Vec<ParamValue> });

/// Runtime state values in schema order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StateSet {
    /// Values in the element definition's state slot order.
    pub values: Vec<StateValue>,
}

impl StateSet {
    /// Empty set.
    pub fn new() -> Self {
        StateSet::default()
    }

    /// Builds a set from values.
    pub fn from_values(values: Vec<StateValue>) -> Self {
        StateSet { values }
    }

    /// Number of values.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether the set is empty.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

wire_struct!(StateSet { values: Vec<StateValue> });

/// A structural dimension declared by an element definition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DimDef {
    /// Stable key.
    pub key: Key,
    /// Default value used when a preset does not override it.
    pub default: u32,
}

wire_struct!(DimDef { key: Key, default: u32 });

/// Dimension values in the element definition's order.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Dims(pub Vec<u32>);

impl Dims {
    /// Builds a dimension vector.
    pub fn new(values: Vec<u32>) -> Dims {
        Dims(values)
    }

    /// Values in order.
    pub fn as_slice(&self) -> &[u32] {
        &self.0
    }

    /// Number of dimensions.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are no dimensions.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Encode for Dims {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode(out);
    }
}

impl Decode for Dims {
    fn decode(r: &mut Reader<'_>) -> Result<Self, crate::codec::DecodeError> {
        Ok(Dims(Vec::<u32>::decode(r)?))
    }
}

/// A user-facing parameter declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct ParamDef {
    /// Text key of the parameter name.
    pub key: L10nKey,
    /// Schema type.
    pub ty: ParamType,
    /// Unit, when the parameter has one.
    pub unit: Option<Id<super::UnitDef>>,
    /// Optional lower bound.
    pub min: Option<f64>,
    /// Optional upper bound.
    pub max: Option<f64>,
    /// Optional step.
    pub step: Option<f64>,
    /// Whether the value enters the undo stack.
    pub undoable: bool,
}

wire_struct!(ParamDef {
    key: L10nKey,
    ty: ParamType,
    unit: Option<Id<super::UnitDef>>,
    min: Option<f64>,
    max: Option<f64>,
    step: Option<f64>,
    undoable: bool,
});

/// A runtime state slot declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct StateSlotDef {
    /// Text key of the slot name.
    pub key: L10nKey,
    /// Schema type.
    pub ty: StateType,
    /// Default value.
    pub default: StateValue,
}

wire_struct!(StateSlotDef {
    key: L10nKey,
    ty: StateType,
    default: StateValue,
});

/// A named preset: default dimension and parameter values plus a text key.
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    /// Stable key.
    pub key: Key,
    /// Text key of the preset name.
    pub name_key: L10nKey,
    /// Dimension values.
    pub dims: Dims,
    /// Parameter defaults.
    pub params: ParamSet,
    /// State defaults.
    pub states: StateSet,
}

wire_struct!(Preset {
    key: Key,
    name_key: L10nKey,
    dims: Dims,
    params: ParamSet,
    states: StateSet,
});

/// Build-time expression: parameters, states, dimensions, globals, constants.
#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    /// Real constant.
    Lit(f64),
    /// Integer constant.
    Int(i32),
    /// Boolean constant.
    Bool(bool),
    /// A build parameter.
    Param(Id<ParamDef>),
    /// A state slot.
    State(Id<StateSlotDef>),
    /// A dimension.
    Dim(Id<DimDef>),
    /// A global value.
    Global(super::expr::GlobalId),
    /// Addition.
    Add(Box<Expr>, Box<Expr>),
    /// Subtraction.
    Sub(Box<Expr>, Box<Expr>),
    /// Multiplication.
    Mul(Box<Expr>, Box<Expr>),
    /// Division.
    Div(Box<Expr>, Box<Expr>),
    /// Minimum.
    Min(Box<Expr>, Box<Expr>),
    /// Maximum.
    Max(Box<Expr>, Box<Expr>),
    /// Negation.
    Neg(Box<Expr>),
    /// Comparison.
    Cmp(super::expr::CmpOp, Box<Expr>, Box<Expr>),
    /// Logical and.
    And(Box<Expr>, Box<Expr>),
    /// Logical or.
    Or(Box<Expr>, Box<Expr>),
    /// Logical not.
    Not(Box<Expr>),
    /// Conditional: condition, then-branch, else-branch.
    Select(Box<Expr>, Box<Expr>, Box<Expr>),
    /// Data-table lookup: row is an integer expression.
    Table {
        /// Data table index.
        table: u16,
        /// Row expression.
        row: Box<Expr>,
        /// Column index.
        col: u8,
    },
}

impl Expr {
    #![allow(clippy::should_implement_trait)]
    /// Real constant.
    pub fn lit(value: f64) -> Expr {
        Expr::Lit(value)
    }

    /// Integer constant.
    pub fn int(value: i32) -> Expr {
        Expr::Int(value)
    }

    /// Boolean constant.
    pub fn bool(value: bool) -> Expr {
        Expr::Bool(value)
    }

    /// Adds two expressions.
    pub fn add(self, rhs: Expr) -> Expr {
        Expr::Add(Box::new(self), Box::new(rhs))
    }

    /// Subtracts `rhs` from `self`.
    pub fn sub(self, rhs: Expr) -> Expr {
        Expr::Sub(Box::new(self), Box::new(rhs))
    }

    /// Multiplies two expressions.
    pub fn mul(self, rhs: Expr) -> Expr {
        Expr::Mul(Box::new(self), Box::new(rhs))
    }

    /// Divides `self` by `rhs`.
    pub fn div(self, rhs: Expr) -> Expr {
        Expr::Div(Box::new(self), Box::new(rhs))
    }

    /// Negates the expression.
    pub fn neg(self) -> Expr {
        Expr::Neg(Box::new(self))
    }

    /// Selects between two branches.
    pub fn select(cond: Expr, yes: Expr, no: Expr) -> Expr {
        Expr::Select(Box::new(cond), Box::new(yes), Box::new(no))
    }
}
