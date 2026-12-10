//! Typed expression programs: the small, pure language content uses to compute
//! electrical parameters, symbol labels and variant predicates.
//!
//! An expression is compiled to an [`Function`], a flat sequence of [`Inst`]
//! instructions evaluated on an explicit stack, so evaluation never recurses and
//! a malformed content pack cannot overflow the call stack. Instructions push
//! [`Value`]s, read the values of formal arguments from the [`EvalScope`] passed
//! in, and apply pure operators or built-in functions. An [`FunctionType`]
//! declares the formal arguments and the result types of one program; the owner
//! of the program (an element definition, a line definition or a symbol) decides
//! which actual value feeds each formal argument through [`ParamSource`].
//!
//! Contract:
//! * evaluation has no side effects and reads nothing but the [`EvalScope`]; the
//!   result storage is supplied by the caller, so a numeric expression does not
//!   allocate result storage;
//! * types are checked statically by [`Function::validate`]; evaluation still
//!   reports [`EvalError::TypeMismatch`] instead of guessing a conversion;
//! * a program leaves exactly one value per declared output on the stack, in
//!   declaration order;
//! * the same program evaluated against the same values yields the same result on
//!   every platform; instructions that cannot promise this are documented as
//!   platform-dependent.

use std::fmt;

use ccineud_util::io::{Decode, Encode};

/// Static type of a value, a parameter declaration or an expression result.
///
/// Numeric types are not implicitly interchangeable in declarations: an `I32`
/// parameter only accepts an `I32` default. [`Type::accepts`] is the one place
/// that defines the widening rules used by validation and by edits.
///
/// Arithmetic does not widen implicitly either: [`Inst::Add`] and its siblings
/// require both operands to have the same numeric type. A program that needs a
/// different result type uses [`Inst::Convert`].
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
    /// Dense real matrix, row-major, with a static shape.
    Matrix {
        /// Row count.
        rows: u16,
        /// Column count.
        cols: u16,
    },
}

impl Type {
    /// Whether a value is representable as this type.
    ///
    /// Widening is one-way: an `I32` or `U32` value fits an `F64` parameter, but
    /// never the reverse. `Bool` and `Text` accept only their own variant, and a
    /// matrix is accepted only when both its shape and its payload length match.
    pub fn accepts(self, value: &Value) -> bool {
        match (self, value) {
            (Type::F64, Value::F64(_) | Value::I32(_) | Value::U32(_)) => true,
            (Type::I32, Value::I32(_)) => true,
            (Type::U32, Value::U32(_)) => true,
            (Type::Bool, Value::Bool(_)) => true,
            (Type::Text, Value::Text(_)) => true,
            (
                Type::Matrix { rows, cols },
                Value::Matrix {
                    rows: value_rows,
                    cols: value_cols,
                    data,
                },
            ) => {
                rows == *value_rows
                    && cols == *value_cols
                    && data.len() == usize::from(rows) * usize::from(cols)
            }
            _ => false,
        }
    }

    /// Whether the type is one of the scalar numeric types.
    pub fn is_numeric(self) -> bool {
        matches!(self, Type::F64 | Type::I32 | Type::U32)
    }

    /// Whether the type is one of the scalar types accepted by
    /// [`Inst::Convert`].
    pub fn is_scalar(self) -> bool {
        matches!(self, Type::F64 | Type::I32 | Type::U32 | Type::Bool)
    }
}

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
    /// Static type of the value.
    pub fn ty(&self) -> Type {
        match self {
            Value::F64(_) => Type::F64,
            Value::I32(_) => Type::I32,
            Value::U32(_) => Type::U32,
            Value::Bool(_) => Type::Bool,
            Value::Text(_) => Type::Text,
            Value::Matrix { rows, cols, .. } => Type::Matrix {
                rows: *rows,
                cols: *cols,
            },
        }
    }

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

