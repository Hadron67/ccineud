//! `ccineud-main`: the authoritative game backend.
//!
//! Main owns the world, the documents and their files, editing, terrain windows,
//! simulation and diagnostics; it does not render, read input or play sound. It
//! talks to render only through the messages of `ccineud-common`, and to the
//! platform only through [`host::Host`].
//!
//! The composition root is [`game::Game`]; its [`game::Game::main_loop`] is the
//! only entry point. The modules form these layers:
//!
//! * [`host`] — the platform seam (connections, files, chunk storage, clock);
//! * [`server`] — the session table, handshake, per-client views and outbox;
//! * [`world`] — the authoritative workspace, document runtime and world-to-core
//!   bindings;
//! * [`assemble`] — expansion of world objects into the core netlist;
//! * [`edit`] — validation and application of client proposals;
//! * [`document`] — document lifecycle, asynchronous files and the save format;
//! * [`terrain`] — ticket aggregation, chunk storage requests and streaming;
//! * [`sim`] — per-document simulation control, stepping and frames;
//! * [`sync`] — workspace mirroring, delta broadcast and resend;
//! * [`game`] — the composition root and the fixed phase order of one tick.
//!
//! The crate is platform independent and deterministic: it never reads the
//! clock, the file system or a thread directly, and the same initial state plus
//! the same event sequence produces the same output.

pub mod assemble;
pub mod document;
pub mod edit;
pub mod game;
pub mod host;
pub mod connection;
pub mod sim;
pub mod sync;
pub mod terrain;
pub mod world;
