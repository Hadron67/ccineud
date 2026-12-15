//! The worker state machine behind the `ccineud-server` exports.
//!
//! The worker owns one [`Game`] running in the second wasm instance. Events
//! produced by the page or the worker's file system are buffered here and handed
//! to [`Game::main_loop`] together with the current clock reading. The platform
//! host implements both `Host` and `FsApi`: protocol frames leave through
//! `post_stream`, connection closes through `close_connection`, and file
//! requests through the read/write/list/exists imports.

use std::sync::{Mutex, OnceLock};

use ccineud_common::fs::{FileRequestId, FsApi, FsError, FsEvent};
use ccineud_main::content::PackProvider;
use ccineud_main::game::Game;
use ccineud_main::host::{ConnectionId, Host, HostEvent};
use ccineud_main::settings::Settings;

mod imports;

/// The call succeeded.
pub const OK: u32 = 0;
/// The server has not been started.
pub const NOT_STARTED: u32 = 1;
/// At least one argument is invalid.
pub const INVALID: u32 = 2;
/// The built-in content failed to load during startup.
pub const START_FAILED: u32 = 3;

/// Platform host of the worker: outbound protocol frames and file requests.
struct WasmHost;

impl Host for WasmHost {
    fn send(&mut self, connection: ConnectionId, frame: &[u8]) {
        imports::post_stream(connection.0, frame);
    }

    fn close_connection(&mut self, connection: ConnectionId) {
        imports::close_connection(connection.0);
    }
}

impl FsApi for WasmHost {
    fn read_file(&mut self, request: FileRequestId, path: &str) {
        imports::read_file(request.0, path);
    }

    fn write_file(&mut self, request: FileRequestId, path: &str, bytes: &[u8]) {
        imports::write_file(request.0, path, bytes);
    }

    fn list_files(&mut self, request: FileRequestId, path: &str) {
        imports::list_files(request.0, path);
    }

    fn file_exists(&mut self, request: FileRequestId, path: &str) {
        imports::file_exists(request.0, path);
    }
}

/// Everything one worker instance owns.
struct Server {
    game: Game<PackProvider>,
    host: WasmHost,
    /// Host events queued by `connect`/`disconnect`/`input_message` and consumed
    /// by the next tick.
    pending: Vec<HostEvent>,
    /// File-system completions delivered by the worker and consumed by the next
    /// tick.
    pending_fs: Vec<FsEvent>,
    /// Shared buffer between `input_reserve` and an input message or file
    /// completion.
    scratch: Vec<u8>,
}

static SERVER: OnceLock<Mutex<Option<Server>>> = OnceLock::new();

/// Staging buffer for the behavior-pack archive supplied by the worker.
static CONTENT_STAGING: OnceLock<Mutex<Vec<u8>>> = OnceLock::new();

/// Reserves the content staging buffer and returns its wasm memory pointer.
pub fn content_reserve(len: u32) -> u32 {
    let slot = CONTENT_STAGING.get_or_init(|| Mutex::new(Vec::new()));
    let mut guard = match slot.lock() {
        Ok(guard) => guard,
        Err(_) => return 0,
    };
    let len = len as usize;
    guard.clear();
    guard.resize(len, 0);
    if len == 0 {
        return 0;
    }
    guard.as_mut_ptr() as usize as u32
}

fn staged_content() -> Option<Box<[u8]>> {
    let slot = CONTENT_STAGING.get_or_init(|| Mutex::new(Vec::new()));
    let guard = slot.lock().ok()?;
    if guard.is_empty() {
        return None;
    }
    Some(guard.clone().into_boxed_slice())
}

/// Runs `f` on the live server, if there is one and the lock is healthy.
fn with_server<R>(f: impl FnOnce(&mut Server) -> R) -> Option<R> {
    let slot = SERVER.get_or_init(|| Mutex::new(None));
    let mut guard = slot.lock().ok()?;
    guard.as_mut().map(f)
}

/// Maps the status code of a file completion to the file-system error.
fn status_error(status: u32) -> Option<FsError> {
    match status {
        0 => None,
        1 => Some(FsError::NotFound),
        2 => Some(FsError::Io(Box::from("platform I/O error"))),
        3 => Some(FsError::TooLarge { limit: 0 }),
        4 => Some(FsError::Cancelled),
        _ => Some(FsError::Io(Box::from("unknown file status"))),
    }
}

/// Parses a NUL-separated UTF-8 file list.
fn parse_names(bytes: &[u8]) -> Result<Vec<Box<str>>, FsError> {
    let mut names = Vec::new();
    for part in bytes.split(|byte| *byte == 0) {
        if part.is_empty() {
            continue;
        }
        let name = core::str::from_utf8(part)
            .map_err(|_| FsError::Io(Box::from("invalid UTF-8 in file list")))?;
        names.push(Box::from(name));
    }
    Ok(names)
}

