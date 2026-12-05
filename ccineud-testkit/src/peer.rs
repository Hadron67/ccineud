//! The checking fake renderer.
//!
//! Inbound messages are encoded with `ccineud-common`; outbound frames are
//! decoded and checked. The peer owns one mirror per open document and rejects
//! protocol violations early (sequence jumps, unknown object ids, delta
//! versions that skip a step, messages for documents it does not know).

use std::collections::BTreeMap;

use ccineud_common::proto::{
    self, AckError, DocId, DocInfo, DocState, FileEntry, MainMsg, ModelOp, ObjId, ObjKind, ObjRef,
    Op, RenderMsg, SceneTable, SolverView,
};

/// The Ack of one command or runtime-operation batch.
#[derive(Clone, Debug, PartialEq)]
pub struct AckView {
    /// Document.
    pub doc: DocId,
    /// Request number.
    pub req: u32,
    /// Objects the batch created.
    pub created: Vec<ObjRef>,
    /// Failure, if any.
    pub error: Option<AckError>,
    /// Model changes the batch produced (empty when nothing changed).
    pub delta: Vec<ModelOp>,
}

/// What the peer knows about one open document.
#[derive(Clone, Debug)]
pub struct DocMirror {
    /// Workspace metadata.
    pub info: Option<DocInfo>,
    /// Document state from `SessionState`/`Workspace`.
    pub state: DocState,
    /// Last known world version.
    pub world_version: u64,
    /// Mirror of the object kinds, keyed by id.
    pub objects: BTreeMap<ObjId, ObjKind>,
    /// Number of full worlds received.
    pub world_fulls: u32,
    /// Number of deltas received.
    pub deltas: u32,
    /// Simulation status, if any.
    pub sim: Option<SolverView>,
    /// Loading phase and progress, if any.
    pub busy: Option<(proto::BusyPhase, f32)>,
    /// Last display table.
    pub table: Option<SceneTable>,
    /// Number of snapshots received.
    pub snapshots: u32,
    /// Last snapshot values.
    pub values: Option<Vec<f32>>,
    /// Last `Stats` values and sandbox counters.
    pub stats: Option<(Vec<f32>, proto::SandboxCounts)>,
    /// Last `DocStatus` payload: time, solver and alarm count.
    pub status: Option<(f64, SolverView, u16)>,
    /// Live alarms by id.
    pub alarms: BTreeMap<u32, proto::Alarm>,
    /// Latest diagnostics.
    pub diag: Vec<proto::DiagItem>,
    /// Log entries received so far.
    pub logs: Vec<proto::LogEntry>,
    /// Last history response.
    pub history: Option<(proto::HistoryRange, Vec<proto::HistorySample>)>,
    /// Objective states received so far, by code.
    pub objectives: BTreeMap<u16, proto::ObjectiveState>,
    /// Terrain by chunk: the request id it last arrived with and the cells.
    pub terrain: BTreeMap<ccineud_common::registry::ChunkKey, (u32, Vec<ccineud_common::registry::TileCell>)>,
}

impl Default for DocMirror {
    fn default() -> DocMirror {
        DocMirror {
            info: None,
            state: DocState::Loading,
            world_version: 0,
            objects: BTreeMap::new(),
            world_fulls: 0,
            deltas: 0,
            sim: None,
            busy: None,
            table: None,
            snapshots: 0,
            values: None,
            stats: None,
            status: None,
            alarms: BTreeMap::new(),
            diag: Vec::new(),
            logs: Vec::new(),
            history: None,
            objectives: BTreeMap::new(),
            terrain: BTreeMap::new(),
        }
    }
}

/// One recorded outbound message.
#[derive(Clone, Debug)]
pub struct Recorded {
    /// Tick the message was ingested at.
    pub tick: u64,
    /// Sequence number.
    pub seq: u32,
    /// Message.
    pub message: MainMsg,
}

/// The fake renderer.
#[derive(Debug)]
pub struct Peer {
    docs: BTreeMap<DocId, DocMirror>,
    active: Option<DocId>,
    files: Vec<FileEntry>,
    out_seq: u32,
    in_seq: u32,
    messages: Vec<Recorded>,
    deltas: Vec<(DocId, u64, Vec<ModelOp>)>,
    acks: BTreeMap<(DocId, u32), AckView>,
    errors: Vec<String>,
    file_results: BTreeMap<u32, Result<(), proto::ErrorCode>>,
    tick: u64,
    quit_seen: bool,
    terrain_events: Vec<(DocId, u32, ccineud_common::registry::ChunkKey)>,
}

