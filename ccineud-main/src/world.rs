use ccineud_common::world::terrain::Terrain;
use ccineud_core::world::Circuit;

/// SCAFFOLDING ITEM
///
/// Main-side state of one open document that is not part of the mirrored object
/// workspace.
///
/// The electrical object graph lives in the common [`ccineud_common::world::Document`]
/// so that main and render share one wire form. The authoritative terrain and the
/// compiled circuit are main-only and are kept next to it, keyed by the document
/// slot in [`crate::game::Game`].
///
/// Invariants:
/// * `terrain.info()` equals the owning document's `terrain` metadata;
/// * `circuit` is compiled from the owning document's object world;
/// * the runtime exists for exactly the documents present in the workspace.
#[derive(Debug)]
pub struct DocumentRuntime {
    /// Authoritative terrain of the document.
    pub terrain: Terrain,
    /// Compiled simulation circuit.
    pub circuit: Circuit,
}
