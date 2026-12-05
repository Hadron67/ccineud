//! One document's session: the world plus the registry clone it was built with.
//!
//! A session lives as long as its tab. CPU-side scratch state that depends on
//! editing (the clipboard, the undo stack) joins it in the edit milestone; the
//! session is the natural owner because closing a tab must release it.

use ccineud_common::proto::DocId;
use ccineud_common::registry::Registry;

use crate::edit::Clipboard;
use crate::game::GameWorld;

/// The session of one open document.
#[derive(Debug)]
pub struct GameSession {
    /// The document's world.
    pub world: GameWorld,
    /// Immutable content clone shared with every other open document.
    pub registry: Registry,
    /// Open-instance document id (protocol identity).
    pub doc: DocId,
    /// Clipboard: runtime state, never saved.
    pub clipboard: Clipboard,
}

impl GameSession {
    /// Wraps a world with the registry it was assembled against.
    pub fn new(world: GameWorld, registry: Registry) -> GameSession {
        GameSession {
            world,
            registry,
            doc: DocId(0),
            clipboard: Clipboard::default(),
        }
    }

    /// Wraps a world with its document id and the registry it was assembled
    /// against.
    pub fn with_doc(world: GameWorld, registry: Registry, doc: DocId) -> GameSession {
        GameSession {
            world,
            registry,
            doc,
            clipboard: Clipboard::default(),
        }
    }

    /// The content hash of the session's registry.
    pub fn content(&self) -> u64 {
        self.registry.content
    }
}