impl Peer {
    /// An empty peer.
    pub fn new() -> Peer {
        Peer {
            docs: BTreeMap::new(),
            active: None,
            files: Vec::new(),
            out_seq: 0,
            in_seq: 0,
            messages: Vec::new(),
            deltas: Vec::new(),
            acks: BTreeMap::new(),
            errors: Vec::new(),
            file_results: BTreeMap::new(),
            tick: 0,
            quit_seen: false,
            terrain_events: Vec::new(),
        }
    }

    /// Encodes one inbound message and returns its bytes.
    pub fn send(&mut self, message: &RenderMsg) -> Vec<u8> {
        self.out_seq = self.out_seq.wrapping_add(1);
        proto::encode_render(message, self.out_seq)
    }

    /// The next outbound sequence number.
    pub fn next_seq(&self) -> u32 {
        self.out_seq.wrapping_add(1)
    }

    /// Records one tick (used as the timestamp of ingested messages).
    pub fn set_tick(&mut self, tick: u64) {
        self.tick = tick;
    }

    /// Decodes and applies one outbound frame.
    pub fn ingest(&mut self, bytes: &[u8]) {
        let (seq, message) = match proto::decode_main(bytes) {
            Ok(decoded) => decoded,
            Err(error) => {
                self.error(format!("decode failure: {error:?}"));
                return;
            }
        };
        if seq != self.in_seq.wrapping_add(1) {
            self.error(format!(
                "sequence jump: expected {}, got {seq}",
                self.in_seq.wrapping_add(1)
            ));
        }
        self.in_seq = seq;
        self.record(seq, &message);
        self.apply(message);
    }

    fn record(&mut self, seq: u32, message: &MainMsg) {
        self.messages.push(Recorded {
            tick: self.tick,
            seq,
            message: message.clone(),
        });
    }

