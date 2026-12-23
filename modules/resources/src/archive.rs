//! Archive-to-node-tree loading with file references, directory records and
//! source-located errors.
//!
//! Loading starts at the archive's `pack.yml` and expands every reachable
//! file once. Files are cached by their resolved archive path, so the same
//! file, directory or parsed SVG/GLB is represented by one node even when it
//! is referenced from several places. The resulting [`NodeTree`] is read-only:
//! content loaders receive [`NodeCursor`] values that carry the current node,
//! its source file and the reference chain used to reach it.
//!
//! Files are parsed by extension: `.yml` and `.yaml` become YAML nodes,
//! `.svg` and `.glb` are parsed into their complete syntax, and every other
//! file becomes a raw [`NodeKind::Bytes`] node. `@file:<path>` inlines the
//! target file's root node; a path without an extension gets `.yml` appended,
//! a leading `/` resolves from the archive root and other paths resolve from
//! the referencing file's directory. `@dir:<path>` becomes a record whose
//! keys are the direct files' stems without their last extension, in file
//! name order. Both references reject paths escaping the archive, cycles,
//! wildcards and fragments; `@@file:` and `@@dir:` are literal text.
//!
//! Resource parsing errors carry only a file-internal offset and message.
//! This module attaches the failing node (or source file when no node exists),
//! its source file and line/column, and the full reference chain.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::Range;

use crate::error::{ErrorLocation, PackError, SourceSpan};
use crate::node::{NodeArena, NodeError, NodeId, NodeKind};
use crate::zip::{Archive, Limits};

/// One source file of a loaded archive.
#[derive(Clone, Debug)]
struct SourceFile {
    path: Box<str>,
    bytes: Box<[u8]>,
}

/// A loaded archive node tree: the root node of `pack.yml`, the shared node
/// arena, source files and the reference chain of every inlined edge.
#[derive(Clone, Debug)]
pub struct NodeTree {
    arena: NodeArena,
    sources: Vec<SourceFile>,
    node_sources: Vec<u32>,
    edge_chains: BTreeMap<(NodeId, u32), Vec<Box<str>>>,
    root: NodeId,
    root_chain: Vec<Box<str>>,
}

impl NodeTree {
    /// Loads the archive with the default content limits.
    pub fn load(bytes: &[u8]) -> Result<NodeTree, PackError> {
        NodeTree::load_with_limits(
            bytes,
            Limits {
                max_total_size: crate::DEFAULT_TOTAL_SIZE,
                max_member_size: crate::DEFAULT_MEMBER_SIZE,
            },
        )
    }

    /// Loads the archive with explicit limits.
    pub fn load_with_limits(bytes: &[u8], limits: Limits) -> Result<NodeTree, PackError> {
        let archive =
            Archive::parse(bytes, limits).map_err(|error| PackError::new(error.to_string()))?;
        if !archive.contains("pack.yml") {
            return Err(PackError::new("missing `pack.yml`"));
        }
        let mut builder = Builder::new();
        let root_initial = match builder.parse_file(&archive, "pack.yml", &[])? {
            OpenedFile::Spawn(info) => info.root,
            OpenedFile::Ready(_) => unreachable!("`pack.yml` is parsed as YAML"),
        };
        builder.run(&archive)?;
        builder.finish(root_initial)
    }

    /// Cursor at the root node of `pack.yml`.
    pub fn root(&self) -> NodeCursor<'_> {
        NodeCursor {
            tree: self,
            node: self.root,
            chain: self.root_chain.clone(),
        }
    }

    fn node_location(&self, node: NodeId) -> ErrorLocation {
        archive_node_location(&self.arena, &self.sources, &self.node_sources, node)
    }
}

