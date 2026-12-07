//! SCAFFOLDING ITEM
//!
//! Typed expression programs: the small, pure language content uses to compute
//! electrical parameters, symbol text and variant predicates, terrain rules and
//! scene values.
//!
//! An expression is compiled to an [`InstList`], a flat sequence of [`Inst`]
//! instructions evaluated on an explicit stack, so evaluation never recurses and
//! a malformed content pack cannot overflow the call stack. Instructions push
//! [`Value`]s, read names from the [`EvalScope`] passed in, and apply pure
//! operators or built-in functions. Names are resolved against an [`ExprSchema`]
//! at validation time; a well-formed program can only fail at run time on a
//! missing runtime value.
//!
//! Contract:
//! * evaluation has no side effects, allocates nothing after construction and
//!   reads nothing but the [`EvalScope`];
//! * types are checked statically by [`InstList::validate`]; evaluation still
//!   reports [`EvalError::TypeMismatch`] instead of guessing a conversion;
//! * the same program evaluated against the same values yields the same result on
//!   every platform.

use std::fmt;

/// SCAFFOLDING ITEM
///
/// A stable name in one expression namespace: a parameter key, a state variable
/// key or a dimension key. The namespace is decided by the instruction that reads
/// it, so one [`Symbol`] can name a parameter in one definition and a dimension
/// in another.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Symbol {
    Static(&'static str),
    Dynamic(Box<str>),
}

impl Symbol {
    /// SCAFFOLDING ITEM
    ///
    /// Interns a name.
    pub fn from_box(name: impl Into<Box<str>>) -> Symbol {
        Symbol::Dynamic(name.into())
    }

    /// SCAFFOLDING ITEM
    ///
    /// The bare name.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Static(s) => s,
            Self::Dynamic(b) => &b,
        }
    }
}

impl fmt::Display for Symbol {
    /// SCAFFOLDING ITEM
    ///
    /// Prints the bare name.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// SCAFFOLDING ITEM
///
/// Static type of a value, a parameter declaration or an expression result.
///
/// Numeric types are not implicitly interchangeable in declarations: an `I32`
/// parameter only accepts an `I32` default. [`Type::accepts`] is the one place
/// that defines the widening rules used by validation and by edits.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Type {
    /// Double-precision real.
    F64,
    /// Signed 32-bit integer.
    I32,
    /// Unsigned 32-bit integer.
    U32,
    /// Boolean.
    Bool,
    /// Text, used by labels and names.
    Text,
    /// Dense real matrix, row-major.
    Matrix,
}

impl Type {
    /// SCAFFOLDING ITEM
    ///
    /// Whether a value is representable as this type.
    ///
    /// Widening is one-way: an `I32` or `U32` value fits an `F64` parameter, but
    /// never the reverse. `Bool` and `Text` accept only their own variant, and a
    /// matrix is accepted as a whole; the shape is checked by parameter
    /// validation, not here.
    pub fn accepts(self, value: &Value) -> bool {
        matches!(
            (self, value),
            (Type::F64, Value::F64(_) | Value::I32(_) | Value::U32(_))
                | (Type::I32, Value::I32(_))
                | (Type::U32, Value::U32(_))
                | (Type::Bool, Value::Bool(_))
                | (Type::Text, Value::Text(_))
                | (Type::Matrix, Value::Matrix { .. })
        )
    }

    /// SCAFFOLDING ITEM
    ///
    /// Whether the type is one of the scalar numeric types.
    pub fn is_numeric(self) -> bool {
        matches!(self, Type::F64 | Type::I32 | Type::U32)
    }
}

/// SCAFFOLDING ITEM
///
/// One runtime value an expression can produce or read.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// Double-precision real.
    F64(f64),
    /// Signed 32-bit integer.
    I32(i32),
    /// Unsigned 32-bit integer.
    U32(u32),
    /// Boolean.
    Bool(bool),
    /// Text.
    Text(Box<str>),
    /// Dense real matrix in row-major order; `data.len() == rows * cols`.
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
    /// Static type of the value.
    pub fn ty(&self) -> Type {
        match self {
            Value::F64(_) => Type::F64,
            Value::I32(_) => Type::I32,
            Value::U32(_) => Type::U32,
            Value::Bool(_) => Type::Bool,
            Value::Text(_) => Type::Text,
            Value::Matrix { .. } => Type::Matrix,
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Numeric reading: integers widen to `f64`; booleans, text and matrices
    /// yield `None`.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::F64(value) => Some(*value),
            Value::I32(value) => Some(f64::from(*value)),
            Value::U32(value) => Some(f64::from(*value)),
            Value::Bool(_) | Value::Text(_) | Value::Matrix { .. } => None,
        }
    }
}

