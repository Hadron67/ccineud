//! Expression compilation and the flat stack program evaluator.
//!
//! Build-plan fields and rule/derived programs use one closed instruction set
//! ([`Instr`]). Compilation is iterative (an explicit work stack, no recursion)
//! and type-directed: the expected type flows down, so promotions insert
//! `ToReal` exactly where needed. Evaluation is a linear walk over a fixed-kind
//! stack and never panics on content errors: it returns a deterministic 0.

use ccineud_common::registry::{
    CmpOp, DataTable, Dims, ElementDef, Expr, GlobalId, Instr, LimitKind, ParamSet, ParamType,
    StateSet, StateType, StateValue, Thresholds,
};

use crate::error::ErrorCode;

/// The three expression types.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Ty {
    /// `f64`.
    Real,
    /// `i32`.
    Int,
    /// `bool`.
    Bool,
}

/// A stack value.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Val {
    /// Real.
    Real(f64),
    /// Integer.
    Int(i32),
    /// Boolean.
    Bool(bool),
}

impl Val {
    /// Numeric interpretation.
    pub fn to_real(self) -> f64 {
        match self {
            Val::Real(v) => v,
            Val::Int(v) => f64::from(v),
            Val::Bool(v) => f64::from(u8::from(v)),
        }
    }

    /// Integer interpretation.
    pub fn to_int(self) -> i32 {
        match self {
            Val::Real(v) => v as i32,
            Val::Int(v) => v,
            Val::Bool(v) => i32::from(v),
        }
    }

    /// Boolean interpretation.
    pub fn to_bool(self) -> bool {
        match self {
            Val::Bool(v) => v,
            Val::Real(v) => v != 0.0,
            Val::Int(v) => v != 0,
        }
    }
}

/// Everything a program may read.
pub struct EvalEnv<'a> {
    /// Build parameters.
    pub params: &'a ParamSet,
    /// Runtime states.
    pub states: &'a StateSet,
    /// Dimensions.
    pub dims: &'a Dims,
    /// Load level (`Global(LoadLevel)`).
    pub load_level: f64,
    /// Data tables.
    pub tables: &'a [DataTable],
    /// Rule/derived arguments (`Arg(k)`).
    pub args: &'a [f64],
    /// Statistic values (`Stat(k)`).
    pub stats: &'a [f64],
    /// Thresholds (`Limit(kind)`).
    pub thresholds: &'a Thresholds,
}

impl std::fmt::Debug for EvalEnv<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EvalEnv")
            .field("params", &self.params)
            .field("states", &self.states)
            .field("dims", &self.dims)
            .field("load_level", &self.load_level)
            .field("args", &self.args)
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

impl<'a> EvalEnv<'a> {
    /// An environment for build-plan expressions.
    pub fn plan(
        params: &'a ParamSet,
        states: &'a StateSet,
        dims: &'a Dims,
        load_level: f64,
        tables: &'a [DataTable],
        thresholds: &'a Thresholds,
    ) -> EvalEnv<'a> {
        EvalEnv {
            params,
            states,
            dims,
            load_level,
            tables,
            args: &[],
            stats: &[],
            thresholds,
        }
    }
}

