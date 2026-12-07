use ccineud_common::registry::Registries;
use ccineud_common::world::Workspace;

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
/// The authoritative workspace is [`Workspace`] with [`DocumentRuntime`] as the
/// per-document extra data: every document pairs the shared part, which is
/// mirrored to render by
/// [`ccineud_common::world::sync::WorkspaceDeltaUpdate`], with main's private
/// extra data (authoritative terrain, compiled circuit and bindings). Terrain is
/// not part of the shared part; only its metadata is.
///
/// `terrain_view` is transport state for the one map view render currently shows.
/// It is not part of the workspace and is not saved.
///
/// Invariants:
/// * every occupied document slot carries a runtime whose terrain and circuit
///   match that document's shared part, and a vacant slot carries none;
/// * `terrain_view.doc` is either `None` or an occupied document slot.
pub struct Game<'a> {
    /// Registry source for new documents and content reloads.
    registry_source: &'a dyn RegistryProvider,
    /// Authoritative workspace mirrored to render; `DocumentRuntime` is main's
    /// per-document extra data.
    workspace: Workspace<DocumentRuntime>,
    /// Terrain window currently streamed to render.
    terrain_view: TerrainViewState,
}
