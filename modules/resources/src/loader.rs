//! The node arena, file-reference resolver and structured YAML decoder.
//!
//! Reference syntax accepted in YAML pack files:
//! * `@file:<path>` names another YAML file in the archive; relative paths
//!   resolve from the referencing file, a missing `.yml` extension is added,
//!   and `@@file:` escapes a literal `@file:` text. Cycles and archive escapes
//!   are errors. File references are dereferenced transparently while decoding
//!   a value unless a field requires the raw form (manifest `format` and
//!   `@dir:` fields reject `@file:` references).
//! * `@key:<stable-key>` is a reference to an entry of another table in the
//!   same parent container; it is preserved as a reference key or resolved to a
//!   [`crate::registry::RegistryId`] when the target table is known to the
//!   loading context.
//! * `@dir:<path>` names an archive directory for an asset table. The field
//!   must be written directly; see [`crate::asset::load_directory_assets`] for
//!   the directory entry rules.

use std::collections::{BTreeMap, HashSet};
use std::ops::Range;

use ccineud_codec::{Decode, Decoder, Error as CodecError, ErrorKind};

use crate::error::{ErrorLocation, Location, PackError};
use crate::yaml_legacy::{NodeKind as YamlNodeKind, ParsedNode, ScalarKind, Span};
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

