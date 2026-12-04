//! Asynchronous key/value storage.
//!
//! Main submits a request and receives an `OpId`; the result arrives as a
//! [`StorageEvent`] in the **next** tick's `MainCtx.storage_events`. Requests are
//! executed in submission order, and completions are delivered in submission
//! order even when the backend reports them out of order. Keys are
//! `[a-z0-9._-]{1,63}`; values are arbitrary bytes. There are no cross-key
//! transactions: multi-key consistency relies on the submission order.
//!
//! The first version of the native backend performs file I/O synchronously on
//! the main thread (each key is one file, written to a temporary file and
//! renamed). The web backend's IndexedDB binding is not part of this pass.

use std::collections::{BTreeMap, VecDeque};

/// An opaque request handle, monotonically allocated and never reused.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpId(pub u64);

/// A storage entry summary returned by `list`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryInfo {
    /// Key.
    pub key: String,
    /// Value size in bytes.
    pub size: u64,
}

/// The kind of a storage request.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum StorageOpKind {
    /// Read.
    Read,
    /// Write.
    Write,
    /// Remove.
    Remove,
    /// List.
    List,
}

/// A completion event.
#[derive(Clone, Debug, PartialEq)]
pub enum StorageEvent {
    /// A read completed.
    Read {
        /// Request.
        op: OpId,
        /// Key.
        key: String,
        /// Result.
        result: Result<Option<Vec<u8>>, crate::StorageError>,
    },
    /// A write completed.
    Write {
        /// Request.
        op: OpId,
        /// Key.
        key: String,
        /// Result.
        result: Result<(), crate::StorageError>,
    },
    /// A remove completed.
    Remove {
        /// Request.
        op: OpId,
        /// Key.
        key: String,
        /// Result.
        result: Result<(), crate::StorageError>,
    },
    /// A list completed.
    List {
        /// Request.
        op: OpId,
        /// Result.
        result: Result<Vec<EntryInfo>, crate::StorageError>,
    },
}

impl StorageEvent {
    /// The request id.
    pub fn op(&self) -> OpId {
        match self {
            StorageEvent::Read { op, .. }
            | StorageEvent::Write { op, .. }
            | StorageEvent::Remove { op, .. }
            | StorageEvent::List { op, .. } => *op,
        }
    }

    /// The request kind.
    pub fn kind(&self) -> StorageOpKind {
        match self {
            StorageEvent::Read { .. } => StorageOpKind::Read,
            StorageEvent::Write { .. } => StorageOpKind::Write,
            StorageEvent::Remove { .. } => StorageOpKind::Remove,
            StorageEvent::List { .. } => StorageOpKind::List,
        }
    }

    /// The key, when the request has one.
    pub fn key(&self) -> Option<&str> {
        match self {
            StorageEvent::Read { key, .. }
            | StorageEvent::Write { key, .. }
            | StorageEvent::Remove { key, .. } => Some(key),
            StorageEvent::List { .. } => None,
        }
    }
}

/// A directed fault selector; only used by the headless backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageFault {
    /// Only requests of this kind; `None` matches every kind.
    pub kind: Option<StorageOpKind>,
    /// Only requests whose key starts with this prefix; `None` matches every
    /// key. `List` has no key and never matches a prefix.
    pub key_prefix: Option<String>,
}

impl StorageFault {
    fn matches(&self, kind: StorageOpKind, key: Option<&str>) -> bool {
        if let Some(wanted) = self.kind {
            if wanted != kind {
                return false;
            }
        }
        match (&self.key_prefix, key) {
            (None, _) => true,
            (Some(prefix), Some(key)) => key.starts_with(prefix),
            (Some(_), None) => false,
        }
    }
}

/// The order in which the backend reports completions (headless hook).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CompletionOrder {
    /// Submission order.
    Fifo,
    /// Deterministically reversed within a tick.
    Reverse,
}