    fn apply(&mut self, message: MainMsg) {
        let mut problems: Vec<String> = Vec::new();
        match message {
            MainMsg::Welcome { proto, .. } => {
                if proto != proto::PROTO {
                    problems.push(format!("protocol version {proto}"));
                }
            }
            MainMsg::Fatal { code, .. } => self.error(format!("fatal {code:?}")),
            MainMsg::RegistryMeta { .. } => {
                if !self.docs.is_empty() {
                    problems.push("RegistryMeta while documents are open".to_owned());
                }
            }
            MainMsg::Workspace { docs, active } => {
                let mut seen = BTreeMap::new();
                for info in docs {
                    let id = info.doc;
                    let mut mirror = self.docs.remove(&id).unwrap_or_default();
                    mirror.state = info.state;
                    mirror.info = Some(info);
                    seen.insert(id, mirror);
                }
                self.docs = seen;
                self.active = active;
                if let Some(active) = active {
                    if !self.docs.contains_key(&active) {
                        problems.push(format!("active document {active:?} is not open"));
                    }
                }
            }
            MainMsg::SessionState { doc, state } => {
                if let Some(mirror) = self.docs.get_mut(&doc) {
                    mirror.state = state;
                } else {
                    problems.push(format!("SessionState for unknown document {doc:?}"));
                }
            }
            MainMsg::Busy {
                doc,
                phase,
                progress,
            } => {
                if let Some(mirror) = self.docs.get_mut(&doc) {
                    if let Some((_, last)) = mirror.busy {
                        if progress < last {
                            problems.push(format!("Busy progress went backwards for {doc:?}"));
                        }
                    }
                    mirror.busy = Some((phase, progress));
                } else {
                    problems.push(format!("Busy for unknown document {doc:?}"));
                }
            }
            MainMsg::WorldFull {
                doc,
                world_version,
                elements,
                lines,
                props,
                pins,
                bundles,
                ..
            } => {
                let mirror = match self.docs.get_mut(&doc) {
                    Some(mirror) => mirror,
                    None => {
                        problems.push(format!("WorldFull for unknown document {doc:?}"));
                        for problem in problems {
                            self.error(problem);
                        }
                        return;
                    }
                };
                mirror.world_version = world_version;
                mirror.objects.clear();
                for element in elements {
                    mirror.objects.insert(element.obj, ObjKind::Element);
                    for pin in element.ports.iter().chain(element.taps.iter()) {
                        mirror.objects.insert(*pin, ObjKind::Pin);
                    }
                }
                for line in lines {
                    mirror.objects.insert(line.obj, ObjKind::Line);
                }
                for prop in props {
                    mirror.objects.insert(prop.obj, ObjKind::Prop);
                }
                for pin in pins {
                    mirror.objects.entry(pin.obj).or_insert(ObjKind::Pin);
                }
                for bundle in bundles {
                    mirror.objects.insert(bundle.obj, ObjKind::Bundle);
                    for member in &bundle.members {
                        if !mirror.objects.contains_key(&member.obj) {
                            problems.push(format!(
                                "bundle member {:?} is not in the world",
                                member.obj
                            ));
                        }
                    }
                }
                mirror.world_fulls += 1;
            }
            MainMsg::WorldDelta {
                doc,
                world_version,
                ops,
            } => {
                let mirror = match self.docs.get_mut(&doc) {
                    Some(mirror) => mirror,
                    None => {
                        problems.push(format!("WorldDelta for unknown document {doc:?}"));
                        for problem in problems {
                            self.error(problem);
                        }
                        return;
                    }
                };
                if mirror.world_fulls == 0 {
                    problems.push(format!("WorldDelta before WorldFull for {doc:?}"));
                }
                if world_version != mirror.world_version.wrapping_add(1) {
                    problems.push(format!(
                        "delta version {} after {} for {doc:?}",
                        world_version, mirror.world_version
                    ));
                }
                mirror.world_version = world_version;
                mirror.deltas += 1;
                for op in &ops {
                    match op.op {
                        Op::Add | Op::Update => {
                            if op.payload.is_none() {
                                problems.push(format!("{:?} without payload for {:?}", op.op, op.obj));
                            }
                            if op.op == Op::Update
                                && mirror.objects.get(&op.obj) != Some(&op.kind)
                            {
                                problems.push(format!("Update of unknown object {:?}", op.obj));
                            }
                            mirror.objects.insert(op.obj, op.kind);
                        }
                        Op::Remove => {
                            if mirror.objects.remove(&op.obj) != Some(op.kind) {
                                problems.push(format!("Remove of unknown object {:?}", op.obj));
                            }
                        }
                    }
                }
                self.deltas.push((doc, world_version, ops));
            }
            MainMsg::Ack {
                doc,
                req,
                created,
                error,
            } => {
                let delta = Vec::new();
                if self.acks.contains_key(&(doc, req)) {
                    problems.push(format!("duplicate Ack {req} for {doc:?}"));
                }
                self.acks.insert(
                    (doc, req),
                    AckView {
                        doc,
                        req,
                        created,
                        error,
                        delta,
                    },
                );
            }
            MainMsg::Terrain {
                doc,
                req,
                chunk,
                cells,
            } => match self.docs.get_mut(&doc) {
                Some(mirror) => {
                    if cells.len() != ccineud_common::registry::TILES_PER_CHUNK as usize {
                        problems.push(format!(
                            "Terrain for {doc:?} has {} cells, expected {}",
                            cells.len(),
                            ccineud_common::registry::TILES_PER_CHUNK
                        ));
                    }
                    mirror.terrain.insert(chunk, (req, cells));
                    self.terrain_events.push((doc, req, chunk));
                }
                None => problems.push(format!("Terrain for unknown document {doc:?}")),
            },
            MainMsg::FileList { entries, .. } => {
                self.files = entries;
            }
            MainMsg::FileResult { req, result, .. } => {
                self.file_results.insert(req, result);
            }
            MainMsg::SimStatus { doc, solver, .. } => {
                if let Some(mirror) = self.docs.get_mut(&doc) {
                    mirror.sim = Some(solver);
                } else {
                    problems.push(format!("SimStatus for unknown document {doc:?}"));
                }
            }
            MainMsg::Table { doc, table } => match self.docs.get_mut(&doc) {
                Some(mirror) => {
                    if let Some(previous) = &mirror.table {
                        if table.version <= previous.version {
                            problems.push(format!(
                                "table version {} did not advance for {doc:?}",
                                table.version
                            ));
                        }
                    }
                    for row in &table.rows {
                        match &row.subject {
                            proto::Subject::System => {}
                            other => {
                                let obj = match other {
                                    proto::Subject::Element(id)
                                    | proto::Subject::Pin(id)
                                    | proto::Subject::Line(id) => *id,
                                    proto::Subject::System => continue,
                                };
                                if !mirror.objects.contains_key(&obj) {
                                    problems.push(format!(
                                        "table row references unknown object {obj:?}"
                                    ));
                                }
                                let _ = other;
                            }
                        }
                    }
                    mirror.table = Some(table);
                }
                None => problems.push(format!("Table for unknown document {doc:?}")),
            },
            MainMsg::Snapshot {
                doc,
                table_version,
                sim_time,
                values,
            } => match self.docs.get_mut(&doc) {
                Some(mirror) => {
                    let table = match &mirror.table {
                        Some(table) => table,
                        None => {
                            problems.push(format!("Snapshot before Table for {doc:?}"));
                            return;
                        }
                    };
                    if table_version != table.version {
                        problems.push(format!(
                            "snapshot table version {table_version} after {} for {doc:?}",
                            table.version
                        ));
                    }
                    if values.len() != table.rows.len() {
                        problems.push(format!(
                            "snapshot has {} values for {} rows for {doc:?}",
                            values.len(),
                            table.rows.len()
                        ));
                    }
                    if !sim_time.is_finite() {
                        problems.push(format!("non-finite snapshot time for {doc:?}"));
                    }
                    mirror.values = Some(values);
                    mirror.snapshots += 1;
                }
                None => problems.push(format!("Snapshot for unknown document {doc:?}")),
            },
            MainMsg::Stats { doc, values, sandbox } => match self.docs.get_mut(&doc) {
                Some(mirror) => {
                    mirror.stats = Some((values, sandbox));
                }
                None => problems.push(format!("Stats for unknown document {doc:?}")),
            },
            MainMsg::DocStatus {
                doc,
                sim_time,
                solver,
                alarms,
            } => match self.docs.get_mut(&doc) {
                Some(mirror) => {
                    if alarms as usize != mirror.alarms.len() {
                        problems.push(format!(
                            "DocStatus alarm count {alarms} differs from {} known alarms for {doc:?}",
                            mirror.alarms.len()
                        ));
                    }
                    mirror.status = Some((sim_time, solver, alarms));
                }
                None => problems.push(format!("DocStatus for unknown document {doc:?}")),
            },
            MainMsg::Alarms {
                doc,
                add,
                update,
                remove,
            } => match self.docs.get_mut(&doc) {
                Some(mirror) => {
                    for alarm in add {
                        if mirror.alarms.insert(alarm.id, alarm.clone()).is_some() {
                            problems.push(format!("duplicate alarm {:?} for {doc:?}", alarm.id));
                        }
                    }
                    for alarm in update {
                        if mirror.alarms.insert(alarm.id, alarm.clone()).is_none() {
                            problems.push(format!("update of unknown alarm {alarm:?} for {doc:?}"));
                        }
                    }
                    for id in remove {
                        if mirror.alarms.remove(&id).is_none() {
                            problems.push(format!("removal of unknown alarm {id} for {doc:?}"));
                        }
                    }
                }
                None => problems.push(format!("Alarms for unknown document {doc:?}")),
            },
            MainMsg::Diag { doc, items } => match self.docs.get_mut(&doc) {
                Some(mirror) => mirror.diag = items,
                None => problems.push(format!("Diag for unknown document {doc:?}")),
            },
            MainMsg::Log { doc, entries } => match self.docs.get_mut(&doc) {
                Some(mirror) => mirror.logs.extend(entries),
                None => problems.push(format!("Log for unknown document {doc:?}")),
            },
            MainMsg::History { doc, range, samples } => match self.docs.get_mut(&doc) {
                Some(mirror) => {
                    for sample in &samples {
                        if sample.sim_time < range.from_sim || sample.sim_time > range.to_sim {
                            problems.push(format!("history sample outside range for {doc:?}"));
                        }
                    }
                    mirror.history = Some((range, samples));
                }
                None => problems.push(format!("History for unknown document {doc:?}")),
            },
            MainMsg::Objectives { doc, changed } => match self.docs.get_mut(&doc) {
                Some(mirror) => {
                    for entry in changed {
                        mirror.objectives.insert(entry.code, entry);
                    }
                }
                None => problems.push(format!("Objectives for unknown document {doc:?}")),
            },
            _ => {}
        }
        for problem in problems {
            self.error(problem);
        }
    }

