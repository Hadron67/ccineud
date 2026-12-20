//! `ccineud-main`: the authoritative game backend.
//!
//! Main owns the world, the documents and their files, editing, simulation and
//! diagnostics; it does not render, read input or play sound. It talks to render
//! only through the messages of `ccineud-common`, and to the platform only
//! through [`host::Host`].
//!
//! The composition root is [`game::Game`]; its [`game::Game::main_loop`] is the
//! only entry point. A loop iteration is not a tick: `main_loop` buffers the
//! host events and advances a tick only when a clock notification makes the next
//! one due at the target rate. [`game::Game::tick`] then calls the members in the
//! fixed order
//!
//! ```text
//! clock → workspace → connections
//! ```
//!
//! and then publishes the file requests the members queued during the tick. Each
//! member has one `tick`; no member calls another member's `tick`. See [`game`]
//! for the delays this order and the buffering imply.
//!
//! The modules are:
//!
//! * [`host`] — the platform seam (connections, files, clock) and the per-tick
//!   file request queue and id allocator;
//! * [`clock`] — the loop clock and target logic rate,
//!   [`clock::TickRateManager`], and the [`clock::TickInfo`] every member reads;
//! * [`connection`] — the session table keyed by connection id, handshake,
//!   intents and the single outbox sending point;
//! * [`content`] — the loaded behavior-pack registry and the provider seam;
//! * [`settings`] — main-only settings shared by documents;
//! * [`document`] — the authoritative workspace, its per-document runtime and the
//!   in-flight document file requests;
//! * [`world`] — the compiled circuit and the world-to-core bindings;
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
pub mod game;
pub mod host;
pub mod settings;
pub mod world;

#[cfg(test)]
pub(crate) mod test_support;
