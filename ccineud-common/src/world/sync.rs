//! SCAFFOLDING ITEM
//!
//! Synchronisation of the shared [`Workspace`] between main and render.
//!
//! Main owns the authoritative workspace: it mutates the workspace and emits a
//! [`WorkspaceDeltaUpdate`] for every change. Render holds a replica and applies
//! the same stream in order, so after applying an update both sides hold equal
//! workspaces. The initial copy travels as one whole [`Workspace`]; a divergent
//! replica is replaced by another whole workspace, never repaired by guessing.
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
//! Because divergence is silent, every replica can be fingerprinted with
//! [`Workspace::sync_hash`]. Tests and debug builds compare the two hashes to
//! detect a desync and bisect the update that caused it. The hash is
//! deterministic and covers the documents, the worlds, the vacant slots and the
//! free lists, so equal hashes mean the same future slot allocation.
//!
//! The content registries are session-wide and arrive once in
//! [`crate::proto::ServerToClient::Welcome`]; neither a whole workspace nor a
//! document insertion repeats them on the wire. The replica builds each
//! [`World`](crate::world::World) with the registry of the welcome message.

use ccineud_util::id::Id;
use ccineud_util::str::Str;

use super::chunk::TilePos;
use super::{Document, DocumentStatus, Element, Line, Net, Workspace};
use crate::registry::tile::TileStateId;

/// SCAFFOLDING ITEM
///
/// Deterministic digest of a whole [`Workspace`].
///
/// Two replicas that were kept in sync produce the same hash. Any difference —
/// a document, an object field, a terrain tile, a vacant slot or a free-list
/// link — changes it, which is what makes a lost update detectable even though
/// [`Id`](ccineud_util::id::Id) handles themselves cannot tell that they point
/// at the wrong object.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct WorkspaceHash([u8; 32]);

impl Workspace {
    /// SCAFFOLDING ITEM
    ///
    /// Computes the fingerprint of this replica.
    ///
    /// The walk is deterministic and non-recursive: documents in slot order,
    /// then each world's terrain, nets, elements and lines in slot order,
    /// including vacant slots and the free-list links. Floats enter by bit
    /// pattern, so two runs and two platforms agree. This is a diagnostic and
    /// test aid; it is not saved and never travels in the delta stream.
    pub fn sync_hash(&self) -> WorkspaceHash {
        let _ = self;
        todo!("fold the document slabs and every world into a workspace digest")
    }
}

/// SCAFFOLDING ITEM
///
/// One atomic change of the workspace, emitted by main and applied by render.
///
/// Tags are append-only on the wire: a released tag is never reused or
/// reordered, and removing a variant leaves a hole. A document carried by
/// [`WorkspaceDeltaUpdate::DocumentInserted`] includes its terrain (source and
/// dirty chunks), its object arenas (with vacant slots and free lists) and its
/// tab metadata. The content registry is never part of the message.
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
        /// Document body, including terrain, arenas and tab metadata.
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
    /// One terrain tile was painted.
    ///
    /// The containing chunk is materialized on both sides, so the receiver's
    /// save set stays equal to main's.
    Tile {
        /// Tile position in the infinite map.
        pos: TilePos,
        /// New state.
        state: TileStateId,
    },
}