/// SCAFFOLDING ITEM
///
/// One instruction of an [`InstList`].
///
/// The instruction set is flat: unary operators, binary operators and built-in
/// functions are not grouped behind an operand enum, every one of them is a
/// variant of this type. A compiler therefore emits one instruction per
/// operation, and evaluation is a single `match` over this type.
///
/// Instructions operate on an operand stack: the `Push*` variants append a
/// literal, the three load variants append the named value from the scope, and
/// every remaining variant pops its operands and pushes its result. Operands are
/// popped in reverse source order, so with `a` and `b` pushed in that order the
/// top of the stack is `b`.
#[derive(Clone, Debug, PartialEq)]
pub enum Inst {
    /// Push a real literal.
    PushF64(f64),
    /// Push a signed integer literal.
    PushI32(i32),
    /// Push an unsigned integer literal.
    PushU32(u32),
    /// Push a boolean literal.
    PushBool(bool),
    /// Push a text literal.
    PushText(Box<str>),
    /// Push the current value of a declared parameter.
    Param(Symbol),
    /// Push the current value of a declared state variable.
    State(Symbol),
    /// Push the current value of a declared dimension.
    Dim(Symbol),

    /// Pop one value and push its arithmetic negation.
    Neg,
    /// Pop one value and push its logical negation: zero becomes true, anything
    /// else becomes false.
    Not,

    /// Pop two values and push their sum.
    Add,
    /// Pop two values and push `a - b`.
    Sub,
    /// Pop two values and push their product.
    Mul,
    /// Pop two values and push `a / b`; dividing by zero is an
    /// [`EvalError::DivisionByZero`].
    Div,
    /// Pop two values and push `a < b`.
    Less,
    /// Pop two values and push `a <= b`.
    LessEqual,
    /// Pop two values and push `a > b`.
    Greater,
    /// Pop two values and push `a >= b`.
    GreaterEqual,
    /// Pop two values and push whether their numeric readings are equal.
    Equal,
    /// Pop two values and push whether their numeric readings differ.
    NotEqual,
    /// Pop two values and push whether both are non-zero.
    And,
    /// Pop two values and push whether either is non-zero.
    Or,

    /// Pop one value and push its absolute value.
    Abs,
    /// Pop one value and push its square root; a negative input is an
    /// [`EvalError::Domain`].
    Sqrt,
    /// Pop `argc` values and push the smallest; `argc` is at least one.
    Min {
        /// Number of operands to pop.
        argc: u8,
    },
    /// Pop `argc` values and push the largest; `argc` is at least one.
    Max {
        /// Number of operands to pop.
        argc: u8,
    },
    /// Pop two values and push `a^b`.
    Pow,
    /// Pop one value and push its sine in radians.
    Sin,
    /// Pop one value and push its cosine in radians.
    Cos,
    /// Pop two values, `y` then `x`, and push the arc tangent of `y/x` in
    /// radians.
    Atan2,
    /// Pop one value and push it rounded towards negative infinity.
    Floor,
    /// Pop one value and push it rounded towards positive infinity.
    Ceil,
    /// Pop three values, `x`, `min` and `max`, and push `x` clamped into
    /// `[min, max]`.
    Clamp,
    /// Pop one value and push its sign as `-1`, `0` or `1`.
    Sign,
}

/// SCAFFOLDING ITEM
///
/// One compiled expression program.
///
/// Invariants: a valid program leaves exactly one value on the stack when it
/// yields normally, and the stack never underflows. [`InstList::validate`] checks
/// the stack balance, the result type and every name against an [`ExprSchema`];
/// an empty program is a content error.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InstList(Box<[Inst]>);

impl InstList {
    /// SCAFFOLDING ITEM
    ///
    /// Builds a program from its instructions.
    pub fn new(instructions: Vec<Inst>) -> InstList {
        InstList(instructions.into_boxed_slice())
    }

    /// SCAFFOLDING ITEM
    ///
    /// The instructions.
    pub fn as_slice(&self) -> &[Inst] {
        &self.0
    }

