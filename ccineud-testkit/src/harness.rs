//! The protocol-path harness: virtual clock, message pump and the `Game`.
//!
//! Everything goes through the real main loop: the harness encodes frames with
//! the protocol codec, ticks the headless loop on an injected clock and hands
//! the decoded outbound messages to the checking peer. It never calls into the
//! model to make something happen; `Sim` exists for read-only inspection.

use std::collections::BTreeSet;

use ccineud_common::proto::{
    self, BusyPhase, CmdOp, DocId, DocState, ErrorCode, FileEntry, FileId, FileKind, FileOp,
    HistoryRange, HistorySample, MainMsg, ObjId, RenderMsg, RuntimeOp,
};
use ccineud_common::registry::{ChunkKey, Key, MapPreset, Registry};
use ccineud_lib::headless::Headless;
use ccineud_lib::runtime::main::{Flow, MainConfig};
use ccineud_main::runtime::{
    AppMode, BuildInfo, ContentSource, FixedContent, Game, GameConfig, GameEnv,
};
use ccineud_main::session::GameSession;
use ccineud_main::testkit::DebugSummary;
use ccineud_util::Id;

use crate::fixture::{Fixture, FixtureView, RegistryMetaView};
use crate::oracle;
use crate::peer::{AckView, Peer};
use crate::replay::ReplayFile;
use crate::sim::Sim;
use crate::trace::Trace;

/// The deterministic virtual clock.
#[derive(Copy, Clone, Debug)]
pub struct VirtualClock {
    /// Wall-clock seconds.
    pub wall: f64,
    /// Delta of the next tick.
    pub dt: f64,
    /// Tick counter.
    pub tick: u64,
}

impl VirtualClock {
    /// The default 60 Hz clock.
    pub fn new() -> VirtualClock {
        VirtualClock {
            wall: 0.0,
            dt: 1.0 / 60.0,
            tick: 0,
        }
    }
}

impl Default for VirtualClock {
    fn default() -> VirtualClock {
        VirtualClock::new()
    }
}

/// The parameters of one `FileCmd::New`.
#[derive(Clone, Debug)]
pub struct NewFileSpec {
    /// Scene preset key.
    pub preset: String,
    /// Load level scale.
    pub load_level: f64,
    /// Start of day in seconds.
    pub start_of_day: f64,
}

impl NewFileSpec {
    /// A new file from a scene preset key.
    pub fn preset(key: &str) -> NewFileSpec {
        NewFileSpec {
            preset: key.to_owned(),
            load_level: 1.0,
            start_of_day: 6.0 * 3600.0,
        }
    }

    /// Sets the load level.
    pub fn with_load_level(mut self, load_level: f64) -> NewFileSpec {
        self.load_level = load_level;
        self
    }

    /// Sets the start of day.
    pub fn with_start_of_day(mut self, start_of_day: f64) -> NewFileSpec {
        self.start_of_day = start_of_day;
        self
    }
}

/// The protocol-path harness.
pub struct Harness {
    fixture: FixtureView,
    headless: Headless,
    game: Game,
    clock: VirtualClock,
    peer: Peer,
    trace: Trace,
    req: u32,
    booted: bool,
    exited: bool,
    recording: Option<ReplayFile>,
}

impl std::fmt::Debug for Harness {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Harness")
            .field("fixture", &self.fixture.name)
            .field("clock", &self.clock)
            .field("docs", &self.game.workspace().len())
            .finish_non_exhaustive()
    }
}

impl Harness {
    /// A harness around one content fixture.
    pub fn new(fixture: Fixture) -> Harness {
        let view = fixture.view();
        let registry = fixture.registry;
        Harness::with_view_and_content(view, Box::new(FixedContent::new(registry)))
    }

    /// A harness whose content source is not a fixed registry.
    ///
    /// `meta` only fills the harness-side view; the registry actually loaded
    /// comes from `content` (at boot and again on `ReloadContent`). This is how
    /// the content-refresh case hands out a different registry on the second
    /// load (`IT-REG-022`).
    pub fn with_content_source(
        name: &'static str,
        meta: &Registry,
        content: Box<dyn ContentSource>,
    ) -> Harness {
        let view = FixtureView {
            name,
            meta: RegistryMetaView {
                schema: meta.schema,
                content: meta.content,
                view: meta.view(),
            },
        };
        Harness::with_view_and_content(view, content)
    }

