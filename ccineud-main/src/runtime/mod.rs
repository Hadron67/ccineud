//! The composition root: `Game`, the `MainHandler` of the main side.
//!
//! `Game` owns the content source, the registry master copy, the game
//! configuration, the workspace, the file index, the global settings and the
//! process-wide `ObjId` high-water mark. It routes inbound messages by `DocId`
//! (by global state for file messages), drives the loading jobs and emits the
//! outbound queue. It never owns a world: every world lives in a document's
//! session.
//!
//! The library hands storage to `step` only, so the `files` and `settings` keys
//! are read on the first tick instead of in the constructor; content loading and
//! validation happen in the constructor, exactly as the architecture document
//! describes.

use std::collections::{BTreeMap, BTreeSet};

use ccineud_common::proto::{
    self, CmdOp, DocId, DocState, EditorKind, ErrorCode, FileEntry, FileId, FileKind, FileOp,
    MainMsg, RenderMsg, RuntimeOp, SolverView,
};
use ccineud_common::registry::{ChunkKey, MapPreset, Registry};
use ccineud_lib::message::Message;
use ccineud_lib::runtime::main::{Flow, MainCtx, MainHandler};
use ccineud_lib::storage::{OpId, Storage, StorageEvent};
use ccineud_lib::StorageError;
use ccineud_util::Id;

use crate::error::{BootError, ContentError};
use crate::file::{self, AppSettings, FileIndex};
use crate::game::{GameWorld, SolverState};
use crate::loading::{LoadingJob, LoadingStep};
use crate::session::GameSession;
use crate::wire;
use crate::workspace::{DocBody, Document, Workspace};

/// Build identity reported by `Welcome`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BuildInfo {
    /// Protocol version.
    pub proto: u16,
    /// Session number inside the process.
    pub session: u32,
    /// Build number.
    pub build: u32,
}

impl Default for BuildInfo {
    fn default() -> BuildInfo {
        BuildInfo {
            proto: proto::PROTO,
            session: 1,
            build: 1,
        }
    }
}

/// Where a registry comes from. The source only produces data; the semantic
/// validation is main's.
pub trait ContentSource {
    /// Loads a registry.
    fn load(&self) -> Result<Registry, ContentError>;
}

/// A fixed registry, used by tools and integration tests.
#[derive(Clone, Debug)]
pub struct FixedContent {
    /// The registry to hand out.
    pub registry: Registry,
}

impl FixedContent {
    /// Wraps a registry.
    pub fn new(registry: Registry) -> FixedContent {
        FixedContent { registry }
    }
}

impl ContentSource for FixedContent {
    fn load(&self) -> Result<Registry, ContentError> {
        Ok(self.registry.clone())
    }
}

/// The built-in content pack.
#[derive(Copy, Clone, Debug, Default)]
pub struct BuiltinContent;

impl ContentSource for BuiltinContent {
    fn load(&self) -> Result<Registry, ContentError> {
        Ok(ccineud_common::content::build())
    }
}

/// The injection surface of tools, tests and future external content packs.
pub struct GameEnv {
    /// Content source.
    pub content: Box<dyn ContentSource>,
    /// New-file configuration template.
    pub config: GameConfig,
    /// Build identity.
    pub build: BuildInfo,
}

impl std::fmt::Debug for GameEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GameEnv")
            .field("config", &self.config)
            .field("build", &self.build)
            .finish_non_exhaustive()
    }
}

/// The configuration of the next new file.
#[derive(Clone, Debug)]
pub struct GameConfig {
    /// Simulation configuration template.
    pub default_sim: ccineud_core::config::Config,
    /// Last chosen scene preset (from settings).
    pub last_map: Option<Id<MapPreset>>,
}

impl Default for GameConfig {
    fn default() -> GameConfig {
        GameConfig {
            default_sim: crate::game::default_core_config(),
            last_map: None,
        }
    }
}

/// The global application state.
#[derive(Debug)]
pub enum AppMode {
    /// Content loaded and validated, waiting for the handshake.
    Boot,
    /// The workspace, with zero or more documents.
    Workspace,
    /// Unrecoverable failure.
    Fatal {
        /// The boot failure.
        error: BootError,
    },
}

impl AppMode {
    /// Whether the application is in `Fatal`.
    pub fn is_fatal(&self) -> bool {
        matches!(self, AppMode::Fatal { .. })
    }
}

/// A storage request tracked until its completion arrives.
#[derive(Clone, Debug, PartialEq)]
enum Request {
    /// Read the `files` index.
    ReadFiles,
    /// Read `settings`.
    ReadSettings,
    /// Write the `files` index.
    WriteFiles,
    /// Write `settings`.
    WriteSettings,
    /// Read one save file for a loading document.
    ReadFile {
        /// Document that is loading.
        doc: DocId,
        /// File being read.
        file: FileId,
        /// Request number of the `Open`.
        req: u32,
        /// The `Open` operation.
        op: FileOp,
    },
}

/// Wall-clock seconds between two autosave checks of one document.
const AUTOSAVE_PERIOD: f64 = 300.0;

/// What a completed write does.
#[derive(Clone, Debug, PartialEq)]
enum WriteKind {
    /// Save back to the bound file.
    Save,
    /// Save to a new file and bind it.
    SaveAs {
        /// Display name of the new file.
        name: String,
    },
    /// Save before closing.
    Close,
    /// Periodic save of a bound, dirty document; no `FileResult`.
    AutoSave,
}

impl WriteKind {
    /// Whether the completion answers a renderer request.
    fn answers_request(&self) -> bool {
        !matches!(self, WriteKind::AutoSave)
    }
}

/// One in-flight file write.
#[derive(Clone, Debug, PartialEq)]
struct PendingWrite {
    /// Document.
    doc: DocId,
    /// File being written.
    file: FileId,
    /// Request number of the file command.
    req: u32,
    /// The file command.
    op: FileOp,
    /// What to do on success.
    kind: WriteKind,
    /// `dirty_epoch` captured before encoding.
    save_epoch: u64,
    /// Encoded size in bytes.
    size: u64,
}

/// The composition root.
pub struct Game {
    build: BuildInfo,
    content: Box<dyn ContentSource>,
    registry: Option<Registry>,
    config: GameConfig,
    workspace: Workspace,
    files: FileIndex,
    ids: u64,
    settings: AppSettings,
    mode: AppMode,
    pending: BTreeMap<OpId, Request>,
    writes: BTreeMap<OpId, PendingWrite>,
    read_queue: Vec<Request>,
    write_queue: Vec<(PendingWrite, Vec<u8>)>,
    remove_queue: Vec<String>,
    started: bool,
    index_ready: bool,
    ready_received: bool,
    welcome_sent: bool,
    settings_dirty: bool,
    files_dirty: bool,
    next_seq: u32,
    /// Last accepted renderer request number (`FileCmd`/`Cmd`/`Ops` share one
    /// counter); 0 means no request was accepted yet.
    last_req: u32,
    outbox: Vec<MainMsg>,
    want_exit: bool,
    last_snapshot: f64,
    last_status: f64,
    last_stats: f64,
    pending_snapshot: BTreeSet<DocId>,
    sent_diag: BTreeMap<DocId, Vec<proto::DiagItem>>,
    /// Wall time of the last autosave check of each document.
    autosave_check: BTreeMap<DocId, f64>,
}

impl std::fmt::Debug for Game {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Game")
            .field("build", &self.build)
            .field("mode", &self.mode)
            .field("docs", &self.workspace.len())
            .field("files", &self.files.entries.len())
            .finish_non_exhaustive()
    }
}

impl Default for Game {
    fn default() -> Game {
        Game::new()
    }
}

impl Game {
    /// The game with the built-in content pack and defaults.
    pub fn new() -> Game {
        Game::with_env(GameEnv {
            content: Box::new(BuiltinContent),
            config: GameConfig::default(),
            build: BuildInfo::default(),
        })
    }

