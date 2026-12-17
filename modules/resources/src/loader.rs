//! The node arena, file-reference resolver and generic [`Load`] protocol.
//!
//! Reference syntax accepted in YAML pack files:
//! * `@file:<path>` names another YAML file in the archive; relative paths
//!   resolve from the referencing file, a missing `.yml` extension is added,
//!   and `@@file:` escapes a literal `@file:` text. Cycles and archive escapes
//!   are errors. File references are dereferenced transparently before
//!   [`Load::load`] unless a field requires the raw form (manifest `format`
//!   and `@dir:` fields reject `@file:` references).
//! * `@key:<stable-key>` is a reference to an entry of another table in the
//!   same parent container; it is preserved as a [`crate::registry::RegistryKey`]
//!   or resolved to a [`crate::registry::RegistryId`] when the target table is
//!   known to the loading context.
//! * `@dir:<path>` names an archive directory for an asset table. The field
//!   must be written directly; see [`crate::asset::load_directory_assets`] for
//!   the directory entry rules.

use std::collections::{BTreeMap, HashSet};
use std::ops::Range;

use ccineud_util::math::{Rect, Rgba, Vec2};
use ccineud_util::str::Str;

use crate::error::{Location, PackError};
use crate::yaml::{NodeKind as YamlNodeKind, ParsedNode, ScalarKind, Span};
use crate::zip::{Archive, Limits, ZipError};

/// Index of one node in the loader's arena.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(u32);

impl NodeId {
    /// Raw arena index.
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// One node of the YAML node arena.
struct Node {
    span: NodeSpan,
    kind: Kind,
}

#[derive(Copy, Clone)]
struct NodeSpan {
    source: u32,
    start: u32,
}

enum Kind {
    Scalar {
        kind: ScalarKind,
        text: Box<str>,
    },
    Sequence {
        items: Range<u32>,
    },
    Mapping {
        entries: Range<u32>,
    },
    FileRef {
        path: Box<str>,
        target: Option<NodeId>,
    },
}

struct SourceFile {
    path: Box<str>,
    text: Box<str>,
    line_starts: Vec<u32>,
}

/// Reads a YAML value of type `T` from a node using the caller-supplied
/// loading context `C`.
pub trait Load<C: ?Sized>: Sized {
    /// Loads a value from a node that has already been dereferenced by the
    /// loader. Implementations must not expect the node to be a file reference.
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError>;

    /// Loads the value of an absent mapping field.
    ///
    /// `Option<T>` overrides this to return `None`; every other type reports a
    /// missing field.
    fn load_missing(loader: &mut Loader, ctx: &mut C, field: &str) -> Result<Self, PackError> {
        let _ = (loader, ctx);
        Err(PackError::missing(field))
    }
}

/// Shared loading state: the archive, the YAML node arena, parsed file roots
/// and the current registry key. Content contexts are explicit parameters of
/// [`Load`] and live outside the loader.
pub struct Loader {
    bytes: Box<[u8]>,
    limits: Limits,
    nodes: Vec<Node>,
    children: Vec<NodeId>,
    sources: Vec<SourceFile>,
    roots: BTreeMap<Box<str>, NodeId>,
    key: Option<Box<str>>,
}

impl Loader {
    /// Builds a loader over the bytes of one pack archive and the game
    /// archive limits. The archive metadata is validated immediately; file
    /// contents are read lazily on first use.
    pub fn new(bytes: &[u8], limits: Limits) -> Result<Loader, PackError> {
        Archive::parse(bytes, limits).map_err(|error| PackError::new(error.to_string()))?;
        Ok(Loader {
            bytes: bytes.to_vec().into_boxed_slice(),
            limits,
            nodes: Vec::new(),
            children: Vec::new(),
            sources: Vec::new(),
            roots: BTreeMap::new(),
            key: None,
        })
    }

    /// Loads the root of `pack.yml`.
    pub fn load_pack<T: Load<C>, C: ?Sized>(&mut self, ctx: &mut C) -> Result<T, PackError> {
        let root = match self.parse_file("pack.yml") {
            Ok(root) => root,
            Err(error) => {
                if error.message.as_ref() == "file not found" {
                    return Err(PackError::new("missing `pack.yml`"));
                }
                return Err(error);
            }
        };
        self.load(root, ctx)
    }