    fn with_view_and_content(view: FixtureView, content: Box<dyn ContentSource>) -> Harness {
        let game = Game::with_env(GameEnv {
            content,
            config: GameConfig::default(),
            build: BuildInfo::default(),
        });
        Harness {
            fixture: view,
            headless: Headless::new(MainConfig::new("ccineud-testkit")),
            game,
            clock: VirtualClock::new(),
            peer: Peer::new(),
            trace: Trace::new(),
            req: 0,
            booted: false,
            exited: false,
            recording: None,
        }
    }

    /// A harness whose process-wide object id base is set before boot.
    ///
    /// Two harnesses built with different bases run the same script with
    /// different `ObjId` values; the normalised trace must still agree.
    pub fn new_with_id_base(fixture: Fixture, base: u64) -> Harness {
        let mut harness = Harness::new(fixture);
        harness
            .game
            .set_next_obj(base)
            .expect("the object id base can be set before boot");
        harness
    }

    /// The fixture view.
    pub fn fixture(&self) -> &FixtureView {
        &self.fixture
    }

    /// Boots to an empty workspace.
    pub fn boot(&mut self) {
        let bytes = self.peer.send(&RenderMsg::Ready { proto: proto::PROTO });
        self.queue_inbound(bytes);
        for _ in 0..8 {
            self.tick();
            let booted = matches!(self.game.mode(), AppMode::Workspace)
                && self.peer.active().is_none()
                && self.peer.docs().count() == 0;
            if booted && self.busy_none() {
                self.booted = true;
                return;
            }
        }
        panic!(
            "the harness did not reach an empty workspace: mode {:?}, docs {:?}",
            self.game.mode(),
            self.game.workspace().ids()
        );
    }

    fn busy_none(&self) -> bool {
        self.peer.docs().all(|(_, mirror)| mirror.busy.is_none())
    }

    /// Starts recording the renderer → main stream (`IT-DET-011`).
    ///
    /// Recording starts at the current tick; a replay instance must have run
    /// the same boot so its tick counter matches.
    pub fn start_recording(&mut self) {
        self.recording = Some(ReplayFile::new());
    }

    /// Stops recording and returns the stream.
    pub fn stop_recording(&mut self) -> ReplayFile {
        self.recording.take().expect("recording was started")
    }

    /// The recording in progress, if any.
    pub fn recording(&self) -> Option<&ReplayFile> {
        self.recording.as_ref()
    }

    /// Ticks the virtual clock has run.
    pub fn tick_count(&self) -> u64 {
        self.clock.tick
    }

    /// Queues one already-encoded renderer frame, recording it when a recording
    /// is active.
    fn queue_inbound(&mut self, bytes: Vec<u8>) {
        if let Some(recording) = &mut self.recording {
            recording.record_message(self.clock.tick, &bytes);
        }
        self.headless.push_bytes(bytes);
    }

    /// One tick with the default delta.
    pub fn tick(&mut self) {
        self.tick_dt(self.clock.dt);
    }

    /// One tick with an explicit delta.
    pub fn tick_dt(&mut self, dt: f64) {
        self.tick_dt_cost(dt);
    }

    /// One tick with an explicit delta, returning the main-side cost.
    ///
    /// The measured span is the headless tick: frame decoding, the handler and
    /// outbound encoding. The checking peer's own work is not part of it, so the
    /// number is the `MainHandler::step` cost the architecture document targets.
    pub fn tick_dt_cost(&mut self, dt: f64) -> std::time::Duration {
        self.tick_dt_impl(dt)
    }

