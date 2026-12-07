use std::collections::BTreeMap;

use ccineud_common::registry::Registries;
use ccineud_common::world::{Document, Workspace};
use ccineud_util::id::Id;

use crate::terrain_view::TerrainViewState;
use crate::world::DocumentRuntime;

/// SCAFFOLDING ITEM
///
/// Source of the immutable content registry used to build and validate worlds.
pub trait RegistryProvider {
    /// Current registries of the session.
    fn registries(&self) -> Registries;
}

/// SCAFFOLDING ITEM
///
/// Main-side composition root.
///
/// The authoritative object workspace is the shared [`Workspace`]: it is mirrored
/// to render by [`ccineud_common::world::sync::WorkspaceDeltaUpdate`]. Terrain is
/// not part of it; the full authoritative terrain and the compiled circuit of
/// each document live in `runtimes`, keyed by the document slot.
///
/// `terrain_view` is transport state for the one map view render currently shows.
/// It is not part of the workspace and is not saved.
///
/// Invariants:
/// * `runtimes` has exactly one entry per occupied slot of `workspace.docs`, and
///   no entry for a vacant slot;
/// * a document's runtime terrain metadata equals the document's;
/// * `terrain_view.doc` is either `None` or an occupied document slot.
pub struct Game<'a> {
    /// Registry source for new documents and content reloads.
    registry_source: &'a dyn RegistryProvider,
    /// Authoritative object workspace mirrored to render.
    workspace: Workspace,
    /// Main-only terrain and circuit per document slot.
    runtimes: BTreeMap<Id<Document>, DocumentRuntime>,
    /// Terrain window currently streamed to render.
    terrain_view: TerrainViewState,
}