    /// Resolves file references and then calls [`Load::load`].
    pub fn load<T: Load<C>, C: ?Sized>(
        &mut self,
        node: NodeId,
        ctx: &mut C,
    ) -> Result<T, PackError> {
        let (resolved, chain) = self.resolve_chain(node)?;
        match T::load(resolved, self, ctx) {
            Ok(value) => Ok(value),
            Err(mut error) => {
                error.prepend_chain(&chain);
                Err(error)
            }
        }
    }

    /// Stable key of the registry entry currently being loaded.
    pub fn key(&self) -> Option<&str> {
        self.key.as_deref()
    }

    /// Runs `f` with the current registry key set to `key`, restoring the
    /// previous key afterwards.
    #[allow(clippy::type_complexity)]
    pub fn with_key<T>(
        &mut self,
        key: &str,
        f: impl FnOnce(&mut Loader) -> Result<T, PackError>,
    ) -> Result<T, PackError> {
        let previous = self.key.replace(Box::from(key));
        let result = f(self);
        self.key = previous;
        result
    }

    /// Mapping entries of `node` as decoded key text and raw value nodes.
    pub fn mapping(&mut self, node: NodeId) -> Result<Vec<(Box<str>, NodeId)>, PackError> {
        let resolved = self.resolve(node)?;
        let range = match &self.nodes[resolved.0 as usize].kind {
            Kind::Mapping { entries } => entries.clone(),
            _ => {
                return Err(self.error(
                    resolved,
                    format!("expected a mapping, found {}", self.shape_name(resolved)),
                ))
            }
        };
        let children = self.children[range.start as usize..range.end as usize].to_vec();
        let mut fields = Vec::with_capacity(children.len() / 2);
        for pair in children.chunks(2) {
            let key_node = pair[0];
            let value_node = pair[1];
            let key = self.decode_key(key_node)?;
            fields.push((key, value_node));
        }
        Ok(fields)
    }

    /// Raw item nodes of a sequence.
    pub fn sequence(&mut self, node: NodeId) -> Result<Vec<NodeId>, PackError> {
        let resolved = self.resolve(node)?;
        match &self.nodes[resolved.0 as usize].kind {
            Kind::Sequence { items } => {
                Ok(self.children[items.start as usize..items.end as usize].to_vec())
            }
            _ => Err(self.error(
                resolved,
                format!("expected a sequence, found {}", self.shape_name(resolved)),
            )),
        }
    }

    /// Whether `node` resolves to a scalar.
    pub fn is_scalar(&mut self, node: NodeId) -> Result<bool, PackError> {
        let resolved = self.resolve(node)?;
        Ok(matches!(
            self.nodes[resolved.0 as usize].kind,
            Kind::Scalar { .. }
        ))
    }

    /// Whether `node` resolves to a mapping.
    pub fn is_mapping(&mut self, node: NodeId) -> Result<bool, PackError> {
        let resolved = self.resolve(node)?;
        Ok(matches!(
            self.nodes[resolved.0 as usize].kind,
            Kind::Mapping { .. }
        ))
    }

    /// Whether `node` resolves to a sequence.
    pub fn is_sequence(&mut self, node: NodeId) -> Result<bool, PackError> {
        let resolved = self.resolve(node)?;
        Ok(matches!(
            self.nodes[resolved.0 as usize].kind,
            Kind::Sequence { .. }
        ))
    }

    /// Text of a string scalar.
    pub fn string(&mut self, node: NodeId) -> Result<String, PackError> {
        let resolved = self.resolve(node)?;
        match &self.nodes[resolved.0 as usize].kind {
            Kind::Scalar {
                kind: ScalarKind::String,
                text,
            } => Ok(text.to_string()),
            _ => Err(self.error(
                resolved,
                format!("expected a string, found {}", self.shape_name(resolved)),
            )),
        }
    }

    /// Whether `node` is a null scalar.
    pub fn is_null(&mut self, node: NodeId) -> Result<bool, PackError> {
        let resolved = self.resolve(node)?;
        Ok(matches!(
            self.nodes[resolved.0 as usize].kind,
            Kind::Scalar {
                kind: ScalarKind::Null,
                ..
            }
        ))
    }