    /// Marks the loop as exited (successful `Quit`).
    pub fn mark_quit(&mut self) {
        self.quit_seen = true;
    }

    /// Whether a `Quit` exit was observed.
    pub fn quit_seen(&self) -> bool {
        self.quit_seen
    }

    /// The first recorded error, if any.
    pub fn errors(&self) -> &[String] {
        &self.errors
    }

    /// Panics when the peer saw a protocol violation.
    pub fn assert_no_errors(&self) {
        assert!(
            self.errors.is_empty(),
            "protocol violations: {:?}",
            self.errors
        );
    }

    fn error(&mut self, detail: String) {
        if self.errors.len() < 64 {
            self.errors.push(detail);
        }
    }

    /// A document mirror.
    pub fn doc(&self, doc: DocId) -> Option<&DocMirror> {
        self.docs.get(&doc)
    }

    /// Every open document in id order.
    pub fn docs(&self) -> impl Iterator<Item = (DocId, &DocMirror)> + '_ {
        self.docs.iter().map(|(id, mirror)| (*id, mirror))
    }

    /// The active document id.
    pub fn active(&self) -> Option<DocId> {
        self.active
    }

    /// The last `FileList` entries.
    pub fn files(&self) -> &[FileEntry] {
        &self.files
    }

    /// Takes the ack of a request, if it arrived.
    pub fn take_ack(&mut self, doc: DocId, req: u32) -> Option<AckView> {
        self.acks.remove(&(doc, req))
    }

    /// Takes the result of a file request, if it arrived.
    pub fn take_file_result(&mut self, req: u32) -> Option<Result<(), proto::ErrorCode>> {
        self.file_results.remove(&req)
    }

    /// The last known world version of a document.
    pub fn world_version(&self, doc: DocId) -> Option<u64> {
        self.docs.get(&doc).map(|mirror| mirror.world_version)
    }

    /// All recorded messages.
    pub fn messages(&self) -> &[Recorded] {
        &self.messages
    }

    /// Every delta received so far.
    pub fn deltas(&self) -> &[(DocId, u64, Vec<ModelOp>)] {
        &self.deltas
    }

    /// The object kinds a document currently has.
    pub fn objects(&self, doc: DocId) -> Option<&BTreeMap<ObjId, ObjKind>> {
        self.docs.get(&doc).map(|mirror| &mirror.objects)
    }

    /// The last display table of a document.
    pub fn table(&self, doc: DocId) -> Option<&SceneTable> {
        self.docs.get(&doc).and_then(|mirror| mirror.table.as_ref())
    }

    /// The last snapshot values of a document.
    pub fn values(&self, doc: DocId) -> Option<&[f32]> {
        self.docs
            .get(&doc)
            .and_then(|mirror| mirror.values.as_deref())
    }

    /// The live alarms of a document.
    pub fn alarms(&self, doc: DocId) -> Option<&BTreeMap<u32, proto::Alarm>> {
        self.docs.get(&doc).map(|mirror| &mirror.alarms)
    }

    /// The objective states the peer knows for a document.
    pub fn objectives(&self, doc: DocId) -> Option<&BTreeMap<u16, proto::ObjectiveState>> {
        self.docs.get(&doc).map(|mirror| &mirror.objectives)
    }

    /// The latest diagnostics of a document.
    pub fn diag(&self, doc: DocId) -> Option<&[proto::DiagItem]> {
        self.docs.get(&doc).map(|mirror| mirror.diag.as_slice())
    }

    /// The log entries received for a document.
    pub fn logs(&self, doc: DocId) -> Option<&[proto::LogEntry]> {
        self.docs.get(&doc).map(|mirror| mirror.logs.as_slice())
    }

    /// Every terrain message received so far as `(doc, req, chunk)`.
    pub fn terrain_events(&self) -> &[(DocId, u32, ccineud_common::registry::ChunkKey)] {
        &self.terrain_events
    }

    /// The terrain a document has received, by chunk.
    pub fn terrain(
        &self,
        doc: DocId,
    ) -> Option<&BTreeMap<ccineud_common::registry::ChunkKey, (u32, Vec<ccineud_common::registry::TileCell>)>>
    {
        self.docs.get(&doc).map(|mirror| &mirror.terrain)
    }

    /// The last history response of a document.
    pub fn history(&self, doc: DocId) -> Option<&(proto::HistoryRange, Vec<proto::HistorySample>)> {
        self.docs.get(&doc).and_then(|mirror| mirror.history.as_ref())
    }

    /// The number of snapshots received for a document.
    pub fn snapshots(&self, doc: DocId) -> u32 {
        self.docs
            .get(&doc)
            .map(|mirror| mirror.snapshots)
            .unwrap_or(0)
    }
}

impl Default for Peer {
    fn default() -> Peer {
        Peer::new()
    }
}
