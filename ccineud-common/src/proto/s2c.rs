//! Messages from main (the "back end") to render (the "front end").
//!
//! Main is authoritative and is the only allocator of [`DocId`] and [`ObjId`].
//! A session starts from an empty replica: after [`ServerToClient::Welcome`] the
//! server introduces every open document with [`ServerToClient::NewDocument`],
//! then sends the document's objects as [`ServerToClient::DocumentUpdate`]
//! values. Every later change travels the same way, and
//! [`ServerToClient::CloseDocument`] ends the document. A document insertion
//! always precedes any update that refers to it; a `DocumentUpdate` names
//! objects by `ObjId` and refers only to identities already sent.
//!
//! The identity translation tables are runtime state of each replica and are
//! never part of this stream: render builds them by binding the identities in
//! the `New*` updates. A stale identity therefore resolves to nothing and the
//! update is rejected instead of silently editing another object. A lost or
//! duplicated update is a bug, not a recoverable state; replicas are compared
//! with [`crate::world::Workspace::sync_hash`], which covers the shared world
//! and metadata but not the session-only identity tables.
//!
//! Each document's [`crate::world::World`] carries its own content registry, so
//! no session-wide registry is sent in the handshake.
//!
//! Terrain is a second, independent stream. The workspace carries only the
//! per-document [`TerrainInfo`]; chunk cells arrive as
//! [`ServerToClient::TerrainChunks`], [`ServerToClient::TerrainChunkUpdated`]
//! and [`ServerToClient::TerrainUnloaded`]. Every document is independent, so
//! terrain messages are addressed by document id and applied in order; they carry
//! no revisions and are never resent per chunk.

use ccineud_util::str::Str;

use crate::proto::c2s::SimScheme;
use crate::proto::element::WorldUpdate;
use crate::proto::ObjId;
use crate::registry::Registries;
use crate::world::chunk::ChunkPos;
use crate::world::terrain::{TerrainChunkDelta, TerrainChunkSnapshot, TerrainInfo};
use crate::world::{DocId, DocumentStatus, Element, Line, Net};

use ccineud_util::io::{Decode, Encode};

/// Messages main sends to render.
#[derive(Debug)]
pub enum ServerToClient {
    /// Handshake answer.
    Welcome,
    /// Introduces a document and its metadata.
    ///
    /// The replica starts with an empty [`crate::world::World`] built from
    /// `reg`; main then sends the document's objects as `DocumentUpdate`
    /// values. Sending this for an already open document is a protocol error.
    NewDocument {
        /// Document identity, allocated by main.
        doc: DocId,
        /// Content registry of this document.
        reg: Registries,
        /// Terrain generator and tile scale.
        terrain: TerrainInfo,
        /// Displayed title.
        title: Str,
        /// File path, if the document has one.
        path: Option<Str>,
        /// Whether there are unsaved edits.
        dirty: bool,
        /// Simulation phase shown in the tab.
        status: DocumentStatus,
    },
    /// One incremental change of one document.
    DocumentUpdate {
        /// Target document.
        doc: DocId,
        /// The change.
        update: DocumentDelta,
    },
    /// A document was closed; its identity is never reused.
    CloseDocument {
        /// Document that was closed.
        doc: DocId,
    },
    /// Raw terrain snapshots of newly loaded chunks.
    ///
    /// Sent in batches after a [`crate::proto::c2s::TerrainViewCommand::Set`]. The
    /// document is independent, so no additional view identity is needed.
    TerrainChunks {
        /// Document whose terrain is shown.
        doc: DocId,
        /// Snapshots, batched to bound one message's terrain payload.
        chunks: Vec<TerrainChunkSnapshot>,
    },
    /// One loaded chunk changed by one or more painted tiles.
    ///
    /// The delta is applied in order to the replica's loaded chunk; a delta for
    /// an unloaded chunk is rejected instead of guessed.
    TerrainChunkUpdated {
        /// Document whose terrain is shown.
        doc: DocId,
        /// Chunk that changed.
        pos: ChunkPos,
        /// Changed cells.
        delta: TerrainChunkDelta,
    },
    /// Chunks left the visible window and were dropped by main.
    TerrainUnloaded {
        /// Document whose terrain is shown.
        doc: DocId,
        /// Chunks render must drop.
        chunks: Vec<ChunkPos>,
    },
    /// Main terminated the terrain window of a document (document closed or
    /// window target invalid).
    TerrainViewReset {
        /// Document whose terrain window ends.
        doc: DocId,
    },
    /// Diagnostics of one document; replaces the previous list.
    Diagnostics {
        /// Target document.
        doc: DocId,
        /// Current diagnostics, most severe first.
        list: Vec<DiagnosticWire>,
    },
    /// Result of a save request.
    Saved {
        /// Target document.
        doc: DocId,
        /// Outcome.
        outcome: SaveOutcome,
    },
    /// Session-level failure (content rejected, message malformed, worker
    /// crashed). Render shows it and stops talking to this session.
    Fatal {
        /// Human-readable reason; already localized by main.
        message: Box<str>,
    },
    /// Answer to [`crate::proto::c2s::ClientToServer::Ping`].
    Pong {
        /// The nonce of the ping.
        nonce: u32,
    },
    /// One simulation frame of one document.
    ///
    /// Frames are transient: they are not part of the workspace, are never
    /// saved, and are not acknowledged. Main sends a frame when a document the
    /// session is looking at has new results; the exact column layout is
    /// described by [`Frame`] and is still provisional. A frame may refer only
    /// to objects present in the last applied workspace state, so the document
    /// insertion always precedes it.
    Frame {
        /// Document the frame belongs to.
        doc: DocId,
        /// Frame payload.
        frame: Box<Frame>,
    },
    /// Progress of an asynchronous document open, addressed by path.
    ///
    /// Sent while the file is being read so that render can show progress for
    /// an open that has no document identity yet. The final result is either the
    /// document introduction in the workspace stream or
    /// [`ServerToClient::OpenFailed`].
    OpenProgress {
        /// Path being read.
        path: Box<str>,
        /// Bytes read so far.
        loaded: u64,
        /// Total bytes, when the host knows it.
        total: Option<u64>,
    },
    /// An asynchronous document open failed; no document identity was occupied.
    OpenFailed {
        /// Path that was opened.
        path: Box<str>,
        /// Human-readable reason, already localized by main.
        message: Box<str>,
    },
}