    fn tick_dt_impl(&mut self, dt: f64) -> std::time::Duration {
        if self.exited {
            panic!("tick after the loop exited");
        }
        if let Some(recording) = &mut self.recording {
            recording.record_tick(self.clock.tick, dt);
        }
        if !dt.is_finite() || dt < 0.0 {
            // The library passes the value through unclamped; the handler owns
            // the defensive path, so negative/NaN deltas are allowed here.
        }
        self.clock.dt = dt;
        self.clock.wall += dt.max(0.0);
        self.peer.set_tick(self.clock.tick);
        self.headless
            .set_clock(self.clock.wall, dt as f32);
        let trace_start = self.peer.messages().len();
        let started = std::time::Instant::now();
        let flow = self.headless.tick(&mut self.game);
        let cost = started.elapsed();
        if flow == Flow::Exit {
            self.peer.mark_quit();
            self.exited = true;
        }
        for message in self.headless.take_to_render() {
            self.peer.ingest(message.as_bytes());
        }
        for index in trace_start..self.peer.messages().len() {
            let recorded = &self.peer.messages()[index];
            let tick = recorded.tick;
            let seq = recorded.seq;
            let message = recorded.message.clone();
            self.trace.record_message(tick, seq, &message);
        }
        self.peer.assert_no_errors();
        self.clock.tick += 1;
        cost
    }

    /// Runs `ticks` ticks with an explicit wall-clock delta each.
    pub fn tick_many(&mut self, ticks: usize, dt: f64) {
        for _ in 0..ticks {
            self.tick_dt(dt);
        }
    }

    /// Sends one file command without waiting for its result.
    pub fn send_file_cmd(&mut self, op: FileOp) -> u32 {
        let req = self.next_req();
        let bytes = self.peer.send(&RenderMsg::FileCmd { req, op });
        self.queue_inbound(bytes);
        req
    }

    /// Waits for the `FileResult` of a request sent with [`Harness::send_file_cmd`].
    pub fn wait_file_result(&mut self, req: u32) -> Result<(), ErrorCode> {
        for _ in 0..32 {
            self.tick();
            if let Some(result) = self.peer.take_file_result(req) {
                return result;
            }
        }
        panic!("file request {req} was not answered");
    }

    /// The next request number (shared by file, command and operation requests).
    pub fn next_req(&mut self) -> u32 {
        self.req = self.req.wrapping_add(1).max(1);
        self.req
    }

    /// The request number the next request method will use.
    pub fn peek_request(&self) -> u32 {
        self.req.wrapping_add(1).max(1)
    }

    /// The last request number sent by this peer.
    pub fn last_request(&self) -> u32 {
        self.req
    }

    /// Sets the last accepted request number on both sides (wrap-around and
    /// misordering tests).
    pub fn set_last_request(&mut self, req: u32) {
        self.req = req;
        self.game.set_last_request(req);
    }

    /// Asks main to resynchronise one document and waits for the reply.
    ///
    /// The direct `Sim` path edits a session without emitting deltas, so the
    /// peer mirror must be rebuilt before the document is ticked again: a
    /// periodic snapshot would otherwise disagree with the stale table.
    pub fn resync(&mut self, doc: DocId) {
        let start = self.peer.messages().len();
        let bytes = self.peer.send(&RenderMsg::RequestResync {
            doc,
            world_version: 0,
        });
        self.queue_inbound(bytes);
        for _ in 0..8 {
            self.tick();
            let replied = self.peer.messages()[start..].iter().any(|recorded| {
                matches!(&recorded.message, MainMsg::WorldFull { doc: replied, .. } if *replied == doc)
            });
            if replied && self.peer.values(doc).is_some() {
                return;
            }
        }
        panic!("the document {doc:?} was not resynchronised");
    }

    /// Opens a new file and waits for the document to finish loading.
    pub fn new_file(&mut self, spec: &NewFileSpec) -> DocId {
        assert!(self.booted, "boot() before new_file()");
        let registry = self
            .game
            .registry()
            .cloned()
            .expect("a registry is loaded");
        let map = preset_id(&registry, &spec.preset);
        let before: BTreeSet<DocId> = self.game.workspace().ids().into_iter().collect();
        let req = self.next_req();
        let bytes = self.peer.send(&RenderMsg::FileCmd {
            req,
            op: FileOp::New {
                kind: FileKind::Save,
                map,
                load_level: spec.load_level,
                start_of_day: spec.start_of_day,
            },
        });
        self.queue_inbound(bytes);
        for _ in 0..64 {
            self.tick();
            if let Some(Err(code)) = self.peer.take_file_result(req) {
                panic!("new file failed: {code:?}");
            }
            let docs = self.game.workspace().ids();
            if let Some(doc) = docs.iter().find(|doc| !before.contains(doc)) {
                if self.game.session(*doc).is_some() {
                    return *doc;
                }
            }
        }
        panic!("the new document did not finish loading");
    }