/// Shared loading state: the archive, the YAML node arena, parsed file roots
/// and the current registry key. Decoding contexts are explicit parameters of
/// the codec traits and live outside the loader.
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

    /// Parses `pack.yml` and returns its root node for resource-layer entry
    /// loading.
    pub fn pack_root(&mut self) -> Result<NodeId, PackError> {
        match self.parse_file("pack.yml") {
            Ok(root) => Ok(root),
            Err(error) => {
                if error.message.as_ref() == "file not found" {
                    Err(PackError::new("missing `pack.yml`"))
                } else {
                    Err(error)
                }
            }
        }
    }

    /// Decodes the root of `pack.yml`.
    pub fn load_pack<T: Decode<C>, C: ?Sized>(&mut self, ctx: &mut C) -> Result<T, PackError> {
        let root = match self.parse_file("pack.yml") {
            Ok(root) => root,
            Err(error) => {
                if error.message.as_ref() == "file not found" {
                    return Err(PackError::new("missing `pack.yml`"));
                }
                return Err(error);
            }
        };
        self.decode(root, ctx)
    }

    /// Decodes a YAML node with the structured backend.
    ///
    /// File references are followed transparently and their chain is kept on
    /// errors. The returned value must consume the whole node.
    pub fn decode<T: Decode<C>, C: ?Sized>(
        &mut self,
        node: NodeId,
        ctx: &mut C,
    ) -> Result<T, PackError> {
        let (result, balanced) = {
            let mut decoder = YamlDecoder {
                loader: self,
                stack: vec![Frame::Root {
                    pending: Some(node),
                }],
            };
            let result = decoder.decode::<T, C>(ctx);
            let balanced = decoder.stack.len() == 1
                && matches!(decoder.stack.first(), Some(Frame::Root { pending: None }));
            (result, balanced)
        };
        match result {
            Ok(value) if balanced => Ok(value),
            Ok(_) => Err(PackError::new("decoder did not consume its root value")),
            Err(error) => Err(error_to_pack(error)),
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
    /// `fields`. Missing fields are allowed here; the caller reports them.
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
        let parsed = crate::yaml_legacy::parse(&text).map_err(|error| {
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

// ---------------------------------------------------------------------------
// Structured YAML decoder
// ---------------------------------------------------------------------------

struct StructField {
    key: Box<str>,
    node: NodeId,
    used: bool,
}

enum EnumShape {
    Unit { name: Box<str> },
    Payload { name: Box<str>, payload: NodeId },
}

enum Frame {
    Root {
        pending: Option<NodeId>,
    },
    Value {
        node: NodeId,
        chain: Vec<Box<str>>,
    },
    Struct {
        chain: Vec<Box<str>>,
        fields: Vec<StructField>,
        pending: Option<usize>,
    },
    Seq {
        chain: Vec<Box<str>>,
        items: Vec<NodeId>,
        next: usize,
    },
    Enum {
        node: NodeId,
        chain: Vec<Box<str>>,
        shape: EnumShape,
        queries: u32,
        matched: bool,
        payload_consumed: bool,
    },
}

struct YamlDecoder<'a> {
    loader: &'a mut Loader,
    stack: Vec<Frame>,
}

fn error_to_pack(error: CodecError<PackError>) -> PackError {
    let (kind, message, source) = error.into_parts();
    match source {
        Some(mut pack) => {
            if pack.message.is_empty() && !message.is_empty() {
                pack.message = message;
            }
            pack
        }
        None => {
            let prefix = match kind {
                ErrorKind::Backend => "backend error: ",
                ErrorKind::Protocol => "codec protocol error: ",
                ErrorKind::Invalid => "",
                ErrorKind::Unsupported => "unsupported value: ",
            };
            if prefix.is_empty() {
                PackError::new(message)
            } else {
                PackError::new(format!("{prefix}{message}"))
            }
        }
    }
}

impl<'a> YamlDecoder<'a> {
    fn invalid_at(
        &self,
        node: NodeId,
        chain: &[Box<str>],
        message: impl Into<Box<str>>,
    ) -> CodecError<PackError> {
        let message = message.into();
        let mut pack = PackError::new(message.clone()).at(self.loader.location(node));
        if !chain.is_empty() {
            pack.prepend_chain(chain);
        }
        CodecError::from_parts(ErrorKind::Invalid, message, Some(pack))
    }

    fn protocol_at(
        &self,
        node: NodeId,
        chain: &[Box<str>],
        message: impl Into<Box<str>>,
    ) -> CodecError<PackError> {
        let message = message.into();
        let mut pack = PackError::new(message.clone()).at(self.loader.location(node));
        if !chain.is_empty() {
            pack.prepend_chain(chain);
        }
        CodecError::from_parts(ErrorKind::Protocol, message, Some(pack))
    }

    fn mapped_pack(
        &self,
        mut pack: PackError,
        node: NodeId,
        chain: &[Box<str>],
    ) -> CodecError<PackError> {
        if pack.location.is_none() {
            pack.location = Some(ErrorLocation::from(self.loader.location(node)));
        }
        if !chain.is_empty() {
            pack.prepend_chain(chain);
        }
        CodecError::from_parts(ErrorKind::Invalid, "", Some(pack))
    }

    fn locate_error(
        &self,
        error: CodecError<PackError>,
        node: NodeId,
        chain: &[Box<str>],
    ) -> CodecError<PackError> {
        let (kind, message, source) = error.into_parts();
        match source {
            Some(mut pack) => {
                if pack.location.is_none() {
                    pack.location = Some(ErrorLocation::from(self.loader.location(node)));
                    if !chain.is_empty() {
                        pack.prepend_chain(chain);
                    }
                }
                CodecError::from_parts(kind, message, Some(pack))
            }
            None => {
                let mut pack = PackError::new(message.clone()).at(self.loader.location(node));
                if !chain.is_empty() {
                    pack.prepend_chain(chain);
                }
                CodecError::from_parts(kind, message, Some(pack))
            }
        }
    }

    fn take_next(&mut self) -> Result<(NodeId, Vec<Box<str>>), CodecError<PackError>> {
        let top = match self.stack.last_mut() {
            Some(top) => top,
            None => return Err(CodecError::protocol("decoder has no open frame")),
        };
        match top {
            Frame::Root { pending } => {
                let node = pending
                    .take()
                    .ok_or_else(|| CodecError::protocol("root value was already read"))?;
                Ok((node, Vec::new()))
            }
            Frame::Struct {
                fields,
                pending,
                chain,
                ..
            } => {
                let index = pending
                    .take()
                    .ok_or_else(|| CodecError::protocol("value requested without a field"))?;
                Ok((fields[index].node, chain.clone()))
            }
            Frame::Seq {
                items, next, chain, ..
            } => {
                if *next >= items.len() {
                    return Err(CodecError::protocol(
                        "value requested past the end of a sequence",
                    ));
                }
                let node = items[*next];
                *next += 1;
                Ok((node, chain.clone()))
            }
            Frame::Enum {
                shape,
                chain,
                matched,
                payload_consumed,
                ..
            } => {
                if !*matched {
                    return Err(CodecError::protocol(
                        "enum payload requested before a variant was selected",
                    ));
                }
                if *payload_consumed {
                    return Err(CodecError::protocol("enum payload requested twice"));
                }
                match shape {
                    EnumShape::Unit { .. } => {
                        Err(CodecError::protocol("a unit enum variant has no payload"))
                    }
                    EnumShape::Payload { payload, .. } => {
                        let node = *payload;
                        *payload_consumed = true;
                        Ok((node, chain.clone()))
                    }
                }
            }
            Frame::Value { .. } => Err(CodecError::protocol(
                "a value is already waiting to be decoded",
            )),
        }
    }

    fn decode_value<T, C>(&mut self, ctx: &mut C) -> Result<T, CodecError<PackError>>
    where
        T: Decode<C>,
        C: ?Sized,
    {
        let base = self.stack.len();
        let (raw, ancestor_chain) = self.take_next()?;
        let (resolved, extra_chain) = match self.loader.resolve_chain(raw) {
            Ok(resolved) => resolved,
            Err(mut pack) => {
                if !ancestor_chain.is_empty() {
                    pack.prepend_chain(&ancestor_chain);
                }
                return Err(CodecError::from_parts(ErrorKind::Backend, "", Some(pack)));
            }
        };
        let mut chain = ancestor_chain;
        chain.extend(extra_chain);
        self.stack.push(Frame::Value {
            node: resolved,
            chain: chain.clone(),
        });
        let result = T::decode(self, ctx);
        match result {
            Ok(value) => {
                if self.stack.len() != base {
                    let error = self.protocol_at(
                        resolved,
                        &chain,
                        "value did not consume exactly one node",
                    );
                    self.stack.truncate(base);
                    Err(error)
                } else {
                    Ok(value)
                }
            }
            Err(error) => {
                let error = self.locate_error(error, resolved, &chain);
                self.stack.truncate(base);
                Err(error)
            }
        }
    }

    fn take_value(&mut self) -> Result<(NodeId, Vec<Box<str>>), CodecError<PackError>> {
        if matches!(self.stack.last(), Some(Frame::Value { .. })) {
            if let Some(Frame::Value { node, chain }) = self.stack.pop() {
                return Ok((node, chain));
            }
        }
        let (raw, ancestor_chain) = self.take_next()?;
        let (resolved, extra_chain) = match self.loader.resolve_chain(raw) {
            Ok(resolved) => resolved,
            Err(mut pack) => {
                if !ancestor_chain.is_empty() {
                    pack.prepend_chain(&ancestor_chain);
                }
                return Err(CodecError::from_parts(ErrorKind::Backend, "", Some(pack)));
            }
        };
        let mut chain = ancestor_chain;
        chain.extend(extra_chain);
        Ok((resolved, chain))
    }

    fn take_scalar(
        &mut self,
    ) -> Result<(NodeId, Vec<Box<str>>, ScalarKind, Box<str>), CodecError<PackError>> {
        let (node, chain) = self.take_value()?;
        let data = match &self.loader.nodes[node.0 as usize].kind {
            Kind::Scalar { kind, text } => (*kind, text.clone()),
            _ => {
                let shape = self.loader.shape_name(node);
                return Err(self.invalid_at(
                    node,
                    &chain,
                    format!("expected a scalar, found {shape}"),
                ));
            }
        };
        Ok((node, chain, data.0, data.1))
    }

    fn finish_scalar<T>(
        &self,
        node: NodeId,
        chain: &[Box<str>],
        result: Result<T, Box<str>>,
    ) -> Result<T, CodecError<PackError>> {
        result.map_err(|message| self.invalid_at(node, chain, message))
    }
}

impl Decoder for YamlDecoder<'_> {
    type Source = PackError;

    fn begin_struct(&mut self, _name: &str) -> Result<(), CodecError<Self::Source>> {
        let (node, chain) = self.take_value()?;
        let entries = match self.loader.mapping(node) {
            Ok(entries) => entries,
            Err(pack) => return Err(self.mapped_pack(pack, node, &chain)),
        };
        let mut seen = HashSet::new();
        let mut fields = Vec::with_capacity(entries.len());
        for (key, value) in entries {
            if !seen.insert(key.clone()) {
                return Err(self.invalid_at(value, &chain, format!("duplicate field `{key}`")));
            }
            fields.push(StructField {
                key,
                node: value,
                used: false,
            });
        }
        self.stack.push(Frame::Struct {
            chain,
            fields,
            pending: None,
        });
        Ok(())
    }

    fn field(&mut self, name: &str) -> Result<bool, CodecError<Self::Source>> {
        match self.stack.last_mut() {
            Some(Frame::Struct {
                fields, pending, ..
            }) => {
                if pending.is_some() {
                    return Err(CodecError::protocol("previous field value was not decoded"));
                }
                let Some(index) = fields.iter().position(|field| field.key.as_ref() == name) else {
                    return Ok(false);
                };
                if fields[index].used {
                    return Ok(false);
                }
                fields[index].used = true;
                *pending = Some(index);
                Ok(true)
            }
            _ => Err(CodecError::protocol("field queried outside a record")),
        }
    }

    fn end_struct(&mut self) -> Result<(), CodecError<Self::Source>> {
        let (pending, unused, chain) = match self.stack.last() {
            Some(Frame::Struct {
                chain,
                fields,
                pending,
                ..
            }) => (
                *pending,
                fields
                    .iter()
                    .find(|field| !field.used)
                    .map(|field| (field.node, field.key.clone())),
                chain.clone(),
            ),
            _ => return Err(CodecError::protocol("end_struct outside a record")),
        };
        if pending.is_some() {
            return Err(CodecError::protocol(
                "a record ended before its last field value was decoded",
            ));
        }
        if let Some((node, key)) = unused {
            return Err(self.invalid_at(node, &chain, format!("unknown field `{key}`")));
        }
        self.stack.pop();
        Ok(())
    }

    fn begin_seq(&mut self) -> Result<usize, CodecError<Self::Source>> {
        let (node, chain) = self.take_value()?;
        let items = match self.loader.sequence(node) {
            Ok(items) => items,
            Err(pack) => return Err(self.mapped_pack(pack, node, &chain)),
        };
        let len = items.len();
        self.stack.push(Frame::Seq {
            chain,
            items,
            next: 0,
        });
        Ok(len)
    }

    fn end_seq(&mut self) -> Result<(), CodecError<Self::Source>> {
        let complete = match self.stack.last() {
            Some(Frame::Seq { items, next, .. }) => *next == items.len(),
            _ => return Err(CodecError::protocol("end_seq outside a sequence")),
        };
        if !complete {
            return Err(CodecError::protocol(
                "a sequence ended before all items were decoded",
            ));
        }
        self.stack.pop();
        Ok(())
    }

    fn begin_enum(&mut self, _name: &str) -> Result<(), CodecError<Self::Source>> {
        let (node, chain) = self.take_value()?;
        let shape = match &self.loader.nodes[node.0 as usize].kind {
            Kind::Scalar {
                kind: ScalarKind::String,
                text,
            } => EnumShape::Unit { name: text.clone() },
            Kind::Scalar { kind, .. } => {
                return Err(self.invalid_at(
                    node,
                    &chain,
                    format!(
                        "expected a string or a single-key mapping for an enum variant, found {}",
                        scalar_kind_name(*kind)
                    ),
                ));
            }
            Kind::Mapping { .. } => {
                let entries = match self.loader.mapping(node) {
                    Ok(entries) => entries,
                    Err(pack) => return Err(self.mapped_pack(pack, node, &chain)),
                };
                if entries.len() != 1 {
                    return Err(self.invalid_at(
                        node,
                        &chain,
                        format!(
                            "expected a single-key mapping for an enum variant, found {} keys",
                            entries.len()
                        ),
                    ));
                }
                let Some((name, payload)) = entries.into_iter().next() else {
                    return Err(self.invalid_at(
                        node,
                        &chain,
                        "expected a single-key mapping for an enum variant",
                    ));
                };
                EnumShape::Payload { name, payload }
            }
            _ => {
                let shape = self.loader.shape_name(node);
                return Err(self.invalid_at(
                    node,
                    &chain,
                    format!(
                        "expected a string or a single-key mapping for an enum variant, found {shape}"
                    ),
                ));
            }
        };
        self.stack.push(Frame::Enum {
            node,
            chain,
            shape,
            queries: 0,
            matched: false,
            payload_consumed: false,
        });
        Ok(())
    }

    fn variant(&mut self, name: &str) -> Result<Option<u32>, CodecError<Self::Source>> {
        match self.stack.last_mut() {
            Some(Frame::Enum {
                shape,
                queries,
                matched,
                payload_consumed,
                ..
            }) => {
                if *payload_consumed {
                    return Err(CodecError::protocol(
                        "variant queried after its payload was decoded",
                    ));
                }
                if *matched {
                    return Err(CodecError::protocol("enum variant matched twice"));
                }
                let selected = match shape {
                    EnumShape::Unit { name } => name,
                    EnumShape::Payload { name, .. } => name,
                };
                let index = *queries;
                *queries = queries
                    .checked_add(1)
                    .ok_or_else(|| CodecError::protocol("too many variant queries"))?;
                if selected.as_ref() == name {
                    *matched = true;
                    Ok(Some(index))
                } else {
                    Ok(None)
                }
            }
            _ => Err(CodecError::protocol("variant queried outside an enum")),
        }
    }

    fn end_enum(&mut self) -> Result<(), CodecError<Self::Source>> {
        let (node, chain, matched, name, payload_missing) = match self.stack.last() {
            Some(Frame::Enum {
                node,
                chain,
                shape,
                matched,
                payload_consumed,
                ..
            }) => {
                let (name, payload_missing) = match shape {
                    EnumShape::Unit { name } => (name.clone(), false),
                    EnumShape::Payload { name, .. } => (name.clone(), !*payload_consumed),
                };
                (*node, chain.clone(), *matched, name, payload_missing)
            }
            _ => return Err(CodecError::protocol("end_enum outside an enum")),
        };
        if !matched {
            return Err(self.invalid_at(node, &chain, format!("unknown variant `{name}`")));
        }
        if payload_missing {
            return Err(self.invalid_at(
                node,
                &chain,
                format!("variant `{name}` payload was not decoded"),
            ));
        }
        self.stack.pop();
        Ok(())
    }

    fn bool(&mut self) -> Result<bool, CodecError<Self::Source>> {
        let (node, chain, kind, text) = self.take_scalar()?;
        let result = match kind {
            ScalarKind::Bool => match text.as_ref() {
                "true" | "True" | "TRUE" => Ok(true),
                "false" | "False" | "FALSE" => Ok(false),
                _ => Err(Box::from("invalid boolean scalar")),
            },
            _ => Err(
                format!("expected a boolean, found {}", scalar_kind_name(kind)).into_boxed_str(),
            ),
        };
        self.finish_scalar(node, &chain, result)
    }

    fn i8(&mut self) -> Result<i8, CodecError<Self::Source>> {
        let (node, chain, kind, text) = self.take_scalar()?;
        let result = parse_signed::<8>(kind, &text, "i8").and_then(|value| {
            i8::try_from(value).map_err(|_| Box::from("integer does not fit in i8"))
        });
        self.finish_scalar(node, &chain, result)
    }

    fn i16(&mut self) -> Result<i16, CodecError<Self::Source>> {
        let (node, chain, kind, text) = self.take_scalar()?;
        let result = parse_signed::<16>(kind, &text, "i16").and_then(|value| {
            i16::try_from(value).map_err(|_| Box::from("integer does not fit in i16"))
        });
        self.finish_scalar(node, &chain, result)
    }

    fn i32(&mut self) -> Result<i32, CodecError<Self::Source>> {
        let (node, chain, kind, text) = self.take_scalar()?;
        let result = parse_signed::<32>(kind, &text, "i32").and_then(|value| {
            i32::try_from(value).map_err(|_| Box::from("integer does not fit in i32"))
        });
        self.finish_scalar(node, &chain, result)
    }

    fn i64(&mut self) -> Result<i64, CodecError<Self::Source>> {
        let (node, chain, kind, text) = self.take_scalar()?;
        let result = parse_signed::<64>(kind, &text, "i64");
        self.finish_scalar(node, &chain, result)
    }

    fn u8(&mut self) -> Result<u8, CodecError<Self::Source>> {
        let (node, chain, kind, text) = self.take_scalar()?;
        let result = parse_unsigned::<8>(kind, &text, "u8").and_then(|value| {
            u8::try_from(value).map_err(|_| Box::from("integer does not fit in u8"))
        });
        self.finish_scalar(node, &chain, result)
    }

    fn u16(&mut self) -> Result<u16, CodecError<Self::Source>> {
        let (node, chain, kind, text) = self.take_scalar()?;
        let result = parse_unsigned::<16>(kind, &text, "u16").and_then(|value| {
            u16::try_from(value).map_err(|_| Box::from("integer does not fit in u16"))
        });
        self.finish_scalar(node, &chain, result)
    }

    fn u32(&mut self) -> Result<u32, CodecError<Self::Source>> {
        let (node, chain, kind, text) = self.take_scalar()?;
        let result = parse_unsigned::<32>(kind, &text, "u32").and_then(|value| {
            u32::try_from(value).map_err(|_| Box::from("integer does not fit in u32"))
        });
        self.finish_scalar(node, &chain, result)
    }

    fn u64(&mut self) -> Result<u64, CodecError<Self::Source>> {
        let (node, chain, kind, text) = self.take_scalar()?;
        let result = parse_unsigned::<64>(kind, &text, "u64");
        self.finish_scalar(node, &chain, result)
    }

    fn f32(&mut self) -> Result<f32, CodecError<Self::Source>> {
        let (node, chain, kind, text) = self.take_scalar()?;
        let result = parse_f32_scalar(kind, &text);
        self.finish_scalar(node, &chain, result)
    }

    fn f64(&mut self) -> Result<f64, CodecError<Self::Source>> {
        let (node, chain, kind, text) = self.take_scalar()?;
        let result = parse_f64_scalar(kind, &text);
        self.finish_scalar(node, &chain, result)
    }

    fn str(&mut self) -> Result<String, CodecError<Self::Source>> {
        let (node, chain, kind, text) = self.take_scalar()?;
        let result = if kind == ScalarKind::String {
            Ok(text.into_string())
        } else {
            Err(format!("expected a string, found {}", scalar_kind_name(kind)).into_boxed_str())
        };
        self.finish_scalar(node, &chain, result)
    }

    fn bytes(&mut self) -> Result<Vec<u8>, CodecError<Self::Source>> {
        let (node, chain, _kind, _text) = self.take_scalar()?;
        Err(self.invalid_at(node, &chain, "byte strings are not representable in YAML"))
    }

    fn decode<T, C>(&mut self, ctx: &mut C) -> Result<T, CodecError<Self::Source>>
    where
        T: Decode<C>,
        C: ?Sized,
    {
        self.decode_value(ctx)
    }
}

fn scalar_kind_name(kind: ScalarKind) -> &'static str {
    match kind {
        ScalarKind::Null => "null",
        ScalarKind::Bool => "a boolean",
        ScalarKind::Int => "an integer",
        ScalarKind::Float => "a floating-point number",
        ScalarKind::String => "a string",
    }
}

fn integer_magnitude(value: i128) -> u128 {
    if value < 0 {
        (-(value + 1)) as u128 + 1
    } else {
        value as u128
    }
}

fn integer_fits_float(value: i128, precision: u32) -> bool {
    let magnitude = integer_magnitude(value);
    if magnitude == 0 {
        return true;
    }
    let bits = 128 - magnitude.leading_zeros();
    if bits <= precision {
        return true;
    }
    let shift = bits - precision;
    if shift >= 128 {
        return false;
    }
    magnitude & ((1u128 << shift) - 1) == 0
}

fn parse_unsigned<const BITS: u32>(
    kind: ScalarKind,
    text: &str,
    target: &'static str,
) -> Result<u64, Box<str>> {
    let limit = 1i128 << BITS;
    match kind {
        ScalarKind::Int => {
            let value = parse_integer(text)?;
            if value < 0 || value >= limit {
                return Err(format!("integer does not fit in {target}").into_boxed_str());
            }
            Ok(value as u64)
        }
        ScalarKind::Float => {
            let value =
                parse_float(text).ok_or_else(|| Box::from("invalid floating-point number"))?;
            if !value.is_finite() || value.fract() != 0.0 || value < 0.0 || value >= limit as f64 {
                return Err(
                    format!("number cannot be represented exactly as {target}").into_boxed_str()
                );
            }
            Ok(value as u64)
        }
        _ => Err(format!("expected an integer, found {}", scalar_kind_name(kind)).into_boxed_str()),
    }
}

fn parse_signed<const BITS: u32>(
    kind: ScalarKind,
    text: &str,
    target: &'static str,
) -> Result<i64, Box<str>> {
    let limit = 1i128 << (BITS - 1);
    match kind {
        ScalarKind::Int => {
            let value = parse_integer(text)?;
            if value < -limit || value >= limit {
                return Err(format!("integer does not fit in {target}").into_boxed_str());
            }
            Ok(value as i64)
        }
        ScalarKind::Float => {
            let value =
                parse_float(text).ok_or_else(|| Box::from("invalid floating-point number"))?;
            if !value.is_finite()
                || value.fract() != 0.0
                || value < -(limit as f64)
                || value >= limit as f64
            {
                return Err(
                    format!("number cannot be represented exactly as {target}").into_boxed_str()
                );
            }
            Ok(value as i64)
        }
        _ => Err(format!("expected an integer, found {}", scalar_kind_name(kind)).into_boxed_str()),
    }
}

fn parse_f64_scalar(kind: ScalarKind, text: &str) -> Result<f64, Box<str>> {
    match kind {
        ScalarKind::Float => {
            parse_float(text).ok_or_else(|| Box::from("invalid floating-point number"))
        }
        ScalarKind::Int => {
            let value = parse_integer(text)?;
            if !integer_fits_float(value, 53) {
                return Err(Box::from("integer cannot be represented exactly as f64"));
            }
            Ok(value as f64)
        }
        _ => Err(format!("expected a number, found {}", scalar_kind_name(kind)).into_boxed_str()),
    }
}

fn parse_f32_scalar(kind: ScalarKind, text: &str) -> Result<f32, Box<str>> {
    match kind {
        ScalarKind::Float => {
            let value =
                parse_float(text).ok_or_else(|| Box::from("invalid floating-point number"))?;
            let narrowed = value as f32;
            let preserved = if value.is_nan() {
                narrowed.is_nan()
            } else {
                (narrowed as f64).to_bits() == value.to_bits()
            };
            if preserved {
                Ok(narrowed)
            } else {
                Err(Box::from(
                    "floating-point number cannot be represented exactly as f32",
                ))
            }
        }
        ScalarKind::Int => {
            let value = parse_integer(text)?;
            if !integer_fits_float(value, 24) {
                return Err(Box::from("integer cannot be represented exactly as f32"));
            }
            Ok(value as f32)
        }
        _ => Err(format!("expected a number, found {}", scalar_kind_name(kind)).into_boxed_str()),
    }
}
