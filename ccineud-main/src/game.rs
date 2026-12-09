//! Main-side composition root and the single tick.
//!
//! [`Game`] owns every main-side member: the loop [`Clock`], the content
//! provider, the authoritative [`ServerWorkspace`], the [`ConnectionManager`],
//! the chunk request table [`ChunkIo`] and the file request table [`FileIo`]. The
//! host drives it by calling [`Game::main_loop`] once per iteration with a batch
//! of [`HostEvent`]s, and the loop advances exactly one tick and returns.
//!
//! ## Tick model
//!
//! [`Game::main_loop`] only calls [`Game::tick`]. [`Game::tick`] only calls the
//! `tick` of each member, in this fixed order:
//!
//! ```text
//! clock → chunk_io → workspace → file_io → connections
//! ```
//!
//! There is no event matching, no business logic and no loop in `Game::tick`.
//! Each member has exactly one `tick`; no member `tick` calls another member's
//! `tick`. Cross-member changes go through public interfaces (`send`,
//! `begin_read`, `begin_write`, the intent lists) and still happen inside some
//! member tick.
//!
//! The order fixes a single, documented one-tick delay: members that run later
//! read the state published by earlier members in the same tick, while the
//! earliest members read the previous tick's published state. In particular:
//! * `workspace` sees the chunk completions of this tick and the file outcomes
//!   and connection intents of the previous tick;
//! * `connections` is the last sender, so a message queued by any member during
//!   this tick leaves in this tick, while a view change or edit proposal received
//!   by `connections` is applied by `workspace` on the next tick.
//!
//! ## Content lifecycle
//!
//! [`Game`] keeps no registry of its own: each document's
//! [`World`](ccineud_common::world::World) owns the registry it was created
//! with, and that registry is immutable for the document's lifetime. A new
//! document takes its registry from the [`ContentProvider`]; a registry that
//! arrives in a message or a save is decoded with the document, and a schema
//! mismatch is rejected there. There is no content reload.
//!
//! ## Failure policy
//!
//! Nothing in this module may panic. Malformed protocol messages close the
//! offending session with `Fatal`; illegal edits produce diagnostics; a corrupted
//! save is rejected without touching the workspace; a failed storage read becomes
//! a diagnostic and a retry decision. The loop never blocks and never busy-waits
//! on the host.

use ccineud_common::content::ContentError;
use ccineud_common::registry::{ContentHash, ContentIssue, Registries};

use crate::chunk_io::ChunkIo;
use crate::clock::Clock;
use crate::connection::ConnectionManager;
use crate::file_io::FileIo;
use crate::host::{Host, HostEvent};
use crate::world::ServerWorkspace;

pub use crate::clock::TickInfo;

/// Failure to create a [`Game`].
///
/// Content build and validation failures are reported by the provider when a
/// document is created; these variants remain for a startup content installation
/// path.
#[derive(Debug)]
pub enum StartupError {
    /// The content source could not build a registry.
    Build(ContentError),
    /// The registry failed cross-table validation.
    ContentRejected(Vec<ContentIssue>),
    /// The registry's stored hash does not match a freshly computed one.
    HashMismatch {
        /// Hash stored in the registry.
        stored: ContentHash,
        /// Hash computed from the tables.
        computed: ContentHash,
    },
}

impl core::fmt::Display for StartupError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            StartupError::Build(error) => write!(f, "content build failed: {error}"),
            StartupError::ContentRejected(issues) => {
                write!(f, "content registry is invalid ({} issue(s))", issues.len())
            }
            StartupError::HashMismatch { .. } => f.write_str("content hash does not match"),
        }
    }
}

/// Source of the content registry for newly created documents.
///
/// The provider is consulted only when a new document is created; a document
/// opened from a file carries its registry in the file.
pub trait ContentProvider {
    /// Returns the registry for one new document.
    fn registries(&mut self) -> Registries;
}

/// Main-side composition root.
///
/// The authoritative workspace is [`Workspace`](ccineud_common::world::Workspace)
/// with [`ServerDocument`](crate::world::ServerDocument) as the per-document
/// extra data: every document pairs the shared part, which is mirrored to render
/// by [`ccineud_common::proto::s2c::ServerToClient::NewDocument`] and
/// [`ccineud_common::proto::s2c::ServerToClient::DocumentUpdate`], with main's
/// private data (authoritative terrain, compiled circuit, bindings, simulation
/// state and session-only identity tables). Terrain chunks are not part of the
/// shared part; only their metadata is.
///
/// The session table holds transport state for N connections. Nothing in the
/// game is specialized to exactly one render connection: every loop that sends
/// something iterates all ready sessions.
///
/// Invariants:
/// * every open document carries a runtime whose terrain and circuit match that
///   document's shared part, and a closed document carries none;
/// * every session's `applied` terrain view names an occupied document, and its
///   loading tickets are exactly the tickets of that view; a `desired` view only
///   becomes `applied` in the terrain tick;
/// * the game never holds a pending request that a cancelled operation cannot
///   recognize.
pub struct Game<'a, R: 'a> {
    /// Loop clock; every member reads the same tick snapshot from it.
    clock: Clock,
    /// The content provider. Every document has its own registry and they may
    /// **not** be the same, so [`Game`] only holds the provider.
    reg_provider: &'a mut R,
    /// Authoritative workspace mirrored to render; `ServerDocument` is main's
    /// per-document extra data.
    workspace: ServerWorkspace,
    /// Connection table and per-client play state.
    connections: ConnectionManager,
    /// Global chunk request table; completions are routed per document.
    chunk_io: ChunkIo,
    /// Global document file request table.
    file_io: FileIo,
}

impl<'a, R: ContentProvider> Game<'a, R> {
    /// Builds the game with the given content provider.
    ///
    /// No registry is built here. The workspace starts empty, the server table
    /// has no connections and the loop clock is unset until the first clock
    /// event.
    pub fn new(source: &'a mut R) -> Result<Self, StartupError> {
        Ok(Game {
            clock: Clock::new(),
            reg_provider: source,
            workspace: ServerWorkspace::new(),
            connections: ConnectionManager::new(),
            chunk_io: ChunkIo::new(),
            file_io: FileIo::new(),
        })
    }

    /// This is the main entry point of the game; the host calls it in its event
    /// loop.
    ///
    /// One call advances exactly one tick. The method must return promptly:
    /// every host request is queued, never awaited, and work that does not fit
    /// the tick budget is carried into the next tick.
    pub fn main_loop<H: Host>(&mut self, host: &mut H, events: &[HostEvent]) {
        self.tick(host, events);
    }

    /// Advances one tick by calling every member `tick` exactly once.
    ///
    /// The body deliberately contains nothing but member calls: no `match`, no
    /// loop, no local state and no business logic. The fixed order and its
    /// one-tick delay are documented on [`Game`]; `workspace` additionally
    /// receives the file request table so it can apply the previous tick's
    /// [`FileOutcome`](crate::file_io::FileOutcome) while `file_io` still owns the
    /// current tick's submissions.
    pub fn tick<H: Host>(&mut self, host: &mut H, events: &[HostEvent]) {
        self.clock.tick(events);
        self.chunk_io.tick(events);
        self.workspace.tick(
            &self.clock,
            &mut self.connections,
            &mut self.chunk_io,
            &mut self.file_io,
            &mut *self.reg_provider,
            host,
        );
        self.file_io
            .tick(events, &mut self.connections, &self.workspace, host);
        self.connections.tick(events, &self.workspace, host);
    }
}
