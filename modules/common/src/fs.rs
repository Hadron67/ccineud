//! Platform-independent file system contract shared by main and render.
//!
//! The interface is asynchronous and transport independent: a caller queues one
//! request with an id from [`FileRequestId`], the platform performs it on its own
//! schedule and reports the completion as an [`FsEvent`] carrying the same id.
//! This module only declares the vocabulary and does not implement any I/O.
//!
//! Implementations must return promptly and must never block on the operation.
//! A completion for an id the requesting member no longer knows is discarded by
//! that member. Paths are backend-neutral names: the platform maps them onto its
//! own storage (on the web, application-private OPFS under `ccineud/`).

/// Identifier of one asynchronous file request.
///
/// Allocated by main ([`FileIoManager`](ccineud_main::host::FileIoManager)) and
/// unique for the lifetime of the game; a completion with an id the requesting
/// member does not know is discarded.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct FileRequestId(pub u64);

/// Failure of one file operation.
///
/// Failures are values, never panics: a missing file is a normal open failure,
/// and a cancelled request is dropped by the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FsError {
    /// The file or directory record does not exist.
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

impl core::fmt::Display for FsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            FsError::NotFound => f.write_str("not found"),
            FsError::Io(message) => write!(f, "I/O error: {message}"),
            FsError::TooLarge { limit } => write!(f, "payload exceeds {limit} bytes"),
            FsError::Cancelled => f.write_str("request cancelled"),
        }
    }
}

/// One file completion delivered to the main loop.
///
/// Events are buffered until the next due logic tick and are consumed by the
/// member that queued the request; they never trigger a tick on their own. A
/// list request returns the direct file names of a directory (no path prefix);
/// an existence request returns `true` only for an existing file. Listing a
/// missing directory is an empty success, and querying a missing file is
/// `Ok(false)`; both are reported as values, not failures. The document file
/// format and the decoding of `Read` payloads stay in main.
#[derive(Clone, Debug, PartialEq)]
pub enum FsEvent {
    /// A file read finished.
    Read {
        /// Request that finished.
        request: FileRequestId,
        /// File bytes, or the failure.
        result: Result<Box<[u8]>, FsError>,
    },
    /// A file write finished.
    Written {
        /// Request that finished.
        request: FileRequestId,
        /// Whether the write succeeded.
        result: Result<(), FsError>,
    },
    /// A directory listing finished.
    Listed {
        /// Request that finished.
        request: FileRequestId,
        /// Direct file names, or the failure.
        result: Result<Vec<Box<str>>, FsError>,
    },
    /// A file existence query finished.
    Exists {
        /// Request that finished.
        request: FileRequestId,
        /// Whether the file exists, or the failure.
        result: Result<bool, FsError>,
    },
}

/// The asynchronous file interface main is compiled against.
///
/// Implementations must return promptly: a request is queued and its completion
/// arrives later as an [`FsEvent`]. They must also tolerate being dropped while
/// requests are still running; main discards completions of requests it no
/// longer knows. Nothing in this trait may block, allocate a thread of its own
/// on main's behalf, or call back into main synchronously.
pub trait FsApi {
    /// Queues the read of one whole file.
    fn read_file(&mut self, request: FileRequestId, path: &str);

    /// Queues the write of one whole file.
    ///
    /// The platform copies `bytes` before returning; main may reuse its buffer
    /// immediately.
    fn write_file(&mut self, request: FileRequestId, path: &str, bytes: &[u8]);

    /// Queues the listing of the direct file names of one directory.
    fn list_files(&mut self, request: FileRequestId, path: &str);

    /// Queues the existence query of one file.
    fn file_exists(&mut self, request: FileRequestId, path: &str);
}
