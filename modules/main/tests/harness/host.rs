//! Fake platform behind the integration suites.
//!
//! The host is the only seam between main and the outside world: every outbound
//! frame, every closed connection and every file request goes through it, and
//! every completion comes back as a [`HostEvent`] or an [`FsEvent`]. [`FakeHost`]
//! records the requests instead of performing them, so a test decides when and
//! how they complete; nothing here blocks, spawns a thread or reads the clock.

use std::collections::BTreeMap;

use ccineud_common::fs::{FileRequestId, FsApi, FsError, FsEvent};
use ccineud_main::host::{ConnectionId, Host, HostEvent};

/// In-memory platform used by every suite.
///
/// Requests are recorded, not performed: a test scripts the completions with
/// [`FakeHost::complete_pending`] and feeds them to the next loop iteration.
#[derive(Debug, Default)]
pub struct FakeHost {
    /// Files the platform can serve; a path outside this map fails with
    /// [`FsError::NotFound`].
    pub files: BTreeMap<Box<str>, Vec<u8>>,
    /// Reads queued by main and not completed yet.
    pub pending_reads: Vec<(FileRequestId, Box<str>)>,
    /// Writes queued by main and not completed yet, with the bytes it handed
    /// over.
    pub pending_writes: Vec<(FileRequestId, Box<str>, Vec<u8>)>,
    /// Directory listings queued by main and not completed yet.
    pub pending_lists: Vec<(FileRequestId, Box<str>)>,
    /// Existence queries queued by main and not completed yet.
    pub pending_exists: Vec<(FileRequestId, Box<str>)>,
    /// Connections main asked the platform to close, in request order.
    pub closed: Vec<ConnectionId>,
    /// Injected write failure; `None` means every write succeeds.
    pub fail_writes: Option<FsError>,
    /// Injected listing failure; `None` means every listing succeeds.
    pub fail_lists: Option<FsError>,
    /// Injected existence-query failure; `None` means every query succeeds.
    pub fail_exists: Option<FsError>,
    /// Raw outbound frames per connection, concatenated in send order and not
    /// taken yet.
    sent: BTreeMap<ConnectionId, Vec<u8>>,
    /// Everything ever sent, per connection, for byte-level comparisons.
    sent_total: BTreeMap<ConnectionId, Vec<u8>>,
}

impl FakeHost {
    /// A platform with no file and no request.
    pub fn new() -> FakeHost {
        FakeHost::default()
    }

    /// Makes `path` readable with the given contents.
    pub fn insert_file(&mut self, path: &str, bytes: &[u8]) {
        self.files.insert(path.into(), bytes.to_vec());
    }

    /// Contents of one readable file.
    pub fn file(&self, path: &str) -> Option<&[u8]> {
        self.files.get(path).map(Vec::as_slice)
    }

    /// Removes one file from the platform.
    pub fn remove_file(&mut self, path: &str) {
        self.files.remove(path);
    }

    /// Takes everything main sent to one connection since the last call.
    pub fn take_sent(&mut self, connection: ConnectionId) -> Vec<u8> {
        self.sent.remove(&connection).unwrap_or_default()
    }

    /// The complete outbound stream of one connection, never taken.
    pub fn sent_total(&self, connection: ConnectionId) -> &[u8] {
        self.sent_total
            .get(&connection)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Takes the outbound stream of every connection since the last call.
    pub fn take_all_sent(&mut self) -> BTreeMap<ConnectionId, Vec<u8>> {
        std::mem::take(&mut self.sent)
    }

    /// Builds the completion events of every queued read, write, listing and
    /// existence query.
    ///
    /// A read succeeds with the current contents of [`FakeHost::files`] or fails
    /// with [`FsError::NotFound`]. A write succeeds and installs its bytes, or
    /// fails with [`FakeHost::fail_writes`]. A listing returns the direct file
    /// names under the directory (or fails with [`FakeHost::fail_lists`]); an
    /// existence query reports whether the file is present (or fails with
    /// [`FakeHost::fail_exists`]). Completions are produced in request order;
    /// one batch of events therefore carries a deterministic sequence.
    pub fn complete_pending(&mut self) -> (Vec<HostEvent>, Vec<FsEvent>) {
        let mut fs_events = Vec::new();
        let fail_writes = self.fail_writes.clone();
        for (request, path) in self.pending_reads.drain(..) {
            let result = match self.files.get(path.as_ref()) {
                Some(bytes) => Ok(bytes.clone().into_boxed_slice()),
                None => Err(FsError::NotFound),
            };
            fs_events.push(FsEvent::Read { request, result });
        }
        for (request, path, bytes) in self.pending_writes.drain(..) {
            let result = match &fail_writes {
                Some(error) => Err(error.clone()),
                None => {
                    self.files.insert(path, bytes);
                    Ok(())
                }
            };
            fs_events.push(FsEvent::Written { request, result });
        }
        let fail_lists = self.fail_lists.clone();
        for (request, path) in self.pending_lists.drain(..) {
            let result = match &fail_lists {
                Some(error) => Err(error.clone()),
                None => {
                    let prefix = format!("{path}/");
                    let names: Vec<Box<str>> = self
                        .files
                        .keys()
                        .filter_map(|file| {
                            let rest = file.strip_prefix(&prefix)?;
                            if rest.is_empty() || rest.contains('/') {
                                None
                            } else {
                                Some(Box::from(rest))
                            }
                        })
                        .collect();
                    Ok(names)
                }
            };
            fs_events.push(FsEvent::Listed { request, result });
        }
        let fail_exists = self.fail_exists.clone();
        for (request, path) in self.pending_exists.drain(..) {
            let result = match &fail_exists {
                Some(error) => Err(error.clone()),
                None => Ok(self.files.contains_key(path.as_ref())),
            };
            fs_events.push(FsEvent::Exists { request, result });
        }
        (Vec::new(), fs_events)
    }
}

impl Host for FakeHost {
    /// Appends the frame to the connection's outbound stream.
    fn send(&mut self, connection: ConnectionId, frame: &[u8]) {
        self.sent
            .entry(connection)
            .or_default()
            .extend_from_slice(frame);
        self.sent_total
            .entry(connection)
            .or_default()
            .extend_from_slice(frame);
    }

    /// Records the close request; main never waits for a matching
    /// `Disconnected` event.
    fn close_connection(&mut self, connection: ConnectionId) {
        self.closed.push(connection);
    }
}

impl FsApi for FakeHost {
    /// Records the read request.
    fn read_file(&mut self, request: FileRequestId, path: &str) {
        self.pending_reads.push((request, path.into()));
    }

    /// Records the write request and the bytes main handed over.
    fn write_file(&mut self, request: FileRequestId, path: &str, bytes: &[u8]) {
        self.pending_writes
            .push((request, path.into(), bytes.to_vec()));
    }

    /// Records the directory listing request.
    fn list_files(&mut self, request: FileRequestId, path: &str) {
        self.pending_lists.push((request, path.into()));
    }

    /// Records the existence query.
    fn file_exists(&mut self, request: FileRequestId, path: &str) {
        self.pending_exists.push((request, path.into()));
    }
}