    /// SCAFFOLDING ITEM
    ///
    /// Evaluates the program on an explicit operand stack.
    ///
    /// A name that the scope cannot resolve is [`EvalError::Unbound`]; a stack
    /// underflow, a division by zero and a type mismatch are reported instead of
    /// panicking.
    pub fn eval(&self, scope: &dyn EvalScope) -> Result<Value, EvalError> {
        let _ = scope;
        todo!("evaluate the instruction list on an explicit stack")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Evaluates the program and requires a numeric result.
    pub fn eval_f64(&self, scope: &dyn EvalScope) -> Result<f64, EvalError> {
        let value = self.eval(scope)?;
        match value {
            Value::F64(value) => Ok(value),
            Value::I32(value) => Ok(f64::from(value)),
            Value::U32(value) => Ok(f64::from(value)),
            other => Err(EvalError::TypeMismatch {
                expected: Type::F64,
                found: other.ty(),
            }),
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Evaluates the program and requires a boolean result; a numeric result is
    /// true when non-zero.
    pub fn eval_bool(&self, scope: &dyn EvalScope) -> Result<bool, EvalError> {
        let value = self.eval(scope)?;
        match value {
            Value::Bool(value) => Ok(value),
            Value::F64(value) => Ok(value != 0.0),
            Value::I32(value) => Ok(value != 0),
            Value::U32(value) => Ok(value != 0),
            other => Err(EvalError::TypeMismatch {
                expected: Type::Bool,
                found: other.ty(),
            }),
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Statically type-checks the program against the declared names and returns
    /// the type of its result.
    pub fn validate(&self, schema: &ExprSchema) -> Result<Type, ExprError> {
        let _ = schema;
        todo!("simulate stack types; check names, operators and arities")
    }
}

/// SCAFFOLDING ITEM
///
/// Values an expression can read at evaluation time.
///
/// Implementations are cheap views built per evaluation; returning `None` means
/// the value is genuinely unavailable and becomes [`EvalError::Unbound`].
pub trait EvalScope {
    /// Current value of a declared parameter.
    fn param(&self, key: &Symbol) -> Option<Value>;

    /// Current value of a declared state variable.
    fn state(&self, key: &Symbol) -> Option<Value>;

    /// Current value of a declared dimension.
    fn dim(&self, key: &Symbol) -> Option<Value>;
}

/// SCAFFOLDING ITEM
///
/// Names an expression may reference, as declared by its enclosing definition.
///
/// The schema is built from a definition at validation time and then discarded;
/// instructions themselves only store names.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExprSchema {
    /// Declared parameters and their types.
    pub params: Vec<(Symbol, Type)>,
    /// Declared state variables and their types.
    pub states: Vec<(Symbol, Type)>,
    /// Declared dimensions and their types.
    pub dims: Vec<(Symbol, Type)>,
}

impl ExprSchema {
    /// SCAFFOLDING ITEM
    ///
    /// Type of a declared parameter.
    pub fn param(&self, key: &Symbol) -> Option<Type> {
        Self::lookup(&self.params, key)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Type of a declared state variable.
    pub fn state(&self, key: &Symbol) -> Option<Type> {
        Self::lookup(&self.states, key)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Type of a declared dimension.
    pub fn dim(&self, key: &Symbol) -> Option<Type> {
        Self::lookup(&self.dims, key)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Linear lookup shared by the three namespaces; schemas are small.
    fn lookup(entries: &[(Symbol, Type)], key: &Symbol) -> Option<Type> {
        entries
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, typ)| *typ)
    }
}

/// SCAFFOLDING ITEM
///
/// Evaluation failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EvalError {
    /// A name has no value in the scope.
    Unbound(Symbol),
    /// Division by zero.
    DivisionByZero,
    /// An instruction received an input outside its domain, for example `Sqrt`
    /// of a negative number; carries the instruction's mnemonic.
    Domain(&'static str),
    /// An instruction received a value of the wrong type.
    TypeMismatch {
        /// Type the instruction requires.
        expected: Type,
        /// Type it actually received.
        found: Type,
    },
    /// An instruction popped more operands than the stack contained.
    StackUnderflow,
}

impl fmt::Display for EvalError {
    /// SCAFFOLDING ITEM
    ///
    /// Human-readable description for diagnostics.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EvalError::Unbound(name) => write!(f, "unbound symbol `{name}`"),
            EvalError::DivisionByZero => f.write_str("division by zero"),
            EvalError::Domain(op) => write!(f, "domain error in {op}"),
            EvalError::TypeMismatch { expected, found } => {
                write!(f, "expected {expected:?}, found {found:?}")
            }
            EvalError::StackUnderflow => f.write_str("operand stack underflow"),
        }
    }
}

/// SCAFFOLDING ITEM
///
/// Static validation failure of [`InstList::validate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExprError {
    /// The program references a name its definition does not declare.
    UnknownSymbol(Symbol),
    /// An instruction has the wrong number of operands; carries the
    /// instruction's mnemonic.
    Arity(&'static str),
    /// An operator or function is applied to the wrong type.
    TypeMismatch {
        /// Type the instruction requires.
        expected: Type,
        /// Type it actually receives.
        found: Type,
    },
}

impl fmt::Display for ExprError {
    /// SCAFFOLDING ITEM
    ///
    /// Human-readable description for content diagnostics.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExprError::UnknownSymbol(name) => write!(f, "unknown symbol `{name}`"),
            ExprError::Arity(op) => write!(f, "wrong operand count for {op}"),
            ExprError::TypeMismatch { expected, found } => {
                write!(f, "expected {expected:?}, found {found:?}")
            }
        }
    }
}
