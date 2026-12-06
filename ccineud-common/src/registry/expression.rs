//! SCAFFOLDING ITEM
//!
//! Expressions: the small, pure, total-by-construction language that content
//! uses to describe electrical parameters, state values, symbol variant
//! selectors, map tile rules, placement predicates and alarm conditions.
//!
//! An expression is a tree of literals, name lookups and pure operators. It has
//! no side effects, no allocation at evaluation time and no access to anything
//! but the [`EvalScope`] passed in. Names are resolved at validation time
//! against the declaring definition, so evaluation can only fail on a missing
//! runtime value (which is a diagnostic, never a crash).
//!
//! Evaluation must run on an explicit stack, not by recursion: expressions come
//! from content and are arbitrarily deep, and a malformed content pack must
//! produce a diagnostic instead of a stack overflow.

use std::fmt;

use crate::registry::rule::MetricDef;
use crate::registry::L10nKey;
use crate::registry::RegistryKey;

/// SCAFFOLDING ITEM
///
/// A stable name inside an expression namespace: a parameter key, a state
/// variable key or a dimension key. The namespace is decided by the expression
/// node, so one [`Symbol`] can name a parameter in one definition and a state in
/// another.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Symbol(Box<str>);

impl Symbol {
    /// SCAFFOLDING ITEM
    ///
    /// Interns a name.
    pub fn new(name: impl Into<Box<str>>) -> Symbol {
        Symbol(name.into())
    }

    /// SCAFFOLDING ITEM
    ///
    /// The name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Symbol {
    /// SCAFFOLDING ITEM
    ///
    /// Prints the bare name.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// SCAFFOLDING ITEM
///
/// Unary operator.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum UnaryOp {
    /// Arithmetic negation.
    Neg,
    /// Logical negation; anything equal to zero is false.
    Not,
}

/// SCAFFOLDING ITEM
///
/// Binary operator.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum BinaryOp {
    /// Addition.
    Add,
    /// Subtraction.
    Sub,
    /// Multiplication.
    Mul,
    /// Division; dividing by zero is an [`EvalError::DivisionByZero`].
    Div,
    /// `a < b`, yielding `1.0` or `0.0`.
    Less,
    /// `a <= b`.
    LessEqual,
    /// `a > b`.
    Greater,
    /// `a >= b`.
    GreaterEqual,
    /// `a == b` on the numeric reading.
    Equal,
    /// `a != b` on the numeric reading.
    NotEqual,
    /// Logical and; `1.0` when both operands are non-zero.
    And,
    /// Logical or.
    Or,
}

/// SCAFFOLDING ITEM
///
/// Named pure function.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Func {
    /// Absolute value; one argument.
    Abs,
    /// Square root; one argument, negative input is a domain error.
    Sqrt,
    /// Smallest argument; at least one.
    Min,
    /// Largest argument; at least one.
    Max,
    /// `a^b`; two arguments.
    Pow,
    /// Sine, radians.
    Sin,
    /// Cosine, radians.
    Cos,
    /// Arc tangent of `y/x` in radians; two arguments.
    Atan2,
    /// Round towards negative infinity.
    Floor,
    /// Round towards positive infinity.
    Ceil,
    /// Clamp `x` into `[min, max]`; three arguments.
    Clamp,
    /// Sign, yielding `-1`, `0` or `1`.
    Sign,
}

impl Func {
    /// SCAFFOLDING ITEM
    ///
    /// Accepted argument count of the function.
    pub fn arity(self) -> (usize, usize) {
        match self {
            Func::Abs
            | Func::Sqrt
            | Func::Sin
            | Func::Cos
            | Func::Floor
            | Func::Ceil
            | Func::Sign => (1, 1),
            Func::Pow | Func::Atan2 => (2, 2),
            Func::Clamp => (3, 3),
            Func::Min | Func::Max => (1, usize::MAX),
        }
    }
}

/// SCAFFOLDING ITEM
///
/// One expression node.
#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    /// Literal.
    Const(f64),
    /// Value of one parameter of the enclosing definition.
    Param(Symbol),
    /// Value of one state variable of the enclosing object.
    State(Symbol),
    /// Value of one dimension of the enclosing definition.
    Dim(Symbol),
    /// Value of one registry metric.
    Metric(RegistryKey<MetricDef>),
    /// Unary application.
    Unary {
        /// Operator.
        op: UnaryOp,
        /// Operand.
        operand: Box<Expr>,
    },
    /// Binary application.
    Binary {
        /// Operator.
        op: BinaryOp,
        /// Left operand.
        lhs: Box<Expr>,
        /// Right operand.
        rhs: Box<Expr>,
    },
    /// Function application.
    Call {
        /// Function.
        func: Func,
        /// Arguments.
        args: Vec<Expr>,
    },
    /// Ternary choice; `cond` is true when non-zero.
    Cond {
        /// Condition.
        cond: Box<Expr>,
        /// Result when the condition is true.
        then_expr: Box<Expr>,
        /// Result otherwise.
        else_expr: Box<Expr>,
    },
}

