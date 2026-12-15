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

use ccineud_util::io::{Decode, Encode, Error as CodecError};

pub(crate) mod compile;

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
    /// Port group index of the owning element; only single-line symbol
    /// predicates may use it. The client supplies whether that port group is
    /// currently in an effective merge state.
    PortGroupMerged(u32),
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
        let outputs = &self.typ.outputs;
        if self.insts.is_empty() || outputs.is_empty() {
            return Err(ExprError::Empty);
        }

        let mut stack: Vec<Type> = Vec::with_capacity(self.insts.len());
        for inst in self.insts.iter() {
            match inst {
                Inst::PushF64(_) => stack.push(Type::F64),
                Inst::PushI32(_) => stack.push(Type::I32),
                Inst::PushU32(_) => stack.push(Type::U32),
                Inst::PushBool(_) => stack.push(Type::Bool),
                Inst::PushText(_) => stack.push(Type::Text),
                Inst::Param(index) => {
                    let argc = self.typ.formal_args.len() as u32;
                    let formal = self.typ.formal_args.get(*index as usize).ok_or(
                        ExprError::BadParamIndex {
                            index: *index,
                            argc,
                        },
                    )?;
                    stack.push(formal.typ);
                }
                Inst::Neg => {
                    let ty = pop_type(&mut stack)?;
                    if !matches!(ty, Type::F64 | Type::I32) {
                        return Err(ExprError::TypeMismatch {
                            expected: Type::F64,
                            found: ty,
                        });
                    }
                    stack.push(ty);
                }
                Inst::Not => {
                    expect_type(&mut stack, Type::Bool)?;
                    stack.push(Type::Bool);
                }
                Inst::Add | Inst::Sub | Inst::Mul | Inst::Div => {
                    let ty = pop_numeric_pair(&mut stack)?;
                    stack.push(ty);
                }
                Inst::Less
                | Inst::LessEqual
                | Inst::Greater
                | Inst::GreaterEqual
                | Inst::Equal
                | Inst::NotEqual => {
                    expect_type(&mut stack, Type::F64)?;
                    expect_type(&mut stack, Type::F64)?;
                    stack.push(Type::Bool);
                }
                Inst::And | Inst::Or => {
                    expect_type(&mut stack, Type::Bool)?;
                    expect_type(&mut stack, Type::Bool)?;
                    stack.push(Type::Bool);
                }
                Inst::Abs
                | Inst::Sqrt
                | Inst::Sin
                | Inst::Cos
                | Inst::Floor
                | Inst::Ceil
                | Inst::Sign => {
                    expect_type(&mut stack, Type::F64)?;
                    stack.push(Type::F64);
                }
                Inst::Pow | Inst::Atan2 => {
                    expect_type(&mut stack, Type::F64)?;
                    expect_type(&mut stack, Type::F64)?;
                    stack.push(Type::F64);
                }
                Inst::Clamp => {
                    expect_type(&mut stack, Type::F64)?;
                    expect_type(&mut stack, Type::F64)?;
                    expect_type(&mut stack, Type::F64)?;
                    stack.push(Type::F64);
                }
                Inst::Min { argc } | Inst::Max { argc } => {
                    if *argc == 0 {
                        return Err(ExprError::Arity {
                            op: inst.mnemonic(),
                            expected: 1,
                            found: 0,
                        });
                    }
                    for _ in 0..*argc {
                        expect_type(&mut stack, Type::F64)?;
                    }
                    stack.push(Type::F64);
                }
                Inst::BuildMatrix { rows, cols } => {
                    if *rows == 0 || *cols == 0 {
                        return Err(ExprError::BadMatrixShape {
                            rows: *rows,
                            cols: *cols,
                        });
                    }
                    let count = usize::from(*rows) * usize::from(*cols);
                    for _ in 0..count {
                        expect_type(&mut stack, Type::F64)?;
                    }
                    stack.push(Type::Matrix {
                        rows: *rows,
                        cols: *cols,
                    });
                }
                Inst::MatScale => {
                    expect_type(&mut stack, Type::F64)?;
                    let ty = pop_type(&mut stack)?;
                    if !matches!(ty, Type::Matrix { .. }) {
                        return Err(ExprError::TypeMismatch {
                            expected: Type::Matrix { rows: 0, cols: 0 },
                            found: ty,
                        });
                    }
                    stack.push(ty);
                }
                Inst::Convert { to } => {
                    let from = pop_type(&mut stack)?;
                    if !from.is_scalar() || !to.is_scalar() {
                        return Err(ExprError::TypeMismatch {
                            expected: *to,
                            found: from,
                        });
                    }
                    stack.push(*to);
                }
                Inst::Select => {
                    let false_ty = pop_type(&mut stack)?;
                    let true_ty = pop_type(&mut stack)?;
                    let condition = pop_type(&mut stack)?;
                    if condition != Type::Bool {
                        return Err(ExprError::TypeMismatch {
                            expected: Type::Bool,
                            found: condition,
                        });
                    }
                    if true_ty != false_ty {
                        return Err(ExprError::TypeMismatch {
                            expected: true_ty,
                            found: false_ty,
                        });
                    }
                    stack.push(true_ty);
                }
            }
        }

        if stack.len() != outputs.len() {
            return Err(ExprError::OutputCount {
                expected: outputs.len() as u32,
                found: stack.len() as u32,
            });
        }
        for (index, (expected, found)) in outputs.iter().zip(stack.iter()).enumerate() {
            if !type_accepts(*expected, *found) {
                return Err(ExprError::OutputMismatch {
                    index: index as u32,
                    expected: *expected,
                    found: *found,
                });
            }
        }
        Ok(())
    }

    /// Evaluates every output into `out`.
    ///
    /// `out.len()` must equal the number of declared outputs; each slot is
    /// overwritten in declaration order. The caller owns the buffer, so a
    /// steady-state evaluation does not allocate the result storage itself.
    /// Text and matrix results still allocate their payload.
    pub fn eval_into(&self, scope: &dyn EvalScope, out: &mut [Value]) -> Result<(), EvalError> {
        let outputs = &self.typ.outputs;
        if out.len() != outputs.len() {
            return Err(EvalError::OutputArity {
                expected: outputs.len() as u32,
                found: out.len() as u32,
            });
        }

        let mut stack: Vec<Value> = Vec::with_capacity(self.insts.len());
        for inst in self.insts.iter() {
            match inst {
                Inst::PushF64(value) => stack.push(Value::F64(*value)),
                Inst::PushI32(value) => stack.push(Value::I32(*value)),
                Inst::PushU32(value) => stack.push(Value::U32(*value)),
                Inst::PushBool(value) => stack.push(Value::Bool(*value)),
                Inst::PushText(value) => stack.push(Value::Text(value.clone())),
                Inst::Param(index) => {
                    let value = scope.param(*index).ok_or(EvalError::MissingParam(*index))?;
                    let value = match self.typ.formal_args.get(*index as usize) {
                        Some(formal) => {
                            if !formal.typ.accepts(&value) {
                                return Err(EvalError::TypeMismatch {
                                    expected: formal.typ,
                                    found: value.ty(),
                                });
                            }
                            if formal.typ == Type::F64 {
                                match value {
                                    Value::I32(value) => Value::F64(f64::from(value)),
                                    Value::U32(value) => Value::F64(f64::from(value)),
                                    value => value,
                                }
                            } else {
                                value
                            }
                        }
                        None => value,
                    };
                    stack.push(value);
                }
                Inst::Neg => {
                    let value = pop_value(&mut stack)?;
                    stack.push(match value {
                        Value::F64(value) => Value::F64(-value),
                        Value::I32(value) => {
                            Value::I32(value.checked_neg().ok_or(EvalError::Overflow("neg"))?)
                        }
                        other => {
                            return Err(EvalError::TypeMismatch {
                                expected: Type::F64,
                                found: other.ty(),
                            });
                        }
                    });
                }
                Inst::Not => {
                    let value = pop_value(&mut stack)?;
                    stack.push(Value::Bool(!bool_of(value)?));
                }
                Inst::Add => {
                    let pair = pop_numeric_values(&mut stack)?;
                    stack.push(match pair {
                        NumericPair::F64(a, b) => Value::F64(a + b),
                        NumericPair::I32(a, b) => {
                            Value::I32(a.checked_add(b).ok_or(EvalError::Overflow("add"))?)
                        }
                        NumericPair::U32(a, b) => {
                            Value::U32(a.checked_add(b).ok_or(EvalError::Overflow("add"))?)
                        }
                    });
                }
                Inst::Sub => {
                    let pair = pop_numeric_values(&mut stack)?;
                    stack.push(match pair {
                        NumericPair::F64(a, b) => Value::F64(a - b),
                        NumericPair::I32(a, b) => {
                            Value::I32(a.checked_sub(b).ok_or(EvalError::Overflow("sub"))?)
                        }
                        NumericPair::U32(a, b) => {
                            Value::U32(a.checked_sub(b).ok_or(EvalError::Overflow("sub"))?)
                        }
                    });
                }
                Inst::Mul => {
                    let pair = pop_numeric_values(&mut stack)?;
                    stack.push(match pair {
                        NumericPair::F64(a, b) => Value::F64(a * b),
                        NumericPair::I32(a, b) => {
                            Value::I32(a.checked_mul(b).ok_or(EvalError::Overflow("mul"))?)
                        }
                        NumericPair::U32(a, b) => {
                            Value::U32(a.checked_mul(b).ok_or(EvalError::Overflow("mul"))?)
                        }
                    });
                }
                Inst::Div => {
                    let pair = pop_numeric_values(&mut stack)?;
                    stack.push(match pair {
                        NumericPair::F64(a, b) => Value::F64(a / b),
                        NumericPair::I32(a, b) => {
                            if b == 0 {
                                return Err(EvalError::DivisionByZero);
                            }
                            Value::I32(a.checked_div(b).ok_or(EvalError::Overflow("div"))?)
                        }
                        NumericPair::U32(a, b) => {
                            if b == 0 {
                                return Err(EvalError::DivisionByZero);
                            }
                            Value::U32(a / b)
                        }
                    });
                }
                Inst::Less => compare(&mut stack, |a, b| a < b)?,
                Inst::LessEqual => compare(&mut stack, |a, b| a <= b)?,
                Inst::Greater => compare(&mut stack, |a, b| a > b)?,
                Inst::GreaterEqual => compare(&mut stack, |a, b| a >= b)?,
                Inst::Equal => compare(&mut stack, |a, b| a == b)?,
                Inst::NotEqual => compare(&mut stack, |a, b| a != b)?,
                Inst::And => logical(&mut stack, |a, b| a && b)?,
                Inst::Or => logical(&mut stack, |a, b| a || b)?,
                Inst::Abs => unary_f64(&mut stack, f64::abs)?,
                Inst::Sqrt => {
                    let value = pop_value(&mut stack)?;
                    let value = f64_of(&value)?;
                    if value < 0.0 {
                        return Err(EvalError::Domain("sqrt"));
                    }
                    stack.push(Value::F64(value.sqrt()));
                }
                Inst::Min { argc } | Inst::Max { argc } => {
                    let argc = usize::from(*argc);
                    if argc == 0 || stack.len() < argc {
                        return Err(EvalError::StackUnderflow);
                    }
                    let is_min = matches!(inst, Inst::Min { .. });
                    let mut values = stack.split_off(stack.len() - argc).into_iter();
                    let first = values.next().ok_or(EvalError::StackUnderflow)?;
                    let mut result = f64_of(&first)?;
                    for value in values {
                        let value = f64_of(&value)?;
                        result = if is_min {
                            result.min(value)
                        } else {
                            result.max(value)
                        };
                    }
                    stack.push(Value::F64(result));
                }
                Inst::Pow => {
                    let b = pop_value(&mut stack)?;
                    let a = pop_value(&mut stack)?;
                    let a = f64_of(&a)?;
                    let b = f64_of(&b)?;
                    stack.push(Value::F64(a.powf(b)));
                }
                Inst::Sin => unary_f64(&mut stack, f64::sin)?,
                Inst::Cos => unary_f64(&mut stack, f64::cos)?,
                Inst::Atan2 => {
                    let y = pop_value(&mut stack)?;
                    let x = pop_value(&mut stack)?;
                    let y = f64_of(&y)?;
                    let x = f64_of(&x)?;
                    stack.push(Value::F64(y.atan2(x)));
                }
                Inst::Floor => unary_f64(&mut stack, f64::floor)?,
                Inst::Ceil => unary_f64(&mut stack, f64::ceil)?,
                Inst::Clamp => {
                    let max = pop_value(&mut stack)?;
                    let min = pop_value(&mut stack)?;
                    let x = pop_value(&mut stack)?;
                    let max = f64_of(&max)?;
                    let min = f64_of(&min)?;
                    let x = f64_of(&x)?;
                    if min > max {
                        return Err(EvalError::Domain("clamp"));
                    }
                    stack.push(Value::F64(x.max(min).min(max)));
                }
                Inst::Sign => {
                    let value = pop_value(&mut stack)?;
                    let value = f64_of(&value)?;
                    let sign = if value > 0.0 {
                        1.0
                    } else if value < 0.0 {
                        -1.0
                    } else {
                        0.0
                    };
                    stack.push(Value::F64(sign));
                }
                Inst::BuildMatrix { rows, cols } => {
                    if *rows == 0 || *cols == 0 {
                        return Err(EvalError::Domain("build.matrix"));
                    }
                    let count = usize::from(*rows) * usize::from(*cols);
                    if stack.len() < count {
                        return Err(EvalError::StackUnderflow);
                    }
                    let values = stack.split_off(stack.len() - count);
                    let mut data = Vec::with_capacity(count);
                    for value in values {
                        data.push(f64_of(&value)?);
                    }
                    stack.push(Value::Matrix {
                        rows: *rows,
                        cols: *cols,
                        data,
                    });
                }
                Inst::MatScale => {
                    let scalar = pop_value(&mut stack)?;
                    let matrix = pop_value(&mut stack)?;
                    let factor = f64_of(&scalar)?;
                    match matrix {
                        Value::Matrix { rows, cols, data } => {
                            stack.push(Value::Matrix {
                                rows,
                                cols,
                                data: data.into_iter().map(|value| value * factor).collect(),
                            });
                        }
                        other => {
                            return Err(EvalError::TypeMismatch {
                                expected: Type::Matrix { rows: 0, cols: 0 },
                                found: other.ty(),
                            });
                        }
                    }
                }
                Inst::Convert { to } => {
                    let value = pop_value(&mut stack)?;
                    stack.push(convert(value, *to)?);
                }
                Inst::Select => {
                    let false_value = pop_value(&mut stack)?;
                    let true_value = pop_value(&mut stack)?;
                    let condition = pop_value(&mut stack)?;
                    let condition = match condition {
                        Value::Bool(condition) => condition,
                        other => {
                            return Err(EvalError::TypeMismatch {
                                expected: Type::Bool,
                                found: other.ty(),
                            });
                        }
                    };
                    stack.push(if condition { true_value } else { false_value });
                }
            }
        }

        if stack.len() != out.len() {
            return Err(EvalError::OutputArity {
                expected: out.len() as u32,
                found: stack.len() as u32,
            });
        }
        for (index, value) in stack.into_iter().enumerate() {
            let expected = outputs[index];
            if !expected.accepts(&value) {
                return Err(EvalError::TypeMismatch {
                    expected,
                    found: value.ty(),
                });
            }
            out[index] = value;
        }
        Ok(())
    }

    /// Evaluates a single-output program and returns its result.
    ///
    /// A program with zero or several outputs is [`EvalError::OutputArity`];
    /// use [`Function::eval_into`] for the multi-output case.
    pub fn eval(&self, scope: &dyn EvalScope) -> Result<Value, EvalError> {
        let expected = self.typ.outputs.len() as u32;
        if expected != 1 {
            return Err(EvalError::OutputArity { expected, found: 1 });
        }
        let mut out = [Value::Bool(false)];
        self.eval_into(scope, &mut out)?;
        let [value] = out;
        Ok(value)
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

fn type_accepts(expected: Type, found: Type) -> bool {
    match (expected, found) {
        (Type::F64, Type::F64 | Type::I32 | Type::U32) => true,
        (Type::I32, Type::I32) => true,
        (Type::U32, Type::U32) => true,
        (Type::Bool, Type::Bool) => true,
        (Type::Text, Type::Text) => true,
        (
            Type::Matrix { rows, cols },
            Type::Matrix {
                rows: found_rows,
                cols: found_cols,
            },
        ) => rows == found_rows && cols == found_cols,
        _ => false,
    }
}

fn pop_type(stack: &mut Vec<Type>) -> Result<Type, ExprError> {
    stack.pop().ok_or(ExprError::StackUnderflow)
}

fn expect_type(stack: &mut Vec<Type>, expected: Type) -> Result<(), ExprError> {
    let found = pop_type(stack)?;
    if type_accepts(expected, found) {
        Ok(())
    } else {
        Err(ExprError::TypeMismatch { expected, found })
    }
}

fn pop_numeric_pair(stack: &mut Vec<Type>) -> Result<Type, ExprError> {
    let b = pop_type(stack)?;
    let a = pop_type(stack)?;
    if !a.is_numeric() {
        return Err(ExprError::TypeMismatch {
            expected: Type::F64,
            found: a,
        });
    }
    if a != b {
        return Err(ExprError::TypeMismatch {
            expected: a,
            found: b,
        });
    }
    Ok(a)
}

fn pop_value(stack: &mut Vec<Value>) -> Result<Value, EvalError> {
    stack.pop().ok_or(EvalError::StackUnderflow)
}

fn f64_of(value: &Value) -> Result<f64, EvalError> {
    value.as_f64().ok_or(EvalError::TypeMismatch {
        expected: Type::F64,
        found: value.ty(),
    })
}

fn bool_of(value: Value) -> Result<bool, EvalError> {
    match value {
        Value::Bool(value) => Ok(value),
        other => Err(EvalError::TypeMismatch {
            expected: Type::Bool,
            found: other.ty(),
        }),
    }
}

enum NumericPair {
    F64(f64, f64),
    I32(i32, i32),
    U32(u32, u32),
}

fn numeric_pair(a: Value, b: Value) -> Result<NumericPair, EvalError> {
    match (&a, &b) {
        (Value::F64(a), Value::F64(b)) => Ok(NumericPair::F64(*a, *b)),
        (Value::I32(a), Value::I32(b)) => Ok(NumericPair::I32(*a, *b)),
        (Value::U32(a), Value::U32(b)) => Ok(NumericPair::U32(*a, *b)),
        _ => {
            if a.ty().is_numeric() {
                Err(EvalError::TypeMismatch {
                    expected: a.ty(),
                    found: b.ty(),
                })
            } else {
                Err(EvalError::TypeMismatch {
                    expected: Type::F64,
                    found: a.ty(),
                })
            }
        }
    }
}

fn pop_numeric_values(stack: &mut Vec<Value>) -> Result<NumericPair, EvalError> {
    let b = pop_value(stack)?;
    let a = pop_value(stack)?;
    numeric_pair(a, b)
}

fn compare(stack: &mut Vec<Value>, predicate: fn(f64, f64) -> bool) -> Result<(), EvalError> {
    let b = pop_value(stack)?;
    let a = pop_value(stack)?;
    let a = f64_of(&a)?;
    let b = f64_of(&b)?;
    stack.push(Value::Bool(predicate(a, b)));
    Ok(())
}

fn logical(stack: &mut Vec<Value>, predicate: fn(bool, bool) -> bool) -> Result<(), EvalError> {
    let b = pop_value(stack)?;
    let a = pop_value(stack)?;
    let a = bool_of(a)?;
    let b = bool_of(b)?;
    stack.push(Value::Bool(predicate(a, b)));
    Ok(())
}

fn unary_f64(stack: &mut Vec<Value>, function: fn(f64) -> f64) -> Result<(), EvalError> {
    let value = pop_value(stack)?;
    let value = f64_of(&value)?;
    stack.push(Value::F64(function(value)));
    Ok(())
}

fn convert(value: Value, to: Type) -> Result<Value, EvalError> {
    match to {
        Type::F64 => {
            let result = match &value {
                Value::F64(value) => *value,
                Value::I32(value) => f64::from(*value),
                Value::U32(value) => f64::from(*value),
                Value::Bool(value) => {
                    if *value {
                        1.0
                    } else {
                        0.0
                    }
                }
                other => {
                    return Err(EvalError::TypeMismatch {
                        expected: Type::F64,
                        found: other.ty(),
                    });
                }
            };
            if !result.is_finite() {
                return Err(EvalError::Range("convert"));
            }
            Ok(Value::F64(result))
        }
        Type::I32 => {
            let result = match &value {
                Value::F64(value) => {
                    let truncated = value.trunc();
                    if !truncated.is_finite()
                        || truncated < f64::from(i32::MIN)
                        || truncated > f64::from(i32::MAX)
                    {
                        return Err(EvalError::Range("convert"));
                    }
                    truncated as i32
                }
                Value::I32(value) => *value,
                Value::U32(value) => {
                    i32::try_from(*value).map_err(|_| EvalError::Range("convert"))?
                }
                Value::Bool(value) => i32::from(*value),
                other => {
                    return Err(EvalError::TypeMismatch {
                        expected: Type::I32,
                        found: other.ty(),
                    });
                }
            };
            Ok(Value::I32(result))
        }
        Type::U32 => {
            let result = match &value {
                Value::F64(value) => {
                    let truncated = value.trunc();
                    if !truncated.is_finite() || truncated < 0.0 || truncated > f64::from(u32::MAX)
                    {
                        return Err(EvalError::Range("convert"));
                    }
                    truncated as u32
                }
                Value::I32(value) => {
                    u32::try_from(*value).map_err(|_| EvalError::Range("convert"))?
                }
                Value::U32(value) => *value,
                Value::Bool(value) => u32::from(*value),
                other => {
                    return Err(EvalError::TypeMismatch {
                        expected: Type::U32,
                        found: other.ty(),
                    });
                }
            };
            Ok(Value::U32(result))
        }
        Type::Bool => {
            let result = match &value {
                Value::Bool(value) => *value,
                Value::F64(value) => *value != 0.0,
                Value::I32(value) => *value != 0,
                Value::U32(value) => *value != 0,
                other => {
                    return Err(EvalError::TypeMismatch {
                        expected: Type::Bool,
                        found: other.ty(),
                    });
                }
            };
            Ok(Value::Bool(result))
        }
        other => Err(EvalError::TypeMismatch {
            expected: other,
            found: value.ty(),
        }),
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
        match self {
            Type::F64 => 0u8.encode(sink),
            Type::I32 => 1u8.encode(sink),
            Type::U32 => 2u8.encode(sink),
            Type::Bool => 3u8.encode(sink),
            Type::Text => 4u8.encode(sink),
            Type::Matrix { rows, cols } => {
                5u8.encode(sink)?;
                rows.encode(sink)?;
                cols.encode(sink)
            }
        }
    }
}

impl Decode for Type {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(Type::F64),
            1 => Ok(Type::I32),
            2 => Ok(Type::U32),
            3 => Ok(Type::Bool),
            4 => Ok(Type::Text),
            5 => Ok(Type::Matrix {
                rows: u16::decode(source)?,
                cols: u16::decode(source)?,
            }),
            _ => Err(CodecError::Malformed),
        }
    }
}