enum Task<'a> {
    Emit(&'a Expr, Ty),
    Finish(&'a Expr),
}

/// Compiles one expression to a stack program producing `expected`.
pub fn compile_expr(
    def: Option<&ElementDef>,
    expr: &Expr,
    expected: Ty,
) -> Result<Vec<Instr>, ErrorCode> {
    let mut out = Vec::new();
    let mut tasks = vec![Task::Emit(expr, expected)];
    let mut guard = 0usize;
    while let Some(task) = tasks.pop() {
        guard += 1;
        if guard > 65_536 {
            return Err(ErrorCode::PARAM_VALUE_INVALID);
        }
        match task {
            Task::Emit(node, want) => emit(node, want, def, &mut out, &mut tasks)?,
            Task::Finish(node) => finish(node, &mut out)?,
        }
    }
    Ok(out)
}

fn emit<'a>(
    node: &'a Expr,
    want: Ty,
    def: Option<&ElementDef>,
    out: &mut Vec<Instr>,
    tasks: &mut Vec<Task<'a>>,
) -> Result<(), ErrorCode> {
    match node {
        Expr::Lit(v) => {
            if want != Ty::Real {
                return Err(ErrorCode::PARAM_VALUE_INVALID);
            }
            out.push(Instr::Push(*v));
        }
        Expr::Int(v) => {
            out.push(Instr::PushInt(*v));
            if want == Ty::Real {
                out.push(Instr::ToReal);
            } else if want != Ty::Int {
                return Err(ErrorCode::PARAM_VALUE_INVALID);
            }
        }
        Expr::Bool(v) => {
            if want != Ty::Bool {
                return Err(ErrorCode::PARAM_VALUE_INVALID);
            }
            out.push(Instr::PushBool(*v));
        }
        Expr::Param(id) => {
            let def = def.ok_or(ErrorCode::PARAM_VALUE_INVALID)?;
            let schema = def
                .params
                .get(id.index() as usize)
                .ok_or(ErrorCode::PARAM_VALUE_INVALID)?;
            match schema.ty {
                ParamType::Real => {
                    if want != Ty::Real {
                        return Err(ErrorCode::PARAM_VALUE_INVALID);
                    }
                    out.push(Instr::Param(id.index() as u16));
                }
                ParamType::Int | ParamType::Enum | ParamType::Table => {
                    out.push(Instr::Param(id.index() as u16));
                    if want == Ty::Real {
                        out.push(Instr::ToReal);
                    } else if want != Ty::Int {
                        return Err(ErrorCode::PARAM_VALUE_INVALID);
                    }
                }
                ParamType::Bool => {
                    if want != Ty::Bool {
                        return Err(ErrorCode::PARAM_VALUE_INVALID);
                    }
                    out.push(Instr::Param(id.index() as u16));
                }
                ParamType::Text => return Err(ErrorCode::PARAM_VALUE_INVALID),
            }
        }
        Expr::State(id) => {
            let def = def.ok_or(ErrorCode::PARAM_VALUE_INVALID)?;
            let schema = def
                .states
                .get(id.index() as usize)
                .ok_or(ErrorCode::PARAM_VALUE_INVALID)?;
            match schema.ty {
                StateType::Real => {
                    if want != Ty::Real {
                        return Err(ErrorCode::PARAM_VALUE_INVALID);
                    }
                    out.push(Instr::State(id.index() as u16));
                }
                StateType::Int | StateType::Enum => {
                    out.push(Instr::State(id.index() as u16));
                    if want == Ty::Real {
                        out.push(Instr::ToReal);
                    } else if want != Ty::Int {
                        return Err(ErrorCode::PARAM_VALUE_INVALID);
                    }
                }
                StateType::Bool => {
                    if want != Ty::Bool {
                        return Err(ErrorCode::PARAM_VALUE_INVALID);
                    }
                    out.push(Instr::State(id.index() as u16));
                }
            }
        }
        Expr::Dim(id) => {
            out.push(Instr::Dim(id.index() as u16));
            if want == Ty::Real {
                out.push(Instr::ToReal);
            } else if want != Ty::Int {
                return Err(ErrorCode::PARAM_VALUE_INVALID);
            }
        }
        Expr::Global(GlobalId::LoadLevel) => {
            if want != Ty::Real {
                return Err(ErrorCode::PARAM_VALUE_INVALID);
            }
            out.push(Instr::Global(GlobalId::LoadLevel));
        }
        Expr::Add(a, b) | Expr::Sub(a, b) | Expr::Mul(a, b) | Expr::Div(a, b) => {
            if want == Ty::Bool {
                return Err(ErrorCode::PARAM_VALUE_INVALID);
            }
            tasks.push(Task::Finish(node));
            tasks.push(Task::Emit(b, want));
            tasks.push(Task::Emit(a, want));
        }
        Expr::Min(a, b) | Expr::Max(a, b) => {
            if want == Ty::Bool {
                return Err(ErrorCode::PARAM_VALUE_INVALID);
            }
            tasks.push(Task::Finish(node));
            tasks.push(Task::Emit(b, want));
            tasks.push(Task::Emit(a, want));
        }
        Expr::Neg(inner) => {
            if want == Ty::Bool {
                return Err(ErrorCode::PARAM_VALUE_INVALID);
            }
            tasks.push(Task::Finish(node));
            tasks.push(Task::Emit(inner, want));
        }
        Expr::Cmp(_, a, b) => {
            if want != Ty::Bool {
                return Err(ErrorCode::PARAM_VALUE_INVALID);
            }
            tasks.push(Task::Finish(node));
            tasks.push(Task::Emit(b, Ty::Real));
            tasks.push(Task::Emit(a, Ty::Real));
        }
        Expr::And(a, b) | Expr::Or(a, b) => {
            if want != Ty::Bool {
                return Err(ErrorCode::PARAM_VALUE_INVALID);
            }
            tasks.push(Task::Finish(node));
            tasks.push(Task::Emit(b, Ty::Bool));
            tasks.push(Task::Emit(a, Ty::Bool));
        }
        Expr::Not(inner) => {
            if want != Ty::Bool {
                return Err(ErrorCode::PARAM_VALUE_INVALID);
            }
            tasks.push(Task::Finish(node));
            tasks.push(Task::Emit(inner, Ty::Bool));
        }
        Expr::Select(cond, a, b) => {
            tasks.push(Task::Finish(node));
            tasks.push(Task::Emit(b, want));
            tasks.push(Task::Emit(a, want));
            tasks.push(Task::Emit(cond, Ty::Bool));
        }
        Expr::Table { row, .. } => {
            if want != Ty::Real {
                return Err(ErrorCode::PARAM_VALUE_INVALID);
            }
            tasks.push(Task::Finish(node));
            tasks.push(Task::Emit(row, Ty::Int));
        }
    }
    Ok(())
}

