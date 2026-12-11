//! Asynchronous document file I/O.
//!
//! Opening and saving are host requests: main submits a request with an id, the
//! host performs it asynchronously and the completion arrives as a
//! [`HostEvent`]. [`FileIo`] owns the request table and routes the completion
//! back to the session that asked for it; it never touches a document, so it
//! cannot observe or produce a half-updated document.
//!
//! ## Tick coupling
//!
//! `FileIo::tick` runs after `ServerWorkspace::tick` in the fixed tick order. It
//! reads the previous tick's `Open`/`Save` intents and the `file_writes` the
//! workspace just produced, submits the host requests, and publishes the read
//! results as [`FileOutcome`]s. The workspace applies those outcomes at the start
//! of its next tick, which is the one-tick delay the tick design allows.

use std::collections::HashMap;

use crate::connection::ConnectionManager;
use crate::document::ServerWorkspace;
use crate::host::{ConnectionId, FileRequestId, Host, HostError, HostEvent};
use ccineud_common::proto::RequestId;
use ccineud_common::world::DocId;

/// One pending file request, keyed by [`FileRequestId`].
///
/// The request remembers the session that asked for it so the completion can be
/// answered even when the document no longer exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileRequest {
    /// Read one whole document file; the result is handed to the workspace for
    /// decoding and insertion.
    Open {
        /// Session that asked for the open.
        connection: ConnectionId,
        /// Correlation id chosen by the client.
        request: RequestId,
        /// Path being read.
        path: Box<str>,
    },
    /// Write one encoded document file; the result is sent back as `Saved`.
    Save {
        /// Session that asked for the save.
        connection: ConnectionId,
        /// Correlation id chosen by the client.
        request: RequestId,
        /// Document being saved.
        doc: DocId,
        /// Destination path.
        path: Box<str>,
    },
}

/// One document file the workspace encoded this tick.
///
/// Produced by `ServerWorkspace::tick` from the previous tick's `Save` intents,
/// consumed by [`FileIo::tick`] in the same tick. Carrying the encoded bytes
/// instead of a document handle is what makes the save see the edits of the
/// current tick: the workspace encodes after applying them, and the file layer
/// only submits the bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileWrite {
    /// Document the bytes belong to.
    pub doc: DocId,
    /// Session that asked for the save.
    pub connection: ConnectionId,
    /// Correlation id of the save request.
    pub request: RequestId,
    /// Destination path, already resolved by the workspace.
    pub path: Box<str>,
    /// Encoded document file.
    pub bytes: Box<[u8]>,
}

/// One completed file operation that the workspace must apply.
///
/// A successful open is decoded and inserted by the workspace; the world
/// decodes its own behavior pack from the file, and it is sent to every session
/// in `NewDocument`, not from a session-wide copy. The client resolves element
/// metadata, symbols and models against its own global resource pack. The
/// workspace replies to the
/// requesting session with `CommandResult::Applied` carrying the new document
/// identity. A finished save updates the document's path, title and dirty flag
/// and broadcasts the tab metadata as a `DocumentUpdate`; the session-facing
/// answers (`Saved`/`OpenFailed`) are queued by [`FileIo`] directly, because the
/// workspace does not address sessions.
#[derive(Clone, Debug, PartialEq)]
pub enum FileOutcome {
    /// A document file was read and must be decoded and inserted.
    Opened {
        /// Session that asked for the open.
        connection: ConnectionId,
        /// Correlation id of the open request.
        request: RequestId,
        /// Path that was read.
        path: Box<str>,
        /// Raw file bytes.
        bytes: Box<[u8]>,
    },
    /// A document save finished; the workspace updates the shared tab metadata.
    Saved {
        /// Correlation id of the save request.
        request: RequestId,
        /// Document that was saved.
        doc: DocId,
        /// Path that was written.
        path: Box<str>,
        /// Whether the write succeeded.
        result: Result<(), HostError>,
    },
}

/// Request table of the asynchronous document file operations.
///
/// The table is keyed by id because a completion arrives without a document
/// handle. Unknown or cancelled ids are discarded, and a completion whose
/// document has meanwhile been removed does not recreate it.
#[derive(Debug, Default)]
pub struct FileIo {
    /// Next request id.
    next_req_id: u64,
    /// Pending requests by id.
    requests: HashMap<FileRequestId, FileRequest>,
    /// Read results waiting for the workspace.
    outcomes: Vec<FileOutcome>,
}

impl FileIo {
    /// An empty request table.
    pub fn new() -> FileIo {
        FileIo::default()
    }

    /// Processes the file events and submits the work published by the previous
    /// ticks.
    ///
    /// Order inside the tick:
    /// 1. apply [`HostEvent::Disconnected`] first: every pending open of the
    ///    connection is dropped; pending saves continue and their replies are
    ///    discarded by the connection table;
    /// 2. drain the `Open` intents published by the previous
    ///    [`ConnectionManager::tick`] into host read requests;
    /// 3. drain the workspace's encoded writes (see
    ///    [`ServerWorkspace::take_file_writes`]) into host write requests; the
    ///    workspace is taken mutably only for this drain and is not otherwise
    ///    modified by the file layer;
    /// 4. apply [`HostEvent::FileRead`]/[`HostEvent::FileWritten`] to the request
    ///    table; a successful read becomes a [`FileOutcome::Opened`] carrying the
    ///    requesting client and request id, a failed read is answered with
    ///    `OpenFailed` on the requesting session, and a write completion becomes
    ///    a [`FileOutcome::Saved`] for the workspace and is answered with `Saved`
    ///    on the requesting session (dropped when the document no longer
    ///    exists); every answer carries the request id;
    /// 5. queue those answers on the session outboxes; the last
    ///    [`ConnectionManager::tick`] of the same tick sends them.
    pub fn tick(
        &mut self,
        events: &[HostEvent],
        conn: &mut ConnectionManager,
        workspace: &mut ServerWorkspace,
        host: &mut dyn Host,
    ) {
        let _ = (self, events, conn, workspace, host);
        todo!("route file completions and submit open/save requests")
    }

    /// Takes the read results the workspace has not applied yet.
    ///
    /// The workspace drains this at the start of its tick; every outcome is
    /// applied exactly once.
    pub fn take_outcomes(&mut self) -> Vec<FileOutcome> {
        let _ = self;
        todo!("drain the completed read results")
    }

    /// Drops one request and forgets its completion.
    ///
    /// Used when the document it belongs to is removed; the late completion is
    /// then discarded by the id lookup.
    pub fn discard(&mut self, request: FileRequestId) -> Option<FileRequest> {
        let _ = (self, request);
        todo!("remove one pending request")
    }

    /// Removes every pending save for one document and returns the cancelled
    /// requests.
    ///
    /// The workspace calls this when it removes a document. Each returned save
    /// is answered with a failed `Saved` outcome, so the "exactly one reply per
    /// request" contract still holds; a completion that arrives later finds no
    /// request and is discarded.
    pub fn cancel_document(&mut self, doc: DocId) -> Vec<FileRequest> {
        let _ = (self, doc);
        todo!("remove the pending saves of one document")
    }

    /// Cancels requests that can no longer be answered usefully when a session
    /// goes away.
    ///
    /// A pending open is dropped because nobody can observe its result; a
    /// pending save still completes and updates the document metadata, while its
    /// reply is discarded by the connection table.
    pub fn forget_connection(&mut self, connection: ConnectionId) {
        let _ = (self, connection);
        todo!("cancel the pending opens of the connection")
    }
}
