//! Developer tasks of the ccineud repository.
//!
//! Two commands exist:
//!
//! - `cargo xtask build` compiles the two `ccineud-wasm` binaries for
//!   `wasm32-unknown-unknown` in release mode and copies them into `web/pkg/`;
//!   each feature has its own target directory so the `cdylib`/`staticlib`
//!   outputs of shared crates from the other feature never overwrite its
//!   cached artifacts;
//! - `cargo xtask serve` does the same build and then serves `web/` over HTTP
//!   at `http://127.0.0.1:8099/` (override with `--port`).
//!
//! The server is a deliberately small static file server: it answers `GET` and
//! `HEAD`, refuses paths outside `web/` after resolving them, and knows the
//! handful of content types the page uses. It is a development entry point, not
//! a general-purpose HTTP server.

use std::env;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;

/// Repository root, derived from this crate's location.
const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// Default TCP port of the development server.
const DEFAULT_PORT: u16 = 8099;

/// Repository root with `.` and `..` resolved.
fn root() -> PathBuf {
    Path::new(ROOT)
        .canonicalize()
        .expect("the repository root must resolve")
}

/// The directory the development server exposes.
fn web_directory() -> PathBuf {
    root().join("web")
}

/// The directory the wasm binaries are copied into.
fn package_directory() -> PathBuf {
    web_directory().join("pkg")
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => {}
        Err(message) => {
            eprintln!("xtask: {message}");
            std::process::exit(1);
        }
    }
}

fn run(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("build") if args.len() == 1 => build(),
        Some("serve") => {
            let port = parse_port(&args[1..])?;
            build()?;
            serve(port)
        }
        Some("help") | Some("--help") | Some("-h") | None => {
            print_usage();
            Ok(())
        }
        Some(other) => {
            print_usage();
            Err(format!("unknown command `{other}`"))
        }
    }
}

fn print_usage() {
    println!(
        "usage: cargo xtask <command>\n\
         \n\
         commands:\n\
         \x20 build          build both wasm binaries into web/pkg\n\
         \x20 serve          build, then serve web/ on http://127.0.0.1:{DEFAULT_PORT}/\n\
         \x20 help           print this text\n\
         \n\
         serve options:\n\
         \x20 --port <PORT>  TCP port (default {DEFAULT_PORT})"
    );
}

/// Parses the options of `serve`.
fn parse_port(args: &[String]) -> Result<u16, String> {
    let mut port = DEFAULT_PORT;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--port" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "`--port` needs a value".to_owned())?;
                port = value
                    .parse()
                    .map_err(|_| format!("`{value}` is not a TCP port"))?;
            }
            other => return Err(format!("unknown option `{other}`")),
        }
    }
    Ok(port)
}

/// Reads every file below `root` as a sorted archive member.
fn collect_entries(
    root: &Path,
    current: &Path,
    entries: &mut Vec<(String, Vec<u8>)>,
) -> Result<(), String> {
    let mut children: Vec<PathBuf> = fs::read_dir(root.join(current))
        .map_err(|error| format!("cannot read {}: {error}", root.join(current).display()))?
        .map(|entry| {
            entry
                .map(|entry| entry.path())
                .map_err(|error| format!("cannot read directory entry: {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    children.sort();
    for path in children {
        let relative = path
            .strip_prefix(root)
            .map_err(|_| "content entry is outside its root".to_owned())?
            .to_string_lossy()
            .replace('\\', "/");
        if path.is_dir() {
            collect_entries(root, Path::new(&relative), entries)?;
        } else {
            let bytes = fs::read(&path)
                .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
            entries.push((relative, bytes));
        }
    }
    Ok(())
}

/// Packs a content directory into a stored ZIP archive.
fn pack_directory(root: &Path) -> Result<Vec<u8>, String> {
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    collect_entries(root, Path::new(""), &mut entries)?;
    let borrowed: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(name, data)| (name.as_str(), data.as_slice()))
        .collect();
    ccineud_resources::zip::write_stored(&borrowed).map_err(|error| error.to_string())
}

/// Packs, validates and writes the built-in content archives.
fn package_content() -> Result<(), String> {
    let root = root();
    let behavior = pack_directory(&root.join("content/behavior"))?;
    let resource = pack_directory(&root.join("content/resource"))?;
    let mut loader = ccineud_resources::loader::Loader::new(
        &behavior,
        ccineud_resources::zip::Limits {
            max_total_size: ccineud_resources::DEFAULT_TOTAL_SIZE,
            max_member_size: ccineud_resources::DEFAULT_MEMBER_SIZE,
        },
    )
    .map_err(|error| format!("behavior pack: {error}"))?;
    let root_node = loader
        .pack_root()
        .map_err(|error| format!("behavior pack: {error}"))?;
    let mut context = ccineud_common::load::BehaviorContext::new();
    let _file: ccineud_main::content::BehaviorPackFile =
        ccineud_main::content::load_behavior_pack_file(&mut loader, root_node, &mut context)
            .map_err(|error| format!("behavior pack: {error}"))?;
    ccineud_client::resources::load_resource_pack(&resource)
        .map_err(|error| format!("resource pack: {error}"))?;
    fs::create_dir_all(package_directory())
        .map_err(|error| format!("could not create web/pkg: {error}"))?;
    fs::write(package_directory().join("ccineud-behavior.zip"), behavior)
        .map_err(|error| format!("could not write behavior archive: {error}"))?;
    fs::write(package_directory().join("ccineud-resource.zip"), resource)
        .map_err(|error| format!("could not write resource archive: {error}"))?;
    Ok(())
}

/// Compiles the two wasm binaries in separate builds and copies them next to
/// the page.
///
/// The `front` and `server` features are mutually exclusive so the two
/// dependency graphs never merge; in particular the server-only `content`
/// feature of `ccineud-common` never reaches the front-end wasm.
///
/// Crates such as `ccineud-common` declare `cdylib` and `staticlib` outputs,
/// whose file names carry no feature hash. Building both features into one
/// target directory therefore overwrites and recompiles their artifacts on
/// every alternating build, so each feature gets its own target directory.
fn build() -> Result<(), String> {
    package_content()?;
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    for (feature, name) in [
        ("front", "ccineud-front.wasm"),
        ("server", "ccineud-server.wasm"),
    ] {
        let target_directory = root().join("target/xtask").join(feature);
        let status = Command::new(&cargo)
            .current_dir(root())
            .args([
                "build",
                "-p",
                "ccineud-wasm",
                "--no-default-features",
                "--features",
                feature,
                "--target",
                "wasm32-unknown-unknown",
                "--target-dir",
                target_directory
                    .to_str()
                    .ok_or("target directory is not UTF-8")?,
                "--release",
            ])
            .status()
            .map_err(|error| format!("could not run cargo: {error}"))?;
        if !status.success() {
            return Err(format!("cargo build failed for {feature} ({status})"));
        }
        let target = target_directory.join("wasm32-unknown-unknown/release");
        fs::create_dir_all(package_directory())
            .map_err(|error| format!("could not create web/pkg: {error}"))?;
        fs::copy(target.join(name), package_directory().join(name))
            .map_err(|error| format!("could not copy {name}: {error}"))?;
    }
    println!("copied wasm binaries to {}", package_directory().display());
    Ok(())
}

/// Serves `web/` until the process is stopped.
fn serve(port: u16) -> Result<(), String> {
    let root = web_directory()
        .canonicalize()
        .map_err(|error| format!("could not resolve web/: {error}"))?;
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|error| format!("could not listen on port {port}: {error}"))?;
    println!("serving {} at http://127.0.0.1:{port}/", root.display());
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            continue;
        };
        let root = root.clone();
        thread::spawn(move || {
            if let Err(error) = handle(stream, &root) {
                eprintln!("request failed: {error}");
            }
        });
    }
    Ok(())
}