fn finish(node: &Expr, out: &mut Vec<Instr>) -> Result<(), ErrorCode> {
    match node {
        Expr::Add(_, _) => out.push(Instr::Add),
        Expr::Sub(_, _) => out.push(Instr::Sub),
        Expr::Mul(_, _) => out.push(Instr::Mul),
        Expr::Div(_, _) => out.push(Instr::Div),
        Expr::Min(_, _) => out.push(Instr::Min),
        Expr::Max(_, _) => out.push(Instr::Max),
        Expr::Neg(_) => out.push(Instr::Neg),
        Expr::Cmp(op, _, _) => out.push(Instr::Cmp(*op)),
        Expr::And(_, _) => out.push(Instr::And),
        Expr::Or(_, _) => out.push(Instr::Or),
        Expr::Not(_) => out.push(Instr::Not),
        Expr::Select(_, _, _) => out.push(Instr::Select),
        Expr::Table { table, col, .. } => out.push(Instr::Table {
            table: *table,
            column: *col,
        }),
        _ => return Err(ErrorCode::PARAM_VALUE_INVALID),
    }
    Ok(())
}

/// Evaluates a program.
pub fn eval(instrs: &[Instr], env: &EvalEnv<'_>, stack: &mut Vec<Val>) -> Val {
    stack.clear();
    for instr in instrs {
        match instr {
            Instr::Push(v) => stack.push(Val::Real(*v)),
            Instr::PushInt(v) => stack.push(Val::Int(*v)),
            Instr::PushBool(v) => stack.push(Val::Bool(*v)),
            Instr::Param(index) => stack.push(param_value(env, *index)),
            Instr::State(index) => stack.push(state_value(env, *index)),
            Instr::Dim(index) => stack.push(Val::Int(
                env.dims.0.get(*index as usize).copied().unwrap_or(0) as i32,
            )),
            Instr::Global(GlobalId::LoadLevel) => stack.push(Val::Real(env.load_level)),
            Instr::Arg(index) => stack.push(Val::Real(
                env.args.get(*index as usize).copied().unwrap_or(0.0),
            )),
            Instr::Stat(index) => stack.push(Val::Real(
                env.stats.get(*index as usize).copied().unwrap_or(0.0),
            )),
            Instr::Limit(kind) => {
                let value = limit_value(env, *kind, stack);
                stack.push(value);
            }
            Instr::ToReal => {
                let v = pop(stack).to_real();
                stack.push(Val::Real(v));
            }
            Instr::Neg => {
                let v = pop(stack);
                match v {
                    Val::Int(i) => stack.push(Val::Int(-i)),
                    _ => stack.push(Val::Real(-v.to_real())),
                }
            }
            Instr::Add => push_numeric(stack, |a, b| a + b, |a, b| a + b),
            Instr::Sub => push_numeric(stack, |a, b| a - b, |a, b| a - b),
            Instr::Mul => push_numeric(stack, |a, b| a * b, |a, b| a * b),
            Instr::Div => {
                let b = pop(stack);
                let a = pop(stack);
                if let (Val::Int(x), Val::Int(y)) = (a, b) {
                    stack.push(Val::Int(if y == 0 { 0 } else { x / y }));
                } else {
                    let y = b.to_real();
                    stack.push(Val::Real(if y == 0.0 { 0.0 } else { a.to_real() / y }));
                }
            }
            Instr::Min => push_numeric(stack, f64::min, i32::min),
            Instr::Max => push_numeric(stack, f64::max, i32::max),
            Instr::Cmp(op) => {
                let b = pop(stack).to_real();
                let a = pop(stack).to_real();
                stack.push(Val::Bool(compare(*op, a, b)));
            }
            Instr::And => {
                let b = pop(stack).to_bool();
                let a = pop(stack).to_bool();
                stack.push(Val::Bool(a && b));
            }
            Instr::Or => {
                let b = pop(stack).to_bool();
                let a = pop(stack).to_bool();
                stack.push(Val::Bool(a || b));
            }
            Instr::Not => {
                let a = pop(stack).to_bool();
                stack.push(Val::Bool(!a));
            }
            Instr::Select => {
                let no = pop(stack);
                let yes = pop(stack);
                let cond = pop(stack).to_bool();
                stack.push(if cond { yes } else { no });
            }
            Instr::Table { table, column } => {
                let row = pop(stack).to_int();
                let value = env
                    .tables
                    .get(*table as usize)
                    .and_then(|t| t.rows.get(row.max(0) as usize))
                    .and_then(|r| r.get(*column as usize))
                    .copied()
                    .unwrap_or(0.0);
                stack.push(Val::Real(value));
            }
            Instr::Agg(_) => stack.push(Val::Real(0.0)),
        }
    }
    stack.pop().unwrap_or(Val::Real(0.0))
}