    /// The game with injected content and configuration.
    pub fn with_env(env: GameEnv) -> Game {
        let GameEnv {
            content,
            mut config,
            build,
        } = env;
        let last_map = config.last_map.take();
        let mut game = Game {
            build,
            content,
            registry: None,
            config: GameConfig {
                default_sim: config.default_sim.clone(),
                last_map,
            },
            workspace: Workspace::new(),
            files: FileIndex::new(),
            ids: 0,
            settings: AppSettings::default(),
            mode: AppMode::Boot,
            pending: BTreeMap::new(),
            writes: BTreeMap::new(),
            read_queue: Vec::new(),
            write_queue: Vec::new(),
            remove_queue: Vec::new(),
            started: false,
            index_ready: false,
            ready_received: false,
            welcome_sent: false,
            settings_dirty: false,
            files_dirty: false,
            next_seq: 0,
            last_req: 0,
            outbox: Vec::new(),
            want_exit: false,
            last_snapshot: f64::NEG_INFINITY,
            last_status: 0.0,
            last_stats: 0.0,
            pending_snapshot: BTreeSet::new(),
            sent_diag: BTreeMap::new(),
            autosave_check: BTreeMap::new(),
        };
        match game.load_and_validate() {
            Ok(registry) => game.registry = Some(registry),
            Err(error) => game.mode = AppMode::Fatal { error },
        }
        game
    }

    fn load_and_validate(&mut self) -> Result<Registry, BootError> {
        let registry = self
            .content
            .load()
            .map_err(|error| BootError::content(vec![error.into()]))?;
        if registry.schema != crate::registry::SCHEMA {
            return Err(BootError {
                code: ErrorCode::SCHEMA_MISMATCH,
                items: Vec::new(),
            });
        }
        let items = crate::registry::validate(&registry);
        if items.is_empty() {
            Ok(registry)
        } else {
            Err(BootError::content(items))
        }
    }

    /// The current global mode.
    pub fn mode(&self) -> &AppMode {
        &self.mode
    }

    /// The registry master copy.
    pub fn registry(&self) -> Option<&Registry> {
        self.registry.as_ref()
    }

    /// The workspace.
    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    /// The file index.
    pub fn files(&self) -> &FileIndex {
        &self.files
    }

    /// The global settings.
    pub fn settings(&self) -> &AppSettings {
        &self.settings
    }

    /// The process-wide `ObjId` high-water mark.
    pub fn next_obj(&self) -> u64 {
        self.ids
    }

    /// Sets the object-id high-water mark (test-only hook).
    #[cfg(feature = "testkit")]
    pub(crate) fn set_id_high_water(&mut self, base: u64) {
        self.ids = base;
    }

    /// Sets the last accepted renderer request number (test-only hook).
    #[cfg(feature = "testkit")]
    pub(crate) fn set_request_high_water(&mut self, req: u32) {
        self.last_req = req;
    }

    /// The session of a loaded document.
    pub fn session(&self, doc: DocId) -> Option<&GameSession> {
        self.workspace
            .get(doc)
            .and_then(|document| document.session())
    }

    /// The session of a loaded document, mutably.
    pub fn session_mut(&mut self, doc: DocId) -> Option<&mut GameSession> {
        self.workspace
            .get_mut(doc)
            .and_then(|document| document.session_mut())
    }

    /// The build identity.
    pub fn build_info(&self) -> BuildInfo {
        self.build
    }

    /// Whether the loop is about to exit.
    pub fn wants_exit(&self) -> bool {
        self.want_exit
    }

    // ---- outbound ----

    fn send(&mut self, message: MainMsg) {
        self.outbox.push(message);
    }

    fn flush(&mut self, outbox: &mut ccineud_lib::message::Outbox) {
        for message in self.outbox.drain(..) {
            self.next_seq = self.next_seq.wrapping_add(1);
            let bytes = proto::encode_main(&message, self.next_seq);
            outbox.push(Message::new(bytes));
        }
    }

    fn send_registry_meta(&mut self) {
        if let Some(registry) = self.registry.as_ref() {
            let schema = registry.schema;
            let content = registry.content;
            let view = registry.view();
            self.send(MainMsg::RegistryMeta {
                schema,
                content,
                view,
            });
        }
    }

    fn send_workspace(&mut self) {
        self.send(MainMsg::Workspace {
            docs: self.workspace.infos(),
            active: self.workspace.active(),
        });
    }

    fn send_file_result(
        &mut self,
        req: u32,
        op: FileOp,
        doc: Option<DocId>,
        file: Option<FileId>,
        result: Result<(), ErrorCode>,
    ) {
        self.send(MainMsg::FileResult {
            req,
            op,
            doc,
            file,
            result,
        });
    }

    fn send_fatal(&mut self, error: BootError) {
        let items = error
            .items
            .iter()
            .map(|item| proto::ContentErrorItem {
                rule: item.rule,
                key: item.key.clone(),
                detail: item.detail.clone(),
            })
            .collect();
        self.send(MainMsg::Fatal {
            code: error.code,
            items,
        });
        self.mode = AppMode::Fatal { error };
    }

    fn send_settings(&mut self) {
        let recent = self
            .settings
            .recent
            .iter()
            .filter_map(|id| self.files.get(*id).cloned())
            .collect();
        self.send(MainMsg::Settings {
            blob: if self.settings.ui_blob.is_empty() {
                None
            } else {
                Some(self.settings.ui_blob.clone())
            },
            recent,
        });
    }

    // ---- storage ----

    fn submit(&mut self, storage: &mut Storage, request: Request) {
        let result = match &request {
            Request::ReadFiles => storage.read(file::INDEX_KEY),
            Request::ReadSettings => storage.read(file::SETTINGS_KEY),
            Request::WriteFiles => {
                let bytes = self.files.encode();
                storage.write(file::INDEX_KEY, &bytes)
            }
            Request::WriteSettings => {
                let bytes = self.settings.encode();
                storage.write(file::SETTINGS_KEY, &bytes)
            }
            Request::ReadFile { file, .. } => storage.read(&file::file_key(*file)),
        };
        if let Ok(op) = result {
            self.pending.insert(op, request);
        }
    }

    /// Submits the reads and writes queued by message handlers of this tick.
    fn flush_queues(&mut self, storage: &mut Storage) {
        for request in std::mem::take(&mut self.read_queue) {
            self.submit(storage, request);
        }
        for (pending, bytes) in std::mem::take(&mut self.write_queue) {
            match storage.write(&file::file_key(pending.file), &bytes) {
                Ok(op) => {
                    self.writes.insert(op, pending);
                }
                Err(error) => self.fail_write(pending, &error),
            }
        }
        for key in std::mem::take(&mut self.remove_queue) {
            let _ = storage.remove(&key);
        }
    }

    fn handle_storage_events(&mut self, events: &[StorageEvent]) {
        for event in events {
            if let Some(pending) = self.writes.remove(&event.op()) {
                match event {
                    StorageEvent::Write { result, .. } => match result {
                        Ok(()) => self.finish_write(pending),
                        Err(error) => self.fail_write(pending, error),
                    },
                    _ => self.fail_write(pending, &StorageError::Unavailable),
                }
                continue;
            }
            let pending = match self.pending.remove(&event.op()) {
                Some(pending) => pending,
                None => continue,
            };
            match (pending, event) {
                (Request::ReadFiles, StorageEvent::Read { result, .. }) => {
                    self.files = match result {
                        Ok(Some(bytes)) => FileIndex::decode(bytes).unwrap_or_default(),
                        _ => FileIndex::new(),
                    };
                    self.config.last_map =
                        self.config
                            .last_map
                            .or(self.settings.last_map)
                            .filter(|map| {
                                self.registry
                                    .as_ref()
                                    .map(|r| r.map_preset(*map).is_some())
                                    .unwrap_or(false)
                            });
                    self.index_ready = true;
                    self.enter_workspace();
                }
                (Request::ReadSettings, StorageEvent::Read { result, .. }) => {
                    self.settings = match result {
                        Ok(Some(bytes)) => AppSettings::decode(bytes),
                        _ => AppSettings::default(),
                    };
                    self.config.last_map = self.config.last_map.or(self.settings.last_map);
                }
                (Request::WriteSettings, StorageEvent::Write { result, .. }) => {
                    if result.is_ok() {
                        self.send_settings();
                    }
                }
                (Request::WriteFiles, StorageEvent::Write { .. }) => {}
                (
                    Request::ReadFile {
                        doc,
                        file,
                        req,
                        op,
                    },
                    StorageEvent::Read { result, .. },
                ) => self.finish_read_file(doc, file, req, op, result),
                _ => {}
            }
        }
    }

