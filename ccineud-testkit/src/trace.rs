//! Deterministic event trace, normalisation and text golden files.
//!
//! The trace is fed from the outbound messages the checking peer receives. It
//! deliberately records protocol-visible events only: world payloads are
//! reduced to versions and counts, while `DocId`/`FileId`/`ObjId` are replaced
//! by tokens assigned in first-appearance order. Two runs of the same script
//! therefore produce the same dump even when the process-wide object id base
//! differs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ccineud_common::proto::{
    DocId, DocState, FileId, FileOp, MainMsg, ObjId, ObjKind, Op, SolverView,
};

/// Direction of a message in the trace.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Dir {
    /// Renderer to main.
    In,
    /// Main to renderer.
    Out,
}

impl Dir {
    fn name(self) -> &'static str {
        match self {
            Dir::In => "in",
            Dir::Out => "out",
        }
    }
}

/// The kind of one main-to-render message.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MsgKind {
    /// Handshake answer.
    Welcome,
    /// Fatal error.
    Fatal,
    /// Registry metadata.
    RegistryMeta,
    /// Workspace snapshot.
    Workspace,
    /// Document state.
    SessionState,
    /// Loading progress.
    Busy,
    /// Full world.
    WorldFull,
    /// World delta.
    WorldDelta,
    /// Display table.
    Table,
    /// Display values.
    Snapshot,
    /// Simulation status.
    SimStatus,
    /// Periodic document status.
    DocStatus,
    /// Terrain chunk.
    Terrain,
    /// Diagnostics.
    Diag,
    /// Alarm delta.
    Alarms,
    /// Statistics.
    Stats,
    /// History response.
    History,
    /// Log entries.
    Log,
    /// Objective changes.
    Objectives,
    /// File list.
    FileList,
    /// File result.
    FileResult,
    /// Global settings.
    Settings,
    /// Restore UI blob.
    RestoreUi,
    /// Command acknowledgment.
    Ack,
}

impl MsgKind {
    /// Whether the message is emitted on a wall-clock period rather than by the
    /// script itself.
    fn deterministic(self) -> bool {
        !matches!(
            self,
            MsgKind::Snapshot | MsgKind::DocStatus | MsgKind::SimStatus | MsgKind::Stats
        )
    }

    /// Classifies one main message.
    pub fn of(message: &MainMsg) -> MsgKind {
        match message {
            MainMsg::Welcome { .. } => MsgKind::Welcome,
            MainMsg::Fatal { .. } => MsgKind::Fatal,
            MainMsg::RegistryMeta { .. } => MsgKind::RegistryMeta,
            MainMsg::Workspace { .. } => MsgKind::Workspace,
            MainMsg::SessionState { .. } => MsgKind::SessionState,
            MainMsg::Busy { .. } => MsgKind::Busy,
            MainMsg::WorldFull { .. } => MsgKind::WorldFull,
            MainMsg::WorldDelta { .. } => MsgKind::WorldDelta,
            MainMsg::Table { .. } => MsgKind::Table,
            MainMsg::Snapshot { .. } => MsgKind::Snapshot,
            MainMsg::SimStatus { .. } => MsgKind::SimStatus,
            MainMsg::DocStatus { .. } => MsgKind::DocStatus,
            MainMsg::Terrain { .. } => MsgKind::Terrain,
            MainMsg::Diag { .. } => MsgKind::Diag,
            MainMsg::Alarms { .. } => MsgKind::Alarms,
            MainMsg::Stats { .. } => MsgKind::Stats,
            MainMsg::History { .. } => MsgKind::History,
            MainMsg::Log { .. } => MsgKind::Log,
            MainMsg::Objectives { .. } => MsgKind::Objectives,
            MainMsg::FileList { .. } => MsgKind::FileList,
            MainMsg::FileResult { .. } => MsgKind::FileResult,
            MainMsg::Settings { .. } => MsgKind::Settings,
            MainMsg::RestoreUi { .. } => MsgKind::RestoreUi,
            MainMsg::Ack { .. } => MsgKind::Ack,
        }
    }

