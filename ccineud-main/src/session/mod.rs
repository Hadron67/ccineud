//! One document's session: the world plus the registry clone it was built with.
//!
//! A session lives as long as its tab. CPU-side scratch state that depends on
//! editing (the clipboard, the undo stack) joins it in the edit milestone; the
//! session is the natural owner because closing a tab must release it.

use ccineud_common::registry::Registry;

use crate::game::GameWorld;

/// The session of one open document.
#[derive(Debug)]
pub struct GameSession {
    /// The document's world.
    pub world: GameWorld,
    /// Immutable content clone shared with every other open document.
    pub registry: Registry,
}

impl GameSession {
    /// Wraps a world with the registry it was assembled against.
    pub fn new(world: GameWorld, registry: Registry) -> GameSession {
        GameSession { world, registry }
    }

    /// The content hash of the session's registry.
    pub fn content(&self) -> u64 {
        self.registry.content
    }
}
