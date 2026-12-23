//! Compiles expression source text into a [`Function`].

use super::{Expected, FormalArg, Function, FunctionType, Inst, ParamSource, Type, Variable};

/// Failure to parse or type-check one expression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompileError {
    /// Byte offset into the expression source.
    pub offset: usize,
    /// Human-readable explanation.
    pub message: Box<str>,
}

impl CompileError {
    fn new(offset: usize, message: impl Into<Box<str>>) -> CompileError {
        CompileError {
            offset,
            message: message.into(),
        }
    }
}

struct Parser<'a> {
    source: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

#[derive(Clone, Debug)]
enum ExprKind {
    Bool(bool),
    Int(Box<str>),
    Float(f64),
    Text(Box<str>),
    Var(Box<str>),
    Merged(u32),
    Call {
        name: Box<str>,
        args: Vec<Expr>,
    },
    Unary {
        op: UnaryOp,
        operand: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Conditional {
        condition: Box<Expr>,
        then_value: Box<Expr>,
        else_value: Box<Expr>,
    },
    Matrix(Vec<Vec<Expr>>),
}

#[derive(Clone, Debug)]
struct Expr {
    offset: usize,
    kind: ExprKind,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum UnaryOp {
    Neg,
    Plus,
    Not,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Equal,
    NotEqual,
    And,
    Or,
}

struct Compiler {
    variables: Vec<Variable>,
    line_length: bool,
    merged: bool,
    formals: Vec<FormalArg>,
}

/// A type being inferred; an integer literal has no signedness until there is
/// an integer context.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Ty {
    I32,
    U32,
    F64,
    Bool,
    Text,
    Matrix { rows: u16, cols: u16 },
    UnresolvedInt,
}

impl Ty {
    fn known(self) -> Option<Type> {
        match self {
            Ty::I32 => Some(Type::I32),
            Ty::U32 => Some(Type::U32),
            Ty::F64 => Some(Type::F64),
            Ty::Bool => Some(Type::Bool),
            Ty::Text => Some(Type::Text),
            Ty::Matrix { rows, cols } => Some(Type::Matrix { rows, cols }),
            Ty::UnresolvedInt => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Ty::I32 => "i32",
            Ty::U32 => "u32",
            Ty::F64 => "f64",
            Ty::Bool => "bool",
            Ty::Text => "text",
            Ty::Matrix { .. } => "matrix",
            Ty::UnresolvedInt => "an integer literal",
        }
    }
}

/// Compiles `source` into a single-output [`Function`].
///
/// `variables` are the ordinary names visible to the expression;
/// `line_length` enables the `length` name and `merged` enables the
/// `merged(group)` predicate form.
pub fn compile(
    source: &str,
    variables: &[Variable],
    line_length: bool,
    merged: bool,
    expected: Expected,
) -> Result<Function, CompileError> {
    let mut parser = Parser {
        source,
        bytes: source.as_bytes(),
        pos: 0,
    };
    let expr = parser.parse_expression()?;
    parser.skip_whitespace();
    if parser.pos != source.len() {
        return Err(CompileError::new(
            parser.pos,
            "unexpected trailing characters",
        ));
    }

    let mut compiler = Compiler {
        variables: variables.to_vec(),
        line_length,
        merged,
        formals: Vec::new(),
    };
    let hint = match expected {
        Expected::Value(typ) => Some(typ),
        Expected::Matrix => None,
    };
    let (ty, instructions) = compiler.compile_expr(&expr, hint)?;
    let actual = ty.known().ok_or_else(|| {
        CompileError::new(
            expr.offset,
            "integer literal has no integer type in this position",
        )
    })?;
    let accepted = match expected {
        Expected::Matrix => matches!(actual, Type::Matrix { .. }),
        Expected::Value(declared) => {
            if declared == Type::F64 {
                actual == Type::F64 || actual == Type::I32 || actual == Type::U32
            } else {
                actual == declared
            }
        }
    };
    if !accepted {
        let message = match expected {
            Expected::Matrix => format!("expected a matrix, found {}", type_name(actual)),
            Expected::Value(declared) => {
                format!("expected {:?}, found {}", declared, type_name(actual))
            }
        };
        return Err(CompileError::new(expr.offset, message));
    }
    let function = Function::new(
        FunctionType {
            formal_args: compiler.formals,
            outputs: vec![actual],
        },
        instructions,
    );
    if let Err(error) = function.validate() {
        return Err(CompileError::new(
            expr.offset,
            format!("internal expression validation failed: {error}"),
        ));
    }
    Ok(function)
}

fn type_name(typ: Type) -> &'static str {
    match typ {
        Type::F64 => "f64",
        Type::I32 => "i32",
        Type::U32 => "u32",
        Type::Bool => "bool",
        Type::Text => "text",
        Type::Matrix { .. } => "matrix",
    }
}

impl<'a> Parser<'a> {
    fn err<T>(&self, offset: usize, message: impl Into<Box<str>>) -> Result<T, CompileError> {
        Err(CompileError::new(offset, message))
    }

