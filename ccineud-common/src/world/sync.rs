//! SCAFFOLDING ITEM
//!
//! Synchronisation of the shared [`Workspace`] between main and render.
//!
//! Main owns the authoritative workspace: it mutates the workspace and emits a
//! [`WorkspaceDeltaUpdate`] for every change. Render holds a replica and applies
//! the same stream in order, so after applying an update both sides hold equal
//! object workspaces. The initial copy travels as one whole [`Workspace`]; a
//! divergent replica is replaced by another whole workspace, never repaired by
//! guessing.
//!
//! Identity is the slot handle itself: messages name objects by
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
//! synchronised by chunk with independent revisions. A document carried here
//! includes its object arenas and its [`TerrainInfo`](crate::world::terrain::TerrainInfo)
//! but no chunk cells, so a whole workspace resend never ships explored terrain.
//!
//! Because object divergence is silent, every replica can be fingerprinted with
//! [`Workspace::sync_hash`]. Tests and debug builds compare the two hashes to
//! detect a desync and bisect the update that caused it. The hash is
//! deterministic and covers the documents, the object worlds, the terrain
//! metadata, the vacant slots and the free lists; chunk cells are covered by
//! [`crate::world::terrain::TerrainView::hash`] instead.
//!
//! The content registries are session-wide and arrive once in
//! [`crate::proto::ServerToClient::Welcome`]; neither a whole workspace nor a
//! document insertion repeats them on the wire. The replica builds each
//! [`World`](crate::world::World) with the registry of the welcome message.

use ccineud_util::id::Id;
use ccineud_util::str::Str;

use super::{Document, DocumentStatus, Element, Line, Net, Workspace};

/// SCAFFOLDING ITEM
///
/// Deterministic digest of a whole object [`Workspace`].
///
/// Two replicas that were kept in sync produce the same hash. Any object-side
/// difference — a document, an object field, a terrain metadata field, a vacant
/// slot or a free-list link — changes it, which is what makes a lost update
/// detectable even though [`Id`](ccineud_util::id::Id) handles themselves cannot
/// tell that they point at the wrong object. Terrain chunk cells are not part of
/// this hash.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct WorkspaceHash([u8; 32]);

impl Workspace {
    /// SCAFFOLDING ITEM
    ///
    /// Computes the fingerprint of this replica.
    ///
    /// The walk is deterministic and non-recursive: documents in slot order,
    /// then each world's nets, elements and lines in slot order, including vacant
    /// slots and the free-list links, plus the per-document terrain metadata.
    /// Floats enter by bit pattern, so two runs and two platforms agree. Terrain
    /// chunk cells are excluded; they have their own per-chunk revisions. This is
    /// a diagnostic and test aid; it is not saved and never travels in the delta
    /// stream.
    pub fn sync_hash(&self) -> WorkspaceHash {
        let _ = self;
        todo!("fold the document slabs and every object world into a workspace digest")
    }
}

/// SCAFFOLDING ITEM
///
/// One atomic change of the workspace, emitted by main and applied by render.
///
/// Tags are append-only on the wire: a released tag is never reused or
/// reordered, and removing a variant leaves a hole. A document carried by
/// [`WorkspaceDeltaUpdate::DocumentInserted`] includes its object arenas (with
/// vacant slots and free lists), its per-document terrain metadata and its tab
/// metadata; terrain chunk cells are streamed separately by chunk and never
/// appear here. The content registry is never part of the message.
///
/// Every variant names the slot it modifies; the receiver inserts at that slot,
/// updates or removes it, and therefore keeps the same handle space. Updates
/// must be applied in emission order.
#[derive(Clone, Debug, PartialEq)]
pub enum WorkspaceDeltaUpdate {
    /// A new document was opened and occupies the given document slot.
    ///
    /// The document body may already be fully loaded; its handles are the
    /// document's own arena slots and its vacant slots travel with it, so the
    /// handles are valid as-is on both sides.
    DocumentInserted {
        /// Slot the document occupies.
        doc: Id<Document>,
        /// Document body: object arenas, terrain metadata and tab metadata.
        document: Box<Document>,
    },
    /// A document was closed; its slot becomes vacant on both sides.
    DocumentRemoved {
        /// Slot the document occupied.
        doc: Id<Document>,
    },
    /// The tab metadata of a document changed (rename, save-as, dirty flag).
    DocumentUpdated {
        /// Target document.
        doc: Id<Document>,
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
        doc: Id<Document>,
        /// New phase.
        status: DocumentStatus,
    },
    /// The active document changed; `None` means the start page.
    OpenedDocument(Option<Id<Document>>),
    /// One incremental change inside one document's world.
    World {
        /// The document that owns the world.
        doc: Id<Document>,
        /// The change.
        update: WorldDeltaUpdate,
    },
}

/// SCAFFOLDING ITEM
///
/// One atomic change inside the world of one document.
///
/// An update never carries the document id: it is always applied to the world of
/// the document named by the enclosing [`WorkspaceDeltaUpdate::World`]. Every
/// handle is the slot the object occupies; insertions are replayed into that
/// slot, so the object graph inside [`Element`], [`Line`] and [`Net`] stays valid
/// without a wire projection.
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
