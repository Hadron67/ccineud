//! Fingerprinting the shared part of a [`Workspace`] between main and render.
//!
//! Main and render keep a replica of the same shared document state. Main sends
//! [`crate::proto::s2c::ServerToClient::NewDocument`] for every open document,
//! then the objects as [`crate::proto::s2c::ServerToClient::DocumentUpdate`]
//! values; a client's edit arrives as
//! [`crate::proto::c2s::WorkspaceCommand::DocumentRequest`], is validated and
//! applied by main, and only the accepted authoritative update is echoed.
//! [`crate::proto::s2c::ServerToClient::CloseDocument`] removes a document.
//! There is no whole-workspace message: a new session starts empty and receives
//! a snapshot in the same form.
//!
//! Identity is not the local slot handle. Inside one replica an object is named
//! by its arena slot ([`Id<T>`](ccineud_util::id::Id)), which may be reused after
//! a removal; that handle stays private. The stream names objects by
//! [`ObjId<T>`](crate::proto::ObjId), allocated by main and never reused, and
//! every replica translates between the two with a
//! [`DocumentIds`](crate::proto::DocumentIds) value owned by its document
//! runtime. The translation tables are session-only: they are not stored in
//! [`crate::world::World`], not saved, not sent and not covered by
//! [`Workspace::sync_hash`].
//!
//! A stale update — one whose object was removed while the message was in
//! flight — therefore resolves to nothing and is rejected instead of silently
//! editing whatever now occupies the old slot. Insertions carry the identity
//! assigned by main; a client never allocates one.
//!
//! Both replicas apply the same updates in the same order, so their shared
//! worlds stay equal. A lost or duplicated update is a bug, not a recoverable
//! state. Because object divergence is silent, every replica can be
//! fingerprinted with [`Workspace::sync_hash`]. The hash is deterministic and
//! covers the documents' shared parts, their object worlds (including the
//! registry each world owns) and the terrain metadata; the per-side extra data
//! and the session-only identity tables are excluded, and chunk cells are
//! covered by [`crate::world::terrain::ClientChunkMap::hash`] instead.
//!
//! Terrain is deliberately outside this state. The infinite map is split into
//! [`crate::world::terrain`] and synchronised per chunk by snapshots and deltas,
//! without per-chunk versions. A document carries its object arenas, the content
//! registry owned by its [`World`](crate::world::World) and its
//! [`TerrainInfo`](crate::world::terrain::TerrainInfo) but no chunk cells.
//!
//! Each document's [`World`](crate::world::World) owns its content registry.
//! The registry travels with
//! [`crate::proto::s2c::ServerToClient::NewDocument`], not in the handshake and
//! not encoded in the workspace fingerprint.

use super::Workspace;

/// Deterministic digest of the shared part of a [`Workspace`].
///
/// Two replicas that were kept in sync produce the same hash. Any difference of
/// a document's shared part — a document identity, an object field, a content
/// table in the world's registry, a terrain metadata field, a tab metadata
/// field, a vacant slot or a free-list link — changes it. The per-side extra
/// data and the session-only identity tables differ between the replicas and are
/// not covered; neither are terrain chunk cells.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct WorkspaceHash([u8; 32]);

impl<E> Workspace<E> {
    /// Computes the fingerprint of this replica.
    ///
    /// The walk is deterministic and non-recursive: documents in workspace
    /// order, then each world's nets, elements and lines in slot order,
    /// including vacant slots and the free-list links, plus the per-document
    /// terrain metadata. Floats enter by bit pattern, so two runs and two
    /// platforms agree. The per-side extra data is skipped: it differs between
    /// main and render and its consistency with the shared part is checked
    /// separately. The identity tables in [`crate::proto::DocumentIds`] are
    /// session-only and are also skipped. Terrain chunk cells are excluded too;
    /// the client-side window is checked by
    /// [`crate::world::terrain::ClientChunkMap::hash`]. This is a diagnostic and
    /// test aid; it is not saved and never travels in the message stream.
    pub fn sync_hash(&self) -> WorkspaceHash {
        let _ = self;
        todo!("fold the ordered documents and every object world into a workspace digest")
    }
}