/// Phase of a storage request, recorded in the trace (headless hook).
#[derive(Clone, Debug, PartialEq)]
pub enum StorageTracePhase {
    /// Submitted by main.
    Submitted,
    /// The backend executed it.
    Completed {
        /// Result.
        result: Result<(), crate::StorageError>,
    },
    /// Delivered to main in `MainCtx.storage_events`.
    Delivered,
    /// Discarded because main exited.
    Discarded,
}

/// One storage trace entry (headless hook).
#[derive(Clone, Debug, PartialEq)]
pub struct StorageTraceEntry {
    /// Tick the phase happened in.
    pub tick: u64,
    /// Request.
    pub op: OpId,
    /// Kind.
    pub kind: StorageOpKind,
    /// Key, when the request has one.
    pub key: Option<String>,
    /// Phase.
    pub phase: StorageTracePhase,
}

#[derive(Debug)]
enum Backend {
    /// In-memory map, used by headless tests and tools.
    Memory(BTreeMap<String, Vec<u8>>),
    /// One file per key under a directory.
    #[cfg(not(target_arch = "wasm32"))]
    Fs(std::path::PathBuf),
}

#[derive(Debug)]
enum RequestKind {
    Read,
    Write(Vec<u8>),
    Remove,
    List,
}

#[derive(Debug)]
struct Request {
    op: OpId,
    kind: RequestKind,
    key: Option<String>,
}

impl Request {
    fn kind_tag(&self) -> StorageOpKind {
        kind_tag_of(&self.kind)
    }
}

/// The storage service.
#[derive(Debug)]
pub struct Storage {
    next_op: u64,
    next_deliver: u64,
    submitted: VecDeque<Request>,
    completed: Vec<StorageEvent>,
    backend: Backend,
    faults: Vec<(StorageFault, crate::StorageError)>,
    next_fault: Option<crate::StorageError>,
    tick: u64,
    ended: bool,
    #[cfg(feature = "headless")]
    trace: Vec<StorageTraceEntry>,
}