    /// Completes one `Open` read: validates the header, then hands the bytes to
    /// the loading job. Any failure closes the tab again.
    fn finish_read_file(
        &mut self,
        doc: DocId,
        file: FileId,
        req: u32,
        op: FileOp,
        result: &Result<Option<Vec<u8>>, StorageError>,
    ) {
        let bytes = match result {
            Ok(Some(bytes)) => bytes.clone(),
            Ok(None) => {
                self.drop_stale_file(file);
                self.abort_open(doc, req, op, Some(file), ErrorCode::FILE_NOT_FOUND);
                return;
            }
            Err(error) => {
                let code = storage_code(error);
                self.abort_open(doc, req, op, Some(file), code);
                return;
            }
        };
        let registry = match self.registry.as_ref() {
            Some(registry) => registry.clone(),
            None => {
                self.abort_open(doc, req, op, Some(file), ErrorCode::NOT_READY);
                return;
            }
        };
        if let Err(code) = crate::store::check_header(&bytes, proto::PROTO, &registry) {
            self.abort_open(doc, req, op, Some(file), code);
            return;
        }
        let document = match self.workspace.get_mut(doc) {
            Some(document) => document,
            None => return,
        };
        if let Some(job) = document.body.job_mut() {
            job.provide_bytes(bytes);
        }
    }

    fn abort_open(
        &mut self,
        doc: DocId,
        req: u32,
        op: FileOp,
        file: Option<FileId>,
        code: ErrorCode,
    ) {
        let existed = self.workspace.remove(doc).is_some();
        self.autosave_check.remove(&doc);
        self.sent_diag.remove(&doc);
        if !existed {
            return;
        }
        self.send_workspace();
        self.send_file_result(req, op, Some(doc), file, Err(code));
    }

    /// Removes an index entry (and its recent reference) whose stored bytes are
    /// gone, unless an open document is still bound to it.
    fn drop_stale_file(&mut self, file: FileId) {
        let bound = self
            .workspace
            .iter()
            .any(|(_, document)| document.file == Some(file) && document.body.is_loaded());
        if bound {
            return;
        }
        if self.files.remove(file).is_some() {
            self.files_dirty = true;
        }
        if self.settings.recent.contains(&file) {
            self.settings.forget(file);
            self.settings_dirty = true;
        }
    }

    /// A successful write: update the binding, the dirty epoch and the index,
    /// then answer the file command (autosaves only update the state and log).
    fn finish_write(&mut self, pending: PendingWrite) {
        let PendingWrite {
            doc,
            file,
            req,
            op,
            kind,
            save_epoch,
            size,
        } = pending;
        match kind {
            WriteKind::Save | WriteKind::AutoSave => {
                if let Some(entry) = self.files.get(file).cloned() {
                    if entry.size != size {
                        self.files.upsert(FileEntry { size, ..entry });
                        self.files_dirty = true;
                    }
                }
                if let Some(document) = self.workspace.get_mut(doc) {
                    document.saved_epoch = save_epoch;
                }
                if let Some(session) = self.workspace.get_mut(doc).and_then(|d| d.session_mut()) {
                    session.log(proto::LogKind::Storage, Vec::new(), None);
                }
                if kind.answers_request() {
                    self.settings.touch_recent(file);
                    self.settings_dirty = true;
                    self.send_file_result(req, op, Some(doc), Some(file), Ok(()));
                }
                self.send_workspace();
            }
            WriteKind::SaveAs { name } => {
                self.files.upsert(FileEntry {
                    file,
                    kind: FileKind::Save,
                    name: name.clone(),
                    size,
                });
                self.files_dirty = true;
                if let Some(document) = self.workspace.get_mut(doc) {
                    document.file = Some(file);
                    document.title = name;
                    document.saved_epoch = save_epoch;
                }
                if let Some(session) = self.workspace.get_mut(doc).and_then(|d| d.session_mut()) {
                    session.log(proto::LogKind::Storage, Vec::new(), None);
                }
                self.settings.touch_recent(file);
                self.settings_dirty = true;
                self.send_file_result(req, op, Some(doc), Some(file), Ok(()));
                self.send_workspace();
            }
            WriteKind::Close => {
                if let Some(document) = self.workspace.get_mut(doc) {
                    document.saved_epoch = save_epoch;
                }
                self.workspace.remove(doc);
                self.autosave_check.remove(&doc);
                self.sent_diag.remove(&doc);
                self.send_workspace();
                self.send_file_result(req, op, Some(doc), Some(file), Ok(()));
            }
        }
    }

    /// A failed write: keep the tab open, keep the dirty flag and report the
    /// mapped storage error (autosaves only log it).
    fn fail_write(&mut self, pending: PendingWrite, error: &StorageError) {
        let code = storage_code(error);
        if let Some(session) = self
            .workspace
            .get_mut(pending.doc)
            .and_then(|document| document.session_mut())
        {
            session.log(proto::LogKind::Storage, Vec::new(), Some(code.0));
        }
        if !pending.kind.answers_request() {
            return;
        }
        self.send_file_result(
            pending.req,
            pending.op,
            Some(pending.doc),
            Some(pending.file),
            Err(code),
        );
    }

    // ---- autosave ----

    /// Runs at most one autosave encode per tick, active document first and the
    /// rest in `DocId` order.
    fn run_autosave(&mut self, now: f64) {
        self.autosave_check
            .retain(|doc, _| self.workspace.get(*doc).is_some());
        let active = self.workspace.active();
        let mut order: Vec<DocId> = Vec::new();
        if let Some(doc) = active {
            order.push(doc);
        }
        for doc in self.workspace.ids() {
            if Some(doc) != active {
                order.push(doc);
            }
        }
        for doc in order {
            match self.autosave_check.get(&doc).copied() {
                None => {
                    self.autosave_check.insert(doc, now);
                }
                Some(last) if now - last < AUTOSAVE_PERIOD => {}
                Some(_) => {
                    if self.autosave_document(doc, now) {
                        return;
                    }
                }
            }
        }
    }

    /// Queues one autosave write when the document is eligible; returns whether
    /// a write was queued.
    fn autosave_document(&mut self, doc: DocId, now: f64) -> bool {
        let (file, dirty, state, loaded) = match self.workspace.get(doc) {
            Some(document) => (
                document.file,
                document.dirty(),
                document.state,
                document.body.is_loaded(),
            ),
            None => return false,
        };
        let file = match file {
            Some(file) => file,
            // Unnamed documents are never autosaved.
            None => return false,
        };
        if !loaded
            || !dirty
            || state == DocState::CoreInvalid
            || self.doc_busy(doc)
            || self.files.get(file).is_none()
        {
            return false;
        }
        match self.encode_document(doc) {
            Ok((bytes, save_epoch)) => {
                self.autosave_check.insert(doc, now);
                let size = bytes.len() as u64;
                self.write_queue.push((
                    PendingWrite {
                        doc,
                        file,
                        req: 0,
                        op: FileOp::Save { doc },
                        kind: WriteKind::AutoSave,
                        save_epoch,
                        size,
                    },
                    bytes,
                ));
                true
            }
            Err(code) => {
                // The check is spent: retrying right away cannot succeed (for
                // example while core edits are pending).
                self.autosave_check.insert(doc, now);
                if let Some(session) = self
                    .workspace
                    .get_mut(doc)
                    .and_then(|document| document.session_mut())
                {
                    session.log(proto::LogKind::Storage, Vec::new(), Some(code.0));
                }
                false
            }
        }
    }

    // ---- inbound ----

    fn ingest(&mut self, messages: &[Message]) {
        for message in messages {
            let decoded = match proto::decode_render(message.as_bytes()) {
                Ok((_seq, decoded)) => decoded,
                Err(_) => continue,
            };
            self.handle(decoded);
        }
    }

