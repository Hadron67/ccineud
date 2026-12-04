//! The closed instruction set shared by build plans, derived metrics and rules.
//!
//! Programs are flat stacks of [`Instr`]; evaluation happens in `ccineud-main`
//! (`prim::program`). No closures, function pointers or platform types end up
//! in the registry, so a registry stays pure data.

use crate::codec::{Decode, DecodeError, DecodeErrorKind, Encode, Reader};
use crate::registry::rule::AggOp;
use ccineud_util::Id;

/// Closed set of global values an expression may read.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum GlobalId {
    /// Load level in the range 0.5–2.0.
    LoadLevel,
}

impl Encode for GlobalId {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            GlobalId::LoadLevel => 0,
        });
    }
}

impl Decode for GlobalId {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => GlobalId::LoadLevel,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// Comparison operators.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CmpOp {
    /// Less than.
    Lt,
    /// Less than or equal.
    Le,
    /// Greater than.
    Gt,
    /// Greater than or equal.
    Ge,
    /// Equal.
    Eq,
    /// Not equal.
    Ne,
}

impl CmpOp {
    fn tag(self) -> u8 {
        match self {
            CmpOp::Lt => 0,
            CmpOp::Le => 1,
            CmpOp::Gt => 2,
            CmpOp::Ge => 3,
            CmpOp::Eq => 4,
            CmpOp::Ne => 5,
        }
    }

    fn from_tag(tag: u8) -> Option<CmpOp> {
        Some(match tag {
            0 => CmpOp::Lt,
            1 => CmpOp::Le,
            2 => CmpOp::Gt,
            3 => CmpOp::Ge,
            4 => CmpOp::Eq,
            5 => CmpOp::Ne,
            _ => return None,
        })
    }
}

impl Encode for CmpOp {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(self.tag());
    }
}

impl Decode for CmpOp {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let tag = r.tag()?;
        CmpOp::from_tag(tag).ok_or(DecodeError {
            offset: r.offset() - 1,
            kind: DecodeErrorKind::BadTag,
        })
    }
}

/// The closed set of thresholds a rule program may read.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LimitKind {
    /// Positive voltage deviation limit for a nominal voltage popped from the stack.
    VoltagePlus,
    /// Negative voltage deviation limit for a nominal voltage popped from the stack.
    VoltageMinus,
    /// Lower frequency limit.
    FrequencyLow,
    /// Upper frequency limit.
    FrequencyHigh,
    /// Loading warning limit.
    LoadingWarn,
    /// Loading error limit.
    LoadingError,
}

impl Encode for LimitKind {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            LimitKind::VoltagePlus => 0,
            LimitKind::VoltageMinus => 1,
            LimitKind::FrequencyLow => 2,
            LimitKind::FrequencyHigh => 3,
            LimitKind::LoadingWarn => 4,
            LimitKind::LoadingError => 5,
        });
    }
}