    /// Activates an open document.
    pub fn activate(&mut self, doc: DocId) {
        let req = self.next_req();
        let bytes = self.peer.send(&RenderMsg::FileCmd {
            req,
            op: FileOp::Activate { doc },
        });
        self.queue_inbound(bytes);
        for _ in 0..8 {
            self.tick();
            if let Some(result) = self.peer.take_file_result(req) {
                assert_eq!(result, Ok(()), "activate failed");
                return;
            }
        }
        panic!("activate was not acknowledged");
    }

    /// Sends one command batch and waits for its `Ack`.
    pub fn cmd(&mut self, doc: DocId, ops: &[CmdOp]) -> AckView {
        let req = self.next_req();
        let delta_start = self.peer.deltas().len();
        let bytes = self.peer.send(&RenderMsg::Cmd {
            doc,
            req,
            ops: ops.to_vec(),
        });
        self.queue_inbound(bytes);
        for _ in 0..16 {
            self.tick();
            if let Some(mut ack) = self.peer.take_ack(doc, req) {
                ack.delta = self
                    .peer
                    .deltas()
                    .iter()
                    .skip(delta_start)
                    .filter(|(delta_doc, _, _)| *delta_doc == doc)
                    .flat_map(|(_, _, ops)| ops.iter().cloned())
                    .collect();
                return ack;
            }
        }
        panic!("command batch {req} was not acknowledged");
    }

    /// Sends one runtime-operation batch and waits for its `Ack`.
    pub fn ops(&mut self, doc: DocId, ops: &[RuntimeOp]) -> AckView {
        let req = self.next_req();
        let delta_start = self.peer.deltas().len();
        let bytes = self.peer.send(&RenderMsg::Ops {
            doc,
            req,
            ops: ops.to_vec(),
        });
        self.queue_inbound(bytes);
        for _ in 0..16 {
            self.tick();
            if let Some(mut ack) = self.peer.take_ack(doc, req) {
                ack.delta = self
                    .peer
                    .deltas()
                    .iter()
                    .skip(delta_start)
                    .filter(|(delta_doc, _, _)| *delta_doc == doc)
                    .flat_map(|(_, _, ops)| ops.iter().cloned())
                    .collect();
                return ack;
            }
        }
        panic!("operation batch {req} was not acknowledged");
    }

    /// Saves a loaded document back to its bound file.
    pub fn save(&mut self, doc: DocId) -> Result<(), ErrorCode> {
        let req = self.next_req();
        let bytes = self.peer.send(&RenderMsg::FileCmd {
            req,
            op: FileOp::Save { doc },
        });
        self.queue_inbound(bytes);
        for _ in 0..16 {
            self.tick();
            if let Some(result) = self.peer.take_file_result(req) {
                return result;
            }
        }
        panic!("save was not answered");
    }

    /// Saves a loaded document under a new name.
    pub fn save_as(&mut self, doc: DocId, name: &str) -> Result<FileId, ErrorCode> {
        let req = self.next_req();
        let bytes = self.peer.send(&RenderMsg::FileCmd {
            req,
            op: FileOp::SaveAs {
                doc,
                name: name.to_owned(),
            },
        });
        self.queue_inbound(bytes);
        for _ in 0..16 {
            self.tick();
            if let Some(result) = self.peer.take_file_result(req) {
                result?;
                return self
                    .game
                    .workspace()
                    .get(doc)
                    .and_then(|document| document.file)
                    .ok_or(ErrorCode::FILE_NOT_FOUND);
            }
        }
        panic!("save-as was not answered");
    }