    fn handle(&mut self, message: RenderMsg) {
        if self.mode.is_fatal() {
            return;
        }
        match message {
            RenderMsg::Ready { proto: version } => self.on_ready(version),
            RenderMsg::LoadSettings { req: _ } => self.send_settings(),
            RenderMsg::SaveSettings { blob } => {
                self.settings.ui_blob = blob;
                self.settings_dirty = true;
            }
            RenderMsg::FileCmd { req, op } => {
                if self.accept_request(req) {
                    self.on_file_cmd(req, op);
                } else {
                    self.send_file_result(req, op, None, None, Err(ErrorCode::BAD_REQUEST));
                }
            }
            RenderMsg::Cmd { doc, req, ops } => {
                if self.accept_request(req) {
                    self.on_cmd(doc, req, &ops);
                } else {
                    self.on_ack_failure(doc, req, ErrorCode::BAD_REQUEST);
                }
            }
            RenderMsg::Ops { doc, req, ops } => {
                if self.accept_request(req) {
                    self.on_ops(doc, req, &ops);
                } else {
                    self.on_ack_failure(doc, req, ErrorCode::BAD_REQUEST);
                }
            }
            RenderMsg::DocUi { doc, blob } => {
                if let Some(document) = self.workspace.get_mut(doc) {
                    if let Some(session) = document.body.session_mut() {
                        session.world.ui_blob = blob;
                    } else {
                        document.ui_blob = blob;
                    }
                }
            }
            RenderMsg::TerrainRequest {
                doc,
                req,
                focus,
                visible,
            } => self.on_terrain_request(doc, req, focus, visible),
            RenderMsg::RequestHistory { doc, range } => {
                let samples = self
                    .workspace
                    .get(doc)
                    .and_then(|document| document.session())
                    .map(|session| session.history(range))
                    .unwrap_or_default();
                if self.workspace.get(doc).and_then(|d| d.session()).is_some() {
                    self.send(MainMsg::History {
                        doc,
                        range,
                        samples,
                    });
                }
            }
            RenderMsg::RequestResync { doc, .. } => self.on_resync(doc),
        }
    }

    /// Checks one renderer request number.
    ///
    /// The renderer's request numbers are monotonic and never reused; `FileCmd`,
    /// `Cmd` and `Ops` share the counter, which wraps from `u32::MAX` to 1 and
    /// never to 0. Duplicate or out-of-order numbers are rejected with
    /// `BadRequest` instead of being ignored, so a confused renderer can never
    /// get one request answered twice or have a stale batch applied. Gaps are
    /// legal because messages without a receipt (`TerrainRequest`,
    /// `RequestHistory`) consume the same counter and may be dropped.
    fn accept_request(&mut self, req: u32) -> bool {
        if !matches!(self.mode, AppMode::Workspace) {
            // The handshake paths answer `NotReady` themselves; nothing is
            // recorded before the workspace exists.
            return true;
        }
        if req == 0 {
            return false;
        }
        // Serial-number arithmetic: the counter wraps at `u32::MAX`, so
        // "newer" means the wrapping difference is in the first half of the
        // range. This rejects both duplicates (difference 0) and old numbers
        // from before the wrap without special-casing the boundary.
        let accepted = self.last_req == 0 || {
            let diff = req.wrapping_sub(self.last_req);
            diff != 0 && diff < 0x8000_0000
        };
        if accepted {
            self.last_req = req;
        }
        accepted
    }

    fn on_ack_failure(&mut self, doc: DocId, req: u32, code: ErrorCode) {
        self.send(MainMsg::Ack {
            doc,
            req,
            created: Vec::new(),
            error: Some(proto::AckError { cmd_index: 0, code }),
        });
    }

    fn on_ready(&mut self, version: u16) {
        if version != proto::PROTO {
            let error = BootError {
                code: ErrorCode::PROTOCOL_VERSION_MISMATCH,
                items: Vec::new(),
            };
            self.send_fatal(error);
            return;
        }
        self.ready_received = true;
        self.enter_workspace();
    }

    /// Enters the workspace once the handshake is done and the file index has
    /// been read (the index is loaded at startup, before the start page is
    /// usable).
    fn enter_workspace(&mut self) {
        if !matches!(self.mode, AppMode::Boot) || !self.ready_received || !self.index_ready {
            return;
        }
        self.mode = AppMode::Workspace;
        self.send_registry_meta();
        self.send_workspace();
    }

    fn on_file_cmd(&mut self, req: u32, op: FileOp) {
        if matches!(self.mode, AppMode::Boot) {
            self.send_file_result(req, op, None, None, Err(ErrorCode::NOT_READY));
            return;
        }
        match op.clone() {
            FileOp::Quit { force } => self.on_quit(req, op, force),
            FileOp::ReloadContent => self.on_reload(req, op),
            FileOp::ListFiles { kind } => {
                // The recent list is a cache of the index: drop entries whose
                // file is no longer indexed while answering the listing.
                let before = self.settings.recent.len();
                self.settings.recent.retain(|id| self.files.get(*id).is_some());
                if self.settings.recent.len() != before {
                    self.settings_dirty = true;
                }
                self.send(MainMsg::FileList {
                    req,
                    entries: self.files.listed(kind),
                });
                self.send_file_result(req, op, None, None, Ok(()));
            }
            FileOp::New {
                kind,
                map,
                load_level,
                start_of_day,
            } => self.on_new(req, op, kind, map, load_level, start_of_day),
            FileOp::Open { file } => self.on_open(req, op, file),
            FileOp::Activate { doc } => self.on_activate(req, op, doc),
            FileOp::Close { doc, save } => self.on_close(req, op, doc, save),
            FileOp::Save { doc } => self.on_save(req, op, doc),
            FileOp::SaveAs { doc, name } => self.on_save_as(req, op, doc, &name),
            FileOp::DeleteFile { file } => self.on_delete(req, op, file),
            FileOp::RenameFile { file, name } => self.on_rename(req, op, file, &name),
        }
    }

    fn on_quit(&mut self, req: u32, op: FileOp, force: bool) {
        if !force {
            // `Quit` only succeeds once every document is loaded and no read or
            // write is still in flight; the renderer saves or discards first.
            let busy = self
                .workspace
                .iter()
                .any(|(_, document)| !document.body.is_loaded())
                || !self.pending.is_empty()
                || !self.writes.is_empty()
                || !self.write_queue.is_empty();
            if busy {
                self.send_file_result(req, op, None, None, Err(ErrorCode::DOC_BUSY));
                return;
            }
            if self.workspace.any_dirty() {
                self.send_file_result(req, op, None, None, Err(ErrorCode::DIRTY_DOCUMENTS));
                return;
            }
        }
        self.workspace = Workspace::new();
        self.autosave_check.clear();
        self.want_exit = true;
    }

    fn on_reload(&mut self, req: u32, op: FileOp) {
        if !self.workspace.is_empty() {
            self.send_file_result(req, op, None, None, Err(ErrorCode::DOCUMENTS_OPEN));
            return;
        }
        match self.load_and_validate() {
            Ok(registry) => {
                self.registry = Some(registry);
                self.send_registry_meta();
                self.send_file_result(req, op, None, None, Ok(()));
            }
            Err(error) => self.send_fatal(error),
        }
    }