    /// Boolean scalar.
    pub fn bool(&mut self, node: NodeId) -> Result<bool, PackError> {
        let resolved = self.resolve(node)?;
        let text = self.typed_scalar_text(resolved, ScalarKind::Bool, "a boolean")?;
        match text {
            "true" | "True" | "TRUE" => Ok(true),
            "false" | "False" | "FALSE" => Ok(false),
            _ => Err(self.error(resolved, "invalid boolean scalar")),
        }
    }

    /// Unsigned integer scalar.
    pub fn u64(&mut self, node: NodeId) -> Result<u64, PackError> {
        let resolved = self.resolve(node)?;
        let text = self.typed_scalar_text(resolved, ScalarKind::Int, "an integer")?;
        let value = parse_integer(text).map_err(|message| self.error(resolved, message))?;
        u64::try_from(value).map_err(|_| self.error(resolved, "integer does not fit in u64"))
    }

    /// Unsigned 32-bit integer scalar.
    pub fn u32(&mut self, node: NodeId) -> Result<u32, PackError> {
        let resolved = self.resolve(node)?;
        let text = self.typed_scalar_text(resolved, ScalarKind::Int, "an integer")?;
        let value = parse_integer(text).map_err(|message| self.error(resolved, message))?;
        u32::try_from(value).map_err(|_| self.error(resolved, "integer does not fit in u32"))
    }

    /// Unsigned 16-bit integer scalar.
    pub fn u16(&mut self, node: NodeId) -> Result<u16, PackError> {
        let resolved = self.resolve(node)?;
        let text = self.typed_scalar_text(resolved, ScalarKind::Int, "an integer")?;
        let value = parse_integer(text).map_err(|message| self.error(resolved, message))?;
        u16::try_from(value).map_err(|_| self.error(resolved, "integer does not fit in u16"))
    }

    /// Unsigned 8-bit integer scalar.
    pub fn u8(&mut self, node: NodeId) -> Result<u8, PackError> {
        let resolved = self.resolve(node)?;
        let text = self.typed_scalar_text(resolved, ScalarKind::Int, "an integer")?;
        let value = parse_integer(text).map_err(|message| self.error(resolved, message))?;
        u8::try_from(value).map_err(|_| self.error(resolved, "integer does not fit in u8"))
    }

    /// Signed 32-bit integer scalar.
    pub fn i32(&mut self, node: NodeId) -> Result<i32, PackError> {
        let resolved = self.resolve(node)?;
        let text = self.typed_scalar_text(resolved, ScalarKind::Int, "an integer")?;
        let value = parse_integer(text).map_err(|message| self.error(resolved, message))?;
        i32::try_from(value).map_err(|_| self.error(resolved, "integer does not fit in i32"))
    }

    /// Signed 64-bit integer scalar.
    pub fn i64(&mut self, node: NodeId) -> Result<i64, PackError> {
        let resolved = self.resolve(node)?;
        let text = self.typed_scalar_text(resolved, ScalarKind::Int, "an integer")?;
        let value = parse_integer(text).map_err(|message| self.error(resolved, message))?;
        i64::try_from(value).map_err(|_| self.error(resolved, "integer does not fit in i64"))
    }

    /// Floating-point scalar. Integer literals are not accepted.
    pub fn f64(&mut self, node: NodeId) -> Result<f64, PackError> {
        let resolved = self.resolve(node)?;
        let text =
            self.typed_scalar_text(resolved, ScalarKind::Float, "a floating-point number")?;
        parse_float(text).ok_or_else(|| self.error(resolved, "invalid floating-point number"))
    }

    /// Single-precision floating-point scalar. Integer literals are not
    /// accepted.
    pub fn f32(&mut self, node: NodeId) -> Result<f32, PackError> {
        let resolved = self.resolve(node)?;
        let text =
            self.typed_scalar_text(resolved, ScalarKind::Float, "a floating-point number")?;
        let value = parse_float(text)
            .ok_or_else(|| self.error(resolved, "invalid floating-point number"))?;
        Ok(value as f32)
    }

    /// Path text of a raw file-reference node; `None` for every other node.
    /// Does not resolve the reference.
    pub fn file_ref_path(&self, node: NodeId) -> Option<&str> {
        match &self.nodes[node.0 as usize].kind {
            Kind::FileRef { path, .. } => Some(path),
            _ => None,
        }
    }