/// Answers one HTTP request.
fn handle(stream: TcpStream, root: &Path) -> io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or("/");

    // The headers are irrelevant to a static server, but the request is only
    // complete once the blank line arrives, so drain them.
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if line.len() > 8192 {
            return respond(
                reader.get_mut(),
                431,
                "text/plain; charset=utf-8",
                b"header too large",
                false,
            );
        }
    }

    let head_only = method == "HEAD";
    if method != "GET" && !head_only {
        return respond(
            reader.get_mut(),
            405,
            "text/plain; charset=utf-8",
            b"method not allowed",
            false,
        );
    }

    let path = match percent_decode(target.split('?').next().unwrap_or("/")) {
        Some(path) => path,
        None => {
            return respond(
                reader.get_mut(),
                400,
                "text/plain; charset=utf-8",
                b"bad request",
                head_only,
            )
        }
    };
    if path.contains('\0') {
        return respond(
            reader.get_mut(),
            400,
            "text/plain; charset=utf-8",
            b"bad request",
            head_only,
        );
    }

    let mut file = root.join(path.trim_start_matches('/'));
    if path.ends_with('/') {
        file.push("index.html");
    }
    let resolved = match file.canonicalize() {
        Ok(resolved) => resolved,
        Err(_) => {
            return respond(
                reader.get_mut(),
                404,
                "text/plain; charset=utf-8",
                b"not found",
                head_only,
            )
        }
    };
    // Canonicalisation resolves `..` and symlinks, so this check is what keeps
    // the server inside the page directory.
    if !resolved.starts_with(root) {
        return respond(
            reader.get_mut(),
            403,
            "text/plain; charset=utf-8",
            b"forbidden",
            head_only,
        );
    }
    let resolved = if resolved.is_dir() {
        resolved.join("index.html")
    } else {
        resolved
    };

    let body = match fs::read(&resolved) {
        Ok(body) => body,
        Err(_) => {
            return respond(
                reader.get_mut(),
                404,
                "text/plain; charset=utf-8",
                b"not found",
                head_only,
            )
        }
    };
    let content_type = content_type(&resolved);
    respond(reader.get_mut(), 200, content_type, &body, head_only)
}

/// Writes one response and closes the connection.
fn respond(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
    head_only: bool,
) -> io::Result<()> {
    let headers = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        reason(status),
        body.len()
    );
    stream.write_all(headers.as_bytes())?;
    if !head_only {
        stream.write_all(body)?;
    }
    stream.flush()
}

/// The reason phrase of the statuses this server emits.
fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        431 => "Request Header Fields Too Large",
        _ => "Internal Server Error",
    }
}

/// Content type of a page file, by extension.
fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|extension| extension.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("json") => "application/json; charset=utf-8",
        Some("png") => "image/png",
        Some("svg") => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

/// Decodes `%XX` escapes; `None` means the escape sequence is malformed.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = hex(*bytes.get(index + 1)?)?;
            let low = hex(*bytes.get(index + 2)?)?;
            decoded.push(high << 4 | low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

/// Value of one hexadecimal digit.
fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