    fn on_new(
        &mut self,
        req: u32,
        op: FileOp,
        kind: FileKind,
        map: Id<MapPreset>,
        load_level: f64,
        start_of_day: f64,
    ) {
        if kind != FileKind::Save {
            self.send_file_result(req, op, None, None, Err(ErrorCode::EDITOR_UNAVAILABLE));
            return;
        }
        if !(0.5..=2.0).contains(&load_level) || !(0.0..=86400.0).contains(&start_of_day) {
            self.send_file_result(req, op, None, None, Err(ErrorCode::INVALID_NEW_FILE_PARAM));
            return;
        }
        let registry = match self.registry.as_ref() {
            Some(registry) => registry,
            None => {
                self.send_file_result(req, op, None, None, Err(ErrorCode::NOT_READY));
                return;
            }
        };
        if registry.map_preset(map).is_none() {
            self.send_file_result(req, op, None, None, Err(ErrorCode::UNKNOWN_MAP_PRESET));
            return;
        }
        let doc_id = self.workspace.alloc_id();
        let seed = session_seed(doc_id);
        let run = crate::game::RunState {
            load_level: load_level as f32,
            start_of_day,
            ..crate::game::RunState::default()
        };
        let request = (req, op.clone());
        let job = match LoadingJob::new_file(
            map,
            seed,
            self.config.default_sim.clone(),
            run,
            Some(request),
            registry,
        ) {
            Ok(job) => job,
            Err(code) => {
                self.send_file_result(req, op, None, None, Err(code));
                return;
            }
        };
        self.settings.last_map = Some(map);
        self.settings_dirty = true;
        self.workspace.insert(Document {
            id: doc_id,
            kind,
            editor: EditorKind::Game,
            title: format!("未命名-{}", doc_id.0 + 1),
            file: None,
            state: DocState::Loading,
            dirty_epoch: 0,
            saved_epoch: 0,
            ui_blob: Vec::new(),
            body: DocBody::Loading { job },
        });
        self.workspace.activate(doc_id);
        self.send_workspace();
        self.send(MainMsg::SessionState {
            doc: doc_id,
            state: DocState::Loading,
        });
    }

    fn on_open(&mut self, req: u32, op: FileOp, file: FileId) {
        let entry = match self.files.get(file).cloned() {
            Some(entry) => entry,
            None => {
                self.send_file_result(req, op, None, Some(file), Err(ErrorCode::FILE_NOT_FOUND));
                return;
            }
        };
        if entry.kind != FileKind::Save {
            self.send_file_result(req, op, None, Some(file), Err(ErrorCode::EDITOR_UNAVAILABLE));
            return;
        }
        if self.registry.is_none() {
            self.send_file_result(req, op, None, Some(file), Err(ErrorCode::NOT_READY));
            return;
        }
        let doc_id = self.workspace.alloc_id();
        self.workspace.insert(Document {
            id: doc_id,
            kind: FileKind::Save,
            editor: EditorKind::Game,
            title: entry.name,
            file: Some(file),
            state: DocState::Loading,
            dirty_epoch: 0,
            saved_epoch: 0,
            ui_blob: Vec::new(),
            body: DocBody::Loading {
                job: LoadingJob::open_file(Some((req, op.clone()))),
            },
        });
        self.workspace.activate(doc_id);
        self.send_workspace();
        self.send(MainMsg::SessionState {
            doc: doc_id,
            state: DocState::Loading,
        });
        self.read_queue.push(Request::ReadFile {
            doc: doc_id,
            file,
            req,
            op,
        });
    }

    fn on_activate(&mut self, req: u32, op: FileOp, doc: DocId) {
        if !self.workspace.activate(doc) {
            self.send_file_result(req, op, Some(doc), None, Err(ErrorCode::UNKNOWN_DOC));
            return;
        }
        self.send_workspace();
        self.send_file_result(req, op, Some(doc), None, Ok(()));
        self.last_snapshot = f64::NEG_INFINITY;
        self.refresh_and_send_alarms(doc);
        self.refresh_and_send_objectives(doc);
        self.sync_diagnostics(doc);
        self.send_document_status(doc);
        self.send_stats(doc);
        self.send_snapshot(doc);
    }

    fn on_close(&mut self, req: u32, op: FileOp, doc: DocId, save: bool) {
        let (bound, loaded) = match self.workspace.get(doc) {
            Some(document) => (document.file, document.body.is_loaded()),
            None => {
                self.send_file_result(req, op, Some(doc), None, Err(ErrorCode::UNKNOWN_DOC));
                return;
            }
        };
        // A close competes with an in-flight save of the same document: the
        // write would otherwise complete for a document that is already gone.
        if self.doc_busy(doc) {
            self.send_file_result(req, op, Some(doc), None, Err(ErrorCode::DOC_BUSY));
            return;
        }
        if save {
            if !loaded {
                self.send_file_result(req, op, Some(doc), None, Err(ErrorCode::INVALID_TRANSITION));
                return;
            }
            let file = match bound {
                Some(file) => file,
                None => {
                    self.send_file_result(
                        req,
                        op,
                        Some(doc),
                        None,
                        Err(ErrorCode::UNTITLED_DOCUMENT),
                    );
                    return;
                }
            };
            self.save_document(doc, file, req, op, WriteKind::Close);
            return;
        }
        // Closing a loading document cancels its construction; the request that
        // created it still gets its single result.
        let cancelled = self
            .workspace
            .get(doc)
            .and_then(|document| document.body.job())
            .and_then(|job| job.request.clone());
        self.workspace.remove(doc);
        self.autosave_check.remove(&doc);
        self.sent_diag.remove(&doc);
        self.send_workspace();
        if let Some((cancelled_req, cancelled_op)) = cancelled {
            self.send_file_result(cancelled_req, cancelled_op, Some(doc), None, Ok(()));
        }
        self.send_file_result(req, op, Some(doc), None, Ok(()));
    }

    fn on_save(&mut self, req: u32, op: FileOp, doc: DocId) {
        let file = match self.workspace.get(doc) {
            None => {
                self.send_file_result(req, op, Some(doc), None, Err(ErrorCode::UNKNOWN_DOC));
                return;
            }
            Some(document) if !document.body.is_loaded() => {
                self.send_file_result(req, op, Some(doc), None, Err(ErrorCode::INVALID_TRANSITION));
                return;
            }
            Some(document) => match document.file {
                Some(file) => file,
                None => {
                    self.send_file_result(
                        req,
                        op,
                        Some(doc),
                        None,
                        Err(ErrorCode::UNTITLED_DOCUMENT),
                    );
                    return;
                }
            },
        };
        self.save_document(doc, file, req, op, WriteKind::Save);
    }

    fn on_save_as(&mut self, req: u32, op: FileOp, doc: DocId, name: &str) {
        let loaded = match self.workspace.get(doc) {
            None => {
                self.send_file_result(req, op, Some(doc), None, Err(ErrorCode::UNKNOWN_DOC));
                return;
            }
            Some(document) if !document.body.is_loaded() => {
                self.send_file_result(req, op, Some(doc), None, Err(ErrorCode::INVALID_TRANSITION));
                return;
            }
            Some(_) => true,
        };
        debug_assert!(loaded);
        if let Err(code) = file::validate_name(name) {
            self.send_file_result(req, op, Some(doc), None, Err(code));
            return;
        }
        if self.files.name_taken(name, None) {
            self.send_file_result(req, op, Some(doc), None, Err(ErrorCode::FILE_NAME_TAKEN));
            return;
        }
        if self.doc_busy(doc) {
            self.send_file_result(req, op, Some(doc), None, Err(ErrorCode::DOC_BUSY));
            return;
        }
        let (bytes, save_epoch) = match self.encode_document(doc) {
            Ok(encoded) => encoded,
            Err(code) => {
                self.send_file_result(req, op, Some(doc), None, Err(code));
                return;
            }
        };
        let new_file = self.files.alloc();
        let size = bytes.len() as u64;
        self.write_queue.push((
            PendingWrite {
                doc,
                file: new_file,
                req,
                op,
                kind: WriteKind::SaveAs {
                    name: name.to_owned(),
                },
                save_epoch,
                size,
            },
            bytes,
        ));
    }

    /// Encodes a loaded document and captures the dirty epoch the save covers.
    fn encode_document(&self, doc: DocId) -> Result<(Vec<u8>, u64), ErrorCode> {
        let document = self.workspace.get(doc).ok_or(ErrorCode::UNKNOWN_DOC)?;
        let session = document.body.session().ok_or(ErrorCode::INVALID_TRANSITION)?;
        let bytes = session.to_bytes().map_err(|error| error.code)?;
        Ok((bytes, document.dirty_epoch))
    }

