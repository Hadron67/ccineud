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
    /// One-shot commit injections (testkit only).
    #[cfg(feature = "testkit")]
    pub overrides: crate::testkit::TestOverrides,
}

impl GameSession {
    /// Wraps a world with the registry it was assembled against.
    pub fn new(world: GameWorld, registry: Registry) -> GameSession {
        GameSession {
            world,
            registry,
            doc: DocId(0),
            clipboard: Clipboard::default(),
            #[cfg(feature = "testkit")]
            overrides: crate::testkit::TestOverrides::default(),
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
            #[cfg(feature = "testkit")]
            overrides: crate::testkit::TestOverrides::default(),
        }
    }

    /// Forces the next commit to be rejected (`CoreInvalid`) without touching
    /// the content. Test-only one-shot injection.
    #[cfg(feature = "testkit")]
    pub fn force_core_invalid(&mut self, reject: bool) {
        self.overrides.reject_commit = reject;
    }

    /// Makes the next commit write the model and skip `finish_edits`, leaving
    /// the core world with pending edits. Test-only one-shot injection.
    #[cfg(feature = "testkit")]
    pub fn set_pending_edit(&mut self, pending: bool) {
        self.overrides.skip_commit = pending;
    }

    /// The content hash of the session's registry.
    pub fn content(&self) -> u64 {
        self.registry.content
    }

    /// Compacts the core arenas and rewrites the assembly handles.
    ///
    /// Only legal when no edits are pending; the model is untouched.
    pub fn compact(&mut self) -> Result<(), ccineud_common::proto::ErrorCode> {
        if self.world.sim.core.state().edits_pending {
            return Err(ccineud_common::proto::ErrorCode::EDITS_PENDING);
        }
        let remap = self
            .world
            .sim
            .core
            .compact()
            .map_err(|_| ccineud_common::proto::ErrorCode::CORE_INVALID)?;
        crate::assemble::remap(&mut self.world.sim.assembly, &remap);
        Ok(())
    }

    /// Compacts the core arenas when the document is paused, has no pending
    /// edits and more than a quarter of the slots are holes.
    pub fn maybe_compact(&mut self) -> bool {
        if !self.world.run.paused
            || self.world.sim.core.state().edits_pending
        {
            return false;
        }
        let netlist = self.world.sim.core.netlist();
        let holes = |capacity: usize, len: u32| capacity.saturating_sub(len as usize);
        let node_holes = holes(netlist.nodes.capacity(), netlist.nodes.len());
        let element_holes = holes(netlist.elements.capacity(), netlist.elements.len());
        let node_ratio = if netlist.nodes.capacity() == 0 { 0.0 } else { node_holes as f64 / netlist.nodes.capacity() as f64 };
        let element_ratio = if netlist.elements.capacity() == 0 { 0.0 } else { element_holes as f64 / netlist.elements.capacity() as f64 };
        if node_ratio <= 0.25 && element_ratio <= 0.25 {
            return false;
        }
        self.compact().is_ok()
    }
}
