//! The `env` imports of the worker WebAssembly platform layer.
//!
//! Every import is declared as an `extern "C"` function and wrapped in a safe
//! function. Slices and strings are passed as borrowed pointers and are only
//! valid during the call; the worker copies them before any asynchronous work.

#![allow(unsafe_code)]

#[link(wasm_import_module = "env")]
extern "C" {
    #[link_name = "post_stream"]
    fn post_stream_import(connection: u32, ptr: *const u8, len: u32);
    #[link_name = "close_connection"]
    fn close_connection_import(connection: u32);
    #[link_name = "read_file"]
    fn read_file_import(request: u64, ptr: *const u8, len: u32);
    #[link_name = "write_file"]
    fn write_file_import(
        request: u64,
        path_ptr: *const u8,
        path_len: u32,
        data_ptr: *const u8,
        data_len: u32,
    );
    #[link_name = "list_files"]
    fn list_files_import(request: u64, ptr: *const u8, len: u32);
    #[link_name = "file_exists"]
    fn file_exists_import(request: u64, ptr: *const u8, len: u32);
}

/// Hands one encoded frame stream to the page.
pub fn post_stream(connection: u32, bytes: &[u8]) {
    unsafe { post_stream_import(connection, bytes.as_ptr(), bytes.len() as u32) }
}

/// Tells the page that the server closed the session.
pub fn close_connection(connection: u32) {
    unsafe { close_connection_import(connection) }
}

/// Requests one whole-file read from the worker.
pub fn read_file(request: u64, path: &str) {
    unsafe { read_file_import(request, path.as_ptr(), path.len() as u32) }
}

/// Requests one whole-file write from the worker.
pub fn write_file(request: u64, path: &str, bytes: &[u8]) {
    unsafe {
        write_file_import(
            request,
            path.as_ptr(),
            path.len() as u32,
            bytes.as_ptr(),
            bytes.len() as u32,
        )
    }
}

/// Requests one directory listing from the worker.
pub fn list_files(request: u64, path: &str) {
    unsafe { list_files_import(request, path.as_ptr(), path.len() as u32) }
}

/// Requests one file existence query from the worker.
pub fn file_exists(request: u64, path: &str) {
    unsafe { file_exists_import(request, path.as_ptr(), path.len() as u32) }
}
