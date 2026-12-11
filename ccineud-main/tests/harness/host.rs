//! Fake platform behind the integration suites.
//!
//! The host is the only seam between main and the outside world: every outbound
//! frame, every closed connection and every file request goes through it, and
//! every completion comes back as a [`HostEvent`]. [`FakeHost`] records the
//! requests instead of performing them, so a test decides when and how they
//! complete; nothing here blocks, spawns a thread or reads the clock.

use std::collections::BTreeMap;

use ccineud_main::host::{ConnectionId, FileRequestId, Host, HostError, HostEvent};

/// In-memory platform used by every suite.
///
/// Requests are recorded, not performed: a test scripts the completions with
/// [`FakeHost::complete_pending`] and feeds them to the next loop iteration.
#[derive(Debug, Default)]
pub struct FakeHost {
    /// Files the platform can serve; a path outside this map fails with
    /// [`HostError::NotFound`].
    pub files: BTreeMap<Box<str>, Vec<u8>>,
    /// Reads queued by main and not completed yet.
    pub pending_reads: Vec<(FileRequestId, Box<str>)>,
    /// Writes queued by main and not completed yet, with the bytes it handed
    /// over.
    pub pending_writes: Vec<(FileRequestId, Box<str>, Vec<u8>)>,
    /// Connections main asked the platform to close, in request order.
    pub closed: Vec<ConnectionId>,
    /// Injected write failure; `None` means every write succeeds.
    pub fail_writes: Option<HostError>,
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

    /// Builds the completion events of every queued read and write.
    ///
    /// A read succeeds with the current contents of [`FakeHost::files`] or fails
    /// with [`HostError::NotFound`]. A write succeeds and installs its bytes, or
    /// fails with [`FakeHost::fail_writes`]. Completions are produced in request
    /// order; one batch of events therefore carries a deterministic sequence.
    pub fn complete_pending(&mut self) -> Vec<HostEvent> {
        let mut events = Vec::new();
        let fail_writes = self.fail_writes.clone();
        for (request, path) in self.pending_reads.drain(..) {
            let result = match self.files.get(path.as_ref()) {
                Some(bytes) => Ok(bytes.clone().into_boxed_slice()),
                None => Err(HostError::NotFound),
            };
            events.push(HostEvent::FileRead { request, result });
        }
        for (request, path, bytes) in self.pending_writes.drain(..) {
            let result = match &fail_writes {
                Some(error) => Err(error.clone()),
                None => {
                    self.files.insert(path, bytes);
                    Ok(())
                }
            };
            events.push(HostEvent::FileWritten { request, result });
        }
        events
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

    /// Records the read request.
    fn read_file(&mut self, request: FileRequestId, path: &str) {
        self.pending_reads.push((request, path.into()));
    }

    /// Records the write request and the bytes main handed over.
    fn write_file(&mut self, request: FileRequestId, path: &str, bytes: &[u8]) {
        self.pending_writes
            .push((request, path.into(), bytes.to_vec()));
    }
}
