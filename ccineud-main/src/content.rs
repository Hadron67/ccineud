//! Content lifecycle: the registry every document is compiled against.
//!
//! The registry is session-wide and immutable. [`Content`] owns the only
//! authoritative copy (plus the source it can rebuild from) and publishes a
//! generation counter so that the connection layer can tell sessions to
//! handshake again. A reload is only accepted while the workspace is empty,
//! because a loaded document is bound to the content hash it was opened with.

use ccineud_common::content::ContentSource;
use ccineud_common::registry::Registries;

use crate::connection::ConnectionManager;
use crate::game::StartupError;
use crate::world::ServerWorkspace;

/// Authoritative content registry and its reload state.
///
/// [`Content::tick`] is the only writer: it reads the reload request published by
/// the previous [`ConnectionManager::tick`], rebuilds and validates the registry,
/// and bumps [`Content::generation`]. Every other member only reads
/// [`Content::registries`]; the connections member compares the generation it
/// last sent against the current one and asks sessions to handshake again.
///
/// Invariants:
/// * `registries` is the value produced by the last accepted build, or the
///   startup build; it is never patched in place;
/// * `schema` and `content_hash` always belong to `registries`;
/// * `generation` only grows, and it grows exactly when `registries` is replaced.
pub struct Content {
    /// Source the registry is built from. Kept so a reload can rebuild it.
    source: Box<dyn ContentSource>,
    /// Current authoritative registry.
    registries: Registries,
    /// Number of accepted builds; zero is the startup build.
    generation: u64,
}

impl Content {
    /// Builds the startup registry and validates it.
    ///
    /// The source is asked for a fresh registry, the result is validated, its
    /// stored content hash is checked against a freshly computed one and the
    /// generation starts at zero. This is the only startup failure of the game;
    /// later reload failures leave the previous registry in place.
    pub fn new(source: impl ContentSource + 'static) -> Result<Content, StartupError> {
        let _ = source;
        todo!("build, validate and hash the registry")
    }

    /// Accepts or rejects the reload request of the previous connection tick.
    ///
    /// A reload is accepted only while [`ServerWorkspace::is_empty`] is true.
    /// When multiple sessions asked in the same tick, one rebuild satisfies all
    /// of them. A rejected request is dropped silently, because the requesting
    /// session already sees the workspace and knows a reload is not possible.
    pub fn tick(&mut self, connections: &ConnectionManager, workspace: &ServerWorkspace) {
        let _ = (self, connections, workspace);
        todo!("rebuild the registry when a reload was requested and the workspace is empty")
    }

    /// The authoritative registry.
    ///
    /// Every document's shared world and every handshake use this value; it is
    /// replaced as a whole when a reload is accepted.
    pub fn registries(&self) -> &Registries {
        &self.registries
    }

    /// Number of accepted content builds.
    ///
    /// Sessions remember the generation of their handshake; a difference means
    /// their registry is stale and they must send `Hello` again.
    pub fn generation(&self) -> u64 {
        self.generation
    }
}