    /// Queues one save (or save-and-close) write for a loaded document.
    fn save_document(&mut self, doc: DocId, file: FileId, req: u32, op: FileOp, kind: WriteKind) {
        if self.doc_busy(doc) {
            self.send_file_result(req, op, Some(doc), Some(file), Err(ErrorCode::DOC_BUSY));
            return;
        }
        if self.files.get(file).is_none() {
            self.send_file_result(req, op, Some(doc), Some(file), Err(ErrorCode::FILE_NOT_FOUND));
            return;
        }
        let (bytes, save_epoch) = match self.encode_document(doc) {
            Ok(encoded) => encoded,
            Err(code) => {
                self.send_file_result(req, op, Some(doc), Some(file), Err(code));
                return;
            }
        };
        let size = bytes.len() as u64;
        self.write_queue.push((
            PendingWrite {
                doc,
                file,
                req,
                op,
                kind,
                save_epoch,
                size,
            },
            bytes,
        ));
    }

    fn doc_busy(&self, doc: DocId) -> bool {
        self.writes.values().any(|write| write.doc == doc)
            || self.write_queue.iter().any(|(write, _)| write.doc == doc)
    }

    fn on_delete(&mut self, req: u32, op: FileOp, file: FileId) {
        if self.files.remove(file).is_none() {
            self.send_file_result(req, op, None, Some(file), Err(ErrorCode::FILE_NOT_FOUND));
            return;
        }
        self.settings.forget(file);
        self.settings_dirty = true;
        self.files_dirty = true;
        self.remove_queue.push(file::file_key(file));
        self.send_file_result(req, op, None, Some(file), Ok(()));
    }

    fn on_rename(&mut self, req: u32, op: FileOp, file: FileId, name: &str) {
        if let Err(code) = file::validate_name(name) {
            self.send_file_result(req, op, None, Some(file), Err(code));
            return;
        }
        if self.files.get(file).is_none() {
            self.send_file_result(req, op, None, Some(file), Err(ErrorCode::FILE_NOT_FOUND));
            return;
        }
        if self.files.name_taken(name, Some(file)) {
            self.send_file_result(req, op, None, Some(file), Err(ErrorCode::FILE_NAME_TAKEN));
            return;
        }
        let mut entry = match self.files.get(file).cloned() {
            Some(entry) => entry,
            None => return,
        };
        entry.name = name.to_owned();
        self.files.upsert(entry);
        self.files_dirty = true;
        self.send_file_result(req, op, None, Some(file), Ok(()));
    }

    fn on_terrain_request(
        &mut self,
        doc: DocId,
        req: u32,
        focus: ChunkKey,
        visible: Vec<ChunkKey>,
    ) {
        let loaded = match self.workspace.get_mut(doc).and_then(|d| d.body.session_mut()) {
            Some(session) => session.terrain_request(req, focus, &visible),
            None => return,
        };
        for (chunk, terrain) in loaded {
            self.send(MainMsg::Terrain {
                doc,
                req,
                chunk,
                cells: terrain.cells(),
            });
        }
    }

    /// Generates queued terrain for the active document, with the per-tick
    /// budget and the unload hysteresis.
    fn process_terrain(&mut self) {
        let doc = match self.workspace.active() {
            Some(doc) => doc,
            None => return,
        };
        let chunks = match self.workspace.get_mut(doc).and_then(|d| d.body.session_mut()) {
            Some(session) => session.terrain_step(crate::model::map::LOAD_BUDGET),
            None => return,
        };
        for (chunk, req, terrain) in chunks {
            self.send(MainMsg::Terrain {
                doc,
                req,
                chunk,
                cells: terrain.cells(),
            });
        }
    }

    /// Regenerates the chunks touched by a map edit and pushes them.
    fn push_terrain_edits(&mut self, doc: DocId, keys: &[ChunkKey]) {
        if keys.is_empty() {
            return;
        }
        let chunks = match self.workspace.get_mut(doc).and_then(|d| d.body.session_mut()) {
            Some(session) => session.terrain_edited(keys),
            None => return,
        };
        for (chunk, terrain) in chunks {
            self.send(MainMsg::Terrain {
                doc,
                req: 0,
                chunk,
                cells: terrain.cells(),
            });
        }
    }

    fn on_resync(&mut self, doc: DocId) {
        let (message, table) = match self.workspace.get(doc).and_then(|d| d.session()) {
            Some(session) => (
                wire::world_full(doc, &session.world.model),
                session.scene_table().clone(),
            ),
            None => return,
        };
        self.send(message);
        self.send(MainMsg::Table { doc, table });
        self.send_snapshot(doc);
        self.pending_snapshot.remove(&doc);
    }

    // ---- editing ----

    fn on_cmd(&mut self, doc: DocId, req: u32, ops: &[CmdOp]) {
        if !self.session_ready(doc, req) {
            return;
        }
        let mut messages: Vec<MainMsg> = Vec::new();
        let touch: bool;
        let tile_chunks: Vec<ccineud_common::registry::ChunkKey>;
        let retried: bool;
        let next_obj: u64;
        // Object ids are process-wide: a session that has been idle while
        // another document allocated ids must continue above the high-water
        // mark instead of reusing them.
        let high_water = self.ids;
        {
            let document = match self.workspace.get_mut(doc) {
                Some(document) => document,
                None => return,
            };
            let session = match document.session_mut() {
                Some(session) => session,
                None => return,
            };
            session.world.model.next_obj = session.world.model.next_obj.max(high_water);
            let before = session.world.doc_state();
            let before_solver = session.world.run.solver;
            let table_before = session.scene_table().version;
            let outcome = session.apply_cmd_batch(ops);
            let table_changed = session.scene_table().version != table_before;
            let mut retried = false;
            if outcome.error.is_none()
                && matches!(before_solver, SolverState::Failed)
                && !matches!(session.world.run.solver, SolverState::CoreInvalid)
            {
                retried = session.retry_advance();
            }
            let after = session.world.doc_state();
            if let Some(delta) = wire::world_delta(doc, &session.world.model, &outcome) {
                messages.push(delta);
            }
            if table_changed {
                messages.push(MainMsg::Table {
                    doc,
                    table: session.scene_table().clone(),
                });
                self.pending_snapshot.insert(doc);
            }
            messages.push(MainMsg::Ack {
                doc,
                req,
                created: outcome.created(),
                error: outcome
                    .error
                    .map(|failure| proto::AckError {
                        cmd_index: failure.cmd_index,
                        code: failure.code,
                    }),
            });
            if after != before {
                messages.push(MainMsg::SessionState { doc, state: after });
            }
            if outcome.state_changed || after != before || retried {
                messages.push(sim_status(doc, &session.world));
            }
            touch = outcome.model_changed || outcome.tiles_changed;
            tile_chunks = outcome.tile_chunks;
            next_obj = session.world.model.next_obj;
        }
        let _ = retried;
        // The session allocates object ids from its own model counter; the
        // process-wide high-water mark must follow so the next document or
        // open starts above every id handed out here.
        self.ids = self.ids.max(next_obj);
        self.sync_document_state(doc);
        if touch {
            if let Some(document) = self.workspace.get_mut(doc) {
                document.touch();
            }
        }
        for message in messages {
            self.send(message);
        }
        self.push_terrain_edits(doc, &tile_chunks);
        self.refresh_and_send_alarms(doc);
        self.refresh_and_send_objectives(doc);
        self.sync_diagnostics(doc);
    }