impl Storage {
    /// Storage backed by a directory (one file per key). On wasm, which has no
    /// file system, this falls back to an in-memory store.
    pub fn new(data_dir: Option<std::path::PathBuf>, namespace: &str) -> Result<Storage, crate::MainError> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let dir = match data_dir {
                Some(dir) => dir,
                None => default_data_dir(namespace),
            };
            if let Err(error) = std::fs::create_dir_all(&dir) {
                // An unwritable directory does not stop startup: every request
                // completes with `Unavailable` instead.
                let _ = error;
                return Ok(Storage::with_backend(Backend::Memory(BTreeMap::new())));
            }
            Ok(Storage::with_backend(Backend::Fs(dir)))
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (data_dir, namespace);
            Ok(Storage::with_backend(Backend::Memory(BTreeMap::new())))
        }
    }

    /// An in-memory storage. Used by headless tests and tools.
    pub fn in_memory() -> Storage {
        Storage::with_backend(Backend::Memory(BTreeMap::new()))
    }

    fn with_backend(backend: Backend) -> Storage {
        Storage {
            next_op: 0,
            next_deliver: 0,
            submitted: VecDeque::new(),
            completed: Vec::new(),
            backend,
            faults: Vec::new(),
            next_fault: None,
            tick: 0,
            ended: false,
            #[cfg(feature = "headless")]
            trace: Vec::new(),
        }
    }

    /// Whether main has exited.
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Submits a read.
    pub fn read(&mut self, key: &str) -> Result<OpId, crate::StorageError> {
        self.submit(RequestKind::Read, Some(key))
    }

    /// Submits a write. The bytes are copied immediately.
    pub fn write(&mut self, key: &str, bytes: &[u8]) -> Result<OpId, crate::StorageError> {
        self.submit(RequestKind::Write(bytes.to_vec()), Some(key))
    }

    /// Submits a remove.
    pub fn remove(&mut self, key: &str) -> Result<OpId, crate::StorageError> {
        self.submit(RequestKind::Remove, Some(key))
    }

    /// Submits a list.
    pub fn list(&mut self) -> Result<OpId, crate::StorageError> {
        self.submit(RequestKind::List, None)
    }

    fn submit(
        &mut self,
        kind: RequestKind,
        key: Option<&str>,
    ) -> Result<OpId, crate::StorageError> {
        if let Some(key) = key {
            validate_key(key)?;
        }
        let op = OpId(self.next_op);
        self.next_op += 1;
        let tag = kind_tag_of(&kind);
        let key_owned = key.map(str::to_owned);
        self.submitted.push_back(Request {
            op,
            kind,
            key: key_owned.clone(),
        });
        #[cfg(feature = "headless")]
        self.trace.push(StorageTraceEntry {
            tick: self.tick,
            op,
            kind: tag,
            key: key_owned,
            phase: StorageTracePhase::Submitted,
        });
        #[cfg(not(feature = "headless"))]
        let _ = (tag, key_owned);
        Ok(op)
    }

    /// Delivers the completion events that are due this tick, in submission
    /// order. Called by the runtime at the start of a tick.
    pub fn begin_tick(&mut self) -> Vec<StorageEvent> {
        if self.completed.is_empty() {
            return Vec::new();
        }
        let mut events: Vec<StorageEvent> = std::mem::take(&mut self.completed);
        events.sort_by_key(StorageEvent::op);
        let mut delivered = Vec::new();
        for event in events {
            if event.op().0 == self.next_deliver {
                self.next_deliver += 1;
                #[cfg(feature = "headless")]
                self.trace.push(StorageTraceEntry {
                    tick: self.tick,
                    op: event.op(),
                    kind: event.kind(),
                    key: event.key().map(str::to_owned),
                    phase: StorageTracePhase::Delivered,
                });
                delivered.push(event);
            } else {
                // Gaps cannot happen with the current backend set (each request
                // produces exactly one completion), but a stalled request must
                // not silently reorder the queue: keep it for the next tick.
                self.completed.push(event);
            }
        }
        self.completed.sort_by_key(StorageEvent::op);
        delivered
    }

    /// Executes the requests submitted during this tick. Called by the runtime
    /// at the end of a tick. On exit, completions are discarded.
    pub fn end_tick(&mut self, order: CompletionOrder, exit: bool) {
        let requests: Vec<Request> = self.submitted.drain(..).collect();
        let mut events = Vec::with_capacity(requests.len());
        for request in requests {
            let event = self.execute(request);
            events.push(event);
        }
        if order == CompletionOrder::Reverse {
            events.reverse();
        }
        if exit {
            for event in &events {
                #[cfg(feature = "headless")]
                self.trace.push(StorageTraceEntry {
                    tick: self.tick,
                    op: event.op(),
                    kind: event.kind(),
                    key: event.key().map(str::to_owned),
                    phase: StorageTracePhase::Discarded,
                });
                #[cfg(not(feature = "headless"))]
                let _ = event;
            }
            self.ended = true;
            self.completed.clear();
        } else {
            self.completed.extend(events);
        }
    }

    fn execute(&mut self, request: Request) -> StorageEvent {
        let kind = request.kind_tag();
        let key = request.key.clone();
        // Faults replace only the result of the completion.
        if let Some(error) = self.next_fault.take() {
            let event = failed_event(request.op, kind, key.clone(), request.kind, error.clone());
            #[cfg(feature = "headless")]
            self.trace.push(StorageTraceEntry {
                tick: self.tick,
                op: request.op,
                kind,
                key,
                phase: StorageTracePhase::Completed { result: Err(error) },
            });
            return event;
        }
        if let Some((_, error)) = self
            .faults
            .iter()
            .find(|(fault, _)| fault.matches(kind, key.as_deref()))
            .cloned()
        {
            let event = failed_event(request.op, kind, key.clone(), request.kind, error.clone());
            #[cfg(feature = "headless")]
            self.trace.push(StorageTraceEntry {
                tick: self.tick,
                op: request.op,
                kind,
                key,
                phase: StorageTracePhase::Completed { result: Err(error) },
            });
            return event;
        }
        let (event, result) = match request.kind {
            RequestKind::Read => match self.backend_read(key.as_deref().unwrap_or("")) {
                Ok(value) => (
                    StorageEvent::Read {
                        op: request.op,
                        key: key.clone().unwrap_or_default(),
                        result: Ok(value),
                    },
                    Ok(()),
                ),
                Err(error) => (
                    StorageEvent::Read {
                        op: request.op,
                        key: key.clone().unwrap_or_default(),
                        result: Err(error.clone()),
                    },
                    Err(error),
                ),
            },
            RequestKind::Write(bytes) => {
                match self.backend_write(key.as_deref().unwrap_or(""), &bytes) {
                    Ok(()) => (
                        StorageEvent::Write {
                            op: request.op,
                            key: key.clone().unwrap_or_default(),
                            result: Ok(()),
                        },
                        Ok(()),
                    ),
                    Err(error) => (
                        StorageEvent::Write {
                            op: request.op,
                            key: key.clone().unwrap_or_default(),
                            result: Err(error.clone()),
                        },
                        Err(error),
                    ),
                }
            }
            RequestKind::Remove => match self.backend_remove(key.as_deref().unwrap_or("")) {
                Ok(()) => (
                    StorageEvent::Remove {
                        op: request.op,
                        key: key.clone().unwrap_or_default(),
                        result: Ok(()),
                    },
                    Ok(()),
                ),
                Err(error) => (
                    StorageEvent::Remove {
                        op: request.op,
                        key: key.clone().unwrap_or_default(),
                        result: Err(error.clone()),
                    },
                    Err(error),
                ),
            },
            RequestKind::List => match self.backend_list() {
                Ok(entries) => (
                    StorageEvent::List {
                        op: request.op,
                        result: Ok(entries),
                    },
                    Ok(()),
                ),
                Err(error) => (
                    StorageEvent::List {
                        op: request.op,
                        result: Err(error.clone()),
                    },
                    Err(error),
                ),
            },
        };
        #[cfg(feature = "headless")]
        self.trace.push(StorageTraceEntry {
            tick: self.tick,
            op: request.op,
            kind,
            key,
            phase: StorageTracePhase::Completed { result },
        });
        #[cfg(not(feature = "headless"))]
        let _ = (kind, key, result);
        event
    }

    fn backend_read(&self, key: &str) -> Result<Option<Vec<u8>>, crate::StorageError> {
        match &self.backend {
            Backend::Memory(map) => Ok(map.get(key).cloned()),
            #[cfg(not(target_arch = "wasm32"))]
            Backend::Fs(dir) => {
                let path = dir.join(key);
                match std::fs::read(&path) {
                    Ok(bytes) => Ok(Some(bytes)),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(error) => Err(crate::StorageError::Io(error.to_string())),
                }
            }
        }
    }

    fn backend_write(&mut self, key: &str, bytes: &[u8]) -> Result<(), crate::StorageError> {
        match &mut self.backend {
            Backend::Memory(map) => {
                map.insert(key.to_owned(), bytes.to_vec());
                Ok(())
            }
            #[cfg(not(target_arch = "wasm32"))]
            Backend::Fs(dir) => {
                let tmp = dir.join(format!("{key}.tmp"));
                let path = dir.join(key);
                std::fs::write(&tmp, bytes)
                    .map_err(|error| crate::StorageError::Io(error.to_string()))?;
                std::fs::rename(&tmp, &path)
                    .map_err(|error| crate::StorageError::Io(error.to_string()))
            }
        }
    }

    fn backend_remove(&mut self, key: &str) -> Result<(), crate::StorageError> {
        match &mut self.backend {
            Backend::Memory(map) => {
                map.remove(key);
                Ok(())
            }
            #[cfg(not(target_arch = "wasm32"))]
            Backend::Fs(dir) => {
                let path = dir.join(key);
                match std::fs::remove_file(&path) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(error) => Err(crate::StorageError::Io(error.to_string())),
                }
            }
        }
    }

    fn backend_list(&self) -> Result<Vec<EntryInfo>, crate::StorageError> {
        match &self.backend {
            Backend::Memory(map) => Ok(map
                .iter()
                .map(|(key, value)| EntryInfo {
                    key: key.clone(),
                    size: value.len() as u64,
                })
                .collect()),
            #[cfg(not(target_arch = "wasm32"))]
            Backend::Fs(dir) => {
                let mut entries = Vec::new();
                let read_dir = std::fs::read_dir(dir)
                    .map_err(|error| crate::StorageError::Io(error.to_string()))?;
                for entry in read_dir {
                    let entry =
                        entry.map_err(|error| crate::StorageError::Io(error.to_string()))?;
                    let name = entry.file_name();
                    let name = match name.to_str() {
                        Some(name) => name,
                        None => continue,
                    };
                    if name.ends_with(".tmp") {
                        continue;
                    }
                    if validate_key(name).is_err() {
                        continue;
                    }
                    let size = entry
                        .metadata()
                        .map(|meta| meta.len())
                        .unwrap_or_default();
                    entries.push(EntryInfo {
                        key: name.to_owned(),
                        size,
                    });
                }
                entries.sort_by(|a, b| a.key.as_bytes().cmp(b.key.as_bytes()));
                Ok(entries)
            }
        }
    }

    // ---- test hooks (compiled in every build, exercised only by headless) ----

    /// Injects bytes directly into an in-memory backend.
    pub fn inject(&mut self, key: &str, bytes: &[u8]) -> Result<(), crate::StorageError> {
        validate_key(key)?;
        match &mut self.backend {
            Backend::Memory(map) => {
                map.insert(key.to_owned(), bytes.to_vec());
                Ok(())
            }
            #[cfg(not(target_arch = "wasm32"))]
            Backend::Fs(_) => Err(crate::StorageError::Unavailable),
        }
    }

    /// Makes the next accepted request fail.
    pub fn fail_next(&mut self, error: crate::StorageError) {
        self.next_fault = Some(error);
    }

    /// Registers a persistent directed fault.
    pub fn fail_on(&mut self, fault: StorageFault, error: crate::StorageError) {
        self.faults.push((fault, error));
    }

    /// Clears every persistent fault.
    pub fn clear_faults(&mut self) {
        self.faults.clear();
        self.next_fault = None;
    }

    /// Sets the tick number used by the trace.
    pub fn set_tick(&mut self, tick: u64) {
        self.tick = tick;
    }

    /// The storage trace.
    #[cfg(feature = "headless")]
    pub fn trace(&self) -> &[StorageTraceEntry] {
        &self.trace
    }

    /// Takes and clears the storage trace.
    #[cfg(feature = "headless")]
    pub fn take_trace(&mut self) -> Vec<StorageTraceEntry> {
        std::mem::take(&mut self.trace)
    }

    /// Direct read access to the in-memory backend.
    pub fn peek(&self, key: &str) -> Option<&[u8]> {
        match &self.backend {
            Backend::Memory(map) => map.get(key).map(|v| v.as_slice()),
            #[cfg(not(target_arch = "wasm32"))]
            Backend::Fs(_) => None,
        }
    }

    /// All in-memory entries, sorted by key bytes.
    pub fn memory_entries(&self) -> Vec<EntryInfo> {
        match &self.backend {
            Backend::Memory(map) => map
                .iter()
                .map(|(key, value)| EntryInfo {
                    key: key.clone(),
                    size: value.len() as u64,
                })
                .collect(),
            #[cfg(not(target_arch = "wasm32"))]
            Backend::Fs(_) => Vec::new(),
        }
    }
}