/// Forwards the arena's exact scalar readers through the cursor, wrapping
/// read failures with the current source location and reference chain.
macro_rules! scalar_readers {
    ($(
        $(#[$meta:meta])*
        fn $name:ident() -> $ty:ty;
    )*) => {
        $(
            $(#[$meta])*
            pub fn $name(&self) -> Result<$ty, PackError> {
                self.tree.arena.$name(self.node).map_err(|error| self.wrap(error))
            }
        )*
    };
}

/// Cursor at one node of a [`NodeTree`].
///
/// The cursor carries the current node and the complete reference chain that
/// reached it. Reading failures and errors built through the cursor therefore
/// point at the current node's source position and keep the current chain,
/// even when the node is shared by several references.
#[derive(Clone, Debug)]
pub struct NodeCursor<'a> {
    tree: &'a NodeTree,
    node: NodeId,
    chain: Vec<Box<str>>,
}

impl<'a> NodeCursor<'a> {
    /// Arena id of the current node.
    pub fn id(&self) -> NodeId {
        self.node
    }

    /// Kind of the current node.
    pub fn kind(&self) -> NodeKind {
        self.tree.arena.kind(self.node)
    }

    /// Byte range of the current node's value in its source file.
    pub fn span(&self) -> SourceSpan {
        self.tree.arena.span(self.node)
    }

    /// Source byte offset of an offset into the current node's decoded string
    /// text.
    pub fn source_offset(&self, text_offset: usize) -> usize {
        self.tree.arena.source_offset(self.node, text_offset)
    }

    scalar_readers! {
        /// Exact boolean value.
        fn bool() -> bool;
        /// Exact `u8` value.
        fn u8() -> u8;
        /// Exact `u16` value.
        fn u16() -> u16;
        /// Exact `u32` value.
        fn u32() -> u32;
        /// Exact `u64` value.
        fn u64() -> u64;
        /// Exact `i8` value.
        fn i8() -> i8;
        /// Exact `i16` value.
        fn i16() -> i16;
        /// Exact `i32` value.
        fn i32() -> i32;
        /// Exact `i64` value.
        fn i64() -> i64;
        /// Exact `f32` value.
        fn f32() -> f32;
        /// Exact `f64` value.
        fn f64() -> f64;
    }

    /// Text of a string node.
    pub fn string(&self) -> Result<&'a str, PackError> {
        self.tree.arena.string(self.node).map_err(|e| self.wrap(e))
    }

    /// Items of a sequence node with their chains extended by each item edge.
    pub fn sequence(&self) -> Result<Vec<NodeCursor<'a>>, PackError> {
        let items = self
            .tree
            .arena
            .sequence(self.node)
            .map_err(|e| self.wrap(e))?;
        Ok(items
            .iter()
            .enumerate()
            .map(|(index, item)| self.child(*item, index))
            .collect())
    }

    /// Fields of a record node with their chains extended by each field edge.
    pub fn records(&self) -> Result<Vec<(Box<str>, NodeCursor<'a>)>, PackError> {
        let entries = self
            .tree
            .arena
            .records(self.node)
            .map_err(|e| self.wrap(e))?;
        Ok(entries
            .iter()
            .enumerate()
            .map(|(index, (key, value))| (key.clone(), self.child(*value, index)))
            .collect())
    }

    /// Raw bytes of a bytes node.
    pub fn bytes(&self) -> Result<&'a [u8], PackError> {
        self.tree.arena.bytes(self.node).map_err(|e| self.wrap(e))
    }

    /// Parsed SVG syntax of an SVG node.
    pub fn svg(&self) -> Result<&'a crate::svg::Svg, PackError> {
        self.tree.arena.svg(self.node).map_err(|e| self.wrap(e))
    }

    /// Parsed GLB syntax of a GLB node.
    pub fn glb(&self) -> Result<&'a crate::glb::Glb, PackError> {
        self.tree.arena.glb(self.node).map_err(|e| self.wrap(e))
    }

    /// Builds an error at the current node's position and chain.
    pub fn error(&self, message: impl Into<Box<str>>) -> PackError {
        PackError {
            message: message.into(),
            location: Some(self.tree.node_location(self.node)),
            chain: self.chain.clone(),
        }
    }

    /// Builds an error at `span` inside the current node's source file, still
    /// naming the current node and chain.
    pub fn error_at(&self, span: SourceSpan, message: impl Into<Box<str>>) -> PackError {
        let source = self.tree.node_sources[self.node.index() as usize];
        let file = &self.tree.sources[source as usize];
        let (line, column) = line_column(&file.bytes, span.start);
        PackError {
            message: message.into(),
            location: Some(ErrorLocation::Node {
                node: self.node,
                span,
                file: file.path.clone(),
                line,
                column,
            }),
            chain: self.chain.clone(),
        }
    }

    fn child(&self, node: NodeId, index: usize) -> NodeCursor<'a> {
        let mut chain = self.chain.clone();
        if let Some(paths) = self.tree.edge_chains.get(&(self.node, index as u32)) {
            chain.extend(paths.iter().cloned());
        }
        NodeCursor {
            tree: self.tree,
            node,
            chain,
        }
    }

    fn wrap(&self, error: NodeError) -> PackError {
        self.error(error.message)
    }
}