    fn on_ops(&mut self, doc: DocId, req: u32, ops: &[RuntimeOp]) {
        if !self.session_ready(doc, req) {
            return;
        }
        let mut messages: Vec<MainMsg> = Vec::new();
        let touch: bool;
        {
            let document = match self.workspace.get_mut(doc) {
                Some(document) => document,
                None => return,
            };
            let session = match document.session_mut() {
                Some(session) => session,
                None => return,
            };
            let before = session.world.doc_state();
            let before_solver = session.world.run.solver;
            let outcome = session.apply_ops(ops);
            let mut retried = false;
            if outcome.error.is_none()
                && matches!(before_solver, SolverState::Failed)
                && !matches!(session.world.run.solver, SolverState::CoreInvalid)
            {
                retried = session.retry_advance();
            }
            let after = session.world.doc_state();
            if let Some(delta) = wire::world_delta(doc, &session.world.model, &crate::edit::EditOutcome {
                version: outcome.version,
                changes: outcome.changes.clone(),
                ..Default::default()
            }) {
                messages.push(delta);
            }
            messages.push(MainMsg::Ack {
                doc,
                req,
                created: Vec::new(),
                error: outcome
                    .error
                    .map(|failure| proto::AckError {
                        cmd_index: failure.cmd_index,
                        code: failure.code,
                    }),
            });
            if outcome.run_changed || outcome.state_changed || after != before || retried {
                messages.push(sim_status(doc, &session.world));
            }
            if after != before {
                messages.push(MainMsg::SessionState { doc, state: after });
            }
            if retried {
                self.pending_snapshot.insert(doc);
            }
            touch = outcome.state_changed || outcome.run_changed;
        }
        self.sync_document_state(doc);
        if touch {
            if let Some(document) = self.workspace.get_mut(doc) {
                document.touch();
            }
        }
        for message in messages {
            self.send(message);
        }
        self.refresh_and_send_alarms(doc);
        self.refresh_and_send_objectives(doc);
        self.sync_diagnostics(doc);
    }

    fn sync_document_state(&mut self, doc: DocId) {
        let state = self
            .workspace
            .get(doc)
            .and_then(|document| document.body.session())
            .map(|session| session.world.doc_state());
        if let (Some(state), Some(document)) = (state, self.workspace.get_mut(doc)) {
            document.state = state;
        }
    }

    fn session_ready(&mut self, doc: DocId, req: u32) -> bool {
        let error = match self.workspace.get(doc) {
            None => Some(ErrorCode::UNKNOWN_DOC),
            Some(document) if !document.body.is_loaded() => Some(ErrorCode::NOT_LOADED),
            Some(_) => None,
        };
        match error {
            Some(code) => {
                self.on_ack_failure(doc, req, code);
                false
            }
            None => true,
        }
    }

    // ---- simulation ----

    /// Advances every loaded document once, in `DocId` order.
    fn advance_simulations(&mut self, dt: f32) {
        let ids = self.workspace.ids();
        for doc in ids {
            let mut state_changed = false;
            let mut status: Option<MainMsg> = None;
            let mut after_state = None;
            if let Some(document) = self.workspace.get_mut(doc) {
                if let Some(session) = document.body.session_mut() {
                    let before = session.world.doc_state();
                    let advance = session.advance_wall(f64::from(dt));
                    let after = session.world.doc_state();
                    state_changed = before != after;
                    after_state = Some(after);
                    if advance.steps > 0 || state_changed {
                        status = Some(sim_status(doc, &session.world));
                    }
                }
            }
            if let (true, Some(state)) = (state_changed, after_state) {
                if let Some(document) = self.workspace.get_mut(doc) {
                    document.state = state;
                }
                self.send(MainMsg::SessionState { doc, state });
            }
            if let Some(status) = status {
                self.send(status);
            }
        }
        for doc in self.workspace.ids() {
            self.sync_diagnostics(doc);
        }
    }

    /// Sends a snapshot for the active document when it is due.
    fn sample_active(&mut self, time: f64) {
        let doc = match self.workspace.active() {
            Some(doc) => doc,
            None => return,
        };
        let pending = self.pending_snapshot.remove(&doc);
        if !pending && time - self.last_snapshot < 0.1 {
            return;
        }
        self.last_snapshot = time;
        self.refresh_and_send_alarms(doc);
        self.refresh_and_send_objectives(doc);
        self.send_snapshot(doc);
    }

    fn send_snapshot(&mut self, doc: DocId) {
        let (sample, sim_time) = match self.workspace.get_mut(doc) {
            Some(document) => match document.body.session_mut() {
                Some(session) => match session.sample_scene() {
                    Some(sample) => (sample, session.world.run.sim_time),
                    None => return,
                },
                None => return,
            },
            None => return,
        };
        self.send(MainMsg::Snapshot {
            doc,
            table_version: sample.table_version,
            sim_time,
            values: sample.values,
        });
    }

    fn send_stats(&mut self, doc: DocId) {
        let stats = match self.workspace.get_mut(doc) {
            Some(document) => document.body.session_mut().and_then(|session| session.sample_stats()),
            None => None,
        };
        if let Some(stats) = stats {
            self.send(MainMsg::Stats {
                doc,
                values: stats.values,
                sandbox: stats.sandbox,
            });
        }
    }

    fn send_document_status(&mut self, doc: DocId) {
        let status = match self.workspace.get(doc) {
            Some(document) => match document.body.session() {
                Some(session) => Some(MainMsg::DocStatus {
                    doc,
                    sim_time: session.world.run.sim_time,
                    solver: solver_view(&session.world),
                    alarms: session.alarms().len().min(u16::MAX as usize) as u16,
                }),
                None => None,
            },
            None => None,
        };
        if let Some(status) = status {
            self.send(status);
        }
    }

    /// The once-per-wall-second status bundle.
    fn send_periodic(&mut self, time: f64) {
        if time - self.last_status < 1.0 {
            return;
        }
        let first = self.last_status == 0.0;
        self.last_status = time;
        let ids = self.workspace.ids();
        for doc in ids {
            self.refresh_and_send_alarms(doc);
            self.refresh_and_send_objectives(doc);
            self.sync_diagnostics(doc);
            self.send_document_status(doc);
        }
        if let Some(doc) = self.workspace.active() {
            let loaded = self
                .workspace
                .get(doc)
                .map(|document| document.body.is_loaded())
                .unwrap_or(false);
            if loaded {
                let status = self
                    .workspace
                    .get(doc)
                    .and_then(|document| document.body.session())
                    .map(|session| sim_status(doc, &session.world));
                if let Some(status) = status {
                    self.send(status);
                }
                if first || time - self.last_stats >= 1.0 {
                    self.last_stats = time;
                    self.send_stats(doc);
                }
            }
        }
    }

    // ---- alarms, diagnostics and logs ----

    /// Re-evaluates the document's alarm rules and sends the delta.
    fn refresh_and_send_alarms(&mut self, doc: DocId) {
        let changed = match self.workspace.get_mut(doc).and_then(|d| d.body.session_mut()) {
            Some(session) => session.refresh_alarms(),
            None => return,
        };
        let _ = changed;
        let delta = match self.workspace.get_mut(doc).and_then(|d| d.body.session_mut()) {
            Some(session) => session.take_alarm_delta(),
            None => return,
        };
        if let Some(delta) = delta {
            self.send(MainMsg::Alarms {
                doc,
                add: delta.add,
                update: delta.update,
                remove: delta.remove,
            });
        }
    }

    /// Re-evaluates the document's objective rules and sends the delta.
    fn refresh_and_send_objectives(&mut self, doc: DocId) {
        let changed = match self.workspace.get_mut(doc).and_then(|d| d.body.session_mut()) {
            Some(session) => session.refresh_objectives(),
            None => return,
        };
        if let Some(changed) = changed {
            self.send(MainMsg::Objectives { doc, changed });
        }
    }

    /// Sends the document's core diagnostics when they changed.
    fn sync_diagnostics(&mut self, doc: DocId) {
        let items: Vec<proto::DiagItem> = match self
            .workspace
            .get(doc)
            .and_then(|document| document.body.session())
        {
            Some(session) => session.diagnostic_items(),
            None => return,
        };
        if items.is_empty() {
            // The empty list is announced once (on load, and again when a
            // non-empty list clears), not after every batch.
            match self.sent_diag.get(&doc) {
                Some(previous) if previous.is_empty() => return,
                _ => {
                    self.sent_diag.insert(doc, Vec::new());
                    self.send(MainMsg::Diag { doc, items });
                }
            }
            return;
        }
        if self.sent_diag.get(&doc) == Some(&items) {
            return;
        }
        self.sent_diag.insert(doc, items.clone());
        self.send(MainMsg::Diag { doc, items });
    }

    /// Drains the per-document log rings into one message each.
    fn flush_logs(&mut self) {
        let ids = self.workspace.ids();
        for doc in ids {
            let entries = match self.workspace.get_mut(doc).and_then(|d| d.body.session_mut()) {
                Some(session) => session.take_log(),
                None => continue,
            };
            if !entries.is_empty() {
                self.send(MainMsg::Log { doc, entries });
            }
        }
    }

