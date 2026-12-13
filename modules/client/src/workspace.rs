//! Mirrors the authoritative workspace of main.
//!
//! Applying a [`ServerToClient`] message is a pure structural update of the
//! local replica: no rendering, no input, no UI and no allocation of wire
//! identities. The ordered message stream is the only synchronization
//! mechanism; an update that does not resolve is a divergence and stops the
//! frame.

use ccineud_common::proto::s2c::ServerToClient;
use ccineud_common::proto::ObjRef;
use ccineud_common::world::terrain::TerrainError;
use ccineud_common::world::DocId;
use ccineud_common::world::WorldError;

use crate::document::ClientWorkspace;

/// Failure to apply one authoritative message.
#[derive(Debug)]
pub enum ApplyError {
    /// The message is not a document message and must go to the shell.
    ///
    /// `Client::main_loop` classifies the message stream before calling
    /// [`apply`], so this is the defensive branch for a direct caller.
    NotDocumentMessage,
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

/// Applies one document message to the mirrored workspace.
pub fn apply(workspace: &mut ClientWorkspace, message: ServerToClient) -> Result<(), ApplyError> {
    todo!()
}
