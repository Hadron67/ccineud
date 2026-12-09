//! Messages from main (the "back end") to render (the "front end").
//!
//! Main is authoritative: it sends the registry once, the whole shared
//! workspace, and then a stream of [`WorkspaceDeltaUpdate`] batches. Render owns
//! a replica of the workspace and applies the updates in order; it renders the
//! replica, it never asks for a projection and never mutates anything itself.
//! Render may send [`WorkspaceDeltaUpdate`] proposals in the other direction;
//! main validates them, and only the accepted authoritative values appear in
//! this stream. Simulation values are transient and are not part of the saved
//! or synced workspace.
//!
//! Ordering contract: the first message is [`ServerToClient::Welcome`], followed
//! by exactly one [`ServerToClient::Workspace`]. A [`ServerToClient::Workspace`]
//! replaces the replica and carries every slab entry, including vacant slots, so
//! slot handles survive a resend. After that, every
//! [`ServerToClient::WorkspaceUpdate`] is applied in order to the last state, so
//! both sides hold equal shared parts of each document. A lost update makes a
//! handle silently point at another object; replicas are compared with
//! [`crate::world::Workspace::sync_hash`] and repaired by another whole
//! workspace. Every message may refer only to objects present in the last
//! applied state. A [`ServerToClient::Fatal`] ends the session and invalidates
//! everything after it.
//!
//! Documents are addressed by [`DocId`], the workspace document slot, and the
//! objects inside them by [`ccineud_util::id::Id`] slot handles. Neither names
//! the per-side extra data of a document, which never crosses the boundary.
//!
//! Terrain is a second, independent stream. The workspace carries only the
//! per-document [`crate::world::terrain::TerrainInfo`]; chunk cells arrive as
//! [`ServerToClient::TerrainChunks`], [`ServerToClient::TerrainChunkUpdated`]
//! and [`ServerToClient::TerrainUnloaded`]. Every document is independent, so
//! terrain messages are addressed by document id and applied in order; they carry
//! no revisions and are never resent per chunk.

use crate::proto::c2s::SimScheme;
use crate::registry::ContentHash;
use crate::registry::tile::TileStateId;
use crate::world::chunk::{Chunk, ChunkPos, TilePos};
use crate::world::sync::WorkspaceDeltaUpdate;
use crate::world::{DocId, Element, Line, Net, SharedWorkspace};

use ccineud_util::id::Id;
use ccineud_util::io::{Decode, Encode};

/// One chunk snapshot: the authoritative cell data of one chunk.
///
/// `Clean` means the receiver may regenerate the chunk from [`TerrainInfo`]; a
/// `Dirty` container is shipped whole. Snapshots are used when a chunk enters the
/// client window, never as a periodic resend.
#[derive(Clone, Debug, PartialEq)]
pub struct TerrainChunkSnapshot {
    /// Position in the infinite chunk grid.
    pub pos: ChunkPos,
    /// Terrain of the chunk.
    pub chunk: Chunk,
}

/// One incremental terrain update of one loaded chunk.
///
/// The update is applied in order to the replica's loaded chunk; a delta for an
/// unloaded chunk is rejected instead of guessed. Several painted cells are
/// merged into one delta, with the last state of each cell winning.
#[derive(Clone, Debug, PartialEq)]
pub struct TerrainChunkDelta {
    /// Changed cells; positions may repeat only if the sender did not merge them.
    pub tiles: Vec<(TilePos, TileStateId)>,
}

/// Messages main sends to render.
#[derive(Clone, Debug, PartialEq)]
pub enum ServerToClient {
    /// Handshake answer: the session is accepted and this is the content both
    /// sides must use. `Box` keeps the enum small; the payload is sent once.
    Welcome {
        /// Protocol version of main.
        protocol: u16,
    },
    /// The complete shared workspace: every document's [`crate::world::SharedDocumentPart`]
    /// with the exact slab layout of main, including vacant slots.
    ///
    /// The per-side extra data of a document is not part of this message; render
    /// derives its own extra data from each shared part. Terrain chunk cells are
    /// not part of this message either; they arrive through the separate terrain
    /// stream. Sent once after [`ServerToClient::Welcome`] and again in answer to
    /// [`crate::proto::ClientToServer::RequestWorkspace`]. It replaces the
    /// replica wholesale, which is the only safe repair after a lost object
    /// update because the slot handles must keep their meaning.
    Workspace {
        /// The authoritative state, with the per-side extra data erased.
        state: SharedWorkspace,
    },
    /// Ordered incremental changes, applied on top of the last workspace state.
    WorkspaceUpdate {
        /// The changes, to apply in order.
        updates: Vec<WorkspaceDeltaUpdate>,
    },
    /// Raw terrain snapshots of newly loaded chunks.
    ///
    /// Sent in batches after a [`crate::proto::TerrainViewCommand::Set`]. The
    /// document is independent, so no additional view identity is needed.
    TerrainChunks {
        /// Document whose terrain is shown.
        doc: DocId,
        /// Snapshots, at most `TERRAIN_CHUNKS_PER_MESSAGE` per message.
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
    /// Answer to [`crate::proto::ClientToServer::Ping`].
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
    /// an open that has no document slot yet. The final result is either the
    /// document insertion in the workspace stream or [`ServerToClient::OpenFailed`].
    OpenProgress {
        /// Path being read.
        path: Box<str>,
        /// Bytes read so far.
        loaded: u64,
        /// Total bytes, when the host knows it.
        total: Option<u64>,
    },
    /// An asynchronous document open failed; no document slot was occupied.
    OpenFailed {
        /// Path that was opened.
        path: Box<str>,
        /// Human-readable reason, already localized by main.
        message: Box<str>,
    },
    /// The content registry was replaced and every connected session must
    /// handshake again.
    ///
    /// Main only reloads content while the workspace is empty, but sessions may
    /// still be connected. A client that receives this message treats its
    /// replica and registry as stale, drops them and sends
    /// [`crate::proto::ClientToServer::Hello`] again; main answers with a new
    /// [`ServerToClient::Welcome`] and workspace.
    ContentReplaced {
        /// Schema version of the new content.
        schema: u16,
        /// Content hash of the new content.
        content: ContentHash,
    },
}

impl Encode for ServerToClient {
    fn encode<W: ccineud_util::io::Write + ?Sized>(&self, sink: &mut W) -> Result<(), ccineud_util::io::Error<W::Err>> {
        todo!()
    }
}

impl Decode for ServerToClient {
    fn decode<R: ccineud_util::io::Read + ?Sized>(source: &mut R) -> Result<Self, ccineud_util::io::Error<R::Err>> {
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
/// A frame addresses objects with the slot handles of the workspace revision
/// the session holds. A frame never introduces an object: its document must
/// already be present, and a missing object simply has no column.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    /// Simulation time at the end of the step.
    pub time: f64,
    /// Step size of the last accepted step.
    pub dt: f64,
    /// Integration scheme of the last accepted step.
    pub scheme: SimScheme,
    /// Result columns, ordered by target handle.
    pub columns: Vec<FrameColumn>,
}

/// One addressed group of frame values.
///
/// The value layout of an object is defined by its content definition, so the
/// receiver interprets `values` against the definition it received in the
/// handshake instead of a second table in the protocol.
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
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum FrameTarget {
    /// An element instance.
    Element(Id<Element>),
    /// A world net (one electrical node).
    Net(Id<Net>),
    /// A line instance.
    Line(Id<Line>),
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
}
