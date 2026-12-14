//! Mirrors the authoritative document world into one local replica.
//!
//! The client has no workspace type: the world and the identity tables of an
//! open document live in the `GameScreen` that shows it. Applying an update is a
//! pure structural change of that replica: no rendering, no input, no UI and no
//! allocation of wire identities. The ordered message stream is the only
//! synchronization mechanism; an update that does not resolve is a divergence
//! and stops the frame.

use ccineud_common::proto::element::WorldUpdate;
use ccineud_common::proto::DocumentIds;
use ccineud_common::proto::ObjRef;
use ccineud_common::world::terrain::TerrainError;
use ccineud_common::world::DocId;
use ccineud_common::world::{World, WorldError};

/// Failure to apply one authoritative message.
#[derive(Debug)]
pub enum ApplyError {
    /// The document was introduced twice.
    DuplicateDocument(DocId),
    /// The message names a document that is not open.
    UnknownDocument(DocId),
    /// The update names an object that does not resolve.
    UnknownObject(ObjRef),
    /// The update names an object whose identity is retired.
    StaleIdentity(ObjRef),
    /// The object model rejected the update.
    World(WorldError),
    /// The terrain model rejected the update.
    Terrain(TerrainError),
    /// A replica invariant no longer holds.
    Invariant,
}

/// Applies one authoritative object update to the replica of one document.
///
/// `world` and `ids` belong to the `GameScreen` of that document; both are
/// updated in place. The update order is authoritative, so a failed update is
/// not retried.
pub fn apply_world_update(
    _world: &mut World,
    _ids: &mut DocumentIds,
    _update: WorldUpdate,
) -> Result<(), ApplyError> {
    todo!()
}