    /// Reads one `@key:<stable-key>` reference field. Any other scalar form is
    /// rejected so registry references cannot be confused with plain strings.
    pub fn key_reference(&mut self, node: NodeId) -> Result<String, PackError> {
        let text = self.string(node)?;
        let Some(key) = text.strip_prefix("@key:") else {
            return Err(self.error(
                node,
                format!("expected a `@key:<key>` registry reference, found `{text}`"),
            ));
        };
        if key.is_empty() {
            return Err(self.error(node, "registry reference key is empty"));
        }
        Ok(key.to_owned())
    }

    /// Reads an `@dir:<archive-directory>` manifest field. The directive must
    /// be written directly (not through `@file:`) and names a relative archive
    /// directory.
    pub fn directory_path(&mut self, node: NodeId) -> Result<Box<str>, PackError> {
        if self.file_ref_path(node).is_some() {
            return Err(self.error(
                node,
                "asset directory field must be written directly, not as a file reference",
            ));
        }
        let text = self.string(node)?;
        let Some(dir) = text.strip_prefix("@dir:") else {
            return Err(self.error(
                node,
                format!("expected an `@dir:<directory>` field, found `{text}`"),
            ));
        };
        if dir.is_empty()
            || dir.starts_with('/')
            || dir.ends_with('/')
            || dir.contains('\\')
            || dir.contains('*')
            || dir.contains('?')
            || dir.contains('#')
            || dir
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
        {
            return Err(self.error(node, format!("invalid asset directory `{dir}`")));
        }
        Ok(Box::from(dir))
    }

    /// Reads every direct file of one archive directory. Entries are sorted by
    /// file name so the caller's registry order does not depend on archive
    /// storage order. A missing directory, a subdirectory or a CRC mismatch is
    /// an error.
    pub fn directory_files(&self, dir: &str) -> Result<Vec<(Box<str>, Vec<u8>)>, PackError> {
        let archive = Archive::parse(&self.bytes, self.limits)
            .map_err(|error| PackError::new(error.to_string()))?;
        let prefix = format!("{dir}/");
        let mut files: Vec<(Box<str>, Vec<u8>)> = Vec::new();
        let mut found = false;
        for name in archive.entries() {
            let Some(rest) = name.strip_prefix(&prefix) else {
                continue;
            };
            found = true;
            if rest.contains('/') {
                return Err(PackError::new(format!(
                    "asset directory `{dir}` contains subdirectory entry `{name}`"
                )));
            }
            let bytes = archive
                .read(name)
                .map_err(|error| PackError::new(format!("could not read `{name}`: {error}")))?;
            files.push((Box::from(rest), bytes.to_vec()));
        }
        if !found {
            return Err(PackError::new(format!(
                "asset directory `{dir}` is missing"
            )));
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(files)
    }

    /// Builds a new mapping node containing only the entries whose keys are in
    /// `fields`. Missing fields are allowed here; the called `Load`
    /// implementation reports them.
    pub fn mapping_subset(&mut self, node: NodeId, fields: &[&str]) -> Result<NodeId, PackError> {
        let resolved = self.resolve(node)?;
        let entries = self.mapping(resolved)?;
        let span = self.nodes[resolved.0 as usize].span;
        let mut child_nodes: Vec<NodeId> = Vec::new();
        for (key, value) in entries {
            if !fields.contains(&key.as_ref()) {
                continue;
            }
            let key_id = self.push_node(Node {
                span,
                kind: Kind::Scalar {
                    kind: ScalarKind::String,
                    text: key,
                },
            });
            child_nodes.push(key_id);
            child_nodes.push(value);
        }
        let start = self.children.len() as u32;
        self.children.extend(child_nodes);
        let end = self.children.len() as u32;
        Ok(self.push_node(Node {
            span,
            kind: Kind::Mapping {
                entries: start..end,
            },
        }))
    }

    /// Source location of `node`'s span.
    pub fn location(&self, node: NodeId) -> Location {
        let span = self.nodes[node.0 as usize].span;
        self.location_at_offset(span.source, span.start)
    }

    /// Error at `node`'s span.
    pub fn error(&self, node: NodeId, message: impl Into<Box<str>>) -> PackError {
        PackError::new(message).at(self.location(node))
    }

    /// Error inside the scalar text of `node` at a byte offset.
    pub fn error_in_text(
        &self,
        node: NodeId,
        byte_offset: usize,
        message: impl Into<Box<str>>,
    ) -> PackError {
        let span = self.nodes[node.0 as usize].span;
        let offset = span.start.saturating_add(byte_offset as u32);
        PackError::new(message).at(self.location_at_offset(span.source, offset))
    }

    /// Adds `node`'s location to an error that has none.
    pub fn locate(&self, node: NodeId, error: PackError) -> PackError {
        error.at(self.location(node))
    }

    fn location_at_offset(&self, source: u32, offset: u32) -> Location {
        let Some(file) = self.sources.get(source as usize) else {
            return Location {
                file: Box::from(""),
                line: 1,
                column: 1,
            };
        };
        let mut offset = offset.min(file.text.len() as u32) as usize;
        while offset > 0 && !file.text.is_char_boundary(offset) {
            offset -= 1;
        }
        let line_index = file
            .line_starts
            .partition_point(|start| *start as usize <= offset);
        let line_index = line_index.saturating_sub(1);
        let line_start = file.line_starts[line_index] as usize;
        let column = file.text[line_start..offset].chars().count() + 1;
        Location {
            file: file.path.clone(),
            line: line_index as u32 + 1,
            column: column as u32,
        }
    }

    fn shape_name(&self, node: NodeId) -> &'static str {
        match self.nodes[node.0 as usize].kind {
            Kind::Scalar { .. } => "a scalar",
            Kind::Sequence { .. } => "a sequence",
            Kind::Mapping { .. } => "a mapping",
            Kind::FileRef { .. } => "a file reference",
        }
    }

