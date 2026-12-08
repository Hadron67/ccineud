//! Synchronisation of the shared part of a [`Workspace`] between main and render.
//!
//! The two sides exchange [`WorkspaceDeltaUpdate`] values in both directions.
//! Main owns the authoritative workspace: it validates a delta proposed by
//! render, applies it and echoes the accepted change to every replica. Render
//! holds a replica and applies the authoritative stream in order, so after
//! applying an update the [`crate::world::Document::shared`] parts of both
//! workspaces are equal. A client's own proposal is not authoritative: it must
//! not treat it as applied until main echoes the accepted change, and a rejected
//! proposal leaves its replica as it was. The initial copy travels as one whole
//! [`crate::world::SharedWorkspace`]; a divergent replica is replaced by another
//! whole workspace, never repaired by guessing.
//!
//! The workspace is generic over the per-document extra data
//! ([`crate::world::Document::extra`]), which differs between the two sides.
//! That data is replica-private, so it never travels and is never compared:
//! this stream and [`Workspace::sync_hash`] cover only the shared part. A
//! receiver derives its own extra data from a document's shared part when it
//! inserts the document.
//!
//! Identity is the slot handle itself: documents are named by [`DocId`], the
//! slot in [`Workspace::docs`], and the objects inside a document by
//! [`Id<T>`](ccineud_util::id::Id), exactly the handle the owning arena uses.
//! There is no second, global id space. Synchronisation therefore rests on both
//! replicas keeping the same slab layout: insertions land in the slot named by
//! the update, removals vacate it, and the free list evolves identically on both
//! sides. If an update is lost or applied twice, a handle silently addresses
//! another object; that is a bug, not a recoverable state. A whole workspace
//! carries the slabs, including vacant entries, so a resync preserves every
//! handle.
//!
//! Terrain is deliberately outside this stream. The infinite map is the only
//! unbounded part of the world; it is split into [`crate::world::terrain`] and
//! synchronised per chunk by snapshots and deltas, without per-chunk versions.
//! A document carried here includes its object arenas and its
//! [`TerrainInfo`](crate::world::terrain::TerrainInfo) but no chunk cells, so a
//! whole workspace resend never ships explored terrain.
//!
//! Because object divergence is silent, every replica can be fingerprinted with
//! [`Workspace::sync_hash`]. Tests and debug builds compare the two hashes to
//! detect a desync and bisect the update that caused it. The hash is
//! deterministic and covers the documents' shared parts, their object worlds,
//! the terrain metadata, the vacant slots and the free lists; the per-side extra
//! data is excluded, and chunk cells are covered by
//! [`crate::world::terrain::ClientChunkMap::hash`] instead.
//!
//! The content registries are session-wide and arrive once in
//! [`crate::proto::ServerToClient::Welcome`]; neither a whole workspace nor a
//! document insertion repeats them on the wire. The replica builds each
//! [`World`](crate::world::World) with the registry of the welcome message.

use ccineud_util::id::Id;
use ccineud_util::str::Str;

use super::{DocId, DocumentStatus, Element, Line, Net, SharedDocumentPart, Workspace};

/// Deterministic digest of the shared part of a [`Workspace`].
///
/// Two replicas that were kept in sync produce the same hash. Any difference of
/// a document's shared part — a document slot, an object field, a terrain
/// metadata field, a tab metadata field, a vacant slot or a free-list link —
/// changes it, which is what makes a lost update detectable even though
/// [`Id`](ccineud_util::id::Id) handles themselves cannot tell that they point
/// at the wrong object. The per-side extra data differs between main and render
/// and is not covered; neither are terrain chunk cells.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct WorkspaceHash([u8; 32]);

impl<E> Workspace<E> {
    /// Computes the fingerprint of this replica.
    ///
    /// The walk is deterministic and non-recursive: documents in slot order,
    /// then each world's nets, elements and lines in slot order, including vacant
    /// slots and the free-list links, plus the per-document terrain metadata.
    /// Floats enter by bit pattern, so two runs and two platforms agree. The
    /// per-side extra data is skipped: it differs between main and render and its
    /// consistency with the shared part is checked separately. Terrain chunk
    /// cells are excluded too; the client-side window is checked by
    /// [`crate::world::terrain::ClientChunkMap::hash`]. This is a diagnostic and
    /// test aid; it is not saved and never travels in the delta stream.
    pub fn sync_hash(&self) -> WorkspaceHash {
        let _ = self;
        todo!("fold the document slabs and every object world into a workspace digest")
    }
}

