//! `ccineud-main`: the authoritative game backend.
//!
//! Main owns the world, the documents and their files, editing, terrain windows,
//! simulation and diagnostics; it does not render, read input or play sound. It
//! talks to render only through the messages of `ccineud-common`, and to the
//! platform only through [`host::Host`].
//!
//! The composition root is [`game::Game`]; its [`game::Game::main_loop`] is the
//! only entry point. One loop iteration advances exactly one tick, and
//! [`game::Game::tick`] only calls the members in the fixed order
//!
//! ```text
//! clock → content → chunk_io → workspace → file_io → connections
//! ```
//!
//! Each member has one `tick`; no member calls another member's `tick`. See
//! [`game`] for the one-tick delay this order implies.
//!
//! The modules are:
//!
//! * [`host`] — the platform seam (connections, files, chunk storage, clock);
//! * [`clock`] — the loop clock and the [`clock::TickInfo`] every member reads;
//! * [`content`] — the authoritative registry and its reload lifecycle;
//! * [`connection`] — the session table, handshake, per-client play state,
//!   intents and the single outbox sending point;
//! * [`file_io`] — asynchronous document file requests and their completions;
//! * [`chunk_io`] — asynchronous chunk-storage requests and their completions;
//! * [`chunk`] — the authoritative terrain map, tickets and streaming, owned and
//!   ticked by each document;
//! * [`world`] — the authoritative workspace, the per-document runtime and the
//!   world-to-core bindings;
//! * [`sim`] — per-document simulation control, stepping and frames;
//! * [`game`] — the composition root and the fixed tick order.
//!
//! The crate is platform independent and deterministic: it never reads the
//! clock, the file system or a thread directly, and the same initial state plus
//! the same event sequence produces the same output.

pub mod chunk;
pub mod chunk_io;
pub mod clock;
pub mod connection;
pub mod content;
pub mod file_io;
pub mod game;
pub mod host;
pub mod sim;
pub mod world;