/// One instruction of an [`Function`].
///
/// The instruction set is flat: unary operators, binary operators and built-in
/// functions are not grouped behind an operand enum, every one of them is a
/// variant of this type. A compiler therefore emits one instruction per
/// operation, and evaluation is a single `match` over this type.
///
/// Instructions operate on an operand stack: the `Push*` variants append a
/// literal, [`Inst::Param`] appends the value of a formal argument, and every
/// remaining variant pops its operands and pushes its result. Operands are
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
    /// Push the current value of formal argument `index`.
    ///
    /// The index addresses [`FunctionType::formal_args`], never a definition's
    /// parameter list directly; [`FormalArg::source`] says where the owner gets
    /// the value from.
    Param(u32),

    /// Pop one value and push its arithmetic negation.
    ///
    /// Accepts `F64` and `I32`; integer overflow is an
    /// [`EvalError::Overflow`]. `U32` has no representable negation and is a
    /// static type error.
    Neg,
    /// Pop one boolean and push its logical negation.
    Not,

    /// Pop two values of the same numeric type and push their sum.
    ///
    /// This is a type-dispatching operation: `F64 + F64` yields `F64`,
    /// `I32 + I32` yields `I32` and `U32 + U32` yields `U32`. Mixed numeric
    /// types are a static type error. Integer overflow is an
    /// [`EvalError::Overflow`].
    Add,
    /// Pop two values of the same numeric type and push `a - b`.
    ///
    /// Dispatching and overflow rules are the same as [`Inst::Add`]; unsigned
    /// underflow is an [`EvalError::Overflow`].
    Sub,
    /// Pop two values of the same numeric type and push their product.
    ///
    /// Dispatching and overflow rules are the same as [`Inst::Add`].
    Mul,
    /// Pop two values of the same numeric type and push `a / b`.
    ///
    /// Floating-point division follows IEEE arithmetic; integer division
    /// truncates towards zero and division by zero is an
    /// [`EvalError::DivisionByZero`]. `I32::MIN / -1` is an
    /// [`EvalError::Overflow`].
    Div,
    /// Pop two `F64` values and push `a < b`.
    Less,
    /// Pop two `F64` values and push `a <= b`.
    LessEqual,
    /// Pop two `F64` values and push `a > b`.
    Greater,
    /// Pop two `F64` values and push `a >= b`.
    GreaterEqual,
    /// Pop two `F64` values and push whether they are equal.
    Equal,
    /// Pop two `F64` values and push whether they differ.
    NotEqual,
    /// Pop two booleans and push whether both are true.
    And,
    /// Pop two booleans and push whether either is true.
    Or,

    /// Pop one `F64` value and push its absolute value.
    Abs,
    /// Pop one `F64` value and push its square root; a negative input is an
    /// [`EvalError::Domain`].
    Sqrt,
    /// Pop `argc` `F64` values and push the smallest; `argc` is at least one.
    Min {
        /// Number of operands to pop.
        argc: u8,
    },
    /// Pop `argc` `F64` values and push the largest; `argc` is at least one.
    Max {
        /// Number of operands to pop.
        argc: u8,
    },
    /// Pop two `F64` values and push `a^b`.
    ///
    /// The last bit may follow the platform's floating-point library; do not use
    /// it where bit-identical persisted values are required.
    Pow,
    /// Pop one `F64` value and push its sine in radians.
    ///
    /// The last bit may follow the platform's floating-point library.
    Sin,
    /// Pop one `F64` value and push its cosine in radians.
    ///
    /// The last bit may follow the platform's floating-point library.
    Cos,
    /// Pop two `F64` values, `y` then `x`, and push the arc tangent of `y/x` in
    /// radians.
    ///
    /// The last bit may follow the platform's floating-point library.
    Atan2,
    /// Pop one `F64` value and push it rounded towards negative infinity.
    Floor,
    /// Pop one `F64` value and push it rounded towards positive infinity.
    Ceil,
    /// Pop three `F64` values, `x`, `min` and `max`, and push `x` clamped into
    /// `[min, max]`; `min > max` is an [`EvalError::Domain`].
    Clamp,
    /// Pop one `F64` value and push its sign as `-1`, `0` or `1`.
    Sign,

    /// Pop `rows * cols` `F64` values and push a matrix.
    ///
    /// The values are taken from the stack in row-major order: the last pushed
    /// value becomes the bottom-right entry. Both dimensions must be positive.
    BuildMatrix {
        /// Row count.
        rows: u16,
        /// Column count.
        cols: u16,
    },
    /// Pop one matrix and one `F64` scalar and push the matrix scaled by it.
    ///
    /// The scalar is on top of the stack, the matrix below it.
    MatScale,

    /// Pop one scalar and push it converted to the target type.
    ///
    /// Only the types for which [`Type::is_scalar`] is true are valid targets.
    /// Numeric conversions truncate towards zero; a value outside the target
    /// range or a non-finite value is an [`EvalError::Range`]. Conversion to
    /// `Bool` is true for any non-zero value.
    Convert {
        /// Target type; must be a scalar type.
        to: Type,
    },
    /// Pop the false value, the true value and the condition, then push the
    /// selected branch.
    ///
    /// The false value is on top of the stack, the condition is deepest. The
    /// condition is a `Bool` and both branches must have the same type. Both
    /// branches are evaluated before the selection, so a domain error in the
    /// not-taken branch is still reported.
    Select,
}