impl Decode for LimitKind {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => LimitKind::VoltagePlus,
            1 => LimitKind::VoltageMinus,
            2 => LimitKind::FrequencyLow,
            3 => LimitKind::FrequencyHigh,
            4 => LimitKind::LoadingWarn,
            5 => LimitKind::LoadingError,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// One instruction of the flat stack program.
#[derive(Clone, Debug, PartialEq)]
pub enum Instr {
    /// Pushes a real constant.
    Push(f64),
    /// Pushes an integer constant.
    PushInt(i32),
    /// Pushes a boolean constant.
    PushBool(bool),
    /// Pushes a build parameter (plan programs).
    Param(u16),
    /// Pushes a state slot (plan programs).
    State(u16),
    /// Pushes a dimension (plan programs).
    Dim(u16),
    /// Pushes a global value.
    Global(GlobalId),
    /// Pushes `args[n]` (metric and rule programs).
    Arg(u16),
    /// Pushes statistic rule `n` (rule programs).
    Stat(u16),
    /// Pushes a threshold (rule programs).
    Limit(LimitKind),
    /// Converts the top of the stack to a real.
    ToReal,
    /// Negates the top of the stack.
    Neg,
    /// Adds the top two values.
    Add,
    /// Subtracts the top two values.
    Sub,
    /// Multiplies the top two values.
    Mul,
    /// Divides the top two values.
    Div,
    /// Minimum of the top two values.
    Min,
    /// Maximum of the top two values.
    Max,
    /// Comparison of the top two values.
    Cmp(CmpOp),
    /// Logical and.
    And,
    /// Logical or.
    Or,
    /// Logical not.
    Not,
    /// Selects between the top two values using the third.
    Select,
    /// Pops an integer row and pushes a data-table cell.
    Table {
        /// Data table index.
        table: u16,
        /// Column index.
        column: u8,
    },
    /// Aggregates `n` values of the stack (aggregate metrics).
    Agg(AggOp),
}

impl Encode for Instr {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Instr::Push(v) => {
                out.push(0);
                v.encode(out);
            }
            Instr::PushInt(v) => {
                out.push(1);
                v.encode(out);
            }
            Instr::PushBool(v) => {
                out.push(2);
                v.encode(out);
            }
            Instr::Param(v) => {
                out.push(3);
                v.encode(out);
            }
            Instr::State(v) => {
                out.push(4);
                v.encode(out);
            }
            Instr::Dim(v) => {
                out.push(5);
                v.encode(out);
            }
            Instr::Global(v) => {
                out.push(6);
                v.encode(out);
            }
            Instr::Arg(v) => {
                out.push(7);
                v.encode(out);
            }
            Instr::Stat(v) => {
                out.push(8);
                v.encode(out);
            }
            Instr::Limit(v) => {
                out.push(9);
                v.encode(out);
            }
            Instr::ToReal => out.push(10),
            Instr::Neg => out.push(11),
            Instr::Add => out.push(12),
            Instr::Sub => out.push(13),
            Instr::Mul => out.push(14),
            Instr::Div => out.push(15),
            Instr::Min => out.push(16),
            Instr::Max => out.push(17),
            Instr::Cmp(v) => {
                out.push(18);
                v.encode(out);
            }
            Instr::And => out.push(19),
            Instr::Or => out.push(20),
            Instr::Not => out.push(21),
            Instr::Select => out.push(22),
            Instr::Table { table, column } => {
                out.push(23);
                table.encode(out);
                column.encode(out);
            }
            Instr::Agg(v) => {
                out.push(24);
                v.encode(out);
            }
        }
    }
}

impl Decode for Instr {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => Instr::Push(f64::decode(r)?),
            1 => Instr::PushInt(i32::decode(r)?),
            2 => Instr::PushBool(bool::decode(r)?),
            3 => Instr::Param(u16::decode(r)?),
            4 => Instr::State(u16::decode(r)?),
            5 => Instr::Dim(u16::decode(r)?),
            6 => Instr::Global(GlobalId::decode(r)?),
            7 => Instr::Arg(u16::decode(r)?),
            8 => Instr::Stat(u16::decode(r)?),
            9 => Instr::Limit(LimitKind::decode(r)?),
            10 => Instr::ToReal,
            11 => Instr::Neg,
            12 => Instr::Add,
            13 => Instr::Sub,
            14 => Instr::Mul,
            15 => Instr::Div,
            16 => Instr::Min,
            17 => Instr::Max,
            18 => Instr::Cmp(CmpOp::decode(r)?),
            19 => Instr::And,
            20 => Instr::Or,
            21 => Instr::Not,
            22 => Instr::Select,
            23 => Instr::Table {
                table: u16::decode(r)?,
                column: u8::decode(r)?,
            },
            24 => Instr::Agg(AggOp::decode(r)?),
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// A derived-metric or rule program.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExprProgram {
    /// Instructions in evaluation order.
    pub instrs: Vec<Instr>,
}

impl ExprProgram {
    /// Builds a program from instructions.
    pub fn new(instrs: Vec<Instr>) -> ExprProgram {
        ExprProgram { instrs }
    }

    /// The dense index used by `Id<ExprProgram>`.
    pub fn id(registry_programs: &[ExprProgram], program: &ExprProgram) -> Option<Id<ExprProgram>> {
        registry_programs
            .iter()
            .position(|p| p == program)
            .map(|i| Id::new(i as u32))
    }
}

impl Encode for ExprProgram {
    fn encode(&self, out: &mut Vec<u8>) {
        self.instrs.encode(out);
    }
}

impl Decode for ExprProgram {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(ExprProgram {
            instrs: Vec::<Instr>::decode(r)?,
        })
    }
}