    fn typed_scalar_text(
        &self,
        node: NodeId,
        expected: ScalarKind,
        expected_name: &str,
    ) -> Result<&str, PackError> {
        match &self.nodes[node.0 as usize].kind {
            Kind::Scalar { kind, text } if *kind == expected => Ok(text),
            _ => Err(self.error(
                node,
                format!("expected {expected_name}, found {}", self.shape_name(node)),
            )),
        }
    }

    fn decode_key(&self, node: NodeId) -> Result<Box<str>, PackError> {
        match &self.nodes[node.0 as usize].kind {
            Kind::Scalar {
                kind: ScalarKind::String,
                text,
            } => Ok(text.clone()),
            Kind::FileRef { .. } => Err(self.error(node, "mapping keys cannot be file references")),
            _ => Err(self.error(node, "mapping keys must be strings")),
        }
    }

    fn push_node(&mut self, node: Node) -> NodeId {
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(node);
        id
    }

    fn resolve(&mut self, node: NodeId) -> Result<NodeId, PackError> {
        let (resolved, _) = self.resolve_chain(node)?;
        Ok(resolved)
    }

    fn resolve_chain(&mut self, node: NodeId) -> Result<(NodeId, Vec<Box<str>>), PackError> {
        let mut chain: Vec<Box<str>> = Vec::new();
        let mut ref_nodes: Vec<NodeId> = Vec::new();
        let mut current = node;
        loop {
            let node_data = &self.nodes[current.0 as usize];
            let (path, target, span) = match &node_data.kind {
                Kind::FileRef { path, target } => (path.clone(), *target, node_data.span),
                _ => break,
            };
            let source_path = self.sources[span.source as usize].path.clone();
            let resolved = match resolve_reference_path(&source_path, &path) {
                Ok(resolved) => resolved,
                Err(message) => {
                    let mut error = self.error(current, message);
                    error.prepend_chain(&chain);
                    return Err(error);
                }
            };
            if chain.iter().any(|entry| entry == &resolved) {
                chain.push(resolved);
                if let Some(last) = self.nodes.get(current.0 as usize) {
                    let mut error = PackError::new("file reference cycle");
                    error = error.at(self.location(current));
                    error.chain = chain;
                    let _ = last;
                    return Err(error);
                }
                let mut error = PackError::new("file reference cycle");
                error.chain = chain;
                return Err(error);
            }
            chain.push(resolved.clone());
            if let Some(target) = target {
                current = target;
                continue;
            }
            let target = match self.parse_file(&resolved) {
                Ok(target) => target,
                Err(mut error) => {
                    if error.location.is_none() {
                        error = error.at(self.location(current));
                    }
                    error.prepend_chain(&chain);
                    return Err(error);
                }
            };
            ref_nodes.push(current);
            current = target;
        }
        for ref_node in ref_nodes {
            if let Kind::FileRef { target, .. } = &mut self.nodes[ref_node.0 as usize].kind {
                *target = Some(current);
            }
        }
        Ok((current, chain))
    }

