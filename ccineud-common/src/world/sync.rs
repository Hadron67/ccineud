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
//! covers the documents' shared parts and their whole object worlds, including
//! the content registry and the finite terrain regions each world owns; the
//! per-side extra data and the session-only identity tables are excluded.
//!
//! Terrain is part of each [`World`](crate::world::World): the map is infinite
//! but a world only stores a bounded set of finite regions, so it is mirrored
//! and compared with the rest of the shared state. There is no separate chunk
//! stream or per-chunk version.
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
/// table in the world's registry, a terrain region, a tab metadata field, a
/// vacant slot or a free-list link — changes it. The per-side extra data and the
/// session-only identity tables differ between the replicas and are not covered.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct WorkspaceHash([u8; 32]);

impl<E> Workspace<E> {
    /// Computes the fingerprint of this replica.
    ///
    /// The walk is deterministic and non-recursive: documents in workspace
    /// order, then each world's terrain regions in origin order, then its nets,
    /// elements and lines in slot order, including vacant slots and the
    /// free-list links. Floats enter by bit pattern, so two runs and two
    /// platforms agree. The per-side extra data is skipped: it differs between
    /// main and render and its consistency with the shared part is checked
    /// separately. The identity tables in [`crate::proto::DocumentIds`] are
    /// session-only and are also skipped. This is a diagnostic and test aid; it
    /// is not saved and never travels in the message stream.
    pub fn sync_hash(&self) -> WorkspaceHash {
        let _ = self;
        todo!("fold the ordered documents and every object world into a workspace digest")
    }
}