    /// Closes a document, optionally saving first.
    pub fn close_doc(&mut self, doc: DocId, save: bool) -> Result<(), ErrorCode> {
        let req = self.next_req();
        let bytes = self.peer.send(&RenderMsg::FileCmd {
            req,
            op: FileOp::Close { doc, save },
        });
        self.queue_inbound(bytes);
        for _ in 0..32 {
            self.tick();
            if let Some(result) = self.peer.take_file_result(req) {
                result?;
            }
            if self.game.workspace().get(doc).is_none() {
                return Ok(());
            }
        }
        panic!("close was not answered");
    }

    /// Opens a stored file and waits for the document to load.
    pub fn open_file(&mut self, file: FileId) -> Result<DocId, ErrorCode> {
        let before: BTreeSet<DocId> = self.game.workspace().ids().into_iter().collect();
        let req = self.next_req();
        let bytes = self.peer.send(&RenderMsg::FileCmd {
            req,
            op: FileOp::Open { file },
        });
        self.queue_inbound(bytes);
        let mut error = None;
        for _ in 0..64 {
            self.tick();
            if let Some(Err(code)) = self.peer.take_file_result(req) {
                error = Some(code);
            }
            if let Some(doc) = self
                .game
                .workspace()
                .ids()
                .into_iter()
                .find(|doc| !before.contains(doc))
            {
                if self.game.session(doc).is_some() {
                    return Ok(doc);
                }
            }
            if let Some(code) = error {
                // The tab is removed again on failure.
                if self.game.workspace().ids().iter().all(|doc| before.contains(doc)) {
                    return Err(code);
                }
            }
        }
        panic!("the opened document did not finish loading");
    }

    /// Lists the files of one kind (all when `None`).
    pub fn list_files(&mut self, kind: Option<FileKind>) -> Vec<FileEntry> {
        let req = self.next_req();
        let bytes = self.peer.send(&RenderMsg::FileCmd {
            req,
            op: FileOp::ListFiles { kind },
        });
        self.queue_inbound(bytes);
        for _ in 0..8 {
            self.tick();
            if let Some(result) = self.peer.take_file_result(req) {
                assert_eq!(result, Ok(()));
                return self.peer.files().to_vec();
            }
        }
        panic!("list files was not answered");
    }

    /// Deletes a file.
    pub fn delete_file(&mut self, file: FileId) -> Result<(), ErrorCode> {
        let req = self.next_req();
        let bytes = self.peer.send(&RenderMsg::FileCmd {
            req,
            op: FileOp::DeleteFile { file },
        });
        self.queue_inbound(bytes);
        for _ in 0..8 {
            self.tick();
            if let Some(result) = self.peer.take_file_result(req) {
                return result;
            }
        }
        panic!("delete file was not answered");
    }

    /// Renames a file.
    pub fn rename_file(&mut self, file: FileId, name: &str) -> Result<(), ErrorCode> {
        let req = self.next_req();
        let bytes = self.peer.send(&RenderMsg::FileCmd {
            req,
            op: FileOp::RenameFile {
                file,
                name: name.to_owned(),
            },
        });
        self.queue_inbound(bytes);
        for _ in 0..8 {
            self.tick();
            if let Some(result) = self.peer.take_file_result(req) {
                return result;
            }
        }
        panic!("rename file was not answered");
    }

    /// Requests quitting; returns whether the loop exited.
    pub fn quit(&mut self, force: bool) -> bool {
        matches!(self.quit_result(force), Ok(true))
    }

    /// Requests quitting and returns the exit outcome or the rejection code.
    pub fn quit_result(&mut self, force: bool) -> Result<bool, ErrorCode> {
        let req = self.next_req();
        let bytes = self.peer.send(&RenderMsg::FileCmd {
            req,
            op: FileOp::Quit { force },
        });
        self.queue_inbound(bytes);
        for _ in 0..8 {
            self.tick();
            if self.exited {
                return Ok(true);
            }
            if let Some(result) = self.peer.take_file_result(req) {
                return result.map(|()| false);
            }
        }
        Ok(false)
    }

    /// Injects raw bytes under a storage key (bypassing the request protocol).
    pub fn inject_storage(&mut self, key: &str, bytes: &[u8]) {
        self.headless
            .storage_mut()
            .inject(key, bytes)
            .expect("valid storage key");
    }