    fn name(self) -> &'static str {
        match self {
            MsgKind::Welcome => "Welcome",
            MsgKind::Fatal => "Fatal",
            MsgKind::RegistryMeta => "RegistryMeta",
            MsgKind::Workspace => "Workspace",
            MsgKind::SessionState => "SessionState",
            MsgKind::Busy => "Busy",
            MsgKind::WorldFull => "WorldFull",
            MsgKind::WorldDelta => "WorldDelta",
            MsgKind::Table => "Table",
            MsgKind::Snapshot => "Snapshot",
            MsgKind::SimStatus => "SimStatus",
            MsgKind::DocStatus => "DocStatus",
            MsgKind::Terrain => "Terrain",
            MsgKind::Diag => "Diag",
            MsgKind::Alarms => "Alarms",
            MsgKind::Stats => "Stats",
            MsgKind::History => "History",
            MsgKind::Log => "Log",
            MsgKind::Objectives => "Objectives",
            MsgKind::FileList => "FileList",
            MsgKind::FileResult => "FileResult",
            MsgKind::Settings => "Settings",
            MsgKind::RestoreUi => "RestoreUi",
            MsgKind::Ack => "Ack",
        }
    }
}

/// One normalised trace event.
#[derive(Clone, Debug, PartialEq)]
pub enum Ev {
    /// One protocol message header.
    Msg {
        /// Tick.
        tick: u64,
        /// Normalised document token.
        doc: Option<String>,
        /// Direction.
        dir: Dir,
        /// Kind.
        kind: MsgKind,
        /// Sequence number.
        seq: u32,
    },
    /// One file request result.
    File {
        /// Tick.
        tick: u64,
        /// Normalised request token.
        req: String,
        /// Operation name.
        op: &'static str,
        /// Whether it succeeded.
        ok: bool,
        /// Normalised document token.
        doc: Option<String>,
        /// Normalised file token.
        file: Option<String>,
    },
    /// One workspace snapshot.
    Workspace {
        /// Tick.
        tick: u64,
        /// Documents as `(token, state, dirty)`.
        docs: Vec<(String, DocState, bool)>,
        /// Active document token.
        active: Option<String>,
    },
    /// One command/operation acknowledgment.
    Ack {
        /// Tick.
        tick: u64,
        /// Document token.
        doc: String,
        /// Normalised request token.
        req: String,
        /// Whether it succeeded.
        ok: bool,
        /// Failing command index (`u32::MAX` on success).
        cmd_index: u32,
    },
    /// One world delta.
    Delta {
        /// Tick.
        tick: u64,
        /// Document token.
        doc: String,
        /// Model version.
        version: u64,
        /// Operations as `(op, kind, object)`.
        ops: Vec<(String, String, String)>,
    },
    /// One display table.
    Table {
        /// Tick.
        tick: u64,
        /// Document token.
        doc: String,
        /// Table version.
        version: u64,
        /// Row count.
        rows: u32,
    },
    /// One snapshot.
    Snapshot {
        /// Tick.
        tick: u64,
        /// Document token.
        doc: String,
        /// Table version.
        table: u64,
        /// Value count.
        len: u32,
        /// Digest of the value bits.
        digest: u64,
    },
    /// One `DocStatus`.
    DocStatus {
        /// Tick.
        tick: u64,
        /// Document token.
        doc: String,
        /// Simulation time.
        sim_time: f64,
        /// Solver state name.
        solver: &'static str,
        /// Alarm count.
        alarms: u16,
    },
    /// One alarm delta.
    Alarm {
        /// Tick.
        tick: u64,
        /// Document token.
        doc: String,
        /// Added alarms.
        add: u16,
        /// Updated alarms.
        update: u16,
        /// Removed alarms.
        del: u16,
    },
}

impl Ev {
    /// Whether the event is independent of the wall-clock phase.
    ///
    /// Snapshot/status/stat messages are emitted on wall-clock periods, so the
    /// number of such messages in a fixed tick script depends on when the
    /// script started. The canonical dump drops them; `events()` still exposes
    /// everything that was received.
    fn deterministic(&self) -> bool {
        match self {
            Ev::Msg { kind, .. } => kind.deterministic(),
            Ev::Snapshot { .. } | Ev::DocStatus { .. } => false,
            _ => true,
        }
    }