impl Encode for ParamSource {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        match self {
            ParamSource::Param(index) => {
                0u8.encode(sink)?;
                index.encode(sink)
            }
            ParamSource::LineLength => 1u8.encode(sink),
            ParamSource::Output(index) => {
                2u8.encode(sink)?;
                index.encode(sink)
            }
            ParamSource::PortGroupMerged(index) => {
                3u8.encode(sink)?;
                index.encode(sink)
            }
        }
    }
}

impl Decode for ParamSource {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(ParamSource::Param(u32::decode(source)?)),
            1 => Ok(ParamSource::LineLength),
            2 => Ok(ParamSource::Output(u32::decode(source)?)),
            3 => Ok(ParamSource::PortGroupMerged(u32::decode(source)?)),
            _ => Err(CodecError::Malformed),
        }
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
        match self {
            Value::F64(value) => {
                0u8.encode(sink)?;
                value.encode(sink)
            }
            Value::I32(value) => {
                1u8.encode(sink)?;
                value.encode(sink)
            }
            Value::U32(value) => {
                2u8.encode(sink)?;
                value.encode(sink)
            }
            Value::Bool(value) => {
                3u8.encode(sink)?;
                value.encode(sink)
            }
            Value::Text(value) => {
                4u8.encode(sink)?;
                let value: &str = value;
                value.encode(sink)
            }
            Value::Matrix { rows, cols, data } => {
                5u8.encode(sink)?;
                rows.encode(sink)?;
                cols.encode(sink)?;
                data.encode(sink)
            }
        }
    }
}