/// One atomic change of the workspace, exchanged in both directions.
///
/// Server-to-client values are authoritative changes that a replica applies.
/// Client-to-server values are edit proposals: main validates them against the
/// registry and the authoritative world, applies the accepted change and
/// echoes it to every replica. Both directions use this type and its wire tags,
/// but not the same authority: a proposal is never assumed accepted, and a
/// rejected one leaves the authoritative state untouched.
///
/// Tags are append-only on the wire: a released tag is never reused or
/// reordered, and removing a variant leaves a hole. A document carried by
/// [`WorkspaceDeltaUpdate::DocumentInserted`] includes its object arenas (with
/// vacant slots and free lists), its per-document terrain metadata and its tab
/// metadata; the per-side extra data is not part of the message, so the receiver
/// derives its own extra data from the inserted shared part. Terrain chunk cells
/// are streamed separately by chunk and never appear here. The content registry
/// is never part of the message.
///
/// Every variant names the slot it modifies; the receiver inserts at that slot,
/// updates or removes it, and therefore keeps the same handle space. Updates are
/// applied in emission order in each direction; main serialises proposals from
/// all clients into one authoritative order.
#[derive(Clone, Debug, PartialEq)]
pub enum WorkspaceDeltaUpdate {
    /// A new document was opened and occupies the given document slot.
    ///
    /// The document body may already be fully loaded; its handles are the
    /// document's own arena slots and its vacant slots travel with it, so the
    /// handles are valid as-is on both sides. The receiver pairs the shared part
    /// with extra data of its own concrete document type.
    DocumentInserted {
        /// Slot the document occupies.
        doc: DocId,
        /// Shared part of the document: object arenas, terrain metadata and tab
        /// metadata. The receiver adds its own extra data.
        document: Box<SharedDocumentPart>,
    },
    /// A document was closed; its slot becomes vacant on both sides.
    DocumentRemoved {
        /// Slot the document occupied.
        doc: DocId,
    },
    /// The tab metadata of a document changed (rename, save-as, dirty flag).
    DocumentUpdated {
        /// Target document.
        doc: DocId,
        /// New displayed title.
        title: Str,
        /// New file path, if any.
        path: Option<Str>,
        /// Whether there are unsaved edits.
        dirty: bool,
    },
    /// The simulation phase of a document changed.
    ///
    /// Sent separately because it changes far more often than the rest of the
    /// tab metadata.
    DocumentStatus {
        /// Target document.
        doc: DocId,
        /// New phase.
        status: DocumentStatus,
    },
    /// The active document changed; `None` means the start page.
    OpenedDocument(Option<DocId>),
    /// One incremental change inside one document's world.
    World {
        /// The document that owns the world.
        doc: DocId,
        /// The change.
        update: WorldDeltaUpdate,
    },
}

/// One atomic change inside the world of one document.
///
/// An update never carries the document id: it is always applied to the world of
/// the document named by the enclosing [`WorkspaceDeltaUpdate::World`]. The same
/// variants travel in both directions; a client proposal is validated by main
/// before it enters the authoritative stream. Every handle is the slot the
/// object occupies; insertions are replayed into that slot, so the object graph
/// inside [`Element`], [`Line`] and [`Net`] stays valid without a wire projection.
#[derive(Clone, Debug, PartialEq)]
pub enum WorldDeltaUpdate {
    /// An element was inserted into the given slot.
    ElementInserted {
        /// Slot the element occupies.
        element: Id<Element>,
        /// The inserted element.
        value: Element,
    },
    /// An existing element was replaced wholesale (move, rename, parameter or
    /// connection change).
    ElementUpdated {
        /// Target element.
        element: Id<Element>,
        /// The new value.
        value: Element,
    },
    /// An element was removed; its slot becomes vacant.
    ElementRemoved {
        /// Slot the element occupied.
        element: Id<Element>,
    },
    /// A line was inserted into the given slot.
    LineInserted {
        /// Slot the line occupies.
        line: Id<Line>,
        /// The inserted line.
        value: Line,
    },
    /// An existing line was replaced wholesale (endpoints, route, parameters).
    LineUpdated {
        /// Target line.
        line: Id<Line>,
        /// The new value.
        value: Line,
    },
    /// A line was removed; its slot becomes vacant.
    LineRemoved {
        /// Slot the line occupied.
        line: Id<Line>,
    },
    /// A net was inserted into the given slot.
    NetInserted {
        /// Slot the net occupies.
        net: Id<Net>,
        /// The inserted net.
        value: Net,
    },
    /// An existing net was replaced (a terminal connected or detached).
    NetUpdated {
        /// Target net.
        net: Id<Net>,
        /// The new value.
        value: Net,
    },
    /// A net was removed because it became empty.
    NetRemoved {
        /// Slot the net occupied.
        net: Id<Net>,
    },
}