    fn skip_whitespace(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n')
        {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_whitespace();
        self.bytes.get(self.pos).copied()
    }

    fn starts_with(&mut self, text: &str) -> bool {
        self.skip_whitespace();
        self.source[self.pos..].starts_with(text)
    }

    fn consume(&mut self, byte: u8) -> bool {
        self.skip_whitespace();
        if self.bytes.get(self.pos) == Some(&byte) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, byte: u8, what: &str) -> Result<(), CompileError> {
        if self.consume(byte) {
            Ok(())
        } else {
            let offset = self.pos;
            self.err(offset, format!("expected {what}"))
        }
    }

    fn parse_expression(&mut self) -> Result<Expr, CompileError> {
        let condition = self.parse_binary(0)?;
        if self.consume(b'?') {
            let then_value = self.parse_expression()?;
            self.expect(b':', "`:` in conditional expression")?;
            let else_value = self.parse_expression()?;
            let offset = condition.offset;
            Ok(Expr {
                offset,
                kind: ExprKind::Conditional {
                    condition: Box::new(condition),
                    then_value: Box::new(then_value),
                    else_value: Box::new(else_value),
                },
            })
        } else {
            Ok(condition)
        }
    }

    fn parse_binary(&mut self, min_precedence: u8) -> Result<Expr, CompileError> {
        let mut left = self.parse_unary()?;
        loop {
            let Some((op, precedence, length)) = self.peek_binary_operator() else {
                break;
            };
            if precedence < min_precedence {
                break;
            }
            let offset = self.pos;
            self.pos += length;
            let right = self.parse_binary(precedence + 1)?;
            let left_offset = left.offset;
            left = Expr {
                offset: left_offset,
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
            };
            let _ = offset;
        }
        Ok(left)
    }

    fn peek_binary_operator(&mut self) -> Option<(BinaryOp, u8, usize)> {
        self.skip_whitespace();
        let rest = &self.source[self.pos..];
        for (text, op, precedence) in [
            ("||", BinaryOp::Or, 1),
            ("&&", BinaryOp::And, 2),
            ("==", BinaryOp::Equal, 3),
            ("!=", BinaryOp::NotEqual, 3),
            ("<=", BinaryOp::LessEqual, 4),
            (">=", BinaryOp::GreaterEqual, 4),
            ("<", BinaryOp::Less, 4),
            (">", BinaryOp::Greater, 4),
            ("+", BinaryOp::Add, 5),
            ("-", BinaryOp::Sub, 5),
            ("*", BinaryOp::Mul, 6),
            ("/", BinaryOp::Div, 6),
        ] {
            if rest.starts_with(text) {
                // `!` is unary; `!=` is handled above and `<=` etc. are safe.
                return Some((op, precedence, text.len()));
            }
        }
        None
    }

    fn parse_unary(&mut self) -> Result<Expr, CompileError> {
        self.skip_whitespace();
        let offset = self.pos;
        match self.peek() {
            Some(b'-') => {
                self.pos += 1;
                let operand = self.parse_unary()?;
                Ok(Expr {
                    offset,
                    kind: ExprKind::Unary {
                        op: UnaryOp::Neg,
                        operand: Box::new(operand),
                    },
                })
            }
            Some(b'+') => {
                self.pos += 1;
                let operand = self.parse_unary()?;
                Ok(Expr {
                    offset,
                    kind: ExprKind::Unary {
                        op: UnaryOp::Plus,
                        operand: Box::new(operand),
                    },
                })
            }
            Some(b'!') => {
                if self.starts_with("!=") {
                    return self.parse_primary();
                }
                self.pos += 1;
                let operand = self.parse_unary()?;
                Ok(Expr {
                    offset,
                    kind: ExprKind::Unary {
                        op: UnaryOp::Not,
                        operand: Box::new(operand),
                    },
                })
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Result<Expr, CompileError> {
        self.skip_whitespace();
        let offset = self.pos;
        let Some(byte) = self.peek() else {
            return self.err(offset, "unexpected end of expression");
        };
        match byte {
            b'(' => {
                self.pos += 1;
                let inner = self.parse_expression()?;
                self.expect(b')', "`)`")?;
                Ok(Expr {
                    offset: offset,
                    kind: inner.kind,
                })
            }
            b'"' => self.parse_string(),
            b'[' => self.parse_matrix(),
            b'0'..=b'9' => self.parse_number(),
            b'.' if self
                .bytes
                .get(self.pos + 1)
                .is_some_and(|b| b.is_ascii_digit()) =>
            {
                self.parse_number()
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => self.parse_name(),
            _ => self.err(offset, format!("unexpected character `{}`", byte as char)),
        }
    }

    fn parse_string(&mut self) -> Result<Expr, CompileError> {
        let offset = self.pos;
        self.pos += 1;
        let mut text = String::new();
        while self.pos < self.bytes.len() {
            let byte = self.bytes[self.pos];
            if byte == b'"' {
                self.pos += 1;
                return Ok(Expr {
                    offset,
                    kind: ExprKind::Text(text.into_boxed_str()),
                });
            }
            if byte == b'\\' {
                self.pos += 1;
                let Some(escape) = self.bytes.get(self.pos).copied() else {
                    return self.err(self.pos, "unterminated string escape");
                };
                self.pos += 1;
                match escape {
                    b'n' => text.push('\n'),
                    b't' => text.push('\t'),
                    b'r' => text.push('\r'),
                    b'\\' => text.push('\\'),
                    b'"' => text.push('"'),
                    b'\'' => text.push('\''),
                    b'0' => text.push('\0'),
                    b'u' => {
                        let code = self.parse_hex(4)?;
                        let ch = char::from_u32(code)
                            .ok_or_else(|| CompileError::new(self.pos, "invalid unicode escape"))?;
                        text.push(ch);
                    }
                    other => {
                        return self.err(
                            self.pos,
                            format!("unsupported string escape `\\{}`", other as char),
                        )
                    }
                }
            } else {
                let ch = self.source[self.pos..]
                    .chars()
                    .next()
                    .ok_or_else(|| CompileError::new(self.pos, "invalid UTF-8 in string"))?;
                text.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        self.err(offset, "unterminated string literal")
    }

    fn parse_hex(&mut self, digits: usize) -> Result<u32, CompileError> {
        let mut value = 0u32;
        for _ in 0..digits {
            let Some(byte) = self.bytes.get(self.pos).copied() else {
                return self.err(self.pos, "unterminated unicode escape");
            };
            let digit = match byte {
                b'0'..=b'9' => u32::from(byte - b'0'),
                b'a'..=b'f' => u32::from(byte - b'a') + 10,
                b'A'..=b'F' => u32::from(byte - b'A') + 10,
                _ => return self.err(self.pos, "invalid unicode escape"),
            };
            value = value * 16 + digit;
            self.pos += 1;
        }
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<Expr, CompileError> {
        let offset = self.pos;
        let start = self.pos;
        let mut is_float = false;
        while let Some(byte) = self.bytes.get(self.pos).copied() {
            if byte.is_ascii_digit() {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.bytes.get(self.pos) == Some(&b'.') {
            is_float = true;
            self.pos += 1;
            while let Some(byte) = self.bytes.get(self.pos).copied() {
                if byte.is_ascii_digit() {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }
        if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let exponent_start = self.pos;
            while let Some(byte) = self.bytes.get(self.pos).copied() {
                if byte.is_ascii_digit() {
                    self.pos += 1;
                } else {
                    break;
                }
            }
            if self.pos == exponent_start {
                return self.err(offset, "invalid exponent in number literal");
            }
        }
        let text = &self.source[start..self.pos];
        if is_float {
            let value: f64 = text
                .parse()
                .map_err(|_| CompileError::new(offset, "invalid floating-point literal"))?;
            Ok(Expr {
                offset,
                kind: ExprKind::Float(value),
            })
        } else {
            Ok(Expr {
                offset,
                kind: ExprKind::Int(Box::from(text)),
            })
        }
    }

    fn parse_name(&mut self) -> Result<Expr, CompileError> {
        let offset = self.pos;
        let start = self.pos;
        while let Some(byte) = self.bytes.get(self.pos).copied() {
            if byte.is_ascii_alphanumeric() || byte == b'_' {
                self.pos += 1;
            } else {
                break;
            }
        }
        let name = &self.source[start..self.pos];
        self.skip_whitespace();
        if self.bytes.get(self.pos) == Some(&b'(') {
            if name == "merged" {
                self.pos += 1;
                self.skip_whitespace();
                let group_start = self.pos;
                while let Some(byte) = self.bytes.get(self.pos).copied() {
                    if byte.is_ascii_digit() {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                if self.pos == group_start {
                    return self.err(self.pos, "`merged` expects a literal group number");
                }
                let group: u32 = self.source[group_start..self.pos]
                    .parse()
                    .map_err(|_| CompileError::new(group_start, "invalid group number"))?;
                self.expect(b')', "`)` after merged group")?;
                return Ok(Expr {
                    offset,
                    kind: ExprKind::Merged(group),
                });
            }
            self.pos += 1;
            let mut args = Vec::new();
            self.skip_whitespace();
            if self.bytes.get(self.pos) != Some(&b')') {
                loop {
                    args.push(self.parse_expression()?);
                    if self.consume(b',') {
                        continue;
                    }
                    break;
                }
            }
            self.expect(b')', "`)` after function arguments")?;
            Ok(Expr {
                offset,
                kind: ExprKind::Call {
                    name: Box::from(name),
                    args,
                },
            })
        } else {
            match name {
                "true" => Ok(Expr {
                    offset,
                    kind: ExprKind::Bool(true),
                }),
                "false" => Ok(Expr {
                    offset,
                    kind: ExprKind::Bool(false),
                }),
                _ => Ok(Expr {
                    offset,
                    kind: ExprKind::Var(Box::from(name)),
                }),
            }
        }
    }

    fn parse_matrix(&mut self) -> Result<Expr, CompileError> {
        let offset = self.pos;
        self.pos += 1;
        self.skip_whitespace();
        let mut rows = Vec::new();
        if self.bytes.get(self.pos) == Some(&b']') {
            return self.err(offset, "a matrix literal needs at least one row");
        }
        loop {
            self.expect(b'[', "`[` starting a matrix row")?;
            let mut row = Vec::new();
            self.skip_whitespace();
            if self.bytes.get(self.pos) == Some(&b']') {
                return self.err(self.pos, "a matrix row needs at least one element");
            }
            loop {
                row.push(self.parse_expression()?);
                if self.consume(b',') {
                    continue;
                }
                break;
            }
            self.expect(b']', "`]` ending a matrix row")?;
            rows.push(row);
            if self.consume(b',') {
                continue;
            }
            break;
        }
        self.expect(b']', "`]` ending a matrix literal")?;
        let cols = rows[0].len();
        for row in &rows {
            if row.len() != cols {
                return self.err(offset, "matrix rows must all have the same length");
            }
        }
        if rows.len() > usize::from(u16::MAX) || cols > usize::from(u16::MAX) {
            return self.err(offset, "matrix shape does not fit in u16");
        }
        Ok(Expr {
            offset,
            kind: ExprKind::Matrix(rows),
        })
    }
}

impl Compiler {
    fn compile_expr(
        &mut self,
        expr: &Expr,
        hint: Option<Type>,
    ) -> Result<(Ty, Vec<Inst>), CompileError> {
        match &expr.kind {
            ExprKind::Bool(value) => Ok((Ty::Bool, vec![Inst::PushBool(*value)])),
            ExprKind::Float(value) => Ok((Ty::F64, vec![Inst::PushF64(*value)])),
            ExprKind::Text(value) => Ok((Ty::Text, vec![Inst::PushText(value.clone())])),
            ExprKind::Int(text) => self.compile_int_literal(expr.offset, text, hint),
            ExprKind::Var(name) => self.compile_variable(expr.offset, name),
            ExprKind::Merged(group) => {
                if !self.merged {
                    return Err(CompileError::new(
                        expr.offset,
                        "`merged` is only available in symbol predicates",
                    ));
                }
                let index = self.formal_for(Type::Bool, ParamSource::PortGroupMerged(*group));
                Ok((Ty::Bool, vec![Inst::Param(index)]))
            }
            ExprKind::Unary { op, operand } => self.compile_unary(expr.offset, *op, operand, hint),
            ExprKind::Binary { op, left, right } => {
                self.compile_binary(expr.offset, *op, left, right, hint)
            }
            ExprKind::Conditional {
                condition,
                then_value,
                else_value,
            } => {
                let (condition_ty, mut instructions) =
                    self.compile_expr(condition, Some(Type::Bool))?;
                let condition_ty = condition_ty
                    .known()
                    .ok_or_else(|| CompileError::new(condition.offset, "condition must be bool"))?;
                if condition_ty != Type::Bool {
                    return Err(CompileError::new(
                        condition.offset,
                        format!("condition must be bool, found {}", type_name(condition_ty)),
                    ));
                }
                let (then_ty, then_insts) = self.compile_expr(then_value, hint)?;
                let (else_ty, else_insts) = self.compile_expr(else_value, hint)?;
                let unified = unify(then_ty, else_ty, hint).ok_or_else(|| {
                    CompileError::new(
                        expr.offset,
                        format!(
                            "conditional branches have different types ({}, {})",
                            then_ty.name(),
                            else_ty.name()
                        ),
                    )
                })?;
                instructions.extend(then_insts);
                instructions.extend(else_insts);
                instructions.push(Inst::Select);
                Ok((unified, instructions))
            }
            ExprKind::Call { name, args } => self.compile_call(expr.offset, name, args, hint),
            ExprKind::Matrix(rows) => self.compile_matrix(expr.offset, rows),
        }
    }

    fn compile_int_literal(
        &mut self,
        offset: usize,
        text: &str,
        hint: Option<Type>,
    ) -> Result<(Ty, Vec<Inst>), CompileError> {
        let value: u128 = text
            .parse()
            .map_err(|_| CompileError::new(offset, "integer literal is out of range"))?;
        match hint {
            Some(Type::U32) => {
                let value = u32::try_from(value).map_err(|_| {
                    CompileError::new(
                        offset,
                        format!("integer literal `{text}` does not fit in u32"),
                    )
                })?;
                Ok((Ty::U32, vec![Inst::PushU32(value)]))
            }
            Some(Type::I32) => {
                let value = i32::try_from(value).map_err(|_| {
                    CompileError::new(
                        offset,
                        format!("integer literal `{text}` does not fit in i32"),
                    )
                })?;
                Ok((Ty::I32, vec![Inst::PushI32(value)]))
            }
            Some(other) if other.is_numeric() => Err(CompileError::new(
                offset,
                "an integer literal cannot be used as an f64; write a decimal point or exponent",
            )),
            Some(other) => Err(CompileError::new(
                offset,
                format!("integer literal cannot be used as {}", type_name(other)),
            )),
            None => {
                if let Ok(value) = i32::try_from(value) {
                    Ok((Ty::I32, vec![Inst::PushI32(value)]))
                } else if let Ok(value) = u32::try_from(value) {
                    Ok((Ty::U32, vec![Inst::PushU32(value)]))
                } else {
                    Err(CompileError::new(
                        offset,
                        format!("integer literal `{text}` does not fit in an integer type"),
                    ))
                }
            }
        }
    }

    fn compile_variable(
        &mut self,
        offset: usize,
        name: &str,
    ) -> Result<(Ty, Vec<Inst>), CompileError> {
        if name == "length" && self.line_length && !self.has_variable(name) {
            let index = self.formal_for(Type::F64, ParamSource::LineLength);
            return Ok((Ty::F64, vec![Inst::Param(index)]));
        }
        let variable = self
            .variables
            .iter()
            .find(|variable| variable.name.as_ref() == name)
            .map(|variable| (variable.typ, variable.source.clone()));
        let Some((typ, source)) = variable else {
            return Err(CompileError::new(offset, format!("unknown name `{name}`")));
        };
        let index = self.formal_for(typ, source);
        Ok((to_ty(typ), vec![Inst::Param(index)]))
    }

    fn has_variable(&self, name: &str) -> bool {
        self.variables
            .iter()
            .any(|variable| variable.name.as_ref() == name)
    }

    fn formal_for(&mut self, typ: Type, source: ParamSource) -> u32 {
        if let Some(index) = self
            .formals
            .iter()
            .position(|formal| formal.source == source)
        {
            return index as u32;
        }
        let index = self.formals.len() as u32;
        self.formals.push(FormalArg { typ, source });
        index
    }

    fn compile_unary(
        &mut self,
        offset: usize,
        op: UnaryOp,
        operand: &Expr,
        hint: Option<Type>,
    ) -> Result<(Ty, Vec<Inst>), CompileError> {
        match op {
            UnaryOp::Neg => {
                let operand_hint = match hint {
                    Some(Type::I32) => Some(Type::I32),
                    Some(Type::U32) => Some(Type::I32),
                    Some(Type::F64) => Some(Type::F64),
                    _ => hint,
                };
                let (ty, mut instructions) = self.compile_expr(operand, operand_hint)?;
                let known = ty.known().ok_or_else(|| {
                    CompileError::new(offset, "unary minus needs an integer or f64 operand")
                })?;
                if !matches!(known, Type::F64 | Type::I32) {
                    return Err(CompileError::new(
                        offset,
                        format!("unary minus does not accept {}", type_name(known)),
                    ));
                }
                instructions.push(Inst::Neg);
                Ok((ty, instructions))
            }
            UnaryOp::Plus => self.compile_expr(operand, hint),
            UnaryOp::Not => {
                let (ty, mut instructions) = self.compile_expr(operand, Some(Type::Bool))?;
                let known = ty
                    .known()
                    .ok_or_else(|| CompileError::new(offset, "logical not needs a bool operand"))?;
                if known != Type::Bool {
                    return Err(CompileError::new(
                        offset,
                        format!("logical not does not accept {}", type_name(known)),
                    ));
                }
                instructions.push(Inst::Not);
                Ok((Ty::Bool, instructions))
            }
        }
    }

    fn compile_binary(
        &mut self,
        offset: usize,
        op: BinaryOp,
        left: &Expr,
        right: &Expr,
        hint: Option<Type>,
    ) -> Result<(Ty, Vec<Inst>), CompileError> {
        match op {
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div => {
                if op == BinaryOp::Mul {
                    let left_hint = match hint {
                        Some(Type::I32) | Some(Type::U32) | Some(Type::F64) => hint,
                        _ => None,
                    };
                    let (left_ty, left_insts) = self.compile_expr(left, left_hint)?;
                    if matches!(left_ty, Ty::Matrix { .. }) {
                        let (right_ty, right_insts) = self.compile_expr(right, Some(Type::F64))?;
                        let right_known = right_ty.known().ok_or_else(|| {
                            CompileError::new(offset, "matrix scaling needs an f64 operand")
                        })?;
                        if right_known != Type::F64 {
                            return Err(CompileError::new(
                                offset,
                                format!(
                                    "matrix scaling needs an f64 operand, found {}",
                                    type_name(right_known)
                                ),
                            ));
                        }
                        let mut instructions = left_insts;
                        instructions.extend(right_insts);
                        instructions.push(Inst::MatScale);
                        return Ok((left_ty, instructions));
                    }
                    return self.compile_binary_numeric(offset, op, left, right, hint);
                }
                self.compile_binary_numeric(offset, op, left, right, hint)
            }
            BinaryOp::Less
            | BinaryOp::LessEqual
            | BinaryOp::Greater
            | BinaryOp::GreaterEqual
            | BinaryOp::Equal
            | BinaryOp::NotEqual => {
                let (left_ty, left_insts) = self.compile_expr(left, Some(Type::F64))?;
                let (right_ty, right_insts) = self.compile_expr(right, Some(Type::F64))?;
                let left_known = left_ty
                    .known()
                    .ok_or_else(|| CompileError::new(offset, "comparison operands must be f64"))?;
                let right_known = right_ty
                    .known()
                    .ok_or_else(|| CompileError::new(offset, "comparison operands must be f64"))?;
                if left_known != Type::F64 || right_known != Type::F64 {
                    return Err(CompileError::new(
                        offset,
                        format!(
                            "comparison requires f64 operands, found {} and {}",
                            type_name(left_known),
                            type_name(right_known)
                        ),
                    ));
                }
                let mut instructions = left_insts;
                instructions.extend(right_insts);
                let inst = match op {
                    BinaryOp::Less => Inst::Less,
                    BinaryOp::LessEqual => Inst::LessEqual,
                    BinaryOp::Greater => Inst::Greater,
                    BinaryOp::GreaterEqual => Inst::GreaterEqual,
                    BinaryOp::Equal => Inst::Equal,
                    BinaryOp::NotEqual => Inst::NotEqual,
                    _ => unreachable!(),
                };
                instructions.push(inst);
                Ok((Ty::Bool, instructions))
            }
            BinaryOp::And | BinaryOp::Or => {
                let (left_ty, left_insts) = self.compile_expr(left, Some(Type::Bool))?;
                let (right_ty, right_insts) = self.compile_expr(right, Some(Type::Bool))?;
                let left_known = left_ty
                    .known()
                    .ok_or_else(|| CompileError::new(offset, "logical operands must be bool"))?;
                let right_known = right_ty
                    .known()
                    .ok_or_else(|| CompileError::new(offset, "logical operands must be bool"))?;
                if left_known != Type::Bool || right_known != Type::Bool {
                    return Err(CompileError::new(
                        offset,
                        format!(
                            "logical operation requires bool operands, found {} and {}",
                            type_name(left_known),
                            type_name(right_known)
                        ),
                    ));
                }
                let mut instructions = left_insts;
                instructions.extend(right_insts);
                instructions.push(if op == BinaryOp::And {
                    Inst::And
                } else {
                    Inst::Or
                });
                Ok((Ty::Bool, instructions))
            }
        }
    }

    fn compile_binary_numeric(
        &mut self,
        offset: usize,
        op: BinaryOp,
        left: &Expr,
        right: &Expr,
        hint: Option<Type>,
    ) -> Result<(Ty, Vec<Inst>), CompileError> {
        let numeric_hint = match hint {
            Some(Type::I32) => Some(Type::I32),
            Some(Type::U32) => Some(Type::U32),
            Some(Type::F64) => Some(Type::F64),
            _ => None,
        };
        let (left_ty, left_insts) = self.compile_expr(left, numeric_hint)?;
        if left_ty == Ty::UnresolvedInt {
            let (right_ty, _) = self.compile_expr(right, numeric_hint)?;
            let chosen = match (left_ty, right_ty) {
                (Ty::UnresolvedInt, Ty::U32) => Type::U32,
                (Ty::UnresolvedInt, Ty::I32) => Type::I32,
                (Ty::UnresolvedInt, Ty::UnresolvedInt) => match numeric_hint {
                    Some(Type::U32) => Type::U32,
                    _ => Type::I32,
                },
                (Ty::UnresolvedInt, other) => {
                    return Err(CompileError::new(
                        offset,
                        format!(
                            "arithmetic operands must have the same numeric type, found an integer literal and {}",
                            other.name()
                        ),
                    ))
                }
                _ => unreachable!(),
            };
            let (left_ty, left_insts) = self.compile_expr(left, Some(chosen))?;
            let (right_ty, right_insts) = self.compile_expr(right, Some(chosen))?;
            let _ = (left_ty, right_ty);
            let mut instructions = left_insts;
            instructions.extend(right_insts);
            instructions.push(arithmetic_inst(op));
            return Ok((to_ty(chosen), instructions));
        }
        let left_known = left_ty
            .known()
            .ok_or_else(|| CompileError::new(offset, "arithmetic operand has no numeric type"))?;
        let right_hint = if left_known.is_numeric() {
            Some(left_known)
        } else {
            None
        };
        let (right_ty, right_insts) = self.compile_expr(right, right_hint)?;
        let right_known = right_ty
            .known()
            .ok_or_else(|| CompileError::new(offset, "integer operand has no type"))?;
        if !left_known.is_numeric() || !right_known.is_numeric() {
            return Err(CompileError::new(
                offset,
                format!(
                    "arithmetic requires numeric operands, found {} and {}",
                    type_name(left_known),
                    type_name(right_known)
                ),
            ));
        }
        if left_known != right_known {
            return Err(CompileError::new(
                offset,
                format!(
                    "arithmetic operands must have the same numeric type, found {} and {}",
                    type_name(left_known),
                    type_name(right_known)
                ),
            ));
        }
        if hint == Some(Type::F64) && !matches!(left_known, Type::F64) {
            return Err(CompileError::new(
                offset,
                format!("expected f64 arithmetic, found {}", type_name(left_known)),
            ));
        }
        let mut instructions = left_insts;
        instructions.extend(right_insts);
        instructions.push(arithmetic_inst(op));
        Ok((to_ty(left_known), instructions))
    }

    fn compile_call(
        &mut self,
        offset: usize,
        name: &str,
        args: &[Expr],
        hint: Option<Type>,
    ) -> Result<(Ty, Vec<Inst>), CompileError> {
        match name {
            "f64" | "i32" | "u32" | "bool" => {
                let target = match name {
                    "f64" => Type::F64,
                    "i32" => Type::I32,
                    "u32" => Type::U32,
                    _ => Type::Bool,
                };
                if args.len() != 1 {
                    return Err(CompileError::new(
                        offset,
                        format!("`{name}` takes exactly one argument"),
                    ));
                }
                let (arg_ty, mut instructions) = self.compile_expr(&args[0], None)?;
                let arg_known = arg_ty
                    .known()
                    .ok_or_else(|| CompileError::new(offset, "conversion argument has no type"))?;
                if !arg_known.is_scalar() {
                    return Err(CompileError::new(
                        offset,
                        format!("`{name}` accepts only scalar values"),
                    ));
                }
                instructions.push(Inst::Convert { to: target });
                Ok((to_ty(target), instructions))
            }
            "abs" | "sqrt" | "sin" | "cos" | "floor" | "ceil" | "sign" => {
                self.compile_unary_f64(offset, name, args, hint, |name| match name {
                    "abs" => Inst::Abs,
                    "sqrt" => Inst::Sqrt,
                    "sin" => Inst::Sin,
                    "cos" => Inst::Cos,
                    "floor" => Inst::Floor,
                    "ceil" => Inst::Ceil,
                    "sign" => Inst::Sign,
                    _ => unreachable!(),
                })
            }
            "pow" | "atan2" => {
                if args.len() != 2 {
                    return Err(CompileError::new(
                        offset,
                        format!("`{name}` takes exactly two arguments"),
                    ));
                }
                let mut instructions = Vec::new();
                for arg in args {
                    let (ty, insts) = self.compile_expr(arg, Some(Type::F64))?;
                    let known = ty.known().ok_or_else(|| {
                        CompileError::new(offset, format!("`{name}` takes f64 arguments"))
                    })?;
                    if known != Type::F64 {
                        return Err(CompileError::new(
                            offset,
                            format!("`{name}` takes f64 arguments"),
                        ));
                    }
                    instructions.extend(insts);
                }
                instructions.push(if name == "pow" {
                    Inst::Pow
                } else {
                    Inst::Atan2
                });
                check_hint(hint, Type::F64, offset)?;
                Ok((Ty::F64, instructions))
            }
            "clamp" => {
                if args.len() != 3 {
                    return Err(CompileError::new(
                        offset,
                        "`clamp` takes exactly three arguments",
                    ));
                }
                let mut instructions = Vec::new();
                for arg in args {
                    let (ty, insts) = self.compile_expr(arg, Some(Type::F64))?;
                    let known = ty
                        .known()
                        .ok_or_else(|| CompileError::new(offset, "`clamp` takes f64 arguments"))?;
                    if known != Type::F64 {
                        return Err(CompileError::new(offset, "`clamp` takes f64 arguments"));
                    }
                    instructions.extend(insts);
                }
                instructions.push(Inst::Clamp);
                check_hint(hint, Type::F64, offset)?;
                Ok((Ty::F64, instructions))
            }
            "min" | "max" => {
                if args.len() < 2 || args.len() > usize::from(u8::MAX) {
                    return Err(CompileError::new(
                        offset,
                        format!("`{name}` takes at least two arguments"),
                    ));
                }
                let mut instructions = Vec::new();
                for arg in args {
                    let (ty, insts) = self.compile_expr(arg, Some(Type::F64))?;
                    let known = ty.known().ok_or_else(|| {
                        CompileError::new(offset, format!("`{name}` takes f64 arguments"))
                    })?;
                    if known != Type::F64 {
                        return Err(CompileError::new(
                            offset,
                            format!("`{name}` takes f64 arguments"),
                        ));
                    }
                    instructions.extend(insts);
                }
                let argc = args.len() as u8;
                instructions.push(if name == "min" {
                    Inst::Min { argc }
                } else {
                    Inst::Max { argc }
                });
                check_hint(hint, Type::F64, offset)?;
                Ok((Ty::F64, instructions))
            }
            other => Err(CompileError::new(
                offset,
                format!("unknown function `{other}`"),
            )),
        }
    }

    fn compile_unary_f64(
        &mut self,
        offset: usize,
        name: &str,
        args: &[Expr],
        hint: Option<Type>,
        inst_for: impl FnOnce(&str) -> Inst,
    ) -> Result<(Ty, Vec<Inst>), CompileError> {
        if args.len() != 1 {
            return Err(CompileError::new(
                offset,
                format!("`{name}` takes exactly one argument"),
            ));
        }
        let (ty, mut instructions) = self.compile_expr(&args[0], Some(Type::F64))?;
        let known = ty
            .known()
            .ok_or_else(|| CompileError::new(offset, format!("`{name}` takes an f64 argument")))?;
        if known != Type::F64 {
            return Err(CompileError::new(
                offset,
                format!("`{name}` takes an f64 argument"),
            ));
        }
        instructions.push(inst_for(name));
        check_hint(hint, Type::F64, offset)?;
        Ok((Ty::F64, instructions))
    }

    fn compile_matrix(
        &mut self,
        offset: usize,
        rows: &[Vec<Expr>],
    ) -> Result<(Ty, Vec<Inst>), CompileError> {
        let row_count = rows.len();
        let col_count = rows.first().map_or(0, Vec::len);
        if row_count == 0 || col_count == 0 {
            return Err(CompileError::new(
                offset,
                "a matrix literal needs at least one row and one column",
            ));
        }
        let mut instructions = Vec::new();
        for row in rows {
            if row.len() != col_count {
                return Err(CompileError::new(
                    offset,
                    "matrix rows must all have the same length",
                ));
            }
            for element in row {
                let (ty, insts) = self.compile_expr(element, Some(Type::F64))?;
                let known = ty.known().ok_or_else(|| {
                    CompileError::new(offset, "matrix elements must be f64 values")
                })?;
                if known != Type::F64 {
                    return Err(CompileError::new(
                        offset,
                        "matrix elements must be f64 values",
                    ));
                }
                instructions.extend(insts);
            }
        }
        let rows_u16 = u16::try_from(row_count)
            .map_err(|_| CompileError::new(offset, "matrix has too many rows"))?;
        let cols_u16 = u16::try_from(col_count)
            .map_err(|_| CompileError::new(offset, "matrix has too many columns"))?;
        instructions.push(Inst::BuildMatrix {
            rows: rows_u16,
            cols: cols_u16,
        });
        Ok((
            Ty::Matrix {
                rows: rows_u16,
                cols: cols_u16,
            },
            instructions,
        ))
    }
}

fn to_ty(typ: Type) -> Ty {
    match typ {
        Type::I32 => Ty::I32,
        Type::U32 => Ty::U32,
        Type::F64 => Ty::F64,
        Type::Bool => Ty::Bool,
        Type::Text => Ty::Text,
        Type::Matrix { rows, cols } => Ty::Matrix { rows, cols },
    }
}

fn unify(left: Ty, right: Ty, hint: Option<Type>) -> Option<Ty> {
    if left == right {
        return Some(left);
    }
    match (left, right) {
        (Ty::UnresolvedInt, Ty::UnresolvedInt) => match hint {
            Some(Type::I32) => Some(Ty::I32),
            Some(Type::U32) => Some(Ty::U32),
            _ => Some(Ty::I32),
        },
        (Ty::UnresolvedInt, other) if matches!(other, Ty::I32 | Ty::U32) => Some(other),
        (other, Ty::UnresolvedInt) if matches!(other, Ty::I32 | Ty::U32) => Some(other),
        _ => None,
    }
}

fn check_hint(hint: Option<Type>, actual: Type, offset: usize) -> Result<(), CompileError> {
    if let Some(hint) = hint {
        let accepted = if hint == Type::F64 {
            actual == Type::F64 || actual == Type::I32 || actual == Type::U32
        } else {
            hint == actual
        };
        if !accepted {
            return Err(CompileError::new(
                offset,
                format!("expected {:?}, found {}", hint, type_name(actual)),
            ));
        }
    }
    Ok(())
}

fn arithmetic_inst(op: BinaryOp) -> Inst {
    match op {
        BinaryOp::Add => Inst::Add,
        BinaryOp::Sub => Inst::Sub,
        BinaryOp::Mul => Inst::Mul,
        BinaryOp::Div => Inst::Div,
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::{compile, Expected, Variable};
    use crate::expression::{ParamSource, Type, Value};

    fn compile_plain(
        source: &str,
        variables: &[Variable],
        expected: Expected,
    ) -> Result<crate::expression::Function, super::CompileError> {
        compile(source, variables, false, false, expected)
    }

    fn var(name: &str, typ: Type, index: u32) -> Variable {
        Variable {
            name: Box::from(name),
            typ,
            source: ParamSource::Param(index),
        }
    }

    fn eval(function: &crate::expression::Function, values: &[Value]) -> Value {
        struct ScopeValues<'a>(&'a [Value]);
        impl crate::expression::EvalScope for ScopeValues<'_> {
            fn param(&self, index: u32) -> Option<Value> {
                self.0.get(index as usize).cloned()
            }
        }
        function.eval(&ScopeValues(values)).expect("evaluates")
    }

    #[test]
    fn compiles_arithmetic_with_parameters() {
        let vars = [var("a", Type::F64, 0), var("b", Type::F64, 1)];
        let function =
            compile_plain("a * 2.0 + b", &vars, Expected::Value(Type::F64)).expect("compiles");
        assert_eq!(function.typ().formal_args.len(), 2);
        assert_eq!(
            eval(&function, &[Value::F64(3.0), Value::F64(1.0)]),
            Value::F64(7.0)
        );
    }

    #[test]
    fn integer_literals_follow_integer_context() {
        let vars = [var("n", Type::U32, 0)];
        let function = compile_plain("n + 2", &vars, Expected::Value(Type::U32)).expect("compiles");
        assert_eq!(function.typ().outputs, vec![Type::U32]);
        assert_eq!(eval(&function, &[Value::U32(3)]), Value::U32(5));
        let error = compile_plain("n + 2", &vars, Expected::Value(Type::F64))
            .expect_err("u32 arithmetic is not f64");
        assert!(error.message.contains("expected"));
    }

    #[test]
    fn conditional_selects_branch() {
        let vars = [var("closed", Type::Bool, 0)];
        let function = compile(
            "closed ? 1e-6 : 1e12",
            &vars,
            false,
            false,
            Expected::Value(Type::F64),
        )
        .expect("compiles");
        assert_eq!(eval(&function, &[Value::Bool(true)]), Value::F64(1e-6));
        assert_eq!(eval(&function, &[Value::Bool(false)]), Value::F64(1e12));
    }

    #[test]
    fn functions_and_conversions_compile() {
        let vars = [var("x", Type::I32, 0)];
        let function = compile(
            "f64(abs(f64(i32(x))))",
            &vars,
            false,
            false,
            Expected::Value(Type::F64),
        )
        .expect("compiles");
        assert_eq!(eval(&function, &[Value::I32(-3)]), Value::F64(3.0));
        let function = compile(
            "min(f64(x), 2.0, 3.0)",
            &vars,
            false,
            false,
            Expected::Value(Type::F64),
        )
        .expect("min has f64 args");
        assert!(function.validate().is_ok());
    }

    #[test]
    fn matrix_literal_and_scaling() {
        let vars = [var("s", Type::F64, 0)];
        let function = compile(
            "[[1.0, 2.0], [3.0, 4.0]] * s",
            &vars,
            false,
            false,
            Expected::Matrix,
        )
        .expect("compiles");
        let Value::Matrix { rows, cols, data } = eval(&function, &[Value::F64(2.0)]) else {
            panic!("matrix result");
        };
        assert_eq!((rows, cols), (2, 2));
        assert_eq!(data, vec![2.0, 4.0, 6.0, 8.0]);
    }

    #[test]
    fn line_length_and_merged_sources_are_formal_arguments() {
        let vars = [var("k", Type::F64, 0)];
        let function = compile("length * k", &vars, true, false, Expected::Value(Type::F64))
            .expect("compiles");
        assert_eq!(function.typ().formal_args.len(), 2);
        assert_eq!(
            function.typ().formal_args[0].source,
            ParamSource::LineLength
        );

        let function = compile(
            "merged(3)",
            &[var("k", Type::F64, 0)],
            false,
            true,
            Expected::Value(Type::Bool),
        )
        .expect("compiles");
        assert_eq!(
            function.typ().formal_args[0].source,
            ParamSource::PortGroupMerged(3)
        );
    }

    #[test]
    fn hidden_sources_are_rejected() {
        let vars = [var("k", Type::F64, 0)];
        let length = compile_plain("length * k", &vars, Expected::Value(Type::F64))
            .expect_err("length is hidden");
        assert!(length.message.contains("length"));
        let merged = compile_plain("merged(0)", &vars, Expected::Value(Type::Bool))
            .expect_err("merged is hidden");
        assert!(merged.message.contains("merged"));
    }

    #[test]
    fn expected_result_type_mismatch_is_rejected() {
        let vars = [var("k", Type::F64, 0)];
        let error = compile_plain("k > 1.0", &vars, Expected::Value(Type::F64))
            .expect_err("bool result does not fit f64");
        assert!(error.message.contains("expected"));
        assert_eq!(error.offset, 0);
        let error = compile_plain("k", &vars, Expected::Value(Type::Bool))
            .expect_err("f64 result does not fit bool");
        assert!(error.message.contains("expected"));
        let error = compile_plain("k", &vars, Expected::Matrix)
            .expect_err("f64 result does not fit matrix");
        assert!(error.message.contains("expected"));
    }

    #[test]
    fn compiled_programs_round_trip_only_as_programs() {
        use ccineud_codec::binary::{BinaryDecode, BinaryEncode};

        let vars = [var("k", Type::F64, 0)];
        let function = compile(
            "k * 2.0 + length",
            &vars,
            true,
            false,
            Expected::Value(Type::F64),
        )
        .expect("compiles");
        let bytes = function.to_bytes().expect("encodes");
        let decoded =
            crate::expression::Function::from_bytes(&bytes).expect("compiled program decodes");
        assert_eq!(decoded, function);

        let yaml: &[u8] = b"\"k * 2.0\"\n";
        let archive = ccineud_resources::zip::write_stored(&[("pack.yml", yaml)]).expect("archive");
        let error = ccineud_resources::load::<(), crate::expression::Function>(&archive, ())
            .expect_err("source text is not compiled by a codec context");
        assert!(!error.message.is_empty());
    }

    #[test]
    fn rejects_bad_inputs() {
        let vars = [var("x", Type::F64, 0)];
        for source in [
            "",
            "x +",
            "unknown",
            "x == true",
            "x ? 1.0 : 2",
            "!(x)",
            "x < 1",
            "[[1.0], [2.0, 3.0]]",
            "max(1.0)",
            "abs(1.0, 2.0)",
            "1 + 1.0",
        ] {
            assert!(
                compile_plain(source, &vars, Expected::Value(Type::F64)).is_err(),
                "`{source}` must be rejected"
            );
        }
    }
}