/// One document-level change.
///
/// The world variant is the authoritative object update; the metadata and
/// status variants carry the tab-visible part of the shared document state.
#[derive(Clone, Debug, PartialEq)]
pub enum DocumentDelta {
    /// One operation on the document's object world.
    World(WorldUpdate),
    /// Title, path or dirty flag changed.
    Meta {
        /// New displayed title.
        title: Str,
        /// New file path, if any.
        path: Option<Str>,
        /// Whether there are unsaved edits.
        dirty: bool,
    },
    /// The simulation phase changed.
    Status(DocumentStatus),
}

impl Encode for ServerToClient {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let _ = sink;
        todo!()
    }
}

impl Decode for ServerToClient {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let _ = source;
        todo!()
    }
}

/// One simulation frame of one document.
///
/// Frames are transient and not part of the shared workspace, so this type
/// carries no revision and is never saved: a frame only describes the results
/// of the step that produced it. The exact column layout is provisional (see
/// the main framework's pending decisions), so values are grouped per addressed
/// object rather than being one flat array whose offsets depend on content.
///
/// A frame addresses objects by their wire identity in the workspace revision
/// the session holds. A frame never introduces an object: its document must
/// already be present, and an identity that no longer resolves simply has no
/// column.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    /// Simulation time at the end of the step.
    pub time: f64,
    /// Step size of the last accepted step.
    pub dt: f64,
    /// Integration scheme of the last accepted step.
    pub scheme: SimScheme,
    /// Result columns, ordered by target identity.
    pub columns: Vec<FrameColumn>,
}

/// One addressed group of frame values.
///
/// The value layout of an object is defined by its content definition, so the
/// receiver interprets `values` against the definition in the document's own
/// content registry, which arrived with the document, not in a handshake.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameColumn {
    /// Object the values belong to.
    pub target: FrameTarget,
    /// Values, in the definition's declared output order.
    pub values: Vec<f64>,
    /// Severity used by the UI for tinting this object.
    pub severity: Severity,
}

/// Object a [`FrameColumn`] addresses.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FrameTarget {
    /// An element instance.
    Element(ObjId<Element>),
    /// A world net (one electrical node).
    Net(ObjId<Net>),
    /// A line instance.
    Line(ObjId<Line>),
}

/// Severity of one object or one diagnostic, used by the UI for tinting and
/// filtering.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Severity {
    /// Within limits.
    Normal,
    /// Close to a limit.
    Warning,
    /// Over a limit.
    Alarm,
    /// Over a hard limit; the object may be unavailable.
    Critical,
}

/// Result of a save request.
#[derive(Clone, Debug, PartialEq)]
pub struct SaveOutcome {
    /// Whether the document was written.
    pub ok: bool,
    /// Path written to, when known.
    pub path: Option<Box<str>>,
    /// Human-readable failure reason, already localized by main.
    pub message: Option<Box<str>>,
}

/// One diagnostic crossing the boundary.
///
/// The code is the stable identifier; the message is already localized by main,
/// so render can display it without owning a translation table for engine
/// diagnostics.
#[derive(Clone, Debug, PartialEq)]
pub struct DiagnosticWire {
    /// Severity.
    pub severity: Severity,
    /// Stable diagnostic code (the core's `Code` discriminant, or a main code).
    pub code: u16,
    /// Localized message.
    pub message: Box<str>,
    /// Simulation time at which it was produced.
    pub time: f64,
    /// Object the diagnostic points at, when it still resolves.
    pub target: Option<FrameTarget>,
}
