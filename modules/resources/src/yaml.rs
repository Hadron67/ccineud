//! Dependency-free YAML 1.2 core-schema parser that writes directly into a
//! [`NodeArena`].
//!
//! The parser uses an explicit stack for nested block and flow collections:
//! it never recurses, creates no intermediate syntax tree, and appends each
//! node to the target arena as soon as it is complete. Scalars are stored by
//! exact value: non-negative integers become [`NodeKind::U32`] or
//! [`NodeKind::U64`], negative integers become [`NodeKind::I64`], floating
//! literals become [`NodeKind::F64`], and literals outside the representable
//! range fail with their scalar position. Mapping keys are strings; duplicate
//! keys are rejected. Every node records its zero-based byte range in the
//! source.
//!
//! [`NodeKind::U32`]: crate::node::NodeKind::U32
//! [`NodeKind::U64`]: crate::node::NodeKind::U64
//! [`NodeKind::I64`]: crate::node::NodeKind::I64
//! [`NodeKind::F64`]: crate::node::NodeKind::F64

use std::collections::HashSet;

use crate::error::{ParseError, SourceSpan};
use crate::node::{NodeArena, NodeId};

/// Parses one YAML document and appends its nodes to `arena`, returning the
/// root node. Errors carry a zero-based byte offset in `source` and a message.
pub fn parse(source: &str, arena: &mut NodeArena) -> Result<NodeId, ParseError> {
    Parser::new(source, arena).parse_document()
}

fn is_inline_space(byte: u8) -> bool {
    byte == b' ' || byte == b'\t'
}

fn is_break(byte: u8) -> bool {
    byte == b'\n' || byte == b'\r'
}

fn is_flow_indicator(byte: u8) -> bool {
    matches!(byte, b',' | b'[' | b']' | b'{' | b'}')
}

fn is_ws_or_break(byte: u8) -> bool {
    is_inline_space(byte) || is_break(byte)
}

fn is_more_indented(text: &str) -> bool {
    text.starts_with(' ') || text.starts_with('\t')
}

fn char_len_at(source: &str, pos: usize) -> usize {
    source[pos..].chars().next().map_or(1, char::len_utf8)
}

/// Decoded scalar text together with the source byte offset of every decoded
/// byte, so content loaders can report errors at the original spelling.
struct DecodedText {
    text: String,
    points: Vec<u32>,
}

impl DecodedText {
    fn new() -> DecodedText {
        DecodedText {
            text: String::new(),
            points: Vec::new(),
        }
    }

    /// Appends a source slice unchanged.
    fn push_source(&mut self, source: &str, source_start: usize) {
        self.text.push_str(source);
        for offset in 0..source.len() {
            self.points.push((source_start + offset) as u32);
        }
    }

    /// Appends one decoded character mapped to `at`.
    fn push_char_at(&mut self, ch: char, at: usize) {
        self.text.push(ch);
        for _ in 0..ch.len_utf8() {
            self.points.push(at as u32);
        }
    }

    /// Removes the last decoded character and its map entries.
    fn pop_char(&mut self) {
        if let Some(ch) = self.text.pop() {
            for _ in 0..ch.len_utf8() {
                self.points.pop();
            }
        }
    }

    /// Finishes the text with a sentinel mapping the end offset to `source_end`.
    fn into_parts(mut self, source_end: usize) -> (Box<str>, Box<[u32]>) {
        self.points.truncate(self.text.len());
        self.points.push(source_end as u32);
        (self.text.into_boxed_str(), self.points.into_boxed_slice())
    }
}

enum PlainKind {
    Null,
    Bool,
    Int,
    Float,
    String,
}

fn resolve_plain_scalar(text: &str) -> PlainKind {
    if text.is_empty() || text == "~" || text == "null" || text == "Null" || text == "NULL" {
        return PlainKind::Null;
    }
    if matches!(text, "true" | "True" | "TRUE" | "false" | "False" | "FALSE") {
        return PlainKind::Bool;
    }
    if is_core_int(text) {
        return PlainKind::Int;
    }
    if is_core_float(text) {
        return PlainKind::Float;
    }
    PlainKind::String
}

fn is_core_int(text: &str) -> bool {
    if let Some(rest) = text.strip_prefix("0o") {
        return !rest.is_empty() && rest.bytes().all(|b| matches!(b, b'0'..=b'7'));
    }
    if let Some(rest) = text.strip_prefix("0x") {
        return !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_hexdigit());
    }
    let bytes = text.as_bytes();
    let mut start = 0;
    if let Some(&first) = bytes.first() {
        if first == b'+' || first == b'-' {
            start = 1;
        }
    }
    start < bytes.len() && bytes[start..].iter().all(|b| b.is_ascii_digit())
}

fn is_core_float(text: &str) -> bool {
    const INF: [&str; 9] = [
        ".inf", ".Inf", ".INF", "+.inf", "+.Inf", "+.INF", "-.inf", "-.Inf", "-.INF",
    ];
    if INF.contains(&text) || matches!(text, ".nan" | ".NaN" | ".NAN") {
        return true;
    }
    let bytes = text.as_bytes();
    let mut i = 0;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let mut digits_before = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
        digits_before += 1;
    }
    let mut has_dot = false;
    let mut digits_after = 0;
    if i < bytes.len() && bytes[i] == b'.' {
        has_dot = true;
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
            digits_after += 1;
        }
    }
    if digits_before == 0 && digits_after == 0 {
        return false;
    }
    let mut has_exponent = false;
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        has_exponent = true;
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let exponent_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exponent_start {
            return false;
        }
    }
    i == bytes.len() && (has_dot || has_exponent)
}

fn parse_bool(text: &str) -> bool {
    matches!(text, "true" | "True" | "TRUE")
}

fn parse_integer(text: &str) -> Result<i128, &'static str> {
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let (radix, digits) = if let Some(rest) = digits.strip_prefix("0x") {
        (16u32, rest)
    } else if let Some(rest) = digits.strip_prefix("0o") {
        (8u32, rest)
    } else {
        (10u32, digits)
    };
    if digits.is_empty() {
        return Err("invalid integer literal");
    }
    let mut value: i128 = 0;
    for ch in digits.chars() {
        let digit = ch.to_digit(radix).ok_or("invalid integer literal")?;
        value = value
            .checked_mul(i128::from(radix))
            .and_then(|v| v.checked_add(i128::from(digit)))
            .ok_or("integer literal is out of range")?;
    }
    if negative {
        value = value
            .checked_neg()
            .ok_or("integer literal is out of range")?;
    }
    Ok(value)
}

fn parse_float(text: &str) -> Option<f64> {
    match text {
        ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" => Some(f64::INFINITY),
        "-.inf" | "-.Inf" | "-.INF" => Some(f64::NEG_INFINITY),
        ".nan" | ".NaN" | ".NAN" => Some(f64::NAN),
        _ => {
            let value = text.parse::<f64>().ok()?;
            if value.is_infinite() {
                None
            } else {
                Some(value)
            }
        }
    }
}