    /// One canonical text line.
    pub fn line(&self) -> String {
        match self {
            Ev::Msg {
                tick,
                doc,
                dir,
                kind,
                seq,
            } => format!(
                "msg t={tick} doc={} dir={} kind={} seq={seq}",
                doc.as_deref().unwrap_or("-"),
                dir.name(),
                kind.name()
            ),
            Ev::File {
                tick,
                req,
                op,
                ok,
                doc,
                file,
            } => format!(
                "file t={tick} req={req} op={op} ok={ok} doc={} file={}",
                doc.as_deref().unwrap_or("-"),
                file.as_deref().unwrap_or("-")
            ),
            Ev::Workspace { tick, docs, active } => {
                let docs: Vec<String> = docs
                    .iter()
                    .map(|(doc, state, dirty)| format!("{doc}:{state:?}:{dirty}"))
                    .collect();
                format!(
                    "workspace t={tick} docs=[{}] active={}",
                    docs.join(","),
                    active.as_deref().unwrap_or("-")
                )
            }
            Ev::Ack {
                tick,
                doc,
                req,
                ok,
                cmd_index,
            } => format!("ack t={tick} doc={doc} req={req} ok={ok} index={cmd_index}"),
            Ev::Delta {
                tick,
                doc,
                version,
                ops,
            } => {
                let ops: Vec<String> = ops
                    .iter()
                    .map(|(op, kind, obj)| format!("{op}:{kind}:{obj}"))
                    .collect();
                format!(
                    "delta t={tick} doc={doc} v={version} ops=[{}]",
                    ops.join(",")
                )
            }
            Ev::Table {
                tick,
                doc,
                version,
                rows,
            } => format!("table t={tick} doc={doc} v={version} rows={rows}"),
            Ev::Snapshot {
                tick,
                doc,
                table,
                len,
                digest,
            } => format!("snapshot t={tick} doc={doc} table={table} len={len} digest={digest:016x}"),
            Ev::DocStatus {
                tick,
                doc,
                sim_time,
                solver,
                alarms,
            } => format!(
                "docstatus t={tick} doc={doc} sim={sim_time:.6} solver={solver} alarms={alarms}"
            ),
            Ev::Alarm {
                tick,
                doc,
                add,
                update,
                del,
            } => format!("alarm t={tick} doc={doc} add={add} update={update} del={del}"),
        }
    }
}

/// A deterministic sequence of normalised events.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Trace {
    events: Vec<Ev>,
    tick_base: Option<u64>,
    msg_seq: u32,
    requests: BTreeMap<u32, String>,
    docs: BTreeMap<DocId, String>,
    files: BTreeMap<FileId, String>,
    objects: BTreeMap<ObjId, String>,
}

impl Trace {
    /// An empty trace.
    pub fn new() -> Trace {
        Trace::default()
    }

    /// Every recorded event.
    pub fn events(&self) -> &[Ev] {
        &self.events
    }

    /// Number of events.
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// Whether the trace is empty.
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// Clears the events and the normalisation maps.
    pub fn clear(&mut self) {
        self.events.clear();
        self.tick_base = None;
        self.msg_seq = 0;
        self.requests.clear();
        self.docs.clear();
        self.files.clear();
        self.objects.clear();
    }

    /// Appends one message with its protocol sequence number.
    pub fn record_message(&mut self, tick: u64, _seq: u32, message: &MainMsg) {
        let tick = self.relative_tick(tick);
        let doc = message_doc(message).map(|doc| self.doc(doc));
        let kind = MsgKind::of(message);
        let seq = if kind.deterministic() {
            self.msg_seq = self.msg_seq.wrapping_add(1);
            self.msg_seq
        } else {
            0
        };
        self.events.push(Ev::Msg {
            tick,
            doc,
            dir: Dir::Out,
            kind,
            seq,
        });
        self.record_derived(tick, message);
    }