impl Inst {
    /// Stable mnemonic used by diagnostics.
    pub fn mnemonic(&self) -> &'static str {
        match self {
            Inst::PushF64(_) => "push.f64",
            Inst::PushI32(_) => "push.i32",
            Inst::PushU32(_) => "push.u32",
            Inst::PushBool(_) => "push.bool",
            Inst::PushText(_) => "push.text",
            Inst::Param(_) => "param",
            Inst::Neg => "neg",
            Inst::Not => "not",
            Inst::Add => "add",
            Inst::Sub => "sub",
            Inst::Mul => "mul",
            Inst::Div => "div",
            Inst::Less => "less",
            Inst::LessEqual => "less-equal",
            Inst::Greater => "greater",
            Inst::GreaterEqual => "greater-equal",
            Inst::Equal => "equal",
            Inst::NotEqual => "not-equal",
            Inst::And => "and",
            Inst::Or => "or",
            Inst::Abs => "abs",
            Inst::Sqrt => "sqrt",
            Inst::Min { .. } => "min",
            Inst::Max { .. } => "max",
            Inst::Pow => "pow",
            Inst::Sin => "sin",
            Inst::Cos => "cos",
            Inst::Atan2 => "atan2",
            Inst::Floor => "floor",
            Inst::Ceil => "ceil",
            Inst::Clamp => "clamp",
            Inst::Sign => "sign",
            Inst::BuildMatrix { .. } => "build.matrix",
            Inst::MatScale => "mat.scale",
            Inst::Convert { .. } => "convert",
            Inst::Select => "select",
        }
    }
}

/// One formal argument of an [`Function`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormalArg {
    /// Type of the value passed for this argument.
    pub typ: Type,
    /// Where the owner of the program gets the value from.
    pub source: ParamSource,
}

/// Where the owner of an [`Function`] gets the value of a formal argument.
///
/// The source is interpreted by the definition that owns the program; the
/// expression itself only sees a positional argument. A symbol is validated
/// against every element definition that references it, so all of them must
/// expose a compatible source layout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParamSource {
    /// Index into the owning definition's parameter list.
    Param(u32),
    /// Line length in metres, derived from the route geometry; only line
    /// definitions may use it, and it is never writable.
    LineLength,
    /// Index into the owning definition's declared outputs; see
    /// [`crate::registry::output::OutputDef`]. Output expressions themselves do
    /// not use this source, so the output list cannot form a cycle.
    Output(u32),
}

/// The type of one [`Function`]: its formal arguments and its result types.
///
/// Invariants:
/// * `formal_args` is positional; [`Inst::Param`] indexes this list;
/// * `outputs` is not empty;
/// * a valid program leaves exactly `outputs.len()` values on the stack, in
///   declaration order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionType {
    /// Declared arguments, in [`Inst::Param`] index order.
    pub formal_args: Vec<FormalArg>,
    /// Result types, in stack result order.
    pub outputs: Vec<Type>,
}