impl Decode for Value {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(Value::F64(f64::decode(source)?)),
            1 => Ok(Value::I32(i32::decode(source)?)),
            2 => Ok(Value::U32(u32::decode(source)?)),
            3 => Ok(Value::Bool(bool::decode(source)?)),
            4 => Ok(Value::Text(String::decode(source)?.into_boxed_str())),
            5 => {
                let rows = u16::decode(source)?;
                let cols = u16::decode(source)?;
                let data = Vec::<f64>::decode(source)?;
                let expected = usize::from(rows)
                    .checked_mul(usize::from(cols))
                    .ok_or(CodecError::Malformed)?;
                if data.len() != expected {
                    return Err(CodecError::Malformed);
                }
                Ok(Value::Matrix { rows, cols, data })
            }
            _ => Err(CodecError::Malformed),
        }
    }
}

impl Encode for Inst {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        match self {
            Inst::PushF64(value) => {
                0u8.encode(sink)?;
                value.encode(sink)
            }
            Inst::PushI32(value) => {
                1u8.encode(sink)?;
                value.encode(sink)
            }
            Inst::PushU32(value) => {
                2u8.encode(sink)?;
                value.encode(sink)
            }
            Inst::PushBool(value) => {
                3u8.encode(sink)?;
                value.encode(sink)
            }
            Inst::PushText(value) => {
                4u8.encode(sink)?;
                let value: &str = value;
                value.encode(sink)
            }
            Inst::Param(index) => {
                5u8.encode(sink)?;
                index.encode(sink)
            }
            Inst::Neg => 6u8.encode(sink),
            Inst::Not => 7u8.encode(sink),
            Inst::Add => 8u8.encode(sink),
            Inst::Sub => 9u8.encode(sink),
            Inst::Mul => 10u8.encode(sink),
            Inst::Div => 11u8.encode(sink),
            Inst::Less => 12u8.encode(sink),
            Inst::LessEqual => 13u8.encode(sink),
            Inst::Greater => 14u8.encode(sink),
            Inst::GreaterEqual => 15u8.encode(sink),
            Inst::Equal => 16u8.encode(sink),
            Inst::NotEqual => 17u8.encode(sink),
            Inst::And => 18u8.encode(sink),
            Inst::Or => 19u8.encode(sink),
            Inst::Abs => 20u8.encode(sink),
            Inst::Sqrt => 21u8.encode(sink),
            Inst::Min { argc } => {
                22u8.encode(sink)?;
                argc.encode(sink)
            }
            Inst::Max { argc } => {
                23u8.encode(sink)?;
                argc.encode(sink)
            }
            Inst::Pow => 24u8.encode(sink),
            Inst::Sin => 25u8.encode(sink),
            Inst::Cos => 26u8.encode(sink),
            Inst::Atan2 => 27u8.encode(sink),
            Inst::Floor => 28u8.encode(sink),
            Inst::Ceil => 29u8.encode(sink),
            Inst::Clamp => 30u8.encode(sink),
            Inst::Sign => 31u8.encode(sink),
            Inst::BuildMatrix { rows, cols } => {
                32u8.encode(sink)?;
                rows.encode(sink)?;
                cols.encode(sink)
            }
            Inst::MatScale => 33u8.encode(sink),
            Inst::Convert { to } => {
                34u8.encode(sink)?;
                to.encode(sink)
            }
            Inst::Select => 35u8.encode(sink),
        }
    }
}