    fn record_derived(&mut self, tick: u64, message: &MainMsg) {
        match message {
            MainMsg::Workspace { docs, active } => {
                let mut mapped = Vec::with_capacity(docs.len());
                for info in docs {
                    mapped.push((self.doc(info.doc), info.state, info.dirty));
                }
                let active = active.map(|active| self.doc(active));
                self.events.push(Ev::Workspace {
                    tick,
                    docs: mapped,
                    active,
                });
            }
            MainMsg::FileResult {
                req,
                op,
                doc,
                file,
                result,
            } => {
                let doc = doc.map(|doc| self.doc(doc));
                let file = file.map(|file| self.file(file));
                let req = self.request(*req);
                self.events.push(Ev::File {
                    tick,
                    req,
                    op: file_op_name(op),
                    ok: result.is_ok(),
                    doc,
                    file,
                });
            }
            MainMsg::Ack {
                doc,
                req,
                error,
                ..
            } => {
                let doc = self.doc(*doc);
                let req = self.request(*req);
                self.events.push(Ev::Ack {
                    tick,
                    doc,
                    req,
                    ok: error.is_none(),
                    cmd_index: error.map(|error| error.cmd_index).unwrap_or(u32::MAX),
                });
            }
            MainMsg::WorldDelta {
                doc,
                world_version,
                ops,
            } => {
                let doc = self.doc(*doc);
                let ops: Vec<(String, String, String)> = ops
                    .iter()
                    .map(|op| {
                        (
                            op_name(op.op).to_owned(),
                            kind_name(op.kind).to_owned(),
                            self.object(op.obj),
                        )
                    })
                    .collect();
                self.events.push(Ev::Delta {
                    tick,
                    doc,
                    version: *world_version,
                    ops,
                });
            }
            MainMsg::Table { doc, table } => {
                let doc = self.doc(*doc);
                self.events.push(Ev::Table {
                    tick,
                    doc,
                    version: table.version,
                    rows: table.rows.len() as u32,
                });
            }
            MainMsg::Snapshot {
                doc,
                table_version,
                values,
                ..
            } => {
                let mut digest = FNV_OFFSET;
                for value in values {
                    digest = fnv_bytes(digest, &value.to_bits().to_le_bytes());
                }
                let doc = self.doc(*doc);
                self.events.push(Ev::Snapshot {
                    tick,
                    doc,
                    table: *table_version,
                    len: values.len() as u32,
                    digest,
                });
            }
            MainMsg::DocStatus {
                doc,
                sim_time,
                solver,
                alarms,
            } => {
                let doc = self.doc(*doc);
                self.events.push(Ev::DocStatus {
                    tick,
                    doc,
                    sim_time: *sim_time,
                    solver: solver_name(solver),
                    alarms: *alarms,
                });
            }
            MainMsg::Alarms {
                doc,
                add,
                update,
                remove,
            } => {
                let doc = self.doc(*doc);
                self.events.push(Ev::Alarm {
                    tick,
                    doc,
                    add: add.len() as u16,
                    update: update.len() as u16,
                    del: remove.len() as u16,
                });
            }
            _ => {}
        }
    }

    /// FNV-1a digest of the canonical text dump.
    pub fn digest(&self) -> u64 {
        fnv_bytes(FNV_OFFSET, self.dump().as_bytes())
    }

    /// The canonical line-per-event text dump.
    pub fn dump(&self) -> String {
        let mut out = String::new();
        for event in &self.events {
            if !event.deterministic() {
                continue;
            }
            out.push_str(&event.line());
            out.push('\n');
        }
        out
    }

    /// Panics with a readable diff when the two traces differ.
    pub fn assert_same(&self, other: &Trace) {
        if self.digest() == other.digest() {
            return;
        }
        let left: Vec<String> = self.dump().lines().map(str::to_owned).collect();
        let right: Vec<String> = other.dump().lines().map(str::to_owned).collect();
        let limit = left.len().max(right.len());
        let mut detail = String::new();
        for index in 0..limit {
            let a = left.get(index).map(String::as_str).unwrap_or("<missing>");
            let b = right.get(index).map(String::as_str).unwrap_or("<missing>");
            if a != b {
                let from = index.saturating_sub(4);
                let to = (index + 5).min(limit);
                let mut context = String::new();
                for line in from..to {
                    let left = left.get(line).map(String::as_str).unwrap_or("<missing>");
                    let right = right.get(line).map(String::as_str).unwrap_or("<missing>");
                    let marker = if line == index { ">" } else { " " };
                    context.push_str(&format!("{marker} {line:5} {left}\n"));
                    if left != right {
                        context.push_str(&format!("      {line:5} {right}\n"));
                    }
                }
                detail = format!(
                    "first difference at event {index}:\n  left:  {a}\n  right: {b}\n{context}"
                );
                break;
            }
        }
        panic!(
            "traces differ ({} vs {} events)\n{detail}",
            left.len(),
            right.len()
        );
    }

    fn relative_tick(&mut self, tick: u64) -> u64 {
        let base = *self.tick_base.get_or_insert(tick);
        tick.saturating_sub(base)
    }