    // ---- loading ----

    fn advance_loading(&mut self, now: f64) {
        let ids = self.workspace.ids();
        for doc in ids {
            let step = {
                let registry = match self.registry.as_ref() {
                    Some(registry) => registry,
                    None => return,
                };
                let next_obj = self.ids;
                self.workspace
                    .get_mut(doc)
                    .and_then(|document| document.body.job_mut())
                    .map(|job| job.step(registry, next_obj))
            };
            let step = match step {
                Some(step) => step,
                None => continue,
            };
            // Every phase that allocated objects advances the process-wide
            // high-water mark before the next document takes ids.
            if let Some(high_water) = self
                .workspace
                .get(doc)
                .and_then(|document| document.body.job())
                .and_then(|job| job.high_water())
            {
                self.ids = self.ids.max(high_water);
            }
            match step {
                LoadingStep::Working => {
                    if let Some(document) = self.workspace.get(doc) {
                        if let Some(job) = document.body.job() {
                            self.send(MainMsg::Busy {
                                doc,
                                phase: job.phase,
                                progress: job.progress,
                            });
                        }
                    }
                }
                LoadingStep::Done(world) => self.finish_loading(doc, *world, now),
                LoadingStep::Failed(code) => self.fail_loading(doc, code),
            }
        }
    }

    /// Compacts paused documents whose core arenas have too many holes.
    /// Compaction rewrites only core handles; model ids and messages are
    /// unaffected.
    fn maintain_paused_documents(&mut self) {
        let ids = self.workspace.ids();
        for doc in ids {
            let document = match self.workspace.get_mut(doc) {
                Some(document) => document,
                None => continue,
            };
            if let Some(session) = document.body.session_mut() {
                session.maybe_compact();
            }
        }
    }

    fn finish_loading(&mut self, doc: DocId, world: GameWorld, now: f64) {
        let registry = match self.registry.as_ref() {
            Some(registry) => registry.clone(),
            None => return,
        };
        let (request, ui_blob) = match self.workspace.get(doc) {
            Some(document) => (
                document.body.job().and_then(|job| job.request.clone()),
                document.ui_blob.clone(),
            ),
            None => return,
        };
        self.ids = self.ids.max(world.model.next_obj);
        let mut session = GameSession::with_doc(world, registry, doc);
        let state = session.world.doc_state();
        let message = wire::world_full(doc, &session.world.model);
        let table = session.scene_table().clone();
        let sample = session.sample_scene();
        let stats = session.sample_stats();
        let sim_time = session.world.run.sim_time;
        let status = sim_status(doc, &session.world);
        let ui_blob = if ui_blob.is_empty() {
            session.world.ui_blob.clone()
        } else {
            ui_blob
        };
        let document = match self.workspace.get_mut(doc) {
            Some(document) => document,
            None => return,
        };
        document.state = state;
        document.ui_blob = ui_blob.clone();
        document.body = DocBody::Loaded { session };
        self.autosave_check.insert(doc, now);
        self.send(message);
        self.send(MainMsg::Table { doc, table });
        if !ui_blob.is_empty() {
            self.send(MainMsg::RestoreUi {
                doc,
                blob: ui_blob.clone(),
            });
        }
        self.send(MainMsg::SessionState { doc, state });
        self.send(status);
        if let Some(sample) = sample {
            self.send(MainMsg::Snapshot {
                doc,
                table_version: sample.table_version,
                sim_time,
                values: sample.values,
            });
        }
        if let Some(stats) = stats {
            self.send(MainMsg::Stats {
                doc,
                values: stats.values,
                sandbox: stats.sandbox,
            });
        }
        self.refresh_and_send_alarms(doc);
        self.refresh_and_send_objectives(doc);
        self.sync_diagnostics(doc);
        self.last_snapshot = f64::NEG_INFINITY;
        if let Some((req, op)) = request {
            self.send_file_result(req, op, Some(doc), None, Ok(()));
        }
        self.send_workspace();
    }

    fn fail_loading(&mut self, doc: DocId, code: ErrorCode) {
        let request = self
            .workspace
            .get(doc)
            .and_then(|document| document.body.job())
            .and_then(|job| job.request.clone());
        self.workspace.remove(doc);
        self.autosave_check.remove(&doc);
        self.sent_diag.remove(&doc);
        if let Some((req, op)) = request {
            self.send_file_result(req, op, Some(doc), None, Err(code));
        }
        self.send_workspace();
    }
}

impl MainHandler for Game {
    fn step(&mut self, ctx: &mut MainCtx<'_>) -> Flow {
        if !self.started {
            self.started = true;
            self.submit(ctx.storage, Request::ReadFiles);
            self.submit(ctx.storage, Request::ReadSettings);
        }
        if !self.welcome_sent {
            self.welcome_sent = true;
            let build = self.build;
            self.send(MainMsg::Welcome {
                proto: build.proto,
                session: build.session,
                build: build.build,
            });
        }
        self.ingest(ctx.messages);
        // Autosave encodes before the tick submits its storage queue, so the
        // write of a due document is submitted in this same tick.
        self.run_autosave(ctx.time);
        if self.settings_dirty {
            self.settings_dirty = false;
            self.submit(ctx.storage, Request::WriteSettings);
        }
        if self.files_dirty {
            self.files_dirty = false;
            self.submit(ctx.storage, Request::WriteFiles);
        }
        self.flush_queues(ctx.storage);
        self.handle_storage_events(ctx.storage_events);
        self.advance_loading(ctx.time);
        self.maintain_paused_documents();
        self.advance_simulations(ctx.dt);
        self.process_terrain();
        self.sample_active(ctx.time);
        self.send_periodic(ctx.time);
        self.flush_logs();
        self.flush(ctx.outbox);
        if self.want_exit {
            Flow::Exit
        } else {
            Flow::Continue
        }
    }
}

fn storage_code(error: &StorageError) -> ErrorCode {
    match error {
        StorageError::InvalidKey => ErrorCode::STORAGE_INVALID_KEY,
        StorageError::Quota => ErrorCode::STORAGE_QUOTA,
        StorageError::Unavailable => ErrorCode::STORAGE_UNAVAILABLE,
        StorageError::Io(_) => ErrorCode::STORAGE_IO,
    }
}

/// A deterministic seed for a new world; the document id is the only input.
fn session_seed(doc: DocId) -> u64 {
    let mut z = doc.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn solver_view(world: &GameWorld) -> SolverView {
    match world.run.solver {
        SolverState::Ok => SolverView::Ok,
        SolverState::Failed => SolverView::Failed {
            diag: diagnostic_item(world, ErrorCode::SOLVER_FAILED),
        },
        SolverState::CoreInvalid => SolverView::CoreInvalid {
            diag: diagnostic_item(world, ErrorCode::CORE_INVALID),
        },
    }
}

fn diagnostic_item(world: &GameWorld, fallback: ErrorCode) -> proto::DiagItem {
    match world.sim.diagnostics.iter().find(|diag| diag.is_error()) {
        Some(diag) => proto::DiagItem {
            severity: proto::Severity::Error,
            code: diag.code.as_u16(),
            subjects: crate::sim::subject::diagnostic_subjects(
                &world.model,
                &world.sim.assembly,
                diag,
            ),
            params: Vec::new(),
        },
        None => proto::DiagItem {
            severity: proto::Severity::Error,
            code: fallback.0,
            subjects: Vec::new(),
            params: Vec::new(),
        },
    }
}

fn sim_status(doc: DocId, world: &GameWorld) -> MainMsg {
    let solver = solver_view(world);
    MainMsg::SimStatus {
        doc,
        speed: world.run.speed,
        paused: world.run.paused,
        achieved_speed: world.run.achieved_speed,
        sim_time: world.run.sim_time,
        solver,
        latency: proto::LatencyStats {
            ticks: 0,
            msg_in: 0,
            msg_out: 0,
            sim_ms: 0.0,
            tick_ms: 0.0,
        },
    }
}
