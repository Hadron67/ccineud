//! The platform seam of `ccineud-main`.
//!
//! Everything the game logic needs from the outside world is expressed as a
//! request plus an event: main submits a request to the [`Host`], the host
//! performs it asynchronously (on a worker, a thread pool or the browser's
//! file API) and reports the completion as a [`HostEvent`] on a later loop
//! iteration. Main never blocks on a request, never reads the clock itself and
//! never touches the file system or a socket directly.
//!
//! Two consequences shape the rest of the crate:
//! * every request carries an id chosen by main, so a completion can be matched
//!   back to the document or chunk window that asked for it; an unknown or
//!   cancelled id is discarded;
//! * one fake [`Host`] is enough to drive the whole main loop from a native
//!   test with a scripted event sequence.
//!
//! The host is single-threaded from main's point of view: requests are handed
//! over on the loop iteration that produces them, in a deterministic order, and
//! completions arrive as ordinary events. Ordering between different requests is
//! not guaranteed by the host; main only relies on the order of the events it
//! receives.

use ccineud_common::world::chunk::{Chunk, ChunkPos};

/// Handle of one live connection.
///
/// The value is stable for the lifetime of the connection and is assigned by
/// the host. It is main-internal and never appears on the wire.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct ConnectionId(pub u32);

/// Identifier of one asynchronous file request.
///
/// Chosen by main, unique for the lifetime of the session; a completion with an
/// id that is not pending is discarded.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct FileRequestId(pub u64);

/// Identifier of one asynchronous chunk-storage request.
///
/// Same discipline as [`FileRequestId`]: main allocates it, the completion event
/// repeats it, and it is never reused.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct ChunkRequestId(pub u64);

/// Key of the authoritative chunk store of one document.
///
/// The map of a document is unbounded and its full persistence lives outside
/// main, so the host needs a document-scoped key rather than a document slot
/// (which only exists in the workspace). Main derives the key when the document
/// is created or opened and keeps it in the document's runtime.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ChunkStoreId(Box<str>);

impl ChunkStoreId {
    /// Builds a store key from any string-like value.
    pub fn new(key: impl Into<Box<str>>) -> ChunkStoreId {
        ChunkStoreId(key.into())
    }

    /// The key as seen by the host.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Failure of one host operation.
///
/// Failures are values, never panics: a missing file is a normal open failure, a
/// failed chunk read is a diagnostic plus a retry decision, and a cancelled
/// request is dropped by the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostError {
    /// The file or chunk record does not exist.
    NotFound,
    /// The underlying platform reported an error.
    Io(Box<str>),
    /// The payload exceeds the host's per-request limit.
    TooLarge {
        /// Limit in bytes.
        limit: usize,
    },
    /// The request was cancelled before it completed.
    Cancelled,
}

impl core::fmt::Display for HostError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            HostError::NotFound => f.write_str("not found"),
            HostError::Io(message) => write!(f, "I/O error: {message}"),
            HostError::TooLarge { limit } => write!(f, "payload exceeds {limit} bytes"),
            HostError::Cancelled => f.write_str("request cancelled"),
        }
    }
}

/// One completion or notification delivered to the main loop.
///
/// The events of one batch are consumed by different members, in the fixed tick
/// order: [`HostEvent::Clock`] by `Clock`, [`HostEvent::ChunkRead`] and
/// [`HostEvent::ChunkWritten`] by `ChunkIo`, [`HostEvent::FileRead`] and
/// [`HostEvent::FileWritten`] by `FileIo`, and [`HostEvent::Connected`],
/// [`HostEvent::Disconnected`] and [`HostEvent::Message`] by
/// `ConnectionManager`. Within one batch, a member applies its events in arrival
/// order. No event carries a wall-clock timestamp except [`HostEvent::Clock`],
/// because deterministic replay requires the simulation clock to be an input.
#[derive(Clone, Debug, PartialEq)]
pub enum HostEvent {
    /// A new connection is open; a session is created for it.
    Connected {
        /// Connection now available.
        connection: ConnectionId,
    },
    /// A connection closed; its session is reclaimed.
    Disconnected {
        /// Connection that closed.
        connection: ConnectionId,
    },
    /// One encoded message frame arrived on a connection.
    Message {
        /// Connection the frame belongs to.
        connection: ConnectionId,
        /// Raw frame bytes, decoded by the session loop.
        frame: Box<[u8]>,
    },
    /// A clock notification. Main derives its loop delta from successive events
    /// and advances the simulation from this value alone.
    Clock {
        /// Monotonic wall-clock milliseconds, as read by the host.
        now_millis: u64,
    },
    /// A file read finished.
    FileRead {
        /// Request that finished.
        request: FileRequestId,
        /// File bytes, or the failure.
        result: Result<Box<[u8]>, HostError>,
    },
    /// A file write finished.
    FileWritten {
        /// Request that finished.
        request: FileRequestId,
        /// Whether the write succeeded.
        result: Result<(), HostError>,
    },
    /// A chunk-storage read finished.
    ChunkRead {
        /// Request that finished.
        request: ChunkRequestId,
        /// Chunk data, or the failure.
        result: Result<Chunk, HostError>,
    },
    /// A chunk-storage write finished.
    ChunkWritten {
        /// Request that finished.
        request: ChunkRequestId,
        /// Whether the write succeeded.
        result: Result<(), HostError>,
    },
}

/// The platform interface main is compiled against.
///
/// Implementations must return promptly: a request is queued and its completion
/// arrives later as a [`HostEvent`]. They must also tolerate being dropped while
/// requests are still running; main discards completions of requests it no
/// longer knows.
///
/// A production implementation is provided by `ccineud-lib` (native and wasm);
/// tests provide a fake. Nothing in this trait may block, allocate a thread of
/// its own on main's behalf, or call back into main synchronously.
pub trait Host {
    /// Queues one already encoded frame for a connection.
    ///
    /// The host copies the bytes before returning; main may reuse its buffer
    /// immediately. A send on a connection that is already closed is dropped by
    /// the host.
    fn send(&mut self, connection: ConnectionId, frame: &[u8]);

    /// Asks the host to close a connection and release its platform resources.
    ///
    /// The matching [`HostEvent::Disconnected`] is not required: main already
    /// removed the session when it decided to close.
    fn close_connection(&mut self, connection: ConnectionId);

    /// Queues the read of one whole document file.
    fn read_file(&mut self, request: FileRequestId, path: &str);

    /// Queues the write of one whole document file.
    ///
    /// The host copies `bytes`; the document format is produced by main's
    /// `document` module.
    fn write_file(&mut self, request: FileRequestId, path: &str, bytes: &[u8]);

    /// Queues the read of one chunk from a document's authoritative store.
    ///
    /// A chunk with no stored record must complete successfully as
    /// [`Chunk::Clean`], not as [`HostError::NotFound`].
    fn read_chunk(&mut self, request: ChunkRequestId, store: &ChunkStoreId, pos: ChunkPos);

    /// Queues the write of one chunk to a document's authoritative store.
    fn write_chunk(
        &mut self,
        request: ChunkRequestId,
        store: &ChunkStoreId,
        pos: ChunkPos,
        chunk: &Chunk,
    );
}