    fn parse_file(&mut self, path: &str) -> Result<NodeId, PackError> {
        if let Some(root) = self.roots.get(path) {
            return Ok(*root);
        }
        let bytes = match self.read_archive_file(path)? {
            Some(bytes) => bytes,
            None => return Err(PackError::new("file not found")),
        };
        let text = String::from_utf8(bytes)
            .map_err(|_| PackError::new(format!("file `{path}` is not valid UTF-8")))?;
        let parsed = crate::yaml::parse(&text).map_err(|error| {
            let source_index = self.sources.len() as u32;
            let location = location_for_text(path, &text, error.span.start);
            let _ = source_index;
            PackError::new(error.message).at(location)
        })?;
        let source_index = self.sources.len() as u32;
        let mut line_starts = vec![0u32];
        for (index, byte) in text.bytes().enumerate() {
            if byte == b'\n' {
                line_starts.push(index as u32 + 1);
            }
        }
        self.sources.push(SourceFile {
            path: Box::from(path),
            text: text.into_boxed_str(),
            line_starts,
        });
        let root = self.append_tree(&parsed, source_index);
        self.roots.insert(Box::from(path), root);
        Ok(root)
    }

    fn read_archive_file(&self, path: &str) -> Result<Option<Vec<u8>>, PackError> {
        let archive = Archive::parse(&self.bytes, self.limits)
            .map_err(|error| PackError::new(error.to_string()))?;
        if !archive.contains(path) {
            return Ok(None);
        }
        match archive.read(path) {
            Ok(bytes) => Ok(Some(bytes.to_vec())),
            Err(ZipError::CrcMismatch(name)) => {
                Err(PackError::new(format!("CRC mismatch in `{name}`")))
            }
            Err(error) => Err(PackError::new(format!("could not read `{path}`: {error}"))),
        }
    }