fn pop(stack: &mut Vec<Val>) -> Val {
    stack.pop().unwrap_or(Val::Real(0.0))
}

fn push_numeric(
    stack: &mut Vec<Val>,
    real: fn(f64, f64) -> f64,
    int: fn(i32, i32) -> i32,
) {
    let b = pop(stack);
    let a = pop(stack);
    if let (Val::Int(x), Val::Int(y)) = (a, b) {
        stack.push(Val::Int(int(x, y)));
    } else {
        stack.push(Val::Real(real(a.to_real(), b.to_real())));
    }
}

fn compare(op: CmpOp, a: f64, b: f64) -> bool {
    match op {
        CmpOp::Lt => a < b,
        CmpOp::Le => a <= b,
        CmpOp::Gt => a > b,
        CmpOp::Ge => a >= b,
        CmpOp::Eq => a == b,
        CmpOp::Ne => a != b,
    }
}

fn param_value(env: &EvalEnv<'_>, index: u16) -> Val {
    match env.params.values.get(index as usize) {
        Some(ccineud_common::registry::ParamValue::Real(v)) => Val::Real(*v),
        Some(ccineud_common::registry::ParamValue::Int(v)) => Val::Int(*v),
        Some(ccineud_common::registry::ParamValue::Bool(v)) => Val::Bool(*v),
        Some(ccineud_common::registry::ParamValue::Enum(v)) => Val::Int(i32::from(*v)),
        Some(ccineud_common::registry::ParamValue::Table(v)) => Val::Int(i32::from(*v)),
        Some(ccineud_common::registry::ParamValue::Text(_)) | None => Val::Real(0.0),
    }
}

fn state_value(env: &EvalEnv<'_>, index: u16) -> Val {
    match env.states.values.get(index as usize) {
        Some(StateValue::Bool(v)) => Val::Bool(*v),
        Some(StateValue::Int(v)) => Val::Int(*v),
        Some(StateValue::Enum(v)) => Val::Int(i32::from(*v)),
        Some(StateValue::Real(v)) => Val::Real(*v),
        None => Val::Real(0.0),
    }
}

fn limit_value(env: &EvalEnv<'_>, kind: LimitKind, stack: &mut Vec<Val>) -> Val {
    match kind {
        LimitKind::VoltagePlus | LimitKind::VoltageMinus => {
            let nominal = pop(stack).to_real();
            match env.thresholds.band(nominal) {
                Some(band) => Val::Real(if kind == LimitKind::VoltagePlus {
                    band.plus
                } else {
                    band.minus
                }),
                None => Val::Real(0.0),
            }
        }
        LimitKind::FrequencyLow => Val::Real(env.thresholds.frequency.0),
        LimitKind::FrequencyHigh => Val::Real(env.thresholds.frequency.1),
        LimitKind::LoadingWarn => Val::Real(env.thresholds.loading_warn),
        LimitKind::LoadingError => Val::Real(env.thresholds.loading_error),
    }
}