/// One compiled expression program.
///
/// Invariants: a valid program leaves exactly one value per declared output on
/// the stack when it yields normally, in declaration order, and the stack never
/// underflows. [`Function::validate`] checks the stack balance, the result types,
/// every formal argument index and the shape of every matrix instruction; the
/// owner of the program checks [`ParamSource`] against its own declarations.
#[derive(Clone, Debug, PartialEq)]
pub struct Function {
    typ: FunctionType,
    insts: Box<[Inst]>,
}

impl Function {
    /// Builds a program from its signature and instructions.
    pub fn new(typ: FunctionType, instructions: Vec<Inst>) -> Function {
        Function {
            typ,
            insts: instructions.into_boxed_slice(),
        }
    }

    /// The signature of the program.
    pub fn typ(&self) -> &FunctionType {
        &self.typ
    }

    /// The instructions.
    pub fn as_slice(&self) -> &[Inst] {
        &self.insts
    }

    /// Checks that the instructions match the declared signature.
    ///
    /// This is the local check: it verifies the stack machine, the operand
    /// types, the formal argument indices and the output count/types. It does
    /// not resolve [`ParamSource`], because that requires the owning definition.
    pub fn validate(&self) -> Result<(), ExprError> {
        let _ = self;
        todo!("check the stack balance, operand types, formal argument indices and outputs")
    }

    /// Evaluates every output into `out`.
    ///
    /// `out.len()` must equal the number of declared outputs; each slot is
    /// overwritten in declaration order. The caller owns the buffer, so a
    /// steady-state evaluation does not allocate the result storage itself.
    /// Text and matrix results still allocate their payload.
    pub fn eval_into(&self, scope: &dyn EvalScope, out: &mut [Value]) -> Result<(), EvalError> {
        let _ = (scope, out);
        todo!("evaluate the instruction list on an explicit stack and fill the outputs")
    }

    /// Evaluates a single-output program and returns its result.
    ///
    /// A program with zero or several outputs is [`EvalError::OutputArity`];
    /// use [`Function::eval_into`] for the multi-output case.
    pub fn eval(&self, scope: &dyn EvalScope) -> Result<Value, EvalError> {
        let _ = scope;
        todo!("evaluate the instruction list and return its single output")
    }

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
}

/// Values an expression can read at evaluation time.
///
/// Implementations are cheap views built per evaluation; returning `None` means
/// the value is genuinely unavailable and becomes [`EvalError::MissingParam`].
/// `index` addresses [`FunctionType::formal_args`], not a definition's parameter
/// list; the caller maps [`FormalArg::source`] to the actual value.
pub trait EvalScope {
    /// Current value of formal argument `index`.
    fn param(&self, index: u32) -> Option<Value>;
}

/// Evaluation failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EvalError {
    /// A formal argument has no value in the scope.
    MissingParam(u32),
    /// The program has no single output, or the output buffer has the wrong
    /// length.
    OutputArity {
        /// Number of outputs the program declares.
        expected: u32,
        /// Number of outputs the caller supplied.
        found: u32,
    },
    /// Division by zero.
    DivisionByZero,
    /// Integer arithmetic overflowed its result type; carries the instruction's
    /// mnemonic.
    Overflow(&'static str),
    /// A numeric result was not finite; carries the instruction's mnemonic.
    NotFinite(&'static str),
    /// A conversion is outside the target type's range; carries the
    /// instruction's mnemonic.
    Range(&'static str),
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

/// Static validation failure of [`Function::validate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExprError {
    /// The program has no instructions or no declared outputs.
    Empty,
    /// An instruction popped more operands than the stack contained.
    StackUnderflow,
    /// The program leaves the wrong number of values on the stack.
    OutputCount {
        /// Number of outputs the signature declares.
        expected: u32,
        /// Number of values actually left on the stack.
        found: u32,
    },
    /// An [`Inst::Param`] index is not declared by the signature.
    BadParamIndex {
        /// Index the instruction reads.
        index: u32,
        /// Number of formal arguments the signature declares.
        argc: u32,
    },
    /// An instruction has the wrong number of operands; carries its mnemonic.
    Arity {
        /// Instruction mnemonic.
        op: &'static str,
        /// Operand count the instruction requires.
        expected: u32,
        /// Operand count actually available.
        found: u32,
    },
    /// An operator or function is applied to the wrong type.
    TypeMismatch {
        /// Type the instruction requires.
        expected: Type,
        /// Type it actually receives.
        found: Type,
    },
    /// One result type does not match the signature.
    OutputMismatch {
        /// Output index.
        index: u32,
        /// Type declared by the signature.
        expected: Type,
        /// Type produced by the program.
        found: Type,
    },
    /// A matrix instruction declares an invalid shape.
    BadMatrixShape {
        /// Declared row count.
        rows: u16,
        /// Declared column count.
        cols: u16,
    },
}

impl fmt::Display for EvalError {
    /// Human-readable description for diagnostics.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EvalError::MissingParam(index) => {
                write!(f, "missing value for formal argument {index}")
            }
            EvalError::OutputArity { expected, found } => {
                write!(f, "expected {expected} outputs, found {found}")
            }
            EvalError::DivisionByZero => f.write_str("division by zero"),
            EvalError::Overflow(op) => write!(f, "overflow in {op}"),
            EvalError::NotFinite(op) => write!(f, "non-finite result in {op}"),
            EvalError::Range(op) => write!(f, "value out of range in {op}"),
            EvalError::Domain(op) => write!(f, "domain error in {op}"),
            EvalError::TypeMismatch { expected, found } => {
                write!(f, "expected {expected:?}, found {found:?}")
            }
            EvalError::StackUnderflow => f.write_str("operand stack underflow"),
        }
    }
}