impl Decode for Inst {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(Inst::PushF64(f64::decode(source)?)),
            1 => Ok(Inst::PushI32(i32::decode(source)?)),
            2 => Ok(Inst::PushU32(u32::decode(source)?)),
            3 => Ok(Inst::PushBool(bool::decode(source)?)),
            4 => Ok(Inst::PushText(String::decode(source)?.into_boxed_str())),
            5 => Ok(Inst::Param(u32::decode(source)?)),
            6 => Ok(Inst::Neg),
            7 => Ok(Inst::Not),
            8 => Ok(Inst::Add),
            9 => Ok(Inst::Sub),
            10 => Ok(Inst::Mul),
            11 => Ok(Inst::Div),
            12 => Ok(Inst::Less),
            13 => Ok(Inst::LessEqual),
            14 => Ok(Inst::Greater),
            15 => Ok(Inst::GreaterEqual),
            16 => Ok(Inst::Equal),
            17 => Ok(Inst::NotEqual),
            18 => Ok(Inst::And),
            19 => Ok(Inst::Or),
            20 => Ok(Inst::Abs),
            21 => Ok(Inst::Sqrt),
            22 => Ok(Inst::Min {
                argc: u8::decode(source)?,
            }),
            23 => Ok(Inst::Max {
                argc: u8::decode(source)?,
            }),
            24 => Ok(Inst::Pow),
            25 => Ok(Inst::Sin),
            26 => Ok(Inst::Cos),
            27 => Ok(Inst::Atan2),
            28 => Ok(Inst::Floor),
            29 => Ok(Inst::Ceil),
            30 => Ok(Inst::Clamp),
            31 => Ok(Inst::Sign),
            32 => Ok(Inst::BuildMatrix {
                rows: u16::decode(source)?,
                cols: u16::decode(source)?,
            }),
            33 => Ok(Inst::MatScale),
            34 => Ok(Inst::Convert {
                to: Type::decode(source)?,
            }),
            35 => Ok(Inst::Select),
            _ => Err(CodecError::Malformed),
        }
    }
}

impl Encode for Function {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.typ.encode(sink)?;
        self.insts.as_ref().encode(sink)
    }
}

impl Decode for Function {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let typ = FunctionType::decode(source)?;
        let insts = Vec::<Inst>::decode(source)?;
        let function = Function::new(typ, insts);
        function.validate().map_err(|_| CodecError::Malformed)?;
        Ok(function)
    }
}