/// Compiles and evaluates in one step, returning 0 on a content error.
pub fn eval_expr(
    def: Option<&ElementDef>,
    expr: &Expr,
    env: &EvalEnv<'_>,
    stack: &mut Vec<Val>,
) -> Val {
    match compile_expr(def, expr, Ty::Real) {
        Ok(instrs) => eval(&instrs, env, stack),
        Err(_) => Val::Real(0.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ccineud_common::registry::{
        DimDef, Key, L10nKey, ParamDef, ParamValue, RuleSet, StateSet,
    };
    use ccineud_util::Id;

    fn def() -> ElementDef {
        ElementDef {
            key: Key::new("t"),
            role: ccineud_common::registry::Role::Element,
            name_key: L10nKey::new("t"),
            tags: Default::default(),
            presets: Vec::new(),
            dims: vec![DimDef {
                key: Key::new("d"),
                default: 2,
            }],
            params: vec![
                ParamDef {
                    key: L10nKey::new("p0"),
                    ty: ParamType::Real,
                    unit: None,
                    min: None,
                    max: None,
                    step: None,
                    undoable: true,
                },
                ParamDef {
                    key: L10nKey::new("p1"),
                    ty: ParamType::Int,
                    unit: None,
                    min: None,
                    max: None,
                    step: None,
                    undoable: true,
                },
            ],
            states: Vec::new(),
            build: Default::default(),
            behaviors: Vec::new(),
            ports: Vec::new(),
            taps: Vec::new(),
            route_ports: Vec::new(),
            metrics: Vec::new(),
            conductor_table: None,
            visuals: ccineud_common::registry::Visuals {
                symbol: Id::new(0),
                map: None,
                ports: Vec::new(),
                map_ports: Vec::new(),
                size: (0, 0),
                audio: None,
            },
            place: ccineud_common::registry::PlaceRules {
                footprint: (1, 1),
                predicate: ccineud_common::registry::Predicate::Free,
                rotate: true,
            },
            anim: Vec::new(),
        }
    }

    fn env<'a>(
        params: &'a ParamSet,
        states: &'a StateSet,
        dims: &'a Dims,
        thresholds: &'a Thresholds,
    ) -> EvalEnv<'a> {
        EvalEnv::plan(params, states, dims, 1.0, &[], thresholds)
    }

    #[test]
    fn arithmetic_promotes_ints() {
        let def = def();
        let params = ParamSet::from_values(vec![ParamValue::Real(2.5), ParamValue::Int(3)]);
        let dims = Dims::new(vec![2]);
        let thresholds = RuleSet::default().thresholds;
        let states = StateSet::default();
        let env = env(&params, &states, &dims, &thresholds);
        let expr = Expr::Param(Id::new(0))
            .mul(Expr::Dim(Id::new(0)))
            .add(Expr::Param(Id::new(1)));
        let mut stack = Vec::new();
        assert_eq!(eval_expr(Some(&def), &expr, &env, &mut stack), Val::Real(8.0));
    }

    #[test]
    fn division_by_zero_is_zero() {
        let def = def();
        let params = ParamSet::from_values(vec![ParamValue::Real(1.0), ParamValue::Int(0)]);
        let dims = Dims::new(vec![1]);
        let thresholds = RuleSet::default().thresholds;
        let states = StateSet::default();
        let env = env(&params, &states, &dims, &thresholds);
        let expr = Expr::Param(Id::new(0)).div(Expr::Param(Id::new(1)));
        let mut stack = Vec::new();
        assert_eq!(eval_expr(Some(&def), &expr, &env, &mut stack), Val::Real(0.0));
    }

    #[test]
    fn select_and_comparison() {
        let def = def();
        let params = ParamSet::from_values(vec![ParamValue::Real(2.0), ParamValue::Int(1)]);
        let dims = Dims::new(vec![1]);
        let thresholds = RuleSet::default().thresholds;
        let states = StateSet::default();
        let env = env(&params, &states, &dims, &thresholds);
        let expr = Expr::select(
            Expr::Cmp(
                CmpOp::Gt,
                Box::new(Expr::Param(Id::new(0))),
                Box::new(Expr::Lit(1.0)),
            ),
            Expr::Lit(10.0),
            Expr::Lit(20.0),
        );
        let mut stack = Vec::new();
        assert_eq!(eval_expr(Some(&def), &expr, &env, &mut stack), Val::Real(10.0));
    }

    #[test]
    fn tables_are_looked_up() {
        let def = def();
        let params = ParamSet::from_values(vec![ParamValue::Real(0.0), ParamValue::Int(1)]);
        let dims = Dims::new(vec![1]);
        let thresholds = RuleSet::default().thresholds;
        let tables = vec![DataTable {
            key: Key::new("t"),
            columns: vec![0, 0],
            rows: vec![vec![1.0, 2.0], vec![3.0, 4.0]],
        }];
        let states = StateSet::default();
        let mut env = env(&params, &states, &dims, &thresholds);
        env.tables = &tables;
        let expr = Expr::Table {
            table: 0,
            row: Box::new(Expr::Param(Id::new(1))),
            col: 1,
        };
        let mut stack = Vec::new();
        assert_eq!(eval_expr(Some(&def), &expr, &env, &mut stack), Val::Real(4.0));
    }

    #[test]
    fn rule_programs_read_args_and_limits() {
        let mut thresholds = RuleSet::default().thresholds;
        thresholds.frequency = (49.8, 50.2);
        let args = vec![49.5];
        let env = EvalEnv {
            params: &ParamSet::default(),
            states: &StateSet::default(),
            dims: &Dims::default(),
            load_level: 1.0,
            tables: &[],
            args: &args,
            stats: &[],
            thresholds: &thresholds,
        };
        let program = vec![
            Instr::Arg(0),
            Instr::Limit(LimitKind::FrequencyLow),
            Instr::Cmp(CmpOp::Lt),
        ];
        let mut stack = Vec::new();
        assert_eq!(eval(&program, &env, &mut stack), Val::Bool(true));
    }

    fn documented_thresholds() -> Thresholds {
        Thresholds {
            voltage: vec![
                ccineud_common::registry::VoltageLimit {
                    nominal: (0.0, 1000.0),
                    plus: 0.07,
                    minus: 0.10,
                },
                ccineud_common::registry::VoltageLimit {
                    nominal: (1000.0, 10000.0),
                    plus: 0.07,
                    minus: 0.07,
                },
                ccineud_common::registry::VoltageLimit {
                    nominal: (10000.0, 1.0e9),
                    plus: 0.10,
                    minus: 0.10,
                },
            ],
            frequency: (49.8, 50.2),
            loading_warn: 0.8,
            loading_error: 1.0,
        }
    }

    #[test]
    fn voltage_limits_are_looked_up_by_the_nominal_band() {
        let thresholds = documented_thresholds();
        let params = ParamSet::default();
        let states = StateSet::default();
        let dims = Dims::default();
        let env = env(&params, &states, &dims, &thresholds);
        let limit = |nominal: f64, kind: LimitKind| {
            let program = vec![Instr::Push(nominal), Instr::Limit(kind)];
            let mut stack = Vec::new();
            eval(&program, &env, &mut stack)
        };

        // 0.4 kV: +7% / -10%.
        assert_eq!(limit(400.0, LimitKind::VoltagePlus), Val::Real(0.07));
        assert_eq!(limit(400.0, LimitKind::VoltageMinus), Val::Real(0.10));
        // 10 kV: the band edge belongs to the middle band, +-7%.
        assert_eq!(limit(10_000.0, LimitKind::VoltagePlus), Val::Real(0.07));
        assert_eq!(limit(10_000.0, LimitKind::VoltageMinus), Val::Real(0.07));
        // 35/110/220/500 kV share the top band, +-10%.
        for nominal in [35_000.0, 110_000.0, 220_000.0, 500_000.0] {
            assert_eq!(limit(nominal, LimitKind::VoltagePlus), Val::Real(0.10));
            assert_eq!(limit(nominal, LimitKind::VoltageMinus), Val::Real(0.10));
        }
        // A nominal outside every band reads 0, so `>`/`<` stay false.
        assert_eq!(limit(-1.0, LimitKind::VoltagePlus), Val::Real(0.0));
    }

    #[test]
    fn threshold_comparisons_are_strict_at_the_boundary() {
        assert!(!compare(CmpOp::Gt, 3.0, 3.0));
        assert!(!compare(CmpOp::Lt, -3.0, -3.0));
        assert!(!compare(CmpOp::Ge, 3.0, 3.000_001));
        assert!(compare(CmpOp::Ge, 3.0, 3.0));
        assert!(compare(CmpOp::Le, 3.0, 3.0));
    }
}