#[derive(Clone)]
struct FileInfo {
    root: NodeId,
    source: u32,
    scan: Range<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileStatus {
    Pending,
    Expanding,
    Ready,
}

struct FileEntry {
    info: FileInfo,
    status: FileStatus,
}

enum DirState {
    Expanding,
    Ready(NodeId),
}

enum OpenedFile {
    Ready(NodeId),
    Spawn(FileInfo),
}

struct Frame {
    path: Box<str>,
    info: FileInfo,
    next: u32,
    started: bool,
    chain: Vec<Box<str>>,
}

enum ReferenceKind {
    File,
    Dir,
}

struct Builder {
    arena: NodeArena,
    sources: Vec<SourceFile>,
    node_sources: Vec<u32>,
    replacements: BTreeMap<NodeId, NodeId>,
    ref_paths: BTreeMap<NodeId, Box<str>>,
    dir_edges: BTreeMap<(NodeId, u32), (Box<str>, NodeId)>,
    files: BTreeMap<Box<str>, FileEntry>,
    dirs: BTreeMap<Box<str>, DirState>,
}

impl Builder {
    fn new() -> Builder {
        Builder {
            arena: NodeArena::new(),
            sources: Vec::new(),
            node_sources: Vec::new(),
            replacements: BTreeMap::new(),
            ref_paths: BTreeMap::new(),
            dir_edges: BTreeMap::new(),
            files: BTreeMap::new(),
            dirs: BTreeMap::new(),
        }
    }