    fn append_tree(&mut self, root: &ParsedNode, source: u32) -> NodeId {
        enum Task<'a> {
            Node(&'a ParsedNode),
            WrapSequence { span: NodeSpan, len: usize },
            WrapMapping { span: NodeSpan, len: usize },
        }
        let mut tasks = vec![Task::Node(root)];
        let mut results: Vec<NodeId> = Vec::new();
        while let Some(task) = tasks.pop() {
            match task {
                Task::Node(parsed) => match &parsed.kind {
                    YamlNodeKind::Scalar(scalar) => {
                        let kind = if scalar.kind == ScalarKind::String
                            && scalar.text.starts_with("@@file:")
                        {
                            Kind::Scalar {
                                kind: ScalarKind::String,
                                text: Box::from(&scalar.text[1..]),
                            }
                        } else if scalar.kind == ScalarKind::String
                            && scalar.text.starts_with("@file:")
                        {
                            Kind::FileRef {
                                path: Box::from(&scalar.text["@file:".len()..]),
                                target: None,
                            }
                        } else {
                            Kind::Scalar {
                                kind: scalar.kind,
                                text: scalar.text.clone(),
                            }
                        };
                        let id = self.push_node(Node {
                            span: node_span(source, parsed.span),
                            kind,
                        });
                        results.push(id);
                    }
                    YamlNodeKind::Sequence(items) => {
                        tasks.push(Task::WrapSequence {
                            span: node_span(source, parsed.span),
                            len: items.len(),
                        });
                        for item in items.iter().rev() {
                            tasks.push(Task::Node(item));
                        }
                    }
                    YamlNodeKind::Mapping(entries) => {
                        tasks.push(Task::WrapMapping {
                            span: node_span(source, parsed.span),
                            len: entries.len(),
                        });
                        for (key, value) in entries.iter().rev() {
                            tasks.push(Task::Node(value));
                            tasks.push(Task::Node(key));
                        }
                    }
                },
                Task::WrapSequence { span, len } => {
                    let start = results.len() - len;
                    let item_ids = results.split_off(start);
                    let first = self.children.len() as u32;
                    self.children.extend(item_ids);
                    let last = self.children.len() as u32;
                    let id = self.push_node(Node {
                        span,
                        kind: Kind::Sequence { items: first..last },
                    });
                    results.push(id);
                }
                Task::WrapMapping { span, len } => {
                    let start = results.len() - len * 2;
                    let item_ids = results.split_off(start);
                    let first = self.children.len() as u32;
                    self.children.extend(item_ids);
                    let last = self.children.len() as u32;
                    let id = self.push_node(Node {
                        span,
                        kind: Kind::Mapping {
                            entries: first..last,
                        },
                    });
                    results.push(id);
                }
            }
        }
        results.pop().expect("the root node was appended")
    }
}

fn node_span(source: u32, span: Span) -> NodeSpan {
    let _ = span.end;
    NodeSpan {
        source,
        start: span.start as u32,
    }
}

fn location_for_text(path: &str, text: &str, offset: usize) -> Location {
    let mut offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let mut line = 1u32;
    let mut line_start = 0usize;
    for (index, byte) in text.bytes().enumerate() {
        if index >= offset {
            break;
        }
        if byte == b'\n' {
            line += 1;
            line_start = index + 1;
        }
    }
    let column = text[line_start..offset].chars().count() + 1;
    Location {
        file: Box::from(path),
        line,
        column: column as u32,
    }
}

fn resolve_reference_path(source_file: &str, raw: &str) -> Result<Box<str>, Box<str>> {
    if raw.is_empty() {
        return Err(Box::from("empty file reference path"));
    }
    if raw.starts_with('/') || raw.contains('\\') {
        return Err(Box::from(
            "file reference path must be a relative archive path",
        ));
    }
    if raw.contains('*') || raw.contains('?') || raw.contains('#') || raw.contains('[') {
        return Err(Box::from(
            "file reference path cannot contain wildcards or fragments",
        ));
    }
    if raw.ends_with('/') {
        return Err(Box::from("file reference path cannot name a directory"));
    }
    let with_extension = if raw.ends_with(".yml") {
        raw.to_owned()
    } else {
        format!("{raw}.yml")
    };
    let mut components: Vec<&str> = source_file.split('/').map(|part| part).collect();
    components.pop();
    for part in with_extension.split('/') {
        match part {
            "" | "." => return Err(Box::from("invalid file reference path component")),
            ".." => {
                if components.pop().is_none() {
                    return Err(Box::from("file reference escapes the archive root"));
                }
            }
            other => components.push(other),
        }
    }
    if components.is_empty() {
        return Err(Box::from("empty file reference path"));
    }
    Ok(components.join("/").into_boxed_str())
}

fn parse_integer(text: &str) -> Result<i128, Box<str>> {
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
        return Err(Box::from("invalid integer literal"));
    }
    let mut value: i128 = 0;
    for ch in digits.chars() {
        let digit = ch
            .to_digit(radix)
            .ok_or_else(|| Box::from("invalid integer literal"))?;
        value = value
            .checked_mul(i128::from(radix))
            .and_then(|v| v.checked_add(i128::from(digit)))
            .ok_or_else(|| Box::from("integer literal is out of range"))?;
    }
    if negative {
        value = value
            .checked_neg()
            .ok_or_else(|| Box::from("integer literal is out of range"))?;
    }
    Ok(value)
}

fn parse_float(text: &str) -> Option<f64> {
    match text {
        ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" => Some(f64::INFINITY),
        "-.inf" | "-.Inf" | "-.INF" => Some(f64::NEG_INFINITY),
        ".nan" | ".NaN" | ".NAN" => Some(f64::NAN),
        _ => text.parse::<f64>().ok(),
    }
}

impl<C: ?Sized> Load<C> for String {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        loader.string(node)
    }
}

impl<C: ?Sized> Load<C> for Box<str> {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        Ok(loader.string(node)?.into_boxed_str())
    }
}

impl<C: ?Sized> Load<C> for Str {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        Ok(Str::Dynamic(loader.string(node)?.into_boxed_str()))
    }
}