impl fmt::Display for ExprError {
    /// Human-readable description for content diagnostics.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExprError::Empty => f.write_str("empty expression"),
            ExprError::StackUnderflow => f.write_str("operand stack underflow"),
            ExprError::OutputCount { expected, found } => {
                write!(f, "expected {expected} outputs, found {found}")
            }
            ExprError::BadParamIndex { index, argc } => {
                write!(f, "formal argument {index} out of range (have {argc})")
            }
            ExprError::Arity {
                op,
                expected,
                found,
            } => {
                write!(f, "{op} expects {expected} operands, found {found}")
            }
            ExprError::TypeMismatch { expected, found } => {
                write!(f, "expected {expected:?}, found {found:?}")
            }
            ExprError::OutputMismatch {
                index,
                expected,
                found,
            } => write!(f, "output {index} should be {expected:?}, found {found:?}"),
            ExprError::BadMatrixShape { rows, cols } => {
                write!(f, "invalid matrix shape {rows}x{cols}")
            }
        }
    }
}

impl Encode for Type {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let _ = (self, sink);
        todo!("write the type tag and, for a matrix, its shape")
    }
}

impl Decode for Type {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let _ = source;
        todo!("read the type tag and reject unknown tags")
    }
}

impl Encode for ParamSource {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let _ = (self, sink);
        todo!("write the source tag and its index")
    }
}

impl Decode for ParamSource {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let _ = source;
        todo!("read the source tag and its index, rejecting unknown tags")
    }
}

impl Encode for FormalArg {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.typ.encode(sink)?;
        self.source.encode(sink)
    }
}

impl Decode for FormalArg {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(FormalArg {
            typ: Type::decode(source)?,
            source: ParamSource::decode(source)?,
        })
    }
}

impl Encode for FunctionType {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.formal_args.encode(sink)?;
        self.outputs.encode(sink)
    }
}

impl Decode for FunctionType {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(FunctionType {
            formal_args: <Vec<FormalArg>>::decode(source)?,
            outputs: <Vec<Type>>::decode(source)?,
        })
    }
}

impl Encode for Value {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let _ = (self, sink);
        todo!("write the value tag and payload in declaration order")
    }
}

impl Decode for Value {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let _ = source;
        todo!("read the value tag and payload, rejecting unknown tags")
    }
}

impl Encode for Inst {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let _ = (self, sink);
        todo!("write the instruction tag and operands")
    }
}

impl Decode for Inst {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let _ = source;
        todo!("read the instruction tag and operands, rejecting unknown tags")
    }
}

impl Encode for Function {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let _ = (self, sink);
        todo!("write the signature, then the instructions")
    }
}

impl Decode for Function {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let _ = source;
        todo!("read the signature and instructions, then validate the program")
    }
}
