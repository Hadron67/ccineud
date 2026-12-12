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
//!   back to the operation that asked for it; an unknown or cancelled id is
//!   discarded;
//! * one fake [`Host`] is enough to drive the whole main loop from a native
//!   test with a scripted event sequence.
//!
//! The host is single-threaded from main's point of view: requests are handed
//! over on the loop iteration that produces them, in a deterministic order, and
//! completions arrive as ordinary events. Ordering between different requests is
//! not guaranteed by the host; main only relies on the order of the events it
//! receives.

/// Handle of one live connection.
///
/// The value is assigned by the host, is stable for the lifetime of the
/// connection and is never reused for another connection (main's session table
/// is keyed by it). It is main-internal and never appears on the wire.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct ConnectionId(pub u32);

/// Identifier of one asynchronous file request.
///
/// Allocated by [`FileIoManager`], unique for the lifetime of the game; a
/// completion with an id that the requesting member does not know is discarded.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct FileRequestId(pub u64);

/// Failure of one host operation.
///
/// Failures are values, never panics: a missing file is a normal open failure,
/// and a cancelled request is dropped by the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostError {
    /// The file record does not exist.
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
/// Events are buffered until the next logic tick and then consumed by different
/// members in the fixed tick order: [`HostEvent::Clock`] by `TickRateManager`,
/// [`HostEvent::FileRead`] and [`HostEvent::FileWritten`] by the member that
/// queued the request (currently `ServerWorkspace`), and
/// [`HostEvent::Connected`], [`HostEvent::Disconnected`] and
/// [`HostEvent::Message`] by `ConnectionManager`. Within one batch, a member
/// applies its events in arrival order, except that the workspace applies
/// `Disconnected` before the file completions so a completion of a disconnected
/// session is discarded. No event carries a wall-clock timestamp except
/// [`HostEvent::Clock`], because deterministic replay requires the simulation
/// clock to be an input.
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
    /// and, at the target rate, schedules the logic ticks from them: a
    /// notification that does not make the next tick due only advances the
    /// schedule.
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
    /// [`document::storage`](crate::document::storage).
    fn write_file(&mut self, request: FileRequestId, path: &str, bytes: &[u8]);
}

/// Staging area and id allocator for the host file requests of one tick.
///
/// Any member may queue reads and writes while it ticks; the composition root
/// publishes the queued requests to the [`Host`] after every member has ticked.
/// The manager never sees [`HostEvent`]s: the member that queued a request
/// matches its completion in its own tick, so no cross-member request table or
/// result type is needed.
///
/// The request ids are unique for the lifetime of the game, so several members
/// can share one queue without agreeing on an id space. The queue preserves the
/// order in which the requests were queued.
#[derive(Debug, Default)]
pub struct FileIoManager {
    /// Next request id.
    next_request: u64,
    /// Requests queued since the last publish.
    queued: Vec<QueuedRequest>,
}

impl FileIoManager {
    /// An empty staging area with no queued request.
    pub fn new() -> FileIoManager {
        FileIoManager::default()
    }

    /// Queues a read and returns the id its completion will carry.
    ///
    /// The queue owns the path and hands it to the host on publish.
    pub fn read(&mut self, path: Box<str>) -> FileRequestId {
        let request = self.allocate();
        self.queued.push(QueuedRequest::Read { request, path });
        request
    }

    /// Queues a write and returns the id its completion will carry.
    ///
    /// The queue owns the encoded bytes until [`FileIoManager::publish`] hands
    /// them to the host, which copies them before returning.
    pub fn write(&mut self, path: Box<str>, bytes: Box<[u8]>) -> FileRequestId {
        let request = self.allocate();
        self.queued.push(QueuedRequest::Write {
            request,
            path,
            bytes,
        });
        request
    }

    /// Publishes every queued request to the host in queue order and empties the
    /// queue.
    pub fn publish(&mut self, host: &mut dyn Host) {
        for request in self.queued.drain(..) {
            match request {
                QueuedRequest::Read { request, path } => host.read_file(request, &path),
                QueuedRequest::Write {
                    request,
                    path,
                    bytes,
                } => host.write_file(request, &path, &bytes),
            }
        }
    }

    /// Allocates the next request id; ids are never reused.
    fn allocate(&mut self) -> FileRequestId {
        let request = FileRequestId(self.next_request);
        self.next_request += 1;
        request
    }
}

/// One request waiting for [`FileIoManager::publish`].
#[derive(Debug)]
enum QueuedRequest {
    /// One document file read.
    Read {
        /// Request id handed to the host.
        request: FileRequestId,
        /// File to read.
        path: Box<str>,
    },
    /// One document file write.
    Write {
        /// Request id handed to the host.
        request: FileRequestId,
        /// File to write.
        path: Box<str>,
        /// Encoded document bytes.
        bytes: Box<[u8]>,
    },
}

#[cfg(test)]
mod tests {
    use super::{ConnectionId, FileIoManager, FileRequestId, Host};

    /// Records what main publishes instead of performing the requests.
    #[derive(Debug, Default)]
    struct CountingHost {
        reads: Vec<(FileRequestId, Box<str>)>,
        writes: Vec<(FileRequestId, Box<str>, Vec<u8>)>,
        closes: Vec<ConnectionId>,
    }

    impl Host for CountingHost {
        fn send(&mut self, _connection: ConnectionId, _frame: &[u8]) {}

        fn close_connection(&mut self, connection: ConnectionId) {
            self.closes.push(connection);
        }

        fn read_file(&mut self, request: FileRequestId, path: &str) {
            self.reads.push((request, path.into()));
        }

        fn write_file(&mut self, request: FileRequestId, path: &str, bytes: &[u8]) {
            self.writes.push((request, path.into(), bytes.to_vec()));
        }
    }

    #[test]
    fn request_ids_start_at_zero_and_are_never_reused() {
        let mut files = FileIoManager::new();
        let mut host = CountingHost::default();

        let first = files.read("a.ce".into());
        let second = files.write("b.ce".into(), vec![1, 2, 3].into_boxed_slice());
        assert_eq!(first, FileRequestId(0));
        assert_eq!(second, FileRequestId(1));

        files.publish(&mut host);
        assert_eq!(files.read("c.ce".into()), FileRequestId(2));
        assert_eq!(host.reads.len(), 1, "the new read is not published yet");
    }

    #[test]
    fn publish_hands_the_requests_over_in_queue_order_and_empties_the_queue() {
        let mut files = FileIoManager::new();
        let mut host = CountingHost::default();

        files.read("a.ce".into());
        files.write("b.ce".into(), vec![7, 8].into_boxed_slice());
        files.read("c.ce".into());

        files.publish(&mut host);
        assert_eq!(
            host.reads,
            vec![
                (FileRequestId(0), Box::from("a.ce")),
                (FileRequestId(2), Box::from("c.ce")),
            ]
        );
        assert_eq!(
            host.writes,
            vec![(FileRequestId(1), Box::from("b.ce"), vec![7, 8])]
        );

        files.publish(&mut host);
        assert_eq!(host.reads.len(), 2);
        assert_eq!(host.writes.len(), 1);
        assert!(host.closes.is_empty());
    }
}