struct Parser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    arena: &'a mut NodeArena,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str, arena: &'a mut NodeArena) -> Parser<'a> {
        Parser {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            arena,
        }
    }

    fn error_at(&self, at: usize, message: impl Into<Box<str>>) -> ParseError {
        ParseError {
            offset: at.min(self.bytes.len()),
            message: message.into(),
        }
    }

    fn line_end(&self, pos: usize) -> usize {
        let len = self.bytes.len();
        let mut p = pos.min(len);
        while p < len && !is_break(self.bytes[p]) {
            p += 1;
        }
        p
    }

    fn line_start(&self, pos: usize) -> usize {
        let p = pos.min(self.bytes.len());
        let mut start = p;
        while start > 0 && !is_break(self.bytes[start - 1]) {
            start -= 1;
        }
        if start == 0 && p >= 3 && self.bytes.len() >= 3 && &self.bytes[0..3] == b"\xEF\xBB\xBF" {
            3
        } else {
            start
        }
    }

    fn col(&self, pos: usize) -> usize {
        let p = pos.min(self.bytes.len());
        p - self.line_start(p)
    }

    fn break_end(&self, pos: usize) -> usize {
        let len = self.bytes.len();
        if pos >= len {
            return len;
        }
        if self.bytes[pos] == b'\r' {
            if pos + 1 < len && self.bytes[pos + 1] == b'\n' {
                pos + 2
            } else {
                pos + 1
            }
        } else if self.bytes[pos] == b'\n' {
            pos + 1
        } else {
            pos
        }
    }

    fn skip_inline_spaces(&mut self) {
        while self.pos < self.bytes.len() && is_inline_space(self.bytes[self.pos]) {
            self.pos += 1;
        }
    }

    fn skip_blank_and_comments(&mut self) {
        loop {
            self.skip_inline_spaces();
            if self.pos >= self.bytes.len() {
                return;
            }
            let byte = self.bytes[self.pos];
            if is_break(byte) {
                self.pos = self.break_end(self.pos);
            } else if byte == b'#' {
                self.pos = self.line_end(self.pos);
            } else {
                return;
            }
        }
    }

    fn skip_flow_ws(&mut self) {
        loop {
            while self.pos < self.bytes.len() {
                let byte = self.bytes[self.pos];
                if is_inline_space(byte) {
                    self.pos += 1;
                } else if is_break(byte) {
                    self.pos = self.break_end(self.pos);
                } else {
                    break;
                }
            }
            if self.pos < self.bytes.len() && self.bytes[self.pos] == b'#' {
                self.pos = self.line_end(self.pos);
            } else {
                return;
            }
        }
    }

    fn is_doc_start_at(&self, pos: usize) -> bool {
        self.col(pos) == 0
            && pos + 3 <= self.bytes.len()
            && &self.bytes[pos..pos + 3] == b"---"
            && (pos + 3 == self.bytes.len() || is_ws_or_break(self.bytes[pos + 3]))
    }

    fn is_doc_end_at(&self, pos: usize) -> bool {
        self.col(pos) == 0
            && pos + 3 <= self.bytes.len()
            && &self.bytes[pos..pos + 3] == b"..."
            && (pos + 3 == self.bytes.len() || is_ws_or_break(self.bytes[pos + 3]))
    }

    fn is_directive_line(&self, pos: usize) -> bool {
        self.col(pos) == 0 && self.bytes.get(pos) == Some(&b'%')
    }

    fn is_seq_entry(&self, pos: usize) -> bool {
        pos < self.bytes.len()
            && self.bytes[pos] == b'-'
            && (pos + 1 >= self.bytes.len() || is_ws_or_break(self.bytes[pos + 1]))
    }

    fn is_colon_indicator(&self, pos: usize) -> bool {
        self.bytes.get(pos) == Some(&b':')
            && match self.bytes.get(pos + 1) {
                None => true,
                Some(&next) => is_ws_or_break(next) || is_flow_indicator(next),
            }
    }

    fn span(&self, start: usize, end: usize) -> SourceSpan {
        let len = self.bytes.len();
        let start = start.min(len);
        let end = end.min(len).max(start);
        SourceSpan {
            start,
            length: end - start,
        }
    }

    fn span_end(&self, span: SourceSpan) -> usize {
        span.start + span.length
    }

    fn null_node(&mut self, at: usize) -> NodeId {
        let span = self.span(at, at);
        self.arena.push_null(span)
    }

    fn empty_document_node(&mut self) -> NodeId {
        let span = self.span(0, self.bytes.len());
        self.arena.push_null(span)
    }

    fn node_property_error(&self, at: usize) -> ParseError {
        let message = match self.bytes.get(at) {
            Some(&b'&') => "anchors are not supported",
            Some(&b'*') => "aliases are not supported",
            Some(&b'!') => "tags are not supported",
            _ => "unsupported node property",
        };
        self.error_at(at, message)
    }

    fn push_plain_scalar(
        &mut self,
        span: SourceSpan,
        decoded: DecodedText,
    ) -> Result<NodeId, ParseError> {
        let text = decoded.text.as_str();
        let node = match resolve_plain_scalar(text) {
            PlainKind::Null => self.arena.push_null(span),
            PlainKind::Bool => self.arena.push_bool(span, parse_bool(text)),
            PlainKind::Int => {
                let value =
                    parse_integer(text).map_err(|message| self.error_at(span.start, message))?;
                if value >= 0 {
                    if value <= i128::from(u32::MAX) {
                        self.arena.push_u32(span, value as u32)
                    } else if value <= i128::from(u64::MAX) {
                        self.arena.push_u64(span, value as u64)
                    } else {
                        return Err(self.error_at(span.start, "integer literal is out of range"));
                    }
                } else if value >= i128::from(i64::MIN) {
                    self.arena.push_i64(span, value as i64)
                } else {
                    return Err(self.error_at(span.start, "integer literal is out of range"));
                }
            }
            PlainKind::Float => {
                let value = parse_float(text).ok_or_else(|| {
                    self.error_at(span.start, "floating-point literal is out of range")
                })?;
                self.arena.push_f64(span, value)
            }
            PlainKind::String => {
                let (text, points) = decoded.into_parts(span.start + span.length);
                self.arena.push_str(span, text, points)
            }
        };
        Ok(node)
    }
    fn scan_quoted_end(&self, pos: usize) -> Option<usize> {
        let len = self.bytes.len();
        let quote = *self.bytes.get(pos)?;
        let mut p = pos + 1;
        if quote == b'\'' {
            while p < len {
                if self.bytes[p] == b'\'' {
                    if p + 1 < len && self.bytes[p + 1] == b'\'' {
                        p += 2;
                    } else {
                        return Some(p + 1);
                    }
                } else {
                    p += char_len_at(self.src, p);
                }
            }
            None
        } else {
            while p < len {
                let byte = self.bytes[p];
                if byte == b'\\' {
                    if p + 1 < len {
                        p += 1;
                        p += char_len_at(self.src, p);
                    } else {
                        return None;
                    }
                } else if byte == b'"' {
                    return Some(p + 1);
                } else {
                    p += char_len_at(self.src, p);
                }
            }
            None
        }
    }

    fn scan_flow_end(&self, pos: usize) -> Option<usize> {
        let len = self.bytes.len();
        let mut depth = 0usize;
        let mut p = pos;
        while p < len {
            let byte = self.bytes[p];
            match byte {
                b'\'' | b'"' => {
                    p = self.scan_quoted_end(p)?;
                }
                b'[' | b'{' => {
                    depth += 1;
                    p += 1;
                }
                b']' | b'}' => {
                    if depth == 0 {
                        return None;
                    }
                    depth -= 1;
                    p += 1;
                    if depth == 0 {
                        return Some(p);
                    }
                }
                b'#' if p > pos
                    && (is_ws_or_break(self.bytes[p - 1])
                        || is_flow_indicator(self.bytes[p - 1])) =>
                {
                    p = self.line_end(p);
                }
                _ => {
                    p += char_len_at(self.src, p);
                }
            }
        }
        None
    }

    fn looks_like_block_mapping(&self, pos: usize) -> bool {
        let len = self.bytes.len();
        let Some(&first) = self.bytes.get(pos) else {
            return false;
        };
        match first {
            b'\'' | b'"' => {
                let Some(end) = self.scan_quoted_end(pos) else {
                    return false;
                };
                let mut p = end;
                while p < len && is_inline_space(self.bytes[p]) {
                    p += 1;
                }
                p < len && self.bytes[p] == b':'
            }
            b'[' | b'{' => {
                let Some(end) = self.scan_flow_end(pos) else {
                    return false;
                };
                let mut p = end;
                while p < len && is_inline_space(self.bytes[p]) {
                    p += 1;
                }
                p < len && self.is_colon_indicator(p)
            }
            _ => {
                let mut p = pos;
                while p < len && !is_break(self.bytes[p]) {
                    let byte = self.bytes[p];
                    if byte == b':' && self.is_colon_indicator(p) {
                        return true;
                    }
                    if byte == b'#' && p > pos && is_inline_space(self.bytes[p - 1]) {
                        break;
                    }
                    p += char_len_at(self.src, p);
                }
                false
            }
        }
    }

    fn parse_document(&mut self) -> Result<NodeId, ParseError> {
        if self.src.starts_with('\u{feff}') {
            self.pos = '\u{feff}'.len_utf8();
        }
        self.skip_blank_and_comments();
        if self.pos >= self.bytes.len() {
            return Ok(self.empty_document_node());
        }
        if self.is_directive_line(self.pos) {
            return Err(self.error_at(self.pos, "directives are not supported"));
        }
        let root = if self.is_doc_start_at(self.pos) {
            self.pos += 3;
            self.skip_inline_spaces();
            if self.pos < self.bytes.len() && self.bytes[self.pos] == b'#' {
                self.pos = self.line_end(self.pos);
            }
            if self.pos < self.bytes.len() && !is_break(self.bytes[self.pos]) {
                self.parse_block_node(self.pos, 0, -1)?
            } else {
                if self.pos < self.bytes.len() && is_break(self.bytes[self.pos]) {
                    self.pos = self.break_end(self.pos);
                }
                self.skip_blank_and_comments();
                if self.pos >= self.bytes.len()
                    || self.is_doc_start_at(self.pos)
                    || self.is_doc_end_at(self.pos)
                {
                    self.empty_document_node()
                } else {
                    if self.is_directive_line(self.pos) {
                        return Err(self.error_at(self.pos, "directives are not supported"));
                    }
                    let indent = self.col(self.pos);
                    self.parse_block_node(self.pos, indent, -1)?
                }
            }
        } else if self.is_doc_end_at(self.pos) {
            self.empty_document_node()
        } else {
            let indent = self.col(self.pos);
            self.parse_block_node(self.pos, indent, -1)?
        };

        self.skip_blank_and_comments();
        if self.pos >= self.bytes.len() {
            return Ok(root);
        }
        if self.is_doc_start_at(self.pos) {
            return Err(self.error_at(self.pos, "multiple documents are not supported"));
        }
        if self.is_doc_end_at(self.pos) {
            self.pos += 3;
            self.skip_inline_spaces();
            if self.pos < self.bytes.len() && self.bytes[self.pos] == b'#' {
                self.pos = self.line_end(self.pos);
            }
            if self.pos < self.bytes.len() && !is_break(self.bytes[self.pos]) {
                return Err(self.error_at(self.pos, "unexpected content after document end marker"));
            }
            if self.pos < self.bytes.len() && is_break(self.bytes[self.pos]) {
                self.pos = self.break_end(self.pos);
            }
            self.skip_blank_and_comments();
            if self.pos >= self.bytes.len() {
                return Ok(root);
            }
            if self.is_doc_start_at(self.pos) || self.is_doc_end_at(self.pos) {
                return Err(self.error_at(self.pos, "multiple documents are not supported"));
            }
            return Err(self.error_at(self.pos, "unexpected content after document root"));
        }
        Err(self.error_at(self.pos, "unexpected content after document root"))
    }

    /// Parses one block node without recursion using an explicit task stack.
    fn parse_block_node(
        &mut self,
        pos: usize,
        indent: usize,
        base: isize,
    ) -> Result<NodeId, ParseError> {
        enum Task {
            Node {
                pos: usize,
                indent: usize,
                base: isize,
            },
            Seq {
                start: usize,
                indent: usize,
                items: Vec<NodeId>,
                last_end: Option<usize>,
                awaiting: bool,
            },
            Map {
                start: usize,
                indent: usize,
                entries: Vec<(Box<str>, NodeId)>,
                seen: HashSet<Box<str>>,
                last_end: usize,
                pending_key: Option<Box<str>>,
            },
        }
        let mut tasks = vec![Task::Node { pos, indent, base }];
        let mut values: Vec<NodeId> = Vec::new();
        while let Some(task) = tasks.pop() {
            match task {
                Task::Node { pos, indent, base } => {
                    self.pos = pos;
                    if pos >= self.bytes.len() {
                        return Err(self.error_at(pos, "expected a node"));
                    }
                    match self.bytes[pos] {
                        b'&' | b'*' | b'!' => return Err(self.node_property_error(pos)),
                        _ => {}
                    }
                    if self.is_seq_entry(pos) {
                        tasks.push(Task::Seq {
                            start: pos,
                            indent,
                            items: Vec::new(),
                            last_end: None,
                            awaiting: false,
                        });
                    } else if self.bytes[pos] == b'|' || self.bytes[pos] == b'>' {
                        let node = self.parse_block_scalar(base)?;
                        values.push(node);
                    } else if self.looks_like_block_mapping(pos) {
                        tasks.push(Task::Map {
                            start: pos,
                            indent,
                            entries: Vec::new(),
                            seen: HashSet::new(),
                            last_end: 0,
                            pending_key: None,
                        });
                    } else {
                        let node = match self.bytes[pos] {
                            b'[' | b'{' => self.parse_flow_node()?,
                            b'\'' | b'"' => self.parse_quoted_scalar_node()?,
                            _ => self.parse_block_plain_scalar(base)?,
                        };
                        values.push(node);
                    }
                }
                Task::Seq {
                    start,
                    indent,
                    mut items,
                    mut last_end,
                    awaiting,
                } => {
                    if awaiting {
                        let item = values.pop().expect("sequence item");
                        last_end = Some(self.span_end(self.arena.span(item)));
                        items.push(item);
                    }
                    let mut first = true;
                    let mut finished = false;
                    loop {
                        if !first || awaiting {
                            self.skip_blank_and_comments();
                            let mut stop = self.pos >= self.bytes.len()
                                || self.is_doc_start_at(self.pos)
                                || self.is_doc_end_at(self.pos);
                            if !stop {
                                let column = self.col(self.pos);
                                if column < indent {
                                    stop = true;
                                } else if column > indent {
                                    return Err(self.error_at(self.pos, "unexpected indentation"));
                                } else if !self.is_seq_entry(self.pos) {
                                    stop = true;
                                }
                            }
                            if stop {
                                finished = true;
                                break;
                            }
                        }
                        first = false;
                        if !self.is_seq_entry(self.pos) {
                            return Err(self.error_at(self.pos, "expected a block sequence entry"));
                        }
                        let dash = self.pos;
                        self.pos += 1;
                        self.skip_inline_spaces();
                        let mut inline_item = None;
                        let mut child = None;
                        if self.pos >= self.bytes.len()
                            || is_break(self.bytes[self.pos])
                            || self.bytes[self.pos] == b'#'
                        {
                            if self.pos < self.bytes.len() && self.bytes[self.pos] == b'#' {
                                self.pos = self.line_end(self.pos);
                            }
                            if self.pos < self.bytes.len() && is_break(self.bytes[self.pos]) {
                                self.pos = self.break_end(self.pos);
                            }
                            self.skip_blank_and_comments();
                            if self.pos >= self.bytes.len()
                                || self.is_doc_start_at(self.pos)
                                || self.is_doc_end_at(self.pos)
                            {
                                inline_item = Some(self.null_node(dash + 1));
                            } else {
                                let column = self.col(self.pos);
                                if column > indent {
                                    child = Some((self.pos, column, indent as isize));
                                } else {
                                    inline_item = Some(self.null_node(dash + 1));
                                }
                            }
                        } else {
                            let column = self.col(self.pos);
                            child = Some((self.pos, column, indent as isize));
                        }
                        if let Some((child_pos, child_indent, child_base)) = child {
                            tasks.push(Task::Seq {
                                start,
                                indent,
                                items: std::mem::take(&mut items),
                                last_end,
                                awaiting: true,
                            });
                            tasks.push(Task::Node {
                                pos: child_pos,
                                indent: child_indent,
                                base: child_base,
                            });
                            break;
                        }
                        let item = inline_item.expect("sequence item node");
                        last_end = Some(self.span_end(self.arena.span(item)));
                        items.push(item);
                    }
                    if finished {
                        let end = last_end
                            .unwrap_or(start)
                            .max(start + 1)
                            .min(self.bytes.len());
                        let node = self.arena.push_seq(self.span(start, end), items);
                        values.push(node);
                    }
                }
                Task::Map {
                    start,
                    indent,
                    mut entries,
                    mut seen,
                    mut last_end,
                    mut pending_key,
                } => {
                    let mut post_value = false;
                    'map: loop {
                        if let Some(key) = pending_key.take() {
                            let value = values.pop().expect("mapping value");
                            last_end = self.span_end(self.arena.span(value));
                            entries.push((key, value));
                            post_value = true;
                        }
                        if post_value {
                            post_value = false;
                            self.skip_blank_and_comments();
                            let mut done = self.pos >= self.bytes.len();
                            if !done
                                && (self.is_doc_start_at(self.pos) || self.is_doc_end_at(self.pos))
                            {
                                done = true;
                            }
                            if !done {
                                let column = self.col(self.pos);
                                if column < indent {
                                    done = true;
                                } else if column > indent {
                                    return Err(self.error_at(self.pos, "unexpected indentation"));
                                } else if self.is_seq_entry(self.pos) {
                                    done = true;
                                } else if !self.looks_like_block_mapping(self.pos) {
                                    return Err(
                                        self.error_at(self.pos, "expected ':' in mapping entry")
                                    );
                                }
                            }
                            if done {
                                let end = last_end.max(start);
                                let node = self.arena.push_records(self.span(start, end), entries);
                                values.push(node);
                                break 'map;
                            }
                            continue;
                        }

                        if self.is_seq_entry(self.pos) {
                            return Err(self.error_at(self.pos, "expected a mapping key"));
                        }
                        let (key_text, key_span, plain) = self.parse_block_mapping_key()?;
                        self.skip_inline_spaces();
                        if self.pos >= self.bytes.len() || self.bytes[self.pos] != b':' {
                            return Err(
                                self.error_at(key_span.start, "expected ':' after mapping key")
                            );
                        }
                        let colon = self.pos;
                        self.pos += 1;
                        if plain && key_text.as_ref() == "<<" {
                            return Err(
                                self.error_at(key_span.start, "merge keys are not supported")
                            );
                        }
                        if seen.contains(key_text.as_ref()) {
                            return Err(self.error_at(
                                key_span.start,
                                format!("duplicate mapping key `{key_text}`"),
                            ));
                        }
                        seen.insert(key_text.clone());
                        self.skip_inline_spaces();

                        let mut inline_value = None;
                        let mut child = None;
                        if self.pos >= self.bytes.len()
                            || is_break(self.bytes[self.pos])
                            || self.bytes[self.pos] == b'#'
                        {
                            if self.pos < self.bytes.len() && self.bytes[self.pos] == b'#' {
                                self.pos = self.line_end(self.pos);
                            }
                            if self.pos < self.bytes.len() && is_break(self.bytes[self.pos]) {
                                self.pos = self.break_end(self.pos);
                            }
                            self.skip_blank_and_comments();
                            if self.pos >= self.bytes.len()
                                || self.is_doc_start_at(self.pos)
                                || self.is_doc_end_at(self.pos)
                            {
                                inline_value = Some(self.null_node(colon + 1));
                            } else {
                                let column = self.col(self.pos);
                                if column < indent {
                                    inline_value = Some(self.null_node(colon + 1));
                                } else if column == indent {
                                    if self.is_seq_entry(self.pos) {
                                        child = Some((self.pos, column, indent as isize));
                                    } else {
                                        inline_value = Some(self.null_node(colon + 1));
                                    }
                                } else {
                                    child = Some((self.pos, column, indent as isize));
                                }
                            }
                        } else {
                            inline_value = Some(self.parse_inline_mapping_value(indent)?);
                        }
                        if let Some((child_pos, child_indent, child_base)) = child {
                            tasks.push(Task::Map {
                                start,
                                indent,
                                entries,
                                seen,
                                last_end,
                                pending_key: Some(key_text),
                            });
                            tasks.push(Task::Node {
                                pos: child_pos,
                                indent: child_indent,
                                base: child_base,
                            });
                            break 'map;
                        }
                        let value = inline_value.expect("mapping value node");
                        last_end = self.span_end(self.arena.span(value));
                        entries.push((key_text, value));
                        post_value = true;
                    }
                }
            }
        }
        Ok(values.pop().expect("the root node was parsed"))
    }

    fn parse_block_mapping_key(&mut self) -> Result<(Box<str>, SourceSpan, bool), ParseError> {
        let start = self.pos;
        if start >= self.bytes.len() {
            return Err(self.error_at(start, "expected a mapping key"));
        }
        match self.bytes[start] {
            b'&' | b'*' | b'!' => Err(self.node_property_error(start)),
            b'[' | b'{' => Err(self.error_at(start, "mapping keys must be scalars")),
            b'\'' | b'"' => {
                let (decoded, span) = self.parse_quoted_scalar_text()?;
                Ok((decoded.text.into_boxed_str(), span, false))
            }
            b'|' | b'>' => Err(self.error_at(start, "mapping keys must be single-line scalars")),
            _ => {
                let src = self.src;
                let len = src.len();
                let mut p = start;
                let mut colon = None;
                while p < len && !is_break(self.bytes[p]) {
                    let byte = self.bytes[p];
                    if byte == b':' && self.is_colon_indicator(p) {
                        colon = Some(p);
                        break;
                    }
                    if byte == b'#' && p > start && is_inline_space(self.bytes[p - 1]) {
                        break;
                    }
                    p += char_len_at(src, p);
                }
                let Some(colon) = colon else {
                    return Err(self.error_at(start, "expected ':' after mapping key"));
                };
                let mut end = colon;
                while end > start && is_inline_space(self.bytes[end - 1]) {
                    end -= 1;
                }
                let text = &src[start..end];
                self.pos = colon;
                Ok((Box::from(text), self.span(start, end), true))
            }
        }
    }

    fn parse_inline_mapping_value(&mut self, parent_indent: usize) -> Result<NodeId, ParseError> {
        let start = self.pos;
        if start >= self.bytes.len() {
            return Err(self.error_at(start, "expected a value"));
        }
        match self.bytes[start] {
            b'&' | b'*' | b'!' => Err(self.node_property_error(start)),
            b'[' | b'{' => self.parse_flow_node(),
            b'\'' | b'"' => self.parse_quoted_scalar_node(),
            b'|' | b'>' => self.parse_block_scalar(parent_indent as isize),
            b'-' if self.is_seq_entry(start) => {
                Err(self.error_at(start, "block sequence entries are not allowed here"))
            }
            _ => self.parse_block_plain_scalar(parent_indent as isize),
        }
    }

    fn scan_block_plain_line(&self, start: usize) -> Result<(usize, usize, bool), ParseError> {
        let len = self.bytes.len();
        let mut q = start;
        let mut has_comment = false;
        while q < len {
            let byte = self.bytes[q];
            if is_break(byte) {
                break;
            }
            if byte == b':' && self.is_colon_indicator(q) {
                return Err(self.error_at(q, "mapping values are not allowed in this context"));
            }
            if byte == b'#' && q > start && is_inline_space(self.bytes[q - 1]) {
                has_comment = true;
                break;
            }
            q += char_len_at(self.src, q);
        }
        let mut end = q;
        while end > start && is_inline_space(self.bytes[end - 1]) {
            end -= 1;
        }
        Ok((end, q, has_comment))
    }

    fn parse_block_plain_scalar(&mut self, base: isize) -> Result<NodeId, ParseError> {
        let src = self.src;
        let start = self.pos;
        if start >= src.len() {
            return Err(self.error_at(start, "expected a scalar"));
        }
        let mut out = DecodedText::new();
        let mut last_end;
        let mut first = true;
        let mut pending_blanks = 0usize;
        let mut cursor = start;
        'lines: loop {
            let (line_end, raw_end, has_comment) = self.scan_block_plain_line(cursor)?;
            if first && line_end == cursor {
                return Err(self.error_at(start, "expected a scalar"));
            }
            let text = &src[cursor..line_end];
            if first {
                out.push_source(text, cursor);
                first = false;
            } else {
                if pending_blanks > 0 {
                    for _ in 0..pending_blanks {
                        out.push_char_at('\n', cursor);
                    }
                } else {
                    out.push_char_at(' ', cursor);
                }
                out.push_source(text, cursor);
            }
            last_end = line_end;
            if has_comment || raw_end >= src.len() || !is_break(self.bytes[raw_end]) {
                break 'lines;
            }
            let mut probe = self.break_end(raw_end);
            let mut blanks = 0usize;
            loop {
                if probe >= src.len() {
                    break 'lines;
                }
                let mut r = probe;
                while r < src.len() && is_inline_space(self.bytes[r]) {
                    r += 1;
                }
                if r >= src.len() {
                    break 'lines;
                }
                if is_break(self.bytes[r]) {
                    blanks += 1;
                    probe = self.break_end(r);
                    continue;
                }
                if self.bytes[r] == b'#' {
                    break 'lines;
                }
                if self.col(r) == 0 && (self.is_doc_start_at(r) || self.is_doc_end_at(r)) {
                    break 'lines;
                }
                let column = self.col(r);
                if column as isize <= base {
                    break 'lines;
                }
                cursor = r;
                pending_blanks = blanks;
                continue 'lines;
            }
        }
        self.pos = last_end;
        let span = self.span(start, last_end.max(start));
        self.push_plain_scalar(span, out)
    }

    fn parse_block_scalar(&mut self, base: isize) -> Result<NodeId, ParseError> {
        let src = self.src;
        let start = self.pos;
        let literal = self.bytes[start] == b'|';
        self.pos += 1;
        let mut chomp: i8 = 0;
        let mut explicit: Option<usize> = None;
        loop {
            if self.pos >= src.len() {
                break;
            }
            let byte = self.bytes[self.pos];
            if byte == b'-' && chomp == 0 {
                chomp = -1;
                self.pos += 1;
            } else if byte == b'+' && chomp == 0 {
                chomp = 1;
                self.pos += 1;
            } else if (b'1'..=b'9').contains(&byte) && explicit.is_none() {
                explicit = Some((byte - b'0') as usize);
                self.pos += 1;
            } else {
                break;
            }
        }
        self.skip_inline_spaces();
        if self.pos < src.len() && self.bytes[self.pos] == b'#' {
            self.pos = self.line_end(self.pos);
        }
        if self.pos < src.len() && !is_break(self.bytes[self.pos]) {
            return Err(self.error_at(self.pos, "invalid block scalar header"));
        }
        if self.pos < src.len() && is_break(self.bytes[self.pos]) {
            self.pos = self.break_end(self.pos);
        }
        let content_start = self.pos;

        let scalar_base = base.max(0) as usize;
        let mut content_indent: Option<usize> = explicit.map(|n| scalar_base + n);
        if content_indent.is_none() {
            let mut probe = content_start;
            while probe < src.len() {
                if self.is_doc_start_at(probe) || self.is_doc_end_at(probe) {
                    break;
                }
                let line_end = self.line_end(probe);
                let mut indent = 0usize;
                while probe + indent < line_end && self.bytes[probe + indent] == b' ' {
                    indent += 1;
                }
                if probe + indent < line_end {
                    if indent > scalar_base {
                        content_indent = Some(indent);
                    }
                    break;
                }
                if line_end >= src.len() {
                    break;
                }
                probe = self.break_end(line_end);
            }
        }

        let mut lines: Vec<(&str, usize, bool, usize)> = Vec::new();
        let mut scan = content_start;
        while scan < src.len() {
            if self.is_doc_start_at(scan) || self.is_doc_end_at(scan) {
                break;
            }
            let line_end = self.line_end(scan);
            let had_break = line_end < src.len();
            let mut indent = 0usize;
            while scan + indent < line_end && self.bytes[scan + indent] == b' ' {
                indent += 1;
            }
            if scan + indent == line_end {
                lines.push(("", scan, had_break, line_end));
                scan = if had_break {
                    self.break_end(line_end)
                } else {
                    line_end
                };
                continue;
            }
            let Some(ci) = content_indent else {
                break;
            };
            if indent < ci {
                break;
            }
            lines.push((&src[scan + ci..line_end], scan + ci, had_break, line_end));
            scan = if had_break {
                self.break_end(line_end)
            } else {
                line_end
            };
        }
        self.pos = scan;

        let mut raw = DecodedText::new();
        if literal {
            for (text, source_start, had_break, break_pos) in &lines {
                raw.push_source(text, *source_start);
                if *had_break {
                    raw.push_char_at('\n', *break_pos);
                }
            }
        } else {
            let mut core_end = lines.len();
            while core_end > 0 && lines[core_end - 1].0.is_empty() {
                core_end -= 1;
            }
            if core_end == 0 {
                for (_, _, had_break, break_pos) in &lines {
                    if *had_break {
                        raw.push_char_at('\n', *break_pos);
                    }
                }
            } else {
                let mut first = 0usize;
                while first < core_end && lines[first].0.is_empty() {
                    first += 1;
                }
                for (_, _, had_break, break_pos) in &lines[..first] {
                    if *had_break {
                        raw.push_char_at('\n', *break_pos);
                    }
                }
                raw.push_source(lines[first].0, lines[first].1);
                let mut i = first + 1;
                while i < core_end {
                    if lines[i].0.is_empty() {
                        let mut blanks = 0usize;
                        while i < core_end && lines[i].0.is_empty() {
                            blanks += 1;
                            i += 1;
                        }
                        let prev_more = is_more_indented(lines[i - blanks - 1].0);
                        let next_more = is_more_indented(lines[i].0);
                        let newlines = blanks + usize::from(prev_more || next_more);
                        for _ in 0..newlines {
                            raw.push_char_at('\n', lines[i - 1].3);
                        }
                        raw.push_source(lines[i].0, lines[i].1);
                        i += 1;
                    } else {
                        let prev_more = is_more_indented(lines[i - 1].0);
                        let cur_more = is_more_indented(lines[i].0);
                        if prev_more || cur_more {
                            raw.push_char_at('\n', lines[i].1);
                        } else {
                            raw.push_char_at(' ', lines[i].1);
                        }
                        raw.push_source(lines[i].0, lines[i].1);
                        i += 1;
                    }
                }
                if lines[core_end - 1].2 {
                    raw.push_char_at('\n', lines[core_end - 1].3);
                }
                for (_, _, had_break, break_pos) in &lines[core_end..] {
                    if *had_break {
                        raw.push_char_at('\n', *break_pos);
                    }
                }
            }
        }

        let text = match chomp {
            -1 => raw.text.trim_end_matches('\n').to_string(),
            0 => {
                let trimmed = raw.text.trim_end_matches('\n');
                if trimmed.is_empty() {
                    String::new()
                } else if raw.text.ends_with('\n') {
                    let mut clipped = trimmed.to_string();
                    clipped.push('\n');
                    clipped
                } else {
                    trimmed.to_string()
                }
            }
            _ => raw.text.clone(),
        };
        raw.text = text;
        let span = self.span(start, self.pos.max(start));
        let (text, points) = raw.into_parts(self.span_end(span));
        Ok(self.arena.push_str(span, text, points))
    }

    fn fold_quoted_break(&self, pos: usize, out: &mut DecodedText) -> usize {
        while out.text.ends_with(' ') || out.text.ends_with('\t') {
            out.pop_char();
        }
        let mut q = self.break_end(pos);
        let mut blanks = 0usize;
        loop {
            while q < self.bytes.len() && is_inline_space(self.bytes[q]) {
                q += 1;
            }
            if q < self.bytes.len() && is_break(self.bytes[q]) {
                blanks += 1;
                q = self.break_end(q);
            } else {
                break;
            }
        }
        if blanks == 0 {
            out.push_char_at(' ', pos);
        } else {
            for _ in 0..blanks {
                out.push_char_at('\n', pos);
            }
        }
        q
    }

    fn parse_hex_escape(
        &self,
        pos: usize,
        digits: usize,
        escape_start: usize,
    ) -> Result<(char, usize), ParseError> {
        let len = self.bytes.len();
        let mut q = pos;
        let mut value = 0u32;
        for _ in 0..digits {
            if q >= len {
                return Err(self.error_at(escape_start, "incomplete escape sequence"));
            }
            let digit = match self.bytes[q] {
                b'0'..=b'9' => (self.bytes[q] - b'0') as u32,
                b'a'..=b'f' => (self.bytes[q] - b'a' + 10) as u32,
                b'A'..=b'F' => (self.bytes[q] - b'A' + 10) as u32,
                _ => return Err(self.error_at(escape_start, "invalid escape sequence")),
            };
            value = value * 16 + digit;
            q += 1;
        }
        match char::from_u32(value) {
            Some(ch) => Ok((ch, q)),
            None => Err(self.error_at(escape_start, "invalid unicode escape")),
        }
    }

    fn parse_quoted_scalar_text(&mut self) -> Result<(DecodedText, SourceSpan), ParseError> {
        let src = self.src;
        let len = src.len();
        let start = self.pos;
        if start >= len {
            return Err(self.error_at(start, "expected a quoted scalar"));
        }
        let quote = self.bytes[start];
        let mut out = DecodedText::new();
        let mut p = start + 1;
        if quote == b'\'' {
            loop {
                if p >= len {
                    return Err(self.error_at(start, "unterminated single-quoted scalar"));
                }
                let byte = self.bytes[p];
                if byte == b'\'' {
                    if p + 1 < len && self.bytes[p + 1] == b'\'' {
                        out.push_char_at('\'', p);
                        p += 2;
                    } else {
                        p += 1;
                        break;
                    }
                } else if is_break(byte) {
                    p = self.fold_quoted_break(p, &mut out);
                } else {
                    let ch = match src[p..].chars().next() {
                        Some(ch) => ch,
                        None => break,
                    };
                    out.push_char_at(ch, p);
                    p += ch.len_utf8();
                }
            }
        } else {
            loop {
                if p >= len {
                    return Err(self.error_at(start, "unterminated double-quoted scalar"));
                }
                let byte = self.bytes[p];
                if byte == b'"' {
                    p += 1;
                    break;
                }
                if byte == b'\\' {
                    let escape_start = p;
                    if p + 1 >= len {
                        return Err(self.error_at(escape_start, "unterminated escape sequence"));
                    }
                    let escaped = self.bytes[p + 1];
                    if is_break(escaped) {
                        p = self.break_end(p + 1);
                        while p < len {
                            if is_inline_space(self.bytes[p]) {
                                p += 1;
                            } else if is_break(self.bytes[p]) {
                                p = self.break_end(p);
                            } else {
                                break;
                            }
                        }
                        continue;
                    }
                    match escaped {
                        b'0' => {
                            out.push_char_at('\0', escape_start);
                            p += 2;
                        }
                        b'a' => {
                            out.push_char_at('\u{7}', escape_start);
                            p += 2;
                        }
                        b'b' => {
                            out.push_char_at('\u{8}', escape_start);
                            p += 2;
                        }
                        b't' => {
                            out.push_char_at('\t', escape_start);
                            p += 2;
                        }
                        b'n' => {
                            out.push_char_at('\n', escape_start);
                            p += 2;
                        }
                        b'v' => {
                            out.push_char_at('\u{b}', escape_start);
                            p += 2;
                        }
                        b'f' => {
                            out.push_char_at('\u{c}', escape_start);
                            p += 2;
                        }
                        b'r' => {
                            out.push_char_at('\r', escape_start);
                            p += 2;
                        }
                        b'e' => {
                            out.push_char_at('\u{1b}', escape_start);
                            p += 2;
                        }
                        b' ' => {
                            out.push_char_at(' ', escape_start);
                            p += 2;
                        }
                        b'"' => {
                            out.push_char_at('"', escape_start);
                            p += 2;
                        }
                        b'/' => {
                            out.push_char_at('/', escape_start);
                            p += 2;
                        }
                        b'\\' => {
                            out.push_char_at('\\', escape_start);
                            p += 2;
                        }
                        b'N' => {
                            out.push_char_at('\u{85}', escape_start);
                            p += 2;
                        }
                        b'_' => {
                            out.push_char_at('\u{a0}', escape_start);
                            p += 2;
                        }
                        b'L' => {
                            out.push_char_at('\u{2028}', escape_start);
                            p += 2;
                        }
                        b'P' => {
                            out.push_char_at('\u{2029}', escape_start);
                            p += 2;
                        }
                        b'x' | b'u' | b'U' => {
                            let digits = match escaped {
                                b'x' => 2,
                                b'u' => 4,
                                _ => 8,
                            };
                            let (ch, next) = self.parse_hex_escape(p + 2, digits, escape_start)?;
                            out.push_char_at(ch, escape_start);
                            p = next;
                        }
                        _ => {
                            return Err(self.error_at(escape_start, "invalid escape sequence"));
                        }
                    }
                } else if is_break(byte) {
                    p = self.fold_quoted_break(p, &mut out);
                } else {
                    let ch = match src[p..].chars().next() {
                        Some(ch) => ch,
                        None => break,
                    };
                    out.push_char_at(ch, p);
                    p += ch.len_utf8();
                }
            }
        }
        self.pos = p;
        Ok((out, self.span(start, p)))
    }

    fn parse_quoted_scalar_node(&mut self) -> Result<NodeId, ParseError> {
        let (decoded, span) = self.parse_quoted_scalar_text()?;
        let (text, points) = decoded.into_parts(self.span_end(span));
        Ok(self.arena.push_str(span, text, points))
    }

    fn parse_flow_node(&mut self) -> Result<NodeId, ParseError> {
        enum Task {
            Node,
            Seq {
                start: usize,
                items: Vec<NodeId>,
                awaiting: bool,
            },
            Map {
                start: usize,
                entries: Vec<(Box<str>, NodeId)>,
                seen: HashSet<Box<str>>,
                awaiting_key: Option<Box<str>>,
            },
        }
        let mut tasks = vec![Task::Node];
        let mut values: Vec<NodeId> = Vec::new();
        while let Some(task) = tasks.pop() {
            match task {
                Task::Node => {
                    self.skip_flow_ws();
                    let start = self.pos;
                    if start >= self.bytes.len() {
                        return Err(self.error_at(start, "expected a flow node"));
                    }
                    match self.bytes[start] {
                        b'[' => {
                            self.pos = start + 1;
                            self.skip_flow_ws();
                            if self.pos < self.bytes.len() && self.bytes[self.pos] == b']' {
                                self.pos += 1;
                                let node =
                                    self.arena.push_seq(self.span(start, self.pos), Vec::new());
                                values.push(node);
                            } else {
                                tasks.push(Task::Seq {
                                    start,
                                    items: Vec::new(),
                                    awaiting: false,
                                });
                            }
                        }
                        b'{' => {
                            self.pos = start + 1;
                            self.skip_flow_ws();
                            if self.pos < self.bytes.len() && self.bytes[self.pos] == b'}' {
                                self.pos += 1;
                                let node = self
                                    .arena
                                    .push_records(self.span(start, self.pos), Vec::new());
                                values.push(node);
                            } else {
                                tasks.push(Task::Map {
                                    start,
                                    entries: Vec::new(),
                                    seen: HashSet::new(),
                                    awaiting_key: None,
                                });
                            }
                        }
                        b'\'' | b'"' => {
                            let node = self.parse_quoted_scalar_node()?;
                            values.push(node);
                        }
                        b'&' | b'*' | b'!' => return Err(self.node_property_error(start)),
                        b']' | b'}' | b',' => {
                            return Err(self.error_at(start, "unexpected flow indicator"));
                        }
                        _ => {
                            let (decoded, span) = self.scan_flow_plain_scalar()?;
                            let node = self.push_plain_scalar(span, decoded)?;
                            values.push(node);
                        }
                    }
                }
                Task::Seq {
                    start,
                    mut items,
                    awaiting,
                } => {
                    if awaiting {
                        let item = values.pop().expect("flow sequence item");
                        items.push(item);
                        self.skip_flow_ws();
                        if self.pos >= self.bytes.len() {
                            return Err(self.error_at(start, "unterminated flow sequence"));
                        }
                        match self.bytes[self.pos] {
                            b',' => {
                                self.pos += 1;
                                self.skip_flow_ws();
                                if self.pos < self.bytes.len() && self.bytes[self.pos] == b']' {
                                    self.pos += 1;
                                    let node =
                                        self.arena.push_seq(self.span(start, self.pos), items);
                                    values.push(node);
                                } else {
                                    if self.pos >= self.bytes.len() {
                                        return Err(
                                            self.error_at(start, "unterminated flow sequence")
                                        );
                                    }
                                    tasks.push(Task::Seq {
                                        start,
                                        items,
                                        awaiting: false,
                                    });
                                }
                            }
                            b']' => {
                                self.pos += 1;
                                let node = self.arena.push_seq(self.span(start, self.pos), items);
                                values.push(node);
                            }
                            _ => {
                                return Err(
                                    self.error_at(self.pos, "expected ',' or ']' in flow sequence")
                                );
                            }
                        }
                    } else {
                        if self.pos >= self.bytes.len() {
                            return Err(self.error_at(start, "unterminated flow sequence"));
                        }
                        tasks.push(Task::Seq {
                            start,
                            items,
                            awaiting: true,
                        });
                        tasks.push(Task::Node);
                    }
                }
                Task::Map {
                    start,
                    mut entries,
                    mut seen,
                    mut awaiting_key,
                } => {
                    let mut post_value = false;
                    'map: loop {
                        if let Some(key) = awaiting_key.take() {
                            let value = values.pop().expect("flow mapping value");
                            entries.push((key, value));
                            post_value = true;
                        }
                        if post_value {
                            post_value = false;
                            self.skip_flow_ws();
                            if self.pos >= self.bytes.len() {
                                return Err(self.error_at(start, "unterminated flow mapping"));
                            }
                            match self.bytes[self.pos] {
                                b',' => {
                                    self.pos += 1;
                                    self.skip_flow_ws();
                                    if self.pos < self.bytes.len() && self.bytes[self.pos] == b'}' {
                                        self.pos += 1;
                                        let node = self
                                            .arena
                                            .push_records(self.span(start, self.pos), entries);
                                        values.push(node);
                                        break 'map;
                                    }
                                    if self.pos >= self.bytes.len() {
                                        return Err(
                                            self.error_at(start, "unterminated flow mapping")
                                        );
                                    }
                                    continue;
                                }
                                b'}' => {
                                    self.pos += 1;
                                    let node = self
                                        .arena
                                        .push_records(self.span(start, self.pos), entries);
                                    values.push(node);
                                    break 'map;
                                }
                                _ => {
                                    return Err(self.error_at(
                                        self.pos,
                                        "expected ',' or '}' in flow mapping",
                                    ));
                                }
                            }
                        }

                        let key_start = self.pos;
                        if key_start >= self.bytes.len() {
                            return Err(self.error_at(start, "unterminated flow mapping"));
                        }
                        let plain = self.bytes[key_start] != b'\'' && self.bytes[key_start] != b'"';
                        let (key_text, key_span) = match self.bytes[key_start] {
                            b'&' | b'*' | b'!' => return Err(self.node_property_error(key_start)),
                            b'[' | b'{' => {
                                return Err(
                                    self.error_at(key_start, "mapping keys must be scalars")
                                );
                            }
                            b']' | b'}' | b',' => {
                                return Err(self.error_at(key_start, "unexpected flow indicator"));
                            }
                            b'\'' | b'"' => {
                                let (decoded, span) = self.parse_quoted_scalar_text()?;
                                (decoded.text.into_boxed_str(), span)
                            }
                            _ => {
                                let (decoded, span) = self.scan_flow_plain_scalar()?;
                                (decoded.text.into_boxed_str(), span)
                            }
                        };
                        if plain && key_text.as_ref() == "<<" {
                            return Err(
                                self.error_at(key_span.start, "merge keys are not supported")
                            );
                        }
                        if seen.contains(key_text.as_ref()) {
                            return Err(self.error_at(
                                key_span.start,
                                format!("duplicate mapping key `{key_text}`"),
                            ));
                        }
                        seen.insert(key_text.clone());
                        self.skip_flow_ws();
                        if self.pos >= self.bytes.len() || self.bytes[self.pos] != b':' {
                            return Err(self.error_at(self.pos, "expected ':' in flow mapping"));
                        }
                        self.pos += 1;
                        self.skip_flow_ws();
                        if self.pos >= self.bytes.len() {
                            return Err(self.error_at(start, "unterminated flow mapping"));
                        }
                        if self.bytes[self.pos] == b',' || self.bytes[self.pos] == b'}' {
                            let value = self.null_node(self.pos);
                            entries.push((key_text, value));
                            post_value = true;
                        } else {
                            tasks.push(Task::Map {
                                start,
                                entries,
                                seen,
                                awaiting_key: Some(key_text),
                            });
                            tasks.push(Task::Node);
                            break 'map;
                        }
                    }
                }
            }
        }
        Ok(values.pop().expect("the flow root node was parsed"))
    }

    fn scan_flow_plain_scalar(&mut self) -> Result<(DecodedText, SourceSpan), ParseError> {
        let src = self.src;
        let len = src.len();
        let start = self.pos;
        if start >= len {
            return Err(self.error_at(start, "expected a scalar"));
        }
        let mut out = DecodedText::new();
        let mut last_end;
        let mut first = true;
        let mut pending_blanks = 0usize;
        let mut cursor = start;
        'lines: loop {
            let mut q = cursor;
            let mut stopped = false;
            let mut has_comment = false;
            while q < len {
                let byte = self.bytes[q];
                if is_break(byte) {
                    break;
                }
                if is_flow_indicator(byte) {
                    stopped = true;
                    break;
                }
                if byte == b':' && self.is_colon_indicator(q) {
                    stopped = true;
                    break;
                }
                if byte == b'#' && q > cursor && is_inline_space(self.bytes[q - 1]) {
                    has_comment = true;
                    break;
                }
                q += char_len_at(src, q);
            }
            let mut line_end = q;
            while line_end > cursor && is_inline_space(self.bytes[line_end - 1]) {
                line_end -= 1;
            }
            if first && line_end == cursor {
                return Err(self.error_at(start, "expected a scalar"));
            }
            let text = &src[cursor..line_end];
            if first {
                out.push_source(text, cursor);
                first = false;
            } else {
                if pending_blanks > 0 {
                    for _ in 0..pending_blanks {
                        out.push_char_at('\n', cursor);
                    }
                } else {
                    out.push_char_at(' ', cursor);
                }
                out.push_source(text, cursor);
            }
            last_end = line_end;
            if stopped || has_comment || q >= len || !is_break(self.bytes[q]) {
                break 'lines;
            }
            let mut probe = self.break_end(q);
            let mut blanks = 0usize;
            loop {
                if probe >= len {
                    break 'lines;
                }
                let mut r = probe;
                while r < len && is_inline_space(self.bytes[r]) {
                    r += 1;
                }
                if r >= len {
                    break 'lines;
                }
                if is_break(self.bytes[r]) {
                    blanks += 1;
                    probe = self.break_end(r);
                    continue;
                }
                if self.bytes[r] == b'#' {
                    break 'lines;
                }
                let byte = self.bytes[r];
                if is_flow_indicator(byte) {
                    break 'lines;
                }
                if byte == b':' && self.is_colon_indicator(r) {
                    break 'lines;
                }
                if self.col(r) == 0 && (self.is_doc_start_at(r) || self.is_doc_end_at(r)) {
                    break 'lines;
                }
                cursor = r;
                pending_blanks = blanks;
                continue 'lines;
            }
        }
        self.pos = last_end;
        Ok((out, self.span(start, last_end.max(start))))
    }
}

#[cfg(test)]
mod tests {
    use super::parse;
    use crate::node::{NodeArena, NodeKind};

    #[test]
    fn rejects_deep_flow_nesting_without_stack_overflow() {
        let depth = 20_000;
        let source = format!("{}1{}", "[".repeat(depth), "]".repeat(depth));
        let mut arena = NodeArena::new();
        let root = parse(&source, &mut arena).expect("deep flow nesting parses");
        let mut node = root;
        for _ in 0..depth {
            assert_eq!(arena.kind(node), NodeKind::Seq);
            node = arena.sequence(node).unwrap()[0];
        }
        assert_eq!(arena.u32(node).unwrap(), 1);
    }
}