    /// Makes every matching storage request fail (persistent directed fault).
    pub fn fail_storage(
        &mut self,
        kind: Option<ccineud_lib::storage::StorageOpKind>,
        key_prefix: Option<&str>,
        error: ccineud_lib::StorageError,
    ) {
        self.headless.fail_storage(kind, key_prefix, error);
    }

    /// Clears every storage fault.
    pub fn clear_storage_faults(&mut self) {
        self.headless.clear_storage_faults();
    }

    /// Reads raw bytes of a storage key.
    pub fn storage_bytes(&self, key: &str) -> Option<Vec<u8>> {
        self.headless.storage().get(key).map(|bytes| bytes.to_vec())
    }

    /// Overwrites the `files` index.
    pub fn set_file_index(&mut self, index: &ccineud_main::file::FileIndex) {
        self.inject_storage("files", &index.encode());
    }

    /// The raw bytes of one file.
    pub fn file_bytes(&self, file: FileId) -> Option<Vec<u8>> {
        self.storage_bytes(&ccineud_main::file::file_key(file))
    }

    /// Writes one file plus its index entry directly into storage.
    pub fn seed_file(&mut self, name: &str, kind: FileKind, bytes: &[u8]) -> FileId {
        let mut index = self
            .storage_bytes("files")
            .and_then(|bytes| ccineud_main::file::FileIndex::decode(&bytes).ok())
            .unwrap_or_default();
        let file = index.alloc();
        index.upsert(FileEntry {
            file,
            kind,
            name: name.to_owned(),
            size: bytes.len() as u64,
        });
        self.inject_storage(&ccineud_main::file::file_key(file), bytes);
        self.set_file_index(&index);
        file
    }

    /// The active document id.
    pub fn active_doc(&self) -> Option<DocId> {
        self.game.workspace().active()
    }

    /// The game composition root.
    pub fn game(&self) -> &Game {
        &self.game
    }

    /// The loaded session of a document.
    pub fn session(&self, doc: DocId) -> &GameSession {
        self.game
            .session(doc)
            .unwrap_or_else(|| panic!("document {doc:?} is not loaded"))
    }

    /// The loaded session of a document, mutably (for `Sim` only).
    pub fn session_mut(&mut self, doc: DocId) -> &mut GameSession {
        self.game
            .session_mut(doc)
            .unwrap_or_else(|| panic!("document {doc:?} is not loaded"))
    }

