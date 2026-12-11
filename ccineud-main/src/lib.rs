//! `ccineud-main`: the authoritative game backend.
//!
//! Main owns the world, the documents and their files, editing, simulation and
//! diagnostics; it does not render, read input or play sound. It talks to render
//! only through the messages of `ccineud-common`, and to the platform only
//! through [`host::Host`].
//!
//! The composition root is [`game::Game`]; its [`game::Game::main_loop`] is the
//! only entry point. One loop iteration advances exactly one tick, and
//! [`game::Game::tick`] only calls the members in the fixed order
//!
//! ```text
//! clock → workspace → file_io → connections
//! ```
//!
//! Each member has one `tick`; no member calls another member's `tick`. See
//! [`game`] for the one-tick delay this order implies.
//!
//! The modules are:
//!
//! * [`host`] — the platform seam (connections, files, clock);
//! * [`clock`] — the loop clock, [`clock::TickRateManager`] and the
//!   [`clock::TickInfo`] every member reads;
//! * [`connection`] — the session table keyed by connection id, handshake,
//!   intents and the single outbox sending point;
//! * [`content`] — loaded content packs and the provider seam;
//! * [`settings`] — main-only settings shared by documents;
//! * [`file_io`] — asynchronous document file requests and their completions;
//! * [`world`] — the authoritative workspace, the per-document runtime and the
//!   world-to-core bindings;
//! * [`game`] — the composition root and the fixed tick order.
//!
//! The crate is platform independent and deterministic: it never reads the
//! clock, the file system or a thread directly, and the same initial state plus
//! the same event sequence produces the same output.

#![forbid(unsafe_code)]

pub mod clock;
pub mod connection;
pub mod content;
pub mod document;
pub mod file_io;
pub mod game;
pub mod host;
pub mod settings;
pub mod world;