    fn request(&mut self, req: u32) -> String {
        if let Some(token) = self.requests.get(&req) {
            return token.clone();
        }
        let token = format!("r#{}", self.requests.len() + 1);
        self.requests.insert(req, token.clone());
        token
    }

    fn doc(&mut self, doc: DocId) -> String {
        if let Some(token) = self.docs.get(&doc) {
            return token.clone();
        }
        let token = format!("#{}", self.docs.len() + 1);
        self.docs.insert(doc, token.clone());
        token
    }

    fn file(&mut self, file: FileId) -> String {
        if let Some(token) = self.files.get(&file) {
            return token.clone();
        }
        let token = format!("f#{}", self.files.len() + 1);
        self.files.insert(file, token.clone());
        token
    }

    fn object(&mut self, obj: ObjId) -> String {
        if let Some(token) = self.objects.get(&obj) {
            return token.clone();
        }
        let token = format!("o#{}", self.objects.len() + 1);
        self.objects.insert(obj, token.clone());
        token
    }
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fnv_bytes(mut hash: u64, bytes: &[u8]) -> u64 {
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

fn message_doc(message: &MainMsg) -> Option<DocId> {
    match message {
        MainMsg::SessionState { doc, .. }
        | MainMsg::Busy { doc, .. }
        | MainMsg::WorldFull { doc, .. }
        | MainMsg::WorldDelta { doc, .. }
        | MainMsg::Table { doc, .. }
        | MainMsg::Snapshot { doc, .. }
        | MainMsg::SimStatus { doc, .. }
        | MainMsg::DocStatus { doc, .. }
        | MainMsg::Terrain { doc, .. }
        | MainMsg::Diag { doc, .. }
        | MainMsg::Alarms { doc, .. }
        | MainMsg::Stats { doc, .. }
        | MainMsg::History { doc, .. }
        | MainMsg::Log { doc, .. }
        | MainMsg::Objectives { doc, .. }
        | MainMsg::RestoreUi { doc, .. }
        | MainMsg::Ack { doc, .. } => Some(*doc),
        MainMsg::FileResult { doc, .. } => *doc,
        _ => None,
    }
}

fn op_name(op: Op) -> &'static str {
    match op {
        Op::Add => "Add",
        Op::Remove => "Remove",
        Op::Update => "Update",
    }
}

fn kind_name(kind: ObjKind) -> &'static str {
    match kind {
        ObjKind::Element => "Element",
        ObjKind::Line => "Line",
        ObjKind::Prop => "Prop",
        ObjKind::Pin => "Pin",
        ObjKind::Bundle => "Bundle",
    }
}

fn solver_name(solver: &SolverView) -> &'static str {
    match solver {
        SolverView::Ok => "Ok",
        SolverView::Failed { .. } => "Failed",
        SolverView::CoreInvalid { .. } => "CoreInvalid",
    }
}

fn file_op_name(op: &FileOp) -> &'static str {
    match op {
        FileOp::New { .. } => "New",
        FileOp::Open { .. } => "Open",
        FileOp::Activate { .. } => "Activate",
        FileOp::Close { .. } => "Close",
        FileOp::Save { .. } => "Save",
        FileOp::SaveAs { .. } => "SaveAs",
        FileOp::ListFiles { .. } => "ListFiles",
        FileOp::DeleteFile { .. } => "DeleteFile",
        FileOp::RenameFile { .. } => "RenameFile",
        FileOp::ReloadContent => "ReloadContent",
        FileOp::Quit { .. } => "Quit",
    }
}

/// The path of a golden file under `ccineud-testkit/tests/golden`.
pub fn golden_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden")
        .join(format!("{name}.txt"))
}

/// Compares `actual` to the golden file, or rewrites it when `UPDATE_GOLDEN`
/// is set. The rewrite is intentionally explicit: golden updates must be a
/// separate reviewable change.
pub fn assert_golden(name: &str, actual: &str) {
    let path = golden_path(name);
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("golden directory");
        }
        std::fs::write(&path, actual).expect("write golden");
        return;
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!(
            "missing golden {} ({error}); run with UPDATE_GOLDEN=1 to create it",
            path.display()
        )
    });
    if expected != actual {
        panic!(
            "golden mismatch {}\n--- expected ---\n{expected}\n--- actual ---\n{actual}",
            path.display()
        );
    }
}