/// Builds the game from the built-in content pack.
pub fn start() -> u32 {
    let Some(bytes) = staged_content() else {
        return START_FAILED;
    };
    let game = match Game::new(PackProvider::single(bytes), Settings::default()) {
        Ok(game) => game,
        Err(_) => return START_FAILED,
    };
    let server = Server {
        game,
        host: WasmHost,
        pending: Vec::new(),
        pending_fs: Vec::new(),
        scratch: Vec::new(),
    };
    let slot = SERVER.get_or_init(|| Mutex::new(None));
    let mut guard = match slot.lock() {
        Ok(guard) => guard,
        Err(_) => return INVALID,
    };
    *guard = Some(server);
    OK
}

/// Feeds the events buffered for the next tick together with the current time.
pub fn tick(now_millis: f64) -> u32 {
    if !now_millis.is_finite() || now_millis < 0.0 {
        return INVALID;
    }
    with_server(|server| {
        let mut events = core::mem::take(&mut server.pending);
        let fs_events = core::mem::take(&mut server.pending_fs);
        events.push(HostEvent::Clock {
            now_millis: now_millis as u64,
        });
        server.game.main_loop(&mut server.host, events, fs_events);
        OK
    })
    .unwrap_or(NOT_STARTED)
}

/// Reports that one connection opened.
pub fn connect(connection: u32) -> u32 {
    with_server(|server| {
        server.pending.push(HostEvent::Connected {
            connection: ConnectionId(connection),
        });
        OK
    })
    .unwrap_or(NOT_STARTED)
}

/// Reports that one connection closed.
pub fn disconnect(connection: u32) -> u32 {
    with_server(|server| {
        server.pending.push(HostEvent::Disconnected {
            connection: ConnectionId(connection),
        });
        OK
    })
    .unwrap_or(NOT_STARTED)
}

/// Resizes the shared input buffer and returns its wasm memory pointer.
pub fn input_reserve(len: u32) -> u32 {
    with_server(|server| {
        let len = len as usize;
        server.scratch.clear();
        server.scratch.resize(len, 0);
        let ptr = server.scratch.as_mut_ptr();
        if len > 0 && ptr.is_null() {
            return 0;
        }
        ptr as usize as u32
    })
    .unwrap_or(0)
}

/// Turns the first `len` bytes of the shared buffer into a message event.
pub fn input_message(connection: u32, len: u32) -> u32 {
    with_server(|server| {
        let len = len as usize;
        if len > server.scratch.len() {
            return INVALID;
        }
        let frame = server.scratch[..len].to_vec().into_boxed_slice();
        server.pending.push(HostEvent::Message {
            connection: ConnectionId(connection),
            frame,
        });
        OK
    })
    .unwrap_or(NOT_STARTED)
}

/// Completes one file read.
pub fn file_read(request: u64, status: u32, len: u32) -> u32 {
    with_server(|server| {
        let result = match status_error(status) {
            None => {
                let len = len as usize;
                if len > server.scratch.len() {
                    return INVALID;
                }
                Ok(server.scratch[..len].to_vec().into_boxed_slice())
            }
            Some(error) => Err(error),
        };
        server.pending_fs.push(FsEvent::Read {
            request: FileRequestId(request),
            result,
        });
        OK
    })
    .unwrap_or(NOT_STARTED)
}

/// Completes one file write.
pub fn file_written(request: u64, status: u32) -> u32 {
    with_server(|server| {
        let result = match status_error(status) {
            None => Ok(()),
            Some(error) => Err(error),
        };
        server.pending_fs.push(FsEvent::Written {
            request: FileRequestId(request),
            result,
        });
        OK
    })
    .unwrap_or(NOT_STARTED)
}

/// Completes one directory listing; the buffer holds NUL-separated UTF-8 names.
pub fn files_listed(request: u64, status: u32, len: u32) -> u32 {
    with_server(|server| {
        let result = match status_error(status) {
            None => {
                let len = len as usize;
                if len > server.scratch.len() {
                    return INVALID;
                }
                parse_names(&server.scratch[..len])
            }
            Some(error) => Err(error),
        };
        server.pending_fs.push(FsEvent::Listed {
            request: FileRequestId(request),
            result,
        });
        OK
    })
    .unwrap_or(NOT_STARTED)
}

/// Completes one file existence query.
pub fn file_exists(request: u64, status: u32, exists: u32) -> u32 {
    with_server(|server| {
        let result = match status_error(status) {
            None => Ok(exists != 0),
            Some(error) => Err(error),
        };
        server.pending_fs.push(FsEvent::Exists {
            request: FileRequestId(request),
            result,
        });
        OK
    })
    .unwrap_or(NOT_STARTED)
}