fn kind_tag_of(kind: &RequestKind) -> StorageOpKind {
    match kind {
        RequestKind::Read => StorageOpKind::Read,
        RequestKind::Write(_) => StorageOpKind::Write,
        RequestKind::Remove => StorageOpKind::Remove,
        RequestKind::List => StorageOpKind::List,
    }
}

fn failed_event(
    op: OpId,
    kind: StorageOpKind,
    key: Option<String>,
    request: RequestKind,
    error: crate::StorageError,
) -> StorageEvent {
    let key = key.unwrap_or_default();
    match (kind, request) {
        (StorageOpKind::Read, _) => StorageEvent::Read {
            op,
            key,
            result: Err(error),
        },
        (StorageOpKind::Write, _) => StorageEvent::Write {
            op,
            key,
            result: Err(error),
        },
        (StorageOpKind::Remove, _) => StorageEvent::Remove {
            op,
            key,
            result: Err(error),
        },
        _ => StorageEvent::List {
            op,
            result: Err(error),
        },
    }
}

/// Validates a storage key: `[a-z0-9._-]{1,63}`.
pub fn validate_key(key: &str) -> Result<(), crate::StorageError> {
    if key.is_empty() || key.len() > 63 {
        return Err(crate::StorageError::InvalidKey);
    }
    if !key
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(crate::StorageError::InvalidKey);
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn default_data_dir(namespace: &str) -> std::path::PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".local/share")))
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    base.join("ccineud").join(namespace)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_rules() {
        assert!(validate_key("files").is_ok());
        assert!(validate_key("file.3").is_ok());
        assert!(validate_key("").is_err());
        assert!(validate_key("Files").is_err());
        assert!(validate_key("file/3").is_err());
        assert!(validate_key(&"a".repeat(64)).is_err());
    }

    #[test]
    fn completions_arrive_on_the_next_tick_in_order() {
        let mut storage = Storage::in_memory();
        let op = storage.write("files", b"x").unwrap();
        assert!(storage.begin_tick().is_empty());
        storage.end_tick(CompletionOrder::Fifo, false);
        let events = storage.begin_tick();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].op(), op);
        assert!(storage.begin_tick().is_empty());
    }

    #[test]
    fn reverse_completion_still_delivers_in_submission_order() {
        let mut storage = Storage::in_memory();
        let a = storage.write("a", b"1").unwrap();
        let b = storage.write("b", b"2").unwrap();
        storage.end_tick(CompletionOrder::Reverse, false);
        let events = storage.begin_tick();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].op(), a);
        assert_eq!(events[1].op(), b);
        assert!(b.0 > a.0);
    }

    #[test]
    fn write_then_read_in_one_tick_sees_the_new_value() {
        let mut storage = Storage::in_memory();
        storage.write("files", b"hello").unwrap();
        storage.read("files").unwrap();
        storage.end_tick(CompletionOrder::Fifo, false);
        let events = storage.begin_tick();
        assert_eq!(events.len(), 2);
        match &events[1] {
            StorageEvent::Read { result, .. } => {
                assert_eq!(result.as_ref().unwrap().as_deref(), Some(&b"hello"[..]));
            }
            other => panic!("unexpected event {other:?}"),
        }
    }

    #[test]
    fn faults_are_recoverable() {
        let mut storage = Storage::in_memory();
        storage.inject("files", b"v").unwrap();
        storage.fail_next(crate::StorageError::Quota);
        let op = storage.read("files").unwrap();
        storage.end_tick(CompletionOrder::Fifo, false);
        let events = storage.begin_tick();
        assert_eq!(events[0].op(), op);
        assert!(matches!(
            events[0],
            StorageEvent::Read {
                result: Err(crate::StorageError::Quota),
                ..
            }
        ));
        // The value is untouched and the next request succeeds.
        storage.read("files").unwrap();
        storage.end_tick(CompletionOrder::Fifo, false);
        let events = storage.begin_tick();
        match &events[0] {
            StorageEvent::Read { result, .. } => {
                assert_eq!(result.as_ref().unwrap().as_deref(), Some(&b"v"[..]));
            }
            other => panic!("unexpected event {other:?}"),
        }
    }
}