impl Expr {
    /// SCAFFOLDING ITEM
    ///
    /// Evaluates the expression against a scope.
    ///
    /// Iterative (explicit stack) so that deep content expressions cannot
    /// overflow the call stack. Numeric semantics: IEEE `f64`, no short-circuit
    /// exceptions, `0/0` and `x/0` are [`EvalError::DivisionByZero`].
    pub fn eval(&self, scope: &dyn EvalScope) -> Result<f64, EvalError> {
        let _ = scope;
        todo!("evaluate on an explicit stack")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Truth value: non-zero means true.
    pub fn eval_bool(&self, scope: &dyn EvalScope) -> Result<bool, EvalError> {
        Ok(self.eval(scope)? != 0.0)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Constant folding: `Some` when the expression is a literal or a tree of
    /// literals that folds without error.
    pub fn const_value(&self) -> Option<f64> {
        todo!()
    }

    /// SCAFFOLDING ITEM
    ///
    /// Validates every name against the declaring definition's schema, so that
    /// evaluation cannot fail with [`EvalError::Unbound`] for well-formed
    /// runtime state.
    pub fn validate(&self, schema: &ExprSchema) -> Result<(), ExprError> {
        let _ = schema;
        todo!("walk the tree and check names and arities")
    }
}

/// SCAFFOLDING ITEM
///
/// What an expression may reference, as declared by its enclosing definition.
///
/// The schema is built from the definition at validation time and then thrown
/// away; expressions themselves only store names and metric keys.
#[derive(Clone, Debug, Default)]
pub struct ExprSchema {
    /// Declared parameter keys.
    pub params: Vec<Symbol>,
    /// Declared state variable keys.
    pub states: Vec<Symbol>,
    /// Declared dimension keys.
    pub dims: Vec<Symbol>,
    /// Metrics the expression may read.
    pub metrics: Vec<RegistryKey<MetricDef>>,
}

/// SCAFFOLDING ITEM
///
/// Runtime values an expression can read.
///
/// Implementations must be cheap and immutable; a rule evaluator may build a
/// fresh view per object per step. Returning `None` means the value is genuinely
/// unavailable (for example a metric of a skipped block) and becomes
/// [`EvalError::Unbound`].
pub trait EvalScope {
    /// Value of a declared parameter.
    fn param(&self, key: &Symbol) -> Option<f64>;

    /// Current value of a declared state variable.
    fn state(&self, key: &Symbol) -> Option<f64>;

    /// Value of a declared dimension.
    fn dim(&self, key: &Symbol) -> Option<f64>;

    /// Current value of a registry metric.
    fn metric(&self, metric: RegistryKey<MetricDef>) -> Option<f64>;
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
    /// A function received an input outside its domain (for example `sqrt(-1)`).
    Domain(Func),
    /// A name is not declared by the enclosing definition.
    UnknownSymbol(Symbol),
    /// A function received the wrong argument count.
    Arity(Func),
}

impl fmt::Display for EvalError {
    /// SCAFFOLDING ITEM
    ///
    /// Human-readable description for diagnostics.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EvalError::Unbound(name) => write!(f, "unbound symbol `{name}`"),
            EvalError::DivisionByZero => f.write_str("division by zero"),
            EvalError::Domain(func) => write!(f, "domain error in {func:?}"),
            EvalError::UnknownSymbol(name) => write!(f, "unknown symbol `{name}`"),
            EvalError::Arity(func) => write!(f, "wrong argument count for {func:?}"),
        }
    }
}

/// SCAFFOLDING ITEM
///
/// Validation failure of [`Expr::validate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExprError {
    /// The expression references a name its definition does not declare.
    UnknownSymbol(Symbol),
    /// The expression references a metric its definition may not read.
    UnknownMetric(RegistryKey<MetricDef>),
    /// A function call has the wrong number of arguments.
    Arity(Func),
    /// A localization key referenced by a symbol text is missing.
    MissingL10n(RegistryKey<L10nKey>),
}