impl<C: ?Sized> Load<C> for bool {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        loader.bool(node)
    }
}

impl<C: ?Sized> Load<C> for u8 {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        loader.u8(node)
    }
}

impl<C: ?Sized> Load<C> for u16 {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        loader.u16(node)
    }
}

impl<C: ?Sized> Load<C> for u32 {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        loader.u32(node)
    }
}

impl<C: ?Sized> Load<C> for u64 {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        loader.u64(node)
    }
}

impl<C: ?Sized> Load<C> for i32 {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        loader.i32(node)
    }
}

impl<C: ?Sized> Load<C> for i64 {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        loader.i64(node)
    }
}

impl<C: ?Sized> Load<C> for f32 {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        loader.f32(node)
    }
}

impl<C: ?Sized> Load<C> for f64 {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        loader.f64(node)
    }
}

impl<C: ?Sized, T: Load<C>> Load<C> for Option<T> {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        if loader.is_null(node)? {
            Ok(None)
        } else {
            loader.load(node, ctx).map(Some)
        }
    }

    fn load_missing(_loader: &mut Loader, _ctx: &mut C, _field: &str) -> Result<Self, PackError> {
        Ok(None)
    }
}

impl<C: ?Sized, T: Load<C>> Load<C> for Vec<T> {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        let items = loader.sequence(node)?;
        let mut values = Vec::with_capacity(items.len());
        for item in items {
            values.push(loader.load(item, ctx)?);
        }
        Ok(values)
    }
}

impl<C: ?Sized, T: Load<C> + Eq + std::hash::Hash> Load<C> for HashSet<T> {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        let items = loader.sequence(node)?;
        let mut values = HashSet::with_capacity(items.len());
        for item in items {
            values.insert(loader.load(item, ctx)?);
        }
        Ok(values)
    }
}

impl<C: ?Sized, T: Load<C>, U: Load<C>> Load<C> for (T, U) {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        let items = loader.sequence(node)?;
        let location = loader.location(node);
        if items.len() != 2 {
            return Err(PackError::new(format!(
                "expected a two-element sequence, found {} elements",
                items.len()
            ))
            .at(location));
        }
        Ok((loader.load(items[0], ctx)?, loader.load(items[1], ctx)?))
    }
}

impl<C: ?Sized, T: Load<C>> Load<C> for Vec2<T> {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        let items = loader.sequence(node)?;
        let location = loader.location(node);
        if items.len() != 2 {
            return Err(PackError::new(format!(
                "expected a two-element vector, found {} elements",
                items.len()
            ))
            .at(location));
        }
        Ok(Vec2::new(
            loader.load::<T, C>(items[0], ctx)?,
            loader.load::<T, C>(items[1], ctx)?,
        ))
    }
}

impl<C: ?Sized> Load<C> for Rgba {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        let items = loader.sequence(node)?;
        let location = loader.location(node);
        if items.len() != 4 {
            return Err(PackError::new(format!(
                "expected a four-channel colour, found {} elements",
                items.len()
            ))
            .at(location));
        }
        Ok(Rgba {
            r: loader.load::<u8, C>(items[0], ctx)?,
            g: loader.load::<u8, C>(items[1], ctx)?,
            b: loader.load::<u8, C>(items[2], ctx)?,
            a: loader.load::<u8, C>(items[3], ctx)?,
        })
    }
}

impl<C: ?Sized> Load<C> for Rect {
    fn load(node: NodeId, loader: &mut Loader, ctx: &mut C) -> Result<Self, PackError> {
        let _ = ctx;
        let fields = loader.mapping(node)?;
        let mut min: Option<Vec2<f32>> = None;
        let mut max: Option<Vec2<f32>> = None;
        for (key, value) in fields {
            match key.as_ref() {
                "min" => min = Some(loader.load::<Vec2<f32>, C>(value, ctx)?),
                "max" => max = Some(loader.load::<Vec2<f32>, C>(value, ctx)?),
                other => {
                    return Err(loader.error(value, format!("unknown field `{other}`")));
                }
            }
        }
        let missing = |field: &str| loader.error(node, format!("missing field `{field}`"));
        Ok(Rect {
            min: min.ok_or_else(|| missing("min"))?,
            max: max.ok_or_else(|| missing("max"))?,
        })
    }
}
