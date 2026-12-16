//! A small dependency-free YAML 1.2 core-schema parser for content packs.

use std::fmt;

const MAX_DEPTH: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScalarKind {
    Null,
    Bool,
    Int,
    Float,
    String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scalar {
    pub kind: ScalarKind,
    pub text: Box<str>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NodeKind {
    Scalar(Scalar),
    Sequence(Vec<ParsedNode>),
    Mapping(Vec<(ParsedNode, ParsedNode)>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParsedNode {
    pub span: Span,
    pub kind: NodeKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub message: Box<str>,
    pub span: Span,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

pub fn parse(source: &str) -> Result<ParsedNode, ParseError> {
    Parser::new(source).parse_document()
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

fn resolve_plain_scalar(text: &str) -> ScalarKind {
    if text.is_empty() || text == "~" || text == "null" || text == "Null" || text == "NULL" {
        return ScalarKind::Null;
    }
    if matches!(text, "true" | "True" | "TRUE" | "false" | "False" | "FALSE") {
        return ScalarKind::Bool;
    }
    if is_core_int(text) {
        return ScalarKind::Int;
    }
    if is_core_float(text) {
        return ScalarKind::Float;
    }
    ScalarKind::String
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

struct Parser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        Parser {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            depth: 0,
        }
    }

    fn mk_err(&self, message: &str, start: usize, end: usize) -> ParseError {
        let len = self.bytes.len();
        let start = start.min(len);
        let end = end.min(len).max(start);
        ParseError {
            message: message.into(),
            span: Span { start, end },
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

    fn null_node(&self, at: usize) -> ParsedNode {
        let at = at.min(self.bytes.len());
        ParsedNode {
            span: Span { start: at, end: at },
            kind: NodeKind::Scalar(Scalar {
                kind: ScalarKind::Null,
                text: "".into(),
            }),
        }
    }

    fn empty_document_node(&self) -> ParsedNode {
        ParsedNode {
            span: Span {
                start: 0,
                end: self.bytes.len(),
            },
            kind: NodeKind::Scalar(Scalar {
                kind: ScalarKind::Null,
                text: "".into(),
            }),
        }
    }

    fn node_property_error(&self, at: usize) -> ParseError {
        let message = match self.bytes.get(at) {
            Some(&b'&') => "anchors are not supported",
            Some(&b'*') => "aliases are not supported",
            Some(&b'!') => "tags are not supported",
            _ => "unsupported node property",
        };
        self.mk_err(message, at, at + 1)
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

    fn parse_document(&mut self) -> Result<ParsedNode, ParseError> {
        if self.src.starts_with('\u{feff}') {
            self.pos = 3;
        }
        self.skip_blank_and_comments();
        if self.pos >= self.bytes.len() {
            return Ok(self.empty_document_node());
        }
        if self.is_directive_line(self.pos) {
            return Err(self.mk_err(
                "directives are not supported",
                self.pos,
                self.line_end(self.pos),
            ));
        }
        let root;
        if self.is_doc_start_at(self.pos) {
            self.pos += 3;
            self.skip_inline_spaces();
            if self.pos < self.bytes.len() && self.bytes[self.pos] == b'#' {
                self.pos = self.line_end(self.pos);
            }
            if self.pos < self.bytes.len() && !is_break(self.bytes[self.pos]) {
                root = self.parse_block_node(self.pos, 0, -1)?;
            } else {
                if self.pos < self.bytes.len() && is_break(self.bytes[self.pos]) {
                    self.pos = self.break_end(self.pos);
                }
                self.skip_blank_and_comments();
                if self.pos >= self.bytes.len()
                    || self.is_doc_start_at(self.pos)
                    || self.is_doc_end_at(self.pos)
                {
                    root = self.empty_document_node();
                } else {
                    if self.is_directive_line(self.pos) {
                        return Err(self.mk_err(
                            "directives are not supported",
                            self.pos,
                            self.line_end(self.pos),
                        ));
                    }
                    let indent = self.col(self.pos);
                    root = self.parse_block_node(self.pos, indent, -1)?;
                }
            }
        } else if self.is_doc_end_at(self.pos) {
            root = self.empty_document_node();
        } else {
            let indent = self.col(self.pos);
            root = self.parse_block_node(self.pos, indent, -1)?;
        }

        self.skip_blank_and_comments();
        if self.pos >= self.bytes.len() {
            return Ok(root);
        }
        if self.is_doc_start_at(self.pos) {
            return Err(self.mk_err(
                "multiple documents are not supported",
                self.pos,
                self.pos + 3,
            ));
        }
        if self.is_doc_end_at(self.pos) {
            self.pos += 3;
            self.skip_inline_spaces();
            if self.pos < self.bytes.len() && self.bytes[self.pos] == b'#' {
                self.pos = self.line_end(self.pos);
            }
            if self.pos < self.bytes.len() && !is_break(self.bytes[self.pos]) {
                return Err(self.mk_err(
                    "unexpected content after document end marker",
                    self.pos,
                    self.line_end(self.pos),
                ));
            }
            if self.pos < self.bytes.len() && is_break(self.bytes[self.pos]) {
                self.pos = self.break_end(self.pos);
            }
            self.skip_blank_and_comments();
            if self.pos >= self.bytes.len() {
                return Ok(root);
            }
            if self.is_doc_start_at(self.pos) || self.is_doc_end_at(self.pos) {
                return Err(self.mk_err(
                    "multiple documents are not supported",
                    self.pos,
                    (self.pos + 3).min(self.bytes.len()),
                ));
            }
            return Err(self.mk_err(
                "unexpected content after document root",
                self.pos,
                self.line_end(self.pos),
            ));
        }
        Err(self.mk_err(
            "unexpected content after document root",
            self.pos,
            self.line_end(self.pos),
        ))
    }

    fn parse_block_node(
        &mut self,
        pos: usize,
        indent: usize,
        base: isize,
    ) -> Result<ParsedNode, ParseError> {
        self.pos = pos;
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.depth -= 1;
            return Err(self.mk_err("nesting is too deep", pos, pos));
        }
        let result = self.parse_block_node_inner(indent, base);
        self.depth -= 1;
        result
    }

    fn parse_block_node_inner(
        &mut self,
        indent: usize,
        base: isize,
    ) -> Result<ParsedNode, ParseError> {
        let len = self.bytes.len();
        if self.pos >= len {
            return Err(self.mk_err("expected a node", self.pos, self.pos));
        }
        let start = self.pos;
        match self.bytes[start] {
            b'&' | b'*' | b'!' => return Err(self.node_property_error(start)),
            _ => {}
        }
        if self.is_seq_entry(start) {
            return self.parse_block_sequence(indent);
        }
        if self.bytes[start] == b'|' || self.bytes[start] == b'>' {
            return self.parse_block_scalar(base);
        }
        if self.looks_like_block_mapping(start) {
            return self.parse_block_mapping(indent);
        }
        match self.bytes[start] {
            b'[' | b'{' => self.parse_flow_node(),
            b'\'' | b'"' => self.parse_quoted_scalar(),
            _ => self.parse_block_plain_scalar(base),
        }
    }

    fn parse_block_sequence(&mut self, indent: usize) -> Result<ParsedNode, ParseError> {
        let start = self.pos;
        let mut items = Vec::new();
        let mut last_end;
        loop {
            if !self.is_seq_entry(self.pos) {
                return Err(self.mk_err(
                    "expected a block sequence entry",
                    self.pos,
                    self.line_end(self.pos),
                ));
            }
            let dash = self.pos;
            self.pos += 1;
            self.skip_inline_spaces();
            let item;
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
                    item = self.null_node(dash + 1);
                } else {
                    let column = self.col(self.pos);
                    if column > indent {
                        item = self.parse_block_node(self.pos, column, indent as isize)?;
                    } else {
                        item = self.null_node(dash + 1);
                    }
                }
            } else {
                let column = self.col(self.pos);
                item = self.parse_block_node(self.pos, column, indent as isize)?;
            }
            last_end = item.span.end;
            items.push(item);
            self.skip_blank_and_comments();
            if self.pos >= self.bytes.len() {
                break;
            }
            if self.is_doc_start_at(self.pos) || self.is_doc_end_at(self.pos) {
                break;
            }
            let column = self.col(self.pos);
            if column < indent {
                break;
            }
            if column > indent {
                return Err(self.mk_err(
                    "unexpected indentation",
                    self.pos,
                    self.line_end(self.pos),
                ));
            }
            if self.is_seq_entry(self.pos) {
                continue;
            }
            break;
        }
        Ok(ParsedNode {
            span: Span {
                start,
                end: last_end.max(start + 1).min(self.bytes.len()),
            },
            kind: NodeKind::Sequence(items),
        })
    }

    fn parse_block_mapping(&mut self, indent: usize) -> Result<ParsedNode, ParseError> {
        let start = self.pos;
        let mut entries = Vec::new();
        let mut seen: Vec<Box<str>> = Vec::new();
        let mut last_end;
        loop {
            if self.is_seq_entry(self.pos) {
                return Err(self.mk_err(
                    "expected a mapping key",
                    self.pos,
                    self.line_end(self.pos),
                ));
            }
            let (key, plain) = self.parse_block_mapping_key()?;
            let key_text: Box<str> = match &key.kind {
                NodeKind::Scalar(scalar) => scalar.text.clone(),
                _ => {
                    return Err(self.mk_err(
                        "mapping keys must be scalars",
                        key.span.start,
                        key.span.end,
                    ));
                }
            };
            self.skip_inline_spaces();
            if self.pos >= self.bytes.len() || self.bytes[self.pos] != b':' {
                return Err(self.mk_err(
                    "expected ':' after mapping key",
                    key.span.start,
                    self.line_end(self.pos),
                ));
            }
            let colon = self.pos;
            self.pos += 1;
            if plain && key_text.as_ref() == "<<" {
                return Err(self.mk_err(
                    "merge keys are not supported",
                    key.span.start,
                    key.span.end,
                ));
            }
            if seen
                .iter()
                .any(|seen_key| seen_key.as_ref() == key_text.as_ref())
            {
                return Err(self.mk_err("duplicate mapping key", key.span.start, key.span.end));
            }
            seen.push(key_text);
            self.skip_inline_spaces();
            let value;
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
                    value = self.null_node(colon + 1);
                } else {
                    let column = self.col(self.pos);
                    if column < indent {
                        value = self.null_node(colon + 1);
                    } else if column == indent {
                        if self.is_seq_entry(self.pos) {
                            value = self.parse_block_sequence(indent)?;
                        } else {
                            value = self.null_node(colon + 1);
                        }
                    } else {
                        value = self.parse_block_node(self.pos, column, indent as isize)?;
                    }
                }
            } else {
                value = self.parse_inline_mapping_value(indent)?;
            }
            last_end = value.span.end;
            entries.push((key, value));
            self.skip_blank_and_comments();
            if self.pos >= self.bytes.len() {
                break;
            }
            if self.is_doc_start_at(self.pos) || self.is_doc_end_at(self.pos) {
                break;
            }
            let column = self.col(self.pos);
            if column < indent {
                break;
            }
            if column > indent {
                return Err(self.mk_err(
                    "unexpected indentation",
                    self.pos,
                    self.line_end(self.pos),
                ));
            }
            if self.is_seq_entry(self.pos) {
                break;
            }
            if !self.looks_like_block_mapping(self.pos) {
                return Err(self.mk_err(
                    "expected ':' in mapping entry",
                    self.pos,
                    self.line_end(self.pos),
                ));
            }
        }
        Ok(ParsedNode {
            span: Span {
                start,
                end: last_end.max(start),
            },
            kind: NodeKind::Mapping(entries),
        })
    }

    fn parse_block_mapping_key(&mut self) -> Result<(ParsedNode, bool), ParseError> {
        let start = self.pos;
        if start >= self.bytes.len() {
            return Err(self.mk_err("expected a mapping key", start, start));
        }
        match self.bytes[start] {
            b'&' | b'*' | b'!' => Err(self.node_property_error(start)),
            b'[' | b'{' => {
                Err(self.mk_err("mapping keys must be scalars", start, self.line_end(start)))
            }
            b'\'' | b'"' => {
                let key = self.parse_quoted_scalar()?;
                Ok((key, false))
            }
            b'|' | b'>' => Err(self.mk_err(
                "mapping keys must be single-line scalars",
                start,
                self.line_end(start),
            )),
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
                    return Err(self.mk_err("expected ':' after mapping key", start, p));
                };
                let mut end = colon;
                while end > start && is_inline_space(self.bytes[end - 1]) {
                    end -= 1;
                }
                let text = &src[start..end];
                let kind = resolve_plain_scalar(text);
                let node = ParsedNode {
                    span: Span { start, end },
                    kind: NodeKind::Scalar(Scalar {
                        kind,
                        text: text.into(),
                    }),
                };
                self.pos = colon;
                Ok((node, true))
            }
        }
    }

    fn parse_inline_mapping_value(
        &mut self,
        parent_indent: usize,
    ) -> Result<ParsedNode, ParseError> {
        let start = self.pos;
        if start >= self.bytes.len() {
            return Err(self.mk_err("expected a value", start, start));
        }
        match self.bytes[start] {
            b'&' | b'*' | b'!' => Err(self.node_property_error(start)),
            b'[' | b'{' => self.parse_flow_node(),
            b'\'' | b'"' => self.parse_quoted_scalar(),
            b'|' | b'>' => self.parse_block_scalar(parent_indent as isize),
            b'-' if self.is_seq_entry(start) => Err(self.mk_err(
                "block sequence entries are not allowed here",
                start,
                start + 1,
            )),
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
                return Err(self.mk_err(
                    "mapping values are not allowed in this context",
                    q,
                    q + 1,
                ));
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

    fn parse_block_plain_scalar(&mut self, base: isize) -> Result<ParsedNode, ParseError> {
        let src = self.src;
        let start = self.pos;
        if start >= src.len() {
            return Err(self.mk_err("expected a scalar", start, start));
        }
        let mut out = String::new();
        let mut last_end;
        let mut first = true;
        let mut pending_blanks = 0usize;
        let mut cursor = start;
        'lines: loop {
            let (line_end, raw_end, has_comment) = self.scan_block_plain_line(cursor)?;
            if first && line_end == cursor {
                return Err(self.mk_err("expected a scalar", start, raw_end));
            }
            let text = &src[cursor..line_end];
            if first {
                out.push_str(text);
                first = false;
            } else {
                if pending_blanks > 0 {
                    for _ in 0..pending_blanks {
                        out.push('\n');
                    }
                } else {
                    out.push(' ');
                }
                out.push_str(text);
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
        let kind = resolve_plain_scalar(&out);
        Ok(ParsedNode {
            span: Span {
                start,
                end: last_end.max(start),
            },
            kind: NodeKind::Scalar(Scalar {
                kind,
                text: out.into_boxed_str(),
            }),
        })
    }

    fn parse_block_scalar(&mut self, base: isize) -> Result<ParsedNode, ParseError> {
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
            return Err(self.mk_err(
                "invalid block scalar header",
                self.pos,
                self.line_end(self.pos),
            ));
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

        let mut lines: Vec<(&str, bool)> = Vec::new();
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
                lines.push(("", had_break));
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
            lines.push((&src[scan + ci..line_end], had_break));
            scan = if had_break {
                self.break_end(line_end)
            } else {
                line_end
            };
        }
        self.pos = scan;

        let raw = if literal {
            let mut raw = String::new();
            for (text, had_break) in &lines {
                raw.push_str(text);
                if *had_break {
                    raw.push('\n');
                }
            }
            raw
        } else {
            let mut core_end = lines.len();
            while core_end > 0 && lines[core_end - 1].0.is_empty() {
                core_end -= 1;
            }
            let mut raw = String::new();
            if core_end == 0 {
                for (_, had_break) in &lines {
                    if *had_break {
                        raw.push('\n');
                    }
                }
            } else {
                let mut first = 0usize;
                while first < core_end && lines[first].0.is_empty() {
                    first += 1;
                }
                for (_, had_break) in &lines[..first] {
                    if *had_break {
                        raw.push('\n');
                    }
                }
                raw.push_str(lines[first].0);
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
                            raw.push('\n');
                        }
                        raw.push_str(lines[i].0);
                        i += 1;
                    } else {
                        let prev_more = is_more_indented(lines[i - 1].0);
                        let cur_more = is_more_indented(lines[i].0);
                        if prev_more || cur_more {
                            raw.push('\n');
                        } else {
                            raw.push(' ');
                        }
                        raw.push_str(lines[i].0);
                        i += 1;
                    }
                }
                if lines[core_end - 1].1 {
                    raw.push('\n');
                }
                for (_, had_break) in &lines[core_end..] {
                    if *had_break {
                        raw.push('\n');
                    }
                }
            }
            raw
        };

        let text = match chomp {
            -1 => raw.trim_end_matches('\n').to_string(),
            0 => {
                let trimmed = raw.trim_end_matches('\n');
                if trimmed.is_empty() {
                    String::new()
                } else if raw.ends_with('\n') {
                    let mut clipped = trimmed.to_string();
                    clipped.push('\n');
                    clipped
                } else {
                    trimmed.to_string()
                }
            }
            _ => raw,
        };
        Ok(ParsedNode {
            span: Span {
                start,
                end: self.pos.max(start),
            },
            kind: NodeKind::Scalar(Scalar {
                kind: ScalarKind::String,
                text: text.into_boxed_str(),
            }),
        })
    }

    fn fold_quoted_break(&self, pos: usize, out: &mut String) -> usize {
        while out.ends_with(' ') || out.ends_with('\t') {
            out.pop();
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
            out.push(' ');
        } else {
            for _ in 0..blanks {
                out.push('\n');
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
                return Err(self.mk_err("incomplete escape sequence", escape_start, len));
            }
            let digit = match self.bytes[q] {
                b'0'..=b'9' => (self.bytes[q] - b'0') as u32,
                b'a'..=b'f' => (self.bytes[q] - b'a' + 10) as u32,
                b'A'..=b'F' => (self.bytes[q] - b'A' + 10) as u32,
                _ => {
                    return Err(self.mk_err(
                        "invalid escape sequence",
                        escape_start,
                        (q + 1).min(len),
                    ));
                }
            };
            value = value * 16 + digit;
            q += 1;
        }
        match char::from_u32(value) {
            Some(ch) => Ok((ch, q)),
            None => Err(self.mk_err("invalid unicode escape", escape_start, q)),
        }
    }

    fn parse_quoted_scalar(&mut self) -> Result<ParsedNode, ParseError> {
        let src = self.src;
        let len = src.len();
        let start = self.pos;
        if start >= len {
            return Err(self.mk_err("expected a quoted scalar", start, start));
        }
        let quote = self.bytes[start];
        let mut out = String::new();
        let mut p = start + 1;
        if quote == b'\'' {
            loop {
                if p >= len {
                    return Err(self.mk_err("unterminated single-quoted scalar", start, len));
                }
                let byte = self.bytes[p];
                if byte == b'\'' {
                    if p + 1 < len && self.bytes[p + 1] == b'\'' {
                        out.push('\'');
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
                    out.push(ch);
                    p += ch.len_utf8();
                }
            }
        } else {
            loop {
                if p >= len {
                    return Err(self.mk_err("unterminated double-quoted scalar", start, len));
                }
                let byte = self.bytes[p];
                if byte == b'"' {
                    p += 1;
                    break;
                }
                if byte == b'\\' {
                    let escape_start = p;
                    if p + 1 >= len {
                        return Err(self.mk_err("unterminated escape sequence", escape_start, len));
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
                            out.push('\0');
                            p += 2;
                        }
                        b'a' => {
                            out.push('\u{7}');
                            p += 2;
                        }
                        b'b' => {
                            out.push('\u{8}');
                            p += 2;
                        }
                        b't' => {
                            out.push('\t');
                            p += 2;
                        }
                        b'n' => {
                            out.push('\n');
                            p += 2;
                        }
                        b'v' => {
                            out.push('\u{b}');
                            p += 2;
                        }
                        b'f' => {
                            out.push('\u{c}');
                            p += 2;
                        }
                        b'r' => {
                            out.push('\r');
                            p += 2;
                        }
                        b'e' => {
                            out.push('\u{1b}');
                            p += 2;
                        }
                        b' ' => {
                            out.push(' ');
                            p += 2;
                        }
                        b'"' => {
                            out.push('"');
                            p += 2;
                        }
                        b'/' => {
                            out.push('/');
                            p += 2;
                        }
                        b'\\' => {
                            out.push('\\');
                            p += 2;
                        }
                        b'N' => {
                            out.push('\u{85}');
                            p += 2;
                        }
                        b'_' => {
                            out.push('\u{a0}');
                            p += 2;
                        }
                        b'L' => {
                            out.push('\u{2028}');
                            p += 2;
                        }
                        b'P' => {
                            out.push('\u{2029}');
                            p += 2;
                        }
                        b'x' | b'u' | b'U' => {
                            let digits = match escaped {
                                b'x' => 2,
                                b'u' => 4,
                                _ => 8,
                            };
                            let (ch, next) = self.parse_hex_escape(p + 2, digits, escape_start)?;
                            out.push(ch);
                            p = next;
                        }
                        _ => {
                            return Err(self.mk_err(
                                "invalid escape sequence",
                                escape_start,
                                (escape_start + 2).min(len),
                            ));
                        }
                    }
                } else if is_break(byte) {
                    p = self.fold_quoted_break(p, &mut out);
                } else {
                    let ch = match src[p..].chars().next() {
                        Some(ch) => ch,
                        None => break,
                    };
                    out.push(ch);
                    p += ch.len_utf8();
                }
            }
        }
        self.pos = p;
        Ok(ParsedNode {
            span: Span { start, end: p },
            kind: NodeKind::Scalar(Scalar {
                kind: ScalarKind::String,
                text: out.into_boxed_str(),
            }),
        })
    }

    fn parse_flow_node(&mut self) -> Result<ParsedNode, ParseError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.depth -= 1;
            return Err(self.mk_err("nesting is too deep", self.pos, self.pos));
        }
        let result = self.parse_flow_node_inner();
        self.depth -= 1;
        result
    }

    fn parse_flow_node_inner(&mut self) -> Result<ParsedNode, ParseError> {
        self.skip_flow_ws();
        let start = self.pos;
        if start >= self.bytes.len() {
            return Err(self.mk_err("expected a flow node", start, start));
        }
        match self.bytes[start] {
            b'[' => self.parse_flow_sequence(),
            b'{' => self.parse_flow_mapping(),
            b'\'' | b'"' => self.parse_quoted_scalar(),
            b'&' | b'*' | b'!' => Err(self.node_property_error(start)),
            b']' | b'}' | b',' => Err(self.mk_err("unexpected flow indicator", start, start + 1)),
            _ => self.parse_flow_plain_scalar(),
        }
    }

    fn parse_flow_sequence(&mut self) -> Result<ParsedNode, ParseError> {
        let start = self.pos;
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_flow_ws();
        if self.pos < self.bytes.len() && self.bytes[self.pos] == b']' {
            self.pos += 1;
            return Ok(ParsedNode {
                span: Span {
                    start,
                    end: self.pos,
                },
                kind: NodeKind::Sequence(items),
            });
        }
        loop {
            if self.pos >= self.bytes.len() {
                return Err(self.mk_err("unterminated flow sequence", start, self.bytes.len()));
            }
            let item = self.parse_flow_node()?;
            items.push(item);
            self.skip_flow_ws();
            if self.pos >= self.bytes.len() {
                return Err(self.mk_err("unterminated flow sequence", start, self.bytes.len()));
            }
            match self.bytes[self.pos] {
                b',' => {
                    self.pos += 1;
                    self.skip_flow_ws();
                    if self.pos < self.bytes.len() && self.bytes[self.pos] == b']' {
                        self.pos += 1;
                        break;
                    }
                }
                b']' => {
                    self.pos += 1;
                    break;
                }
                _ => {
                    return Err(self.mk_err(
                        "expected ',' or ']' in flow sequence",
                        self.pos,
                        self.line_end(self.pos),
                    ));
                }
            }
        }
        Ok(ParsedNode {
            span: Span {
                start,
                end: self.pos,
            },
            kind: NodeKind::Sequence(items),
        })
    }

    fn parse_flow_mapping(&mut self) -> Result<ParsedNode, ParseError> {
        let start = self.pos;
        self.pos += 1;
        let mut entries = Vec::new();
        let mut seen: Vec<Box<str>> = Vec::new();
        self.skip_flow_ws();
        if self.pos < self.bytes.len() && self.bytes[self.pos] == b'}' {
            self.pos += 1;
            return Ok(ParsedNode {
                span: Span {
                    start,
                    end: self.pos,
                },
                kind: NodeKind::Mapping(entries),
            });
        }
        loop {
            if self.pos >= self.bytes.len() {
                return Err(self.mk_err("unterminated flow mapping", start, self.bytes.len()));
            }
            let plain = self.bytes[self.pos] != b'\'' && self.bytes[self.pos] != b'"';
            let key = self.parse_flow_node()?;
            let key_text: Box<str> = match &key.kind {
                NodeKind::Scalar(scalar) => scalar.text.clone(),
                _ => {
                    return Err(self.mk_err(
                        "mapping keys must be scalars",
                        key.span.start,
                        key.span.end,
                    ));
                }
            };
            if plain && key_text.as_ref() == "<<" {
                return Err(self.mk_err(
                    "merge keys are not supported",
                    key.span.start,
                    key.span.end,
                ));
            }
            if seen
                .iter()
                .any(|seen_key| seen_key.as_ref() == key_text.as_ref())
            {
                return Err(self.mk_err("duplicate mapping key", key.span.start, key.span.end));
            }
            seen.push(key_text);
            self.skip_flow_ws();
            if self.pos >= self.bytes.len() || self.bytes[self.pos] != b':' {
                return Err(self.mk_err(
                    "expected ':' in flow mapping",
                    self.pos,
                    self.line_end(self.pos),
                ));
            }
            self.pos += 1;
            self.skip_flow_ws();
            if self.pos >= self.bytes.len() {
                return Err(self.mk_err("unterminated flow mapping", start, self.bytes.len()));
            }
            let value = if self.bytes[self.pos] == b',' || self.bytes[self.pos] == b'}' {
                self.null_node(self.pos)
            } else {
                self.parse_flow_node()?
            };
            entries.push((key, value));
            self.skip_flow_ws();
            if self.pos >= self.bytes.len() {
                return Err(self.mk_err("unterminated flow mapping", start, self.bytes.len()));
            }
            match self.bytes[self.pos] {
                b',' => {
                    self.pos += 1;
                    self.skip_flow_ws();
                    if self.pos < self.bytes.len() && self.bytes[self.pos] == b'}' {
                        self.pos += 1;
                        break;
                    }
                }
                b'}' => {
                    self.pos += 1;
                    break;
                }
                _ => {
                    return Err(self.mk_err(
                        "expected ',' or '}' in flow mapping",
                        self.pos,
                        self.line_end(self.pos),
                    ));
                }
            }
        }
        Ok(ParsedNode {
            span: Span {
                start,
                end: self.pos,
            },
            kind: NodeKind::Mapping(entries),
        })
    }

    fn parse_flow_plain_scalar(&mut self) -> Result<ParsedNode, ParseError> {
        let src = self.src;
        let len = src.len();
        let start = self.pos;
        if start >= len {
            return Err(self.mk_err("expected a scalar", start, start));
        }
        let mut out = String::new();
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
                return Err(self.mk_err("expected a scalar", start, q.max(start + 1)));
            }
            let text = &src[cursor..line_end];
            if first {
                out.push_str(text);
                first = false;
            } else {
                if pending_blanks > 0 {
                    for _ in 0..pending_blanks {
                        out.push('\n');
                    }
                } else {
                    out.push(' ');
                }
                out.push_str(text);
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
        let kind = resolve_plain_scalar(&out);
        Ok(ParsedNode {
            span: Span {
                start,
                end: last_end.max(start),
            },
            kind: NodeKind::Scalar(Scalar {
                kind,
                text: out.into_boxed_str(),
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{parse, NodeKind, ParsedNode, Scalar, ScalarKind, Span};

    fn scalar(node: &ParsedNode) -> &Scalar {
        match &node.kind {
            NodeKind::Scalar(scalar) => scalar,
            other => panic!("expected a scalar, got {other:?}"),
        }
    }

    fn map_get<'a>(node: &'a ParsedNode, key: &str) -> &'a ParsedNode {
        match &node.kind {
            NodeKind::Mapping(entries) => {
                for (entry_key, value) in entries {
                    if let NodeKind::Scalar(scalar) = &entry_key.kind {
                        if scalar.text.as_ref() == key {
                            return value;
                        }
                    }
                }
                panic!("key {key:?} not found in mapping");
            }
            other => panic!("expected a mapping, got {other:?}"),
        }
    }

    fn sequence_items(node: &ParsedNode) -> &[ParsedNode] {
        match &node.kind {
            NodeKind::Sequence(items) => items,
            other => panic!("expected a sequence, got {other:?}"),
        }
    }

    fn text_of(node: &ParsedNode) -> &str {
        scalar(node).text.as_ref()
    }

    fn assert_err_contains(source: &str, needle: &str) {
        match parse(source) {
            Ok(node) => panic!("expected an error for {source:?}, got {node:?}"),
            Err(error) => assert!(
                error.message.contains(needle),
                "expected {needle:?} in error message {:?}",
                error.message
            ),
        }
    }

    #[test]
    fn parses_nested_block_collections() {
        let source = r#"name: pack
items:
  - id: 1
    tags:
      - alpha
      - beta
  - id: 2
    tags: []
meta:
  enabled: true
  owner:
    name: me
"#;
        let root = parse(source).unwrap();
        assert_eq!(text_of(map_get(&root, "name")), "pack");
        let items = sequence_items(map_get(&root, "items"));
        assert_eq!(items.len(), 2);
        let id = scalar(map_get(&items[0], "id"));
        assert_eq!(id.kind, ScalarKind::Int);
        assert_eq!(id.text.as_ref(), "1");
        let tags = sequence_items(map_get(&items[0], "tags"));
        assert_eq!(tags.len(), 2);
        assert_eq!(text_of(&tags[0]), "alpha");
        assert_eq!(text_of(&tags[1]), "beta");
        assert_eq!(sequence_items(map_get(&items[1], "tags")).len(), 0);
        let meta = map_get(&root, "meta");
        assert_eq!(scalar(map_get(meta, "enabled")).kind, ScalarKind::Bool);
        let owner = map_get(meta, "owner");
        assert_eq!(text_of(map_get(owner, "name")), "me");
    }

    #[test]
    fn parses_indentless_sequence_values() {
        let root = parse("key:\n- one\n- two\nother: value\n").unwrap();
        let items = sequence_items(map_get(&root, "key"));
        assert_eq!(items.len(), 2);
        assert_eq!(text_of(&items[0]), "one");
        assert_eq!(text_of(&items[1]), "two");
        assert_eq!(text_of(map_get(&root, "other")), "value");
    }

    #[test]
    fn parses_flow_collections() {
        let root = parse(r#"[1, 'two', {a: true, b: [x, y]}, [], {}]"#).unwrap();
        let items = sequence_items(&root);
        assert_eq!(items.len(), 5);
        assert_eq!(scalar(&items[0]).kind, ScalarKind::Int);
        assert_eq!(text_of(&items[1]), "two");
        let mapping = &items[2];
        assert_eq!(scalar(map_get(mapping, "a")).kind, ScalarKind::Bool);
        let nested = sequence_items(map_get(mapping, "b"));
        assert_eq!(nested.len(), 2);
        assert_eq!(text_of(&nested[0]), "x");
        assert_eq!(sequence_items(&items[3]).len(), 0);
        match &items[4].kind {
            NodeKind::Mapping(entries) => assert!(entries.is_empty()),
            other => panic!("expected an empty mapping, got {other:?}"),
        }

        let root = parse("{\n  \"a\": 1, # comment\n  b: [2, 3],\n}\n").unwrap();
        assert_eq!(text_of(map_get(&root, "a")), "1");
        let b = sequence_items(map_get(&root, "b"));
        assert_eq!(text_of(&b[0]), "2");
        assert_eq!(text_of(&b[1]), "3");

        let root = parse("[foo\n  bar, baz]\n").unwrap();
        let items = sequence_items(&root);
        assert_eq!(items.len(), 2);
        assert_eq!(text_of(&items[0]), "foo bar");
        assert_eq!(text_of(&items[1]), "baz");

        let root = parse("{a: , b: 2}\n").unwrap();
        assert_eq!(scalar(map_get(&root, "a")).kind, ScalarKind::Null);
        assert_eq!(text_of(map_get(&root, "b")), "2");
    }

    #[test]
    fn resolves_core_scalar_kinds() {
        let cases: &[(&str, ScalarKind, &str)] = &[
            ("~", ScalarKind::Null, "~"),
            ("null", ScalarKind::Null, "null"),
            ("Null", ScalarKind::Null, "Null"),
            ("NULL", ScalarKind::Null, "NULL"),
            ("true", ScalarKind::Bool, "true"),
            ("True", ScalarKind::Bool, "True"),
            ("TRUE", ScalarKind::Bool, "TRUE"),
            ("false", ScalarKind::Bool, "false"),
            ("False", ScalarKind::Bool, "False"),
            ("FALSE", ScalarKind::Bool, "FALSE"),
            ("0", ScalarKind::Int, "0"),
            ("-42", ScalarKind::Int, "-42"),
            ("+7", ScalarKind::Int, "+7"),
            ("0123", ScalarKind::Int, "0123"),
            ("0o17", ScalarKind::Int, "0o17"),
            ("0x1f", ScalarKind::Int, "0x1f"),
            ("0xFF", ScalarKind::Int, "0xFF"),
            ("1.0", ScalarKind::Float, "1.0"),
            (".5", ScalarKind::Float, ".5"),
            ("5.", ScalarKind::Float, "5."),
            ("1e3", ScalarKind::Float, "1e3"),
            ("1.2e-3", ScalarKind::Float, "1.2e-3"),
            (".inf", ScalarKind::Float, ".inf"),
            ("-.Inf", ScalarKind::Float, "-.Inf"),
            ("+.INF", ScalarKind::Float, "+.INF"),
            (".nan", ScalarKind::Float, ".nan"),
            (".NaN", ScalarKind::Float, ".NaN"),
            (".NAN", ScalarKind::Float, ".NAN"),
            ("hello", ScalarKind::String, "hello"),
            ("1_000", ScalarKind::String, "1_000"),
            ("0o8", ScalarKind::String, "0o8"),
            ("0x", ScalarKind::String, "0x"),
            ("0b101", ScalarKind::String, "0b101"),
            ("-0x10", ScalarKind::String, "-0x10"),
            ("1e", ScalarKind::String, "1e"),
            ("nan", ScalarKind::String, "nan"),
            ("yes", ScalarKind::String, "yes"),
            ("off", ScalarKind::String, "off"),
            ("2012-01-01", ScalarKind::String, "2012-01-01"),
            ("12:30", ScalarKind::String, "12:30"),
            ("'123'", ScalarKind::String, "123"),
            ("\"true\"", ScalarKind::String, "true"),
            ("'~'", ScalarKind::String, "~"),
        ];
        for &(source, kind, text) in cases {
            let node = parse(source).unwrap();
            let scalar = scalar(&node);
            assert_eq!(scalar.kind, kind, "kind for source {source:?}");
            assert_eq!(scalar.text.as_ref(), text, "text for source {source:?}");
        }

        let root = parse("a:\nb: ~\nc: \"\"\n").unwrap();
        assert_eq!(scalar(map_get(&root, "a")).kind, ScalarKind::Null);
        assert_eq!(text_of(map_get(&root, "a")), "");
        assert_eq!(scalar(map_get(&root, "b")).kind, ScalarKind::Null);
        let c = scalar(map_get(&root, "c"));
        assert_eq!(c.kind, ScalarKind::String);
        assert_eq!(c.text.as_ref(), "");
    }

    #[test]
    fn decodes_quoted_scalar_escapes() {
        let node = parse(r#"'it''s'"#).unwrap();
        assert_eq!(text_of(&node), "it's");

        let node = parse(r#""\\\"\/\0\a\b\t\n\v\f\r\e\ \N\_\L\P""#).unwrap();
        let expected = "\\\"/\0\u{7}\u{8}\t\n\u{b}\u{c}\r\u{1b} \u{85}\u{a0}\u{2028}\u{2029}";
        assert_eq!(text_of(&node), expected);

        let node = parse(r#""\x41\u4f60\U0001F600""#).unwrap();
        assert_eq!(text_of(&node), "A你😀");

        let node = parse("\"a\\\n  b\"").unwrap();
        assert_eq!(text_of(&node), "ab");

        let node = parse("\"line1\n  line2\"").unwrap();
        assert_eq!(text_of(&node), "line1 line2");

        let node = parse("'line1\n  line2'").unwrap();
        assert_eq!(text_of(&node), "line1 line2");

        let node = parse("\"a\n\n  b\"").unwrap();
        assert_eq!(text_of(&node), "a\nb");
    }

    #[test]
    fn parses_block_scalars_with_chomping() {
        let root = parse("key: |\n  line1\n  line2\n").unwrap();
        assert_eq!(text_of(map_get(&root, "key")), "line1\nline2\n");

        let root = parse("key: |-\n  line1\n  line2\n").unwrap();
        assert_eq!(text_of(map_get(&root, "key")), "line1\nline2");

        let root = parse("key: |+\n  line1\n  line2\n\n\n").unwrap();
        assert_eq!(text_of(map_get(&root, "key")), "line1\nline2\n\n\n");

        let root = parse("key: |\n  a\n\n  b\n").unwrap();
        assert_eq!(text_of(map_get(&root, "key")), "a\n\nb\n");

        let root = parse("key: |2\n    text\n").unwrap();
        assert_eq!(text_of(map_get(&root, "key")), "  text\n");

        let root = parse("|\n foo\n").unwrap();
        assert_eq!(text_of(&root), "foo\n");

        let root = parse("--- |1\n foo\n").unwrap();
        assert_eq!(text_of(&root), "foo\n");

        let root = parse("|2\n  foo\n").unwrap();
        assert_eq!(text_of(&root), "foo\n");

        let root = parse("key: >\n  foo\n  bar\n\n  baz\n").unwrap();
        assert_eq!(text_of(map_get(&root, "key")), "foo bar\nbaz\n");

        let root = parse("key: >-\n  foo\n  bar\n").unwrap();
        assert_eq!(text_of(map_get(&root, "key")), "foo bar");

        let root = parse("key: >\n  foo\n    indented\n  bar\n").unwrap();
        assert_eq!(text_of(map_get(&root, "key")), "foo\n  indented\nbar\n");

        let root = parse("key: >+\n  foo\n\n").unwrap();
        assert_eq!(text_of(map_get(&root, "key")), "foo\n\n");

        let root = parse("key: |+\n  foo").unwrap();
        assert_eq!(text_of(map_get(&root, "key")), "foo");

        assert_err_contains("key: |x\n", "block scalar");
    }

    #[test]
    fn handles_comments_and_hash_characters() {
        let source = r#"# header comment
key: value # trailing comment
list:
  - one # item comment
  # comment between items
  - two
hashed: a#b
flow: [a, b # flow comment
]
"#;
        let root = parse(source).unwrap();
        assert_eq!(text_of(map_get(&root, "key")), "value");
        let list = sequence_items(map_get(&root, "list"));
        assert_eq!(list.len(), 2);
        assert_eq!(text_of(&list[0]), "one");
        assert_eq!(text_of(&list[1]), "two");
        assert_eq!(text_of(map_get(&root, "hashed")), "a#b");
        let flow = sequence_items(map_get(&root, "flow"));
        assert_eq!(flow.len(), 2);
        assert_eq!(text_of(&flow[0]), "a");
        assert_eq!(text_of(&flow[1]), "b");
    }

    #[test]
    fn rejects_duplicate_mapping_keys() {
        assert_err_contains("a: 1\na: 2\n", "duplicate");
        assert_err_contains("'a': 1\na: 2\n", "duplicate");
        assert_err_contains("a: 1\nb: 2\n\"b\": 3\n", "duplicate");
        assert_err_contains("{a: 1, a: 2}\n", "duplicate");
        assert_err_contains("a:\n  b: 1\n  b: 2\n", "duplicate");
    }

    #[test]
    fn rejects_anchors_aliases_tags_directives_and_merge_keys() {
        assert_err_contains("a: &anchor 1\n", "anchor");
        assert_err_contains("a: *alias\n", "alias");
        assert_err_contains("a: !tag value\n", "tag");
        assert_err_contains("a: !!str value\n", "tag");
        assert_err_contains("&root a: 1\n", "anchor");
        assert_err_contains("- *a\n", "alias");
        assert_err_contains("[&a 1]\n", "anchor");
        assert_err_contains("{a: !t 1}\n", "tag");

        assert_err_contains("<<: 1\n", "merge");
        assert_err_contains("{<<: 1}\n", "merge");
        assert!(parse("\"<<\": 1\n").is_ok());

        assert_err_contains("%YAML 1.2\n---\na: b\n", "directive");
        assert_err_contains("%TAG !e! tag:example.com,2000:\n---\na: b\n", "directive");

        let root = parse("a: x&y\nb: p*q\nc: m!n\n").unwrap();
        assert_eq!(text_of(map_get(&root, "a")), "x&y");
        assert_eq!(text_of(map_get(&root, "b")), "p*q");
        assert_eq!(text_of(map_get(&root, "c")), "m!n");
    }

    #[test]
    fn rejects_multiple_documents_and_trailing_content() {
        assert_err_contains("a: 1\n---\nb: 2\n", "multiple");
        assert_err_contains("---\na: 1\n---\nb: 2\n", "multiple");
        assert_err_contains("--- a\n--- b\n", "multiple");
        assert_err_contains("a: 1\n...\nb: 2\n", "unexpected");
        assert_err_contains("a: 1\nb: 2\n---\n", "multiple");
        assert_err_contains("[a] junk\n", "unexpected");

        assert!(parse("a: 1\n...\n").is_ok());
        assert!(parse("---\na: 1\n...\n").is_ok());
    }

    #[test]
    fn parses_root_scalars_sequences_and_empty_documents() {
        let root = parse("hello").unwrap();
        assert_eq!(text_of(&root), "hello");
        assert_eq!(scalar(&root).kind, ScalarKind::String);
        assert_eq!(root.span, Span { start: 0, end: 5 });

        let root = parse("hello\nworld\n").unwrap();
        assert_eq!(text_of(&root), "hello world");

        let root = parse("- one\n- two\n").unwrap();
        let items = sequence_items(&root);
        assert_eq!(items.len(), 2);
        assert_eq!(text_of(&items[0]), "one");
        assert_eq!(text_of(&items[1]), "two");
        assert_eq!(root.span.start, 0);

        let root = parse("---\n- a\n...\n").unwrap();
        let items = sequence_items(&root);
        assert_eq!(items.len(), 1);
        assert_eq!(text_of(&items[0]), "a");

        for source in ["", "# only a comment\n", "   \n\n"] {
            let root = parse(source).unwrap();
            let scalar = scalar(&root);
            assert_eq!(scalar.kind, ScalarKind::Null);
            assert_eq!(scalar.text.as_ref(), "");
        }

        let root = parse("---\n").unwrap();
        assert_eq!(scalar(&root).kind, ScalarKind::Null);
    }

    #[test]
    fn records_spans() {
        let root = parse("key: value\n").unwrap();
        let value = map_get(&root, "key");
        assert_eq!(value.span, Span { start: 5, end: 10 });
        assert_eq!(root.span, Span { start: 0, end: 10 });
        assert_eq!(root.span.start <= root.span.end, true);
    }

    #[test]
    fn rejects_malformed_indentation_and_flow() {
        assert_err_contains("a:\n  b: 1\n c: 2\n", "indentation");
        assert_err_contains("a: 1\n  b: 2\n", "mapping values");
        assert_err_contains("a:\n  b: 1\n   c: 2\n", "mapping values");
        assert_err_contains("a: b: c\n", "mapping values");
        assert_err_contains("a: 1\nb\n", "expected ':'");
        assert_err_contains("[1, 2\n", "unterminated");
        assert_err_contains("{a: 1\n", "unterminated");
        assert_err_contains("[1,,2]\n", "unexpected");
        assert_err_contains("{a 1}\n", "expected ':'");
        assert_err_contains("\"unterminated\n", "unterminated");
        assert_err_contains("'unterminated\n", "unterminated");
        assert_err_contains("a: \"bad\\q\"\n", "escape");
        assert_err_contains("key: |\n  x\n y\n", "indentation");
        assert_err_contains("[a]: b\n", "mapping keys must be scalars");

        let deep = format!("{}1{}", "[".repeat(300), "]".repeat(300));
        assert_err_contains(&deep, "nesting");
    }
}