    fn run(&mut self, archive: &Archive) -> Result<(), PackError> {
        let info = self
            .files
            .get("pack.yml")
            .expect("`pack.yml` was parsed")
            .info
            .clone();
        let mut frames = vec![Frame {
            path: Box::from("pack.yml"),
            next: info.scan.start,
            info,
            started: false,
            chain: Vec::new(),
        }];
        loop {
            if frames.is_empty() {
                break;
            }
            if !frames.last().expect("frame exists").started {
                let path = frames.last().expect("frame exists").path.clone();
                frames.last_mut().expect("frame exists").started = true;
                self.files
                    .get_mut(&path)
                    .expect("queued file is registered")
                    .status = FileStatus::Expanding;
            }
            let top = frames.last().expect("frame exists");
            if top.next >= top.info.scan.end {
                let frame = frames.pop().expect("frame exists");
                self.files
                    .get_mut(&frame.path)
                    .expect("queued file is registered")
                    .status = FileStatus::Ready;
                continue;
            }
            let node = NodeId::from_index(top.next);
            let source = top.info.source;
            frames.last_mut().expect("frame exists").next += 1;

            if self.arena.kind(node) == NodeKind::Records {
                let chain = frames.last().expect("frame exists").chain.clone();
                let entries = self.arena.records(node).expect("node kind is records");
                let mut seen: BTreeSet<Box<str>> = BTreeSet::new();
                let mut keys = Vec::with_capacity(entries.len());
                let mut changed = false;
                for (key, _) in entries {
                    let unescaped = if key.starts_with("@@file:") || key.starts_with("@@dir:") {
                        changed = true;
                        Box::from(&key[1..])
                    } else {
                        key.clone()
                    };
                    if !seen.insert(unescaped.clone()) {
                        return Err(self.node_error(
                            node,
                            &chain,
                            format!("duplicate key `{unescaped}` after unescaping"),
                        ));
                    }
                    keys.push(unescaped);
                }
                if changed {
                    self.arena.set_record_keys(node, keys);
                }
                continue;
            }

            let text = match self.arena.string(node) {
                Ok(text) => text.to_owned(),
                Err(_) => continue,
            };
            if text.starts_with("@@file:") || text.starts_with("@@dir:") {
                self.arena.set_str(node, Box::from(&text[1..]));
                continue;
            }
            let (kind, raw) = match split_reference(&text) {
                Some(reference) => reference,
                None => continue,
            };
            let source_path = self.sources[source as usize].path.clone();
            let chain = frames.last().expect("frame exists").chain.clone();
            match kind {
                ReferenceKind::File => {
                    let target = match resolve_path(raw, &source_path, true) {
                        Ok(path) => path,
                        Err(message) => {
                            return Err(self.node_error(node, &chain, message));
                        }
                    };
                    let mut target_chain = chain;
                    target_chain.push(target.clone());
                    match self.open_file(archive, &target, node, &target_chain)? {
                        OpenedFile::Ready(root) => {
                            self.replacements.insert(node, root);
                            self.ref_paths.insert(node, target);
                        }
                        OpenedFile::Spawn(info) => {
                            self.replacements.insert(node, info.root);
                            self.ref_paths.insert(node, target.clone());
                            frames.push(Frame {
                                path: target,
                                next: info.scan.start,
                                info,
                                started: false,
                                chain: target_chain,
                            });
                        }
                    }
                }
                ReferenceKind::Dir => {
                    let dir = match resolve_path(raw, &source_path, false) {
                        Ok(path) => path,
                        Err(message) => {
                            return Err(self.node_error(node, &chain, message));
                        }
                    };
                    let mut dir_chain = chain;
                    dir_chain.push(dir.clone());
                    match self.dirs.get(&dir) {
                        Some(DirState::Ready(root)) => {
                            let root = *root;
                            self.replacements.insert(node, root);
                            self.ref_paths.insert(node, dir);
                        }
                        Some(DirState::Expanding) => {
                            return Err(self.node_error(
                                node,
                                &dir_chain,
                                format!("directory reference cycle at `{dir}`"),
                            ));
                        }
                        None => {
                            self.dirs.insert(dir.clone(), DirState::Expanding);
                            let (dir_node, mut new_frames) =
                                self.resolve_dir(archive, node, source, &dir, &dir_chain)?;
                            self.dirs.insert(dir.clone(), DirState::Ready(dir_node));
                            self.replacements.insert(node, dir_node);
                            self.ref_paths.insert(node, dir);
                            frames.append(&mut new_frames);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn open_file(
        &mut self,
        archive: &Archive,
        path: &str,
        error_node: NodeId,
        chain: &[Box<str>],
    ) -> Result<OpenedFile, PackError> {
        match self.files.get(path) {
            Some(entry) => match entry.status {
                FileStatus::Ready | FileStatus::Pending => Ok(OpenedFile::Ready(entry.info.root)),
                FileStatus::Expanding => Err(self.node_error(
                    error_node,
                    chain,
                    format!("file reference cycle at `{path}`"),
                )),
            },
            None => {
                if !archive.contains(path) {
                    return Err(self.node_error(
                        error_node,
                        chain,
                        format!("file `{path}` not found"),
                    ));
                }
                self.parse_file(archive, path, chain)
            }
        }
    }

    fn parse_file(
        &mut self,
        archive: &Archive,
        path: &str,
        chain: &[Box<str>],
    ) -> Result<OpenedFile, PackError> {
        let bytes = archive.read(path).map_err(|error| PackError {
            message: format!("could not read `{path}`: {error}").into_boxed_str(),
            location: None,
            chain: chain.to_vec(),
        })?;
        let span = SourceSpan {
            start: 0,
            length: bytes.len(),
        };
        match file_extension(path) {
            Some(".yml") | Some(".yaml") => {
                let source = self.sources.len() as u32;
                self.sources.push(SourceFile {
                    path: Box::from(path),
                    bytes: bytes.to_vec().into_boxed_slice(),
                });
                let text = std::str::from_utf8(bytes).map_err(|error| {
                    self.file_error(
                        path,
                        bytes,
                        error.valid_up_to(),
                        chain,
                        "file is not valid UTF-8",
                    )
                })?;
                let start = self.arena.len() as u32;
                let root = crate::yaml::parse(text, &mut self.arena).map_err(|error| {
                    self.file_error(path, bytes, error.offset, chain, error.message)
                })?;
                let end = self.arena.len() as u32;
                self.node_sources.resize(self.arena.len(), source);
                let info = FileInfo {
                    root,
                    source,
                    scan: start..end,
                };
                self.files.insert(
                    Box::from(path),
                    FileEntry {
                        info: info.clone(),
                        status: FileStatus::Pending,
                    },
                );
                Ok(OpenedFile::Spawn(info))
            }
            Some(".svg") => {
                let svg = crate::svg::parse(bytes).map_err(|error| {
                    self.file_error(path, bytes, error.offset, chain, error.message)
                })?;
                let source = self.push_source(path, bytes);
                let node = self.arena.push_svg(span, svg);
                self.node_sources.push(source);
                self.files.insert(
                    Box::from(path),
                    FileEntry {
                        info: FileInfo {
                            root: node,
                            source,
                            scan: 0..0,
                        },
                        status: FileStatus::Ready,
                    },
                );
                Ok(OpenedFile::Ready(node))
            }
            Some(".glb") => {
                let glb = crate::glb::parse(bytes).map_err(|error| {
                    self.file_error(path, bytes, error.offset, chain, error.message)
                })?;
                let source = self.push_source(path, bytes);
                let node = self.arena.push_glb(span, glb);
                self.node_sources.push(source);
                self.files.insert(
                    Box::from(path),
                    FileEntry {
                        info: FileInfo {
                            root: node,
                            source,
                            scan: 0..0,
                        },
                        status: FileStatus::Ready,
                    },
                );
                Ok(OpenedFile::Ready(node))
            }
            _ => {
                let source = self.push_source(path, bytes);
                let node = self.arena.push_bytes(span, bytes.to_vec());
                self.node_sources.push(source);
                self.files.insert(
                    Box::from(path),
                    FileEntry {
                        info: FileInfo {
                            root: node,
                            source,
                            scan: 0..0,
                        },
                        status: FileStatus::Ready,
                    },
                );
                Ok(OpenedFile::Ready(node))
            }
        }
    }

    fn push_source(&mut self, path: &str, bytes: &[u8]) -> u32 {
        let source = self.sources.len() as u32;
        self.sources.push(SourceFile {
            path: Box::from(path),
            bytes: bytes.to_vec().into_boxed_slice(),
        });
        source
    }

    fn resolve_dir(
        &mut self,
        archive: &Archive,
        ref_node: NodeId,
        source: u32,
        dir: &str,
        chain: &[Box<str>],
    ) -> Result<(NodeId, Vec<Frame>), PackError> {
        let prefix = format!("{dir}/");
        let mut names: Vec<Box<str>> = Vec::new();
        for name in archive.entries() {
            if let Some(rest) = name.strip_prefix(&prefix) {
                if rest.contains('/') {
                    return Err(self.node_error(
                        ref_node,
                        chain,
                        format!("directory `{dir}` contains subdirectory entry `{name}`"),
                    ));
                }
                names.push(Box::from(rest));
            }
        }
        if names.is_empty() {
            return Err(self.node_error(ref_node, chain, format!("directory `{dir}` is missing")));
        }
        names.sort();
        let mut stems: HashSet<Box<str>> = HashSet::new();
        for name in &names {
            let stem = file_stem(name);
            if stem.is_empty() {
                return Err(self.node_error(
                    ref_node,
                    chain,
                    format!("file `{dir}/{name}` has an empty stem"),
                ));
            }
            if !stems.insert(Box::from(stem)) {
                return Err(self.node_error(
                    ref_node,
                    chain,
                    format!("duplicate stem `{stem}` in directory `{dir}`"),
                ));
            }
        }

        let span = self.arena.span(ref_node);
        let mut entries: Vec<(Box<str>, NodeId)> = Vec::with_capacity(names.len());
        let mut member_paths: Vec<Box<str>> = Vec::with_capacity(names.len());
        let mut new_frames: Vec<Frame> = Vec::new();
        for name in names {
            let member_path = format!("{dir}/{name}");
            let mut member_chain = chain.to_vec();
            member_chain.push(Box::from(member_path.as_str()));
            let root = match self.open_file(archive, &member_path, ref_node, &member_chain)? {
                OpenedFile::Ready(root) => root,
                OpenedFile::Spawn(info) => {
                    let root = info.root;
                    new_frames.push(Frame {
                        path: Box::from(member_path.as_str()),
                        next: info.scan.start,
                        info,
                        started: false,
                        chain: member_chain,
                    });
                    root
                }
            };
            entries.push((Box::from(file_stem(&name)), root));
            member_paths.push(Box::from(member_path.as_str()));
        }
        let dir_node = self.arena.push_records(span, entries);
        self.node_sources.push(source);
        for (index, member_path) in member_paths.into_iter().enumerate() {
            self.dir_edges
                .insert((dir_node, index as u32), (member_path, ref_node));
        }
        Ok((dir_node, new_frames))
    }

    fn file_error(
        &self,
        path: &str,
        bytes: &[u8],
        offset: usize,
        chain: &[Box<str>],
        message: impl Into<Box<str>>,
    ) -> PackError {
        let (line, column) = line_column(bytes, offset);
        PackError {
            message: message.into(),
            location: Some(ErrorLocation::File {
                file: Box::from(path),
                line,
                column,
            }),
            chain: chain.to_vec(),
        }
    }

    fn node_error(
        &self,
        node: NodeId,
        chain: &[Box<str>],
        message: impl Into<Box<str>>,
    ) -> PackError {
        PackError {
            message: message.into(),
            location: Some(archive_node_location(
                &self.arena,
                &self.sources,
                &self.node_sources,
                node,
            )),
            chain: chain.to_vec(),
        }
    }

    fn finish(self, root_initial: NodeId) -> Result<NodeTree, PackError> {
        let Builder {
            mut arena,
            sources,
            node_sources,
            replacements,
            ref_paths,
            dir_edges,
            ..
        } = self;
        let (root, root_chain, _) =
            match resolve_child(root_initial, None, &replacements, &ref_paths) {
                Ok(resolved) => resolved,
                Err((failure, chain)) => {
                    return Err(PackError {
                        message: Box::from("reference cycle"),
                        location: Some(archive_node_location(
                            &arena,
                            &sources,
                            &node_sources,
                            failure,
                        )),
                        chain,
                    });
                }
            };
        let mut edge_chains: BTreeMap<(NodeId, u32), Vec<Box<str>>> = BTreeMap::new();
        let mut state = vec![0u8; arena.len()];
        let mut tasks = vec![MaterializeTask::Enter {
            node: root,
            chain: root_chain.clone(),
        }];
        while let Some(task) = tasks.pop() {
            match task {
                MaterializeTask::Finish(node) => {
                    state[node.index() as usize] = 2;
                }
                MaterializeTask::Enter { node, chain } => {
                    match state[node.index() as usize] {
                        2 => continue,
                        1 => {
                            return Err(PackError {
                                message: Box::from("node reference cycle"),
                                location: Some(archive_node_location(
                                    &arena,
                                    &sources,
                                    &node_sources,
                                    node,
                                )),
                                chain,
                            });
                        }
                        _ => {}
                    }
                    state[node.index() as usize] = 1;
                    tasks.push(MaterializeTask::Finish(node));
                    let mut visits: Vec<(NodeId, Vec<Box<str>>)> = Vec::new();
                    match arena.kind(node) {
                        NodeKind::Seq => {
                            let items: Vec<NodeId> = arena
                                .sequence(node)
                                .expect("sequence node")
                                .iter()
                                .copied()
                                .collect();
                            for (index, initial) in items.into_iter().enumerate() {
                                let (child, edge_chain, origin) =
                                    resolve_child(initial, None, &replacements, &ref_paths)
                                        .map_err(|(failure, edge_chain)| {
                                            let mut full = chain.clone();
                                            full.extend(edge_chain);
                                            PackError {
                                                message: Box::from("reference cycle"),
                                                location: Some(archive_node_location(
                                                    &arena,
                                                    &sources,
                                                    &node_sources,
                                                    failure,
                                                )),
                                                chain: full,
                                            }
                                        })?;
                                arena.set_sequence_item(node, index, child);
                                let mut full = chain.clone();
                                full.extend(edge_chain.iter().cloned());
                                if !edge_chain.is_empty() {
                                    edge_chains.insert((node, index as u32), edge_chain);
                                }
                                if state[child.index() as usize] == 1 {
                                    return Err(PackError {
                                        message: Box::from("node reference cycle"),
                                        location: Some(archive_node_location(
                                            &arena,
                                            &sources,
                                            &node_sources,
                                            origin,
                                        )),
                                        chain: full,
                                    });
                                }
                                visits.push((child, full));
                            }
                        }
                        NodeKind::Records => {
                            let values: Vec<NodeId> = arena
                                .records(node)
                                .expect("record node")
                                .iter()
                                .map(|(_, value)| *value)
                                .collect();
                            for (index, initial) in values.into_iter().enumerate() {
                                let prefix = dir_edges
                                    .get(&(node, index as u32))
                                    .map(|(path, origin)| (path.as_ref(), *origin));
                                let (child, edge_chain, origin) =
                                    resolve_child(initial, prefix, &replacements, &ref_paths)
                                        .map_err(|(failure, edge_chain)| {
                                            let mut full = chain.clone();
                                            full.extend(edge_chain);
                                            PackError {
                                                message: Box::from("reference cycle"),
                                                location: Some(archive_node_location(
                                                    &arena,
                                                    &sources,
                                                    &node_sources,
                                                    failure,
                                                )),
                                                chain: full,
                                            }
                                        })?;
                                arena.set_record_value(node, index, child);
                                let mut full = chain.clone();
                                full.extend(edge_chain.iter().cloned());
                                if !edge_chain.is_empty() {
                                    edge_chains.insert((node, index as u32), edge_chain);
                                }
                                if state[child.index() as usize] == 1 {
                                    return Err(PackError {
                                        message: Box::from("node reference cycle"),
                                        location: Some(archive_node_location(
                                            &arena,
                                            &sources,
                                            &node_sources,
                                            origin,
                                        )),
                                        chain: full,
                                    });
                                }
                                visits.push((child, full));
                            }
                        }
                        _ => {}
                    }
                    for (child, chain) in visits.into_iter().rev() {
                        if state[child.index() as usize] != 2 {
                            tasks.push(MaterializeTask::Enter { node: child, chain });
                        }
                    }
                }
            }
        }
        Ok(NodeTree {
            arena,
            sources,
            node_sources,
            edge_chains,
            root,
            root_chain,
        })
    }
}

enum MaterializeTask {
    Enter { node: NodeId, chain: Vec<Box<str>> },
    Finish(NodeId),
}

fn resolve_child(
    initial: NodeId,
    prefix: Option<(&str, NodeId)>,
    replacements: &BTreeMap<NodeId, NodeId>,
    ref_paths: &BTreeMap<NodeId, Box<str>>,
) -> Result<(NodeId, Vec<Box<str>>, NodeId), (NodeId, Vec<Box<str>>)> {
    let mut chain = Vec::new();
    let mut origin = initial;
    if let Some((path, prefix_origin)) = prefix {
        chain.push(Box::from(path));
        origin = prefix_origin;
    }
    let mut node = initial;
    let mut seen: HashSet<NodeId> = HashSet::new();
    while let Some(path) = ref_paths.get(&node) {
        chain.push(path.clone());
        if !seen.insert(node) {
            return Err((node, chain));
        }
        node = *replacements
            .get(&node)
            .expect("a reference node always has a replacement");
    }
    Ok((node, chain, origin))
}

fn archive_node_location(
    arena: &NodeArena,
    sources: &[SourceFile],
    node_sources: &[u32],
    node: NodeId,
) -> ErrorLocation {
    let source = node_sources[node.index() as usize];
    let file = &sources[source as usize];
    let span = arena.span(node);
    let (line, column) = line_column(&file.bytes, span.start);
    ErrorLocation::Node {
        node,
        span,
        file: file.path.clone(),
        line,
        column,
    }
}

fn split_reference(text: &str) -> Option<(ReferenceKind, &str)> {
    if let Some(raw) = text.strip_prefix("@file:") {
        Some((ReferenceKind::File, raw))
    } else {
        text.strip_prefix("@dir:")
            .map(|raw| (ReferenceKind::Dir, raw))
    }
}

fn file_extension(path: &str) -> Option<&str> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let dot = name.rfind('.')?;
    Some(&name[dot..])
}

fn file_stem(name: &str) -> &str {
    match name.rfind('.') {
        Some(dot) => &name[..dot],
        None => name,
    }
}

fn resolve_path(
    raw: &str,
    source_file: &str,
    add_yaml_extension: bool,
) -> Result<Box<str>, Box<str>> {
    if raw.is_empty() {
        return Err(Box::from("empty reference path"));
    }
    if raw.contains('\\') || raw.contains('\0') {
        return Err(Box::from("reference path must use `/` separators"));
    }
    if raw
        .bytes()
        .any(|byte| matches!(byte, b'*' | b'?' | b'[' | b']' | b'#'))
    {
        return Err(Box::from(
            "reference path cannot contain wildcards or fragments",
        ));
    }
    let (rooted, rest) = match raw.strip_prefix('/') {
        Some(rest) => (true, rest),
        None => (false, raw),
    };
    let mut components: Vec<String> = Vec::new();
    if !rooted {
        let mut parts: Vec<&str> = source_file.split('/').collect();
        parts.pop();
        components.extend(parts.into_iter().map(String::from));
    }
    for part in rest.split('/') {
        match part {
            "" | "." => return Err(Box::from("invalid reference path component")),
            ".." => {
                if components.pop().is_none() {
                    return Err(Box::from("reference path escapes the archive root"));
                }
            }
            other => components.push(String::from(other)),
        }
    }
    if components.is_empty() {
        return Err(Box::from("reference path is empty"));
    }
    if add_yaml_extension {
        let last = components.last_mut().expect("components is not empty");
        if !last.contains('.') {
            last.push_str(".yml");
        }
    }
    Ok(components.join("/").into_boxed_str())
}

fn line_column(bytes: &[u8], offset: usize) -> (u32, u32) {
    let offset = offset.min(bytes.len());
    let mut line = 1u32;
    let mut line_start = 0usize;
    for (index, byte) in bytes[..offset].iter().enumerate() {
        if *byte == b'\n' {
            line += 1;
            line_start = index + 1;
        }
    }
    let column = String::from_utf8_lossy(&bytes[line_start..offset])
        .chars()
        .count()
        + 1;
    (line, column as u32)
}