    /// The direct-path simulator view of one document.
    pub fn sim(&mut self, doc: DocId) -> Sim<'_> {
        // Mirror the product path: object ids are process-wide, so the
        // session counter never starts below the high-water mark.
        let high_water = self.game.next_obj();
        let session = self.session_mut(doc);
        session.world.model.next_obj = session.world.model.next_obj.max(high_water);
        Sim::new(session)
    }

    /// The current registry.
    pub fn registry(&self) -> &Registry {
        self.game.registry().expect("a registry is loaded")
    }

    /// The checking peer.
    pub fn peer(&self) -> &Peer {
        &self.peer
    }

    /// The mutable checking peer.
    pub fn peer_mut(&mut self) -> &mut Peer {
        &mut self.peer
    }

    /// The deterministic event trace.
    pub fn trace(&self) -> &Trace {
        &self.trace
    }

    /// The trace, mutably (for explicit event injection in tests).
    pub fn trace_mut(&mut self) -> &mut Trace {
        &mut self.trace
    }

    /// Clears the trace and its normalisation maps.
    pub fn clear_trace(&mut self) {
        self.trace.clear();
    }

    /// The canonical text dump of the trace.
    pub fn trace_dump(&self) -> String {
        self.trace.dump()
    }

    /// The debug summary of the composition root.
    pub fn debug(&self) -> DebugSummary {
        self.game.debug_summary()
    }

    /// The object ids the peer currently sees for a document.
    pub fn objects(&self, doc: DocId) -> Vec<(ObjId, proto::ObjKind)> {
        self.peer
            .objects(doc)
            .map(|objects| objects.iter().map(|(id, kind)| (*id, *kind)).collect())
            .unwrap_or_default()
    }

    /// Runs the assembly/model invariants on every loaded document.
    pub fn assert_invariants(&self) {
        self.peer.assert_no_errors();
        for doc in self.game.workspace().ids() {
            if let Some(session) = self.game.session(doc) {
                oracle::assert_session_invariants(session);
            }
        }
    }

    /// The document state the peer currently believes.
    pub fn doc_state(&self, doc: DocId) -> DocState {
        self.peer
            .doc(doc)
            .map(|mirror| mirror.state)
            .unwrap_or(DocState::Loading)
    }

    /// Sends one terrain request and returns the `(req, chunk)` terrain
    /// messages it produced in this tick.
    pub fn terrain_request(
        &mut self,
        doc: DocId,
        focus: ChunkKey,
        visible: &[ChunkKey],
    ) -> (u32, Vec<(u32, ChunkKey)>) {
        let start = self.peer.terrain_events().len();
        let req = self.next_req();
        let bytes = self.peer.send(&RenderMsg::TerrainRequest {
            doc,
            req,
            focus,
            visible: visible.to_vec(),
        });
        self.queue_inbound(bytes);
        self.tick();
        let events = self.peer.terrain_events()[start..]
            .iter()
            .filter(|(event_doc, _, _)| *event_doc == doc)
            .map(|(_, event_req, chunk)| (*event_req, *chunk))
            .collect();
        (req, events)
    }

    /// Every terrain message received so far.
    pub fn terrain_events(&self) -> &[(DocId, u32, ChunkKey)] {
        self.peer.terrain_events()
    }

    /// Requests one history range and waits for the response.
    pub fn history(&mut self, doc: DocId, range: HistoryRange) -> Vec<HistorySample> {
        let bytes = self.peer.send(&RenderMsg::RequestHistory { doc, range });
        self.queue_inbound(bytes);
        for _ in 0..8 {
            self.tick();
            if let Some((_, samples)) = self.peer.history(doc) {
                return samples.clone();
            }
        }
        panic!("history request for {doc:?} was not answered");
    }

    /// The live alarms the peer knows for a document.
    pub fn alarms(&self, doc: DocId) -> &std::collections::BTreeMap<u32, proto::Alarm> {
        self.peer
            .alarms(doc)
            .unwrap_or_else(|| panic!("document {doc:?} is not open"))
    }

    /// The latest diagnostics the peer knows for a document.
    pub fn diag(&self, doc: DocId) -> &[proto::DiagItem] {
        self.peer.diag(doc).unwrap_or_default()
    }

    /// The objective states the peer knows for a document.
    pub fn objectives(
        &self,
        doc: DocId,
    ) -> &std::collections::BTreeMap<u16, proto::ObjectiveState> {
        self.peer
            .objectives(doc)
            .unwrap_or_else(|| panic!("document {doc:?} is not open"))
    }

    /// The log entries the peer received for a document.
    pub fn logs(&self, doc: DocId) -> &[proto::LogEntry] {
        self.peer.logs(doc).unwrap_or_default()
    }

    /// The last loading phase seen for a document.
    pub fn loading_phase(&self, doc: DocId) -> Option<(BusyPhase, f32)> {
        self.peer.doc(doc).and_then(|mirror| mirror.busy)
    }

    /// Whether the loop exited.
    pub fn exited(&self) -> bool {
        self.exited
    }
}

fn preset_id(registry: &Registry, key: &str) -> Id<MapPreset> {
    let index = registry
        .map_presets
        .iter()
        .position(|preset| preset.key == Key::new(key))
        .unwrap_or_else(|| panic!("unknown scene preset {key}"));
    Id::new(index as u32)
}

impl Harness {
    /// Encodes one renderer message and queues it for the next tick without
    /// ticking. Used by robustness tests that need to flood the inbox.
    pub fn push_render(&mut self, message: &RenderMsg) {
        let bytes = self.peer.send(message);
        self.queue_inbound(bytes);
    }

    /// Queues one already-encoded renderer frame (malformed frames included).
    pub fn push_raw(&mut self, bytes: Vec<u8>) {
        self.queue_inbound(bytes);
    }
}
