//! SCAFFOLDING ITEM
//!
//! Synchronisation of the shared [`Workspace`](crate::world::Workspace) between
//! main and render.
//!
//! Main owns the authoritative workspace: it mutates the workspace and emits a
//! [`WorkspaceDeltaUpdate`] for every change. Render holds a replica and applies
//! the same stream in order, so after applying an update both sides hold equal
//! workspaces. The replica starts empty; the initial copy is simply the stream
//! that inserts every document and object, so a full resync replays the current
//! stream with the same ids (see
//! [`crate::proto::ClientToServer::RequestWorkspace`]) instead of guessing.
//!
//! Updates carry the world's own data types instead of a wire projection. World
//! objects embed their neighbours' [`Id`](ccineud_util::id::Id)s, so the two
//! replicas must keep the same slab layout: insertions and removals are applied
//! in the order main emits them, and both sides use the same slot allocator.
//! This is also why a full document can be shipped as a [`Document`].
//!
//! Identity is separate from storage: a slot handle
//! ([`Id`](ccineud_util::id::Id)) is local and is reused after a removal, while
//! [`ObjId`] names the logical object. Main assigns an id when it inserts an
//! object and retires it when the object is removed; render keeps the
//! `Id <-> ObjId` table for its replica. Commands, selections and diagnostics
//! use [`ObjId`], so a stale message cannot address an unrelated object that
//! reused the slot. Undo/redo restores the logical object and keeps its id even
//! when it lands in a different slot.
//!
//! The content registries are session-wide and arrive once in
//! [`crate::proto::ServerToClient::Welcome`]; neither the initial insertion
//! stream nor a document insertion repeats them on the wire. The replica builds
//! each [`World`](crate::world::World) with the registry of the welcome message.

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;

use ccineud_util::str::Str;

use super::chunk::TilePos;
use super::{Document, DocumentStatus, Element, Line, Net};
use crate::registry::tile::TileStateId;

/// SCAFFOLDING ITEM
///
/// Stable identity of one logical object of the workspace.
///
/// The arena handle ([`Id`](ccineud_util::id::Id)) is a local slot that may be
/// reused after the object is removed. `ObjId` is assigned once by main, is
/// never reused and is never saved; it is the identity used by
/// [`WorkspaceDeltaUpdate`], by commands, selections and diagnostics. `T` only
/// tags the kind of object.
pub struct ObjId<T> {
    index: u32,
    _marker: PhantomData<T>,
}

impl<T> ObjId<T> {
    /// SCAFFOLDING ITEM
    ///
    /// Wraps a raw id. Only main allocates ids; a replica must never mint one.
    pub const fn new(index: u32) -> ObjId<T> {
        ObjId {
            index,
            _marker: PhantomData,
        }
    }

    /// SCAFFOLDING ITEM
    ///
    /// Raw id.
    pub const fn index(self) -> u32 {
        self.index
    }
}

impl<T> Clone for ObjId<T> {
    /// SCAFFOLDING ITEM
    ///
    /// Ids are plain indices; cloning copies the index.
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for ObjId<T> {}

impl<T> PartialEq for ObjId<T> {
    /// SCAFFOLDING ITEM
    ///
    /// Two ids are equal when their indices are equal, whatever `T` is.
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
    }
}

impl<T> Eq for ObjId<T> {}

impl<T> PartialOrd for ObjId<T> {
    /// SCAFFOLDING ITEM
    ///
    /// Orders by index.
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<T> Ord for ObjId<T> {
    /// SCAFFOLDING ITEM
    ///
    /// Orders by index.
    fn cmp(&self, other: &Self) -> Ordering {
        self.index.cmp(&other.index)
    }
}

impl<T> Hash for ObjId<T> {
    /// SCAFFOLDING ITEM
    ///
    /// Hashes the index only.
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.index.hash(state);
    }
}

impl<T> fmt::Debug for ObjId<T> {
    /// SCAFFOLDING ITEM
    ///
    /// Prints the id without requiring `T: Debug`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ObjId").field(&self.index).finish()
    }
}

/// SCAFFOLDING ITEM
///
/// One atomic change of the workspace, emitted by main and applied by render.
///
/// Tags are append-only on the wire: a released tag is never reused or
/// reordered, and removing a variant leaves a hole. A document carried by
/// [`WorkspaceDeltaUpdate::DocumentInserted`] includes its terrain (source and
/// dirty chunks) and tab metadata but no objects yet; its object arenas are
/// filled by [`WorkspaceDeltaUpdate::World`] inserts. The content registry is
/// never part of the message.
///
/// A replica starts empty. Applying the complete insertion stream of main
/// rebuilds the same workspace with the same [`ObjId`]s, which is also how a
/// full resync works: the client drops its replica and replays the stream.
#[derive(Clone, Debug, PartialEq)]
pub enum WorkspaceDeltaUpdate {
    /// A new document was opened.
    ///
    /// The document body has complete terrain and empty object arenas; its
    /// elements, lines and nets follow as [`WorkspaceDeltaUpdate::World`]
    /// inserts, which carry the stable ids. The document occupies the next free
    /// document slot.
    DocumentInserted {
        /// Stable id of the document.
        doc: ObjId<Document>,
        /// Document body, including the terrain and the empty arenas.
        document: Box<Document>,
    },
    /// A document was closed; its slot becomes vacant on both sides.
    DocumentRemoved {
        /// Stable id of the document.
        doc: ObjId<Document>,
    },
    /// The tab metadata of a document changed (rename, save-as, dirty flag).
    DocumentUpdated {
        /// Stable id of the document.
        doc: ObjId<Document>,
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
        /// Stable id of the document.
        doc: ObjId<Document>,
        /// New phase.
        status: DocumentStatus,
    },
    /// The active document changed; `None` means the start page.
    OpenedDocument(Option<ObjId<Document>>),
    /// One incremental change inside one document's world.
    World {
        /// The document that owns the world.
        doc: ObjId<Document>,
        /// The change.
        update: WorldDeltaUpdate,
    },
}

/// SCAFFOLDING ITEM
///
/// One atomic change inside the world of one document.
///
/// An update never carries the document id: it is always applied to the world of
/// the document named by the enclosing [`WorkspaceDeltaUpdate::World`]. Insert
/// variants are mirrored so that slot reuse on both sides stays in step; update
/// variants carry the whole object because one structural edit usually changes
/// several fields at once.
#[derive(Clone, Debug, PartialEq)]
pub enum WorldDeltaUpdate {
    /// An element was inserted into the next free or reused slot.
    ElementInserted {
        /// Stable id of the element.
        element: ObjId<Element>,
        /// The inserted element.
        value: Element,
    },
    /// An existing element was replaced wholesale (move, rename, parameter or
    /// connection change).
    ElementUpdated {
        /// Stable id of the element.
        element: ObjId<Element>,
        /// The new value.
        value: Element,
    },
    /// An element was removed; its slot becomes vacant.
    ElementRemoved {
        /// Stable id of the element.
        element: ObjId<Element>,
    },
    /// A line was inserted into the next free or reused slot.
    LineInserted {
        /// Stable id of the line.
        line: ObjId<Line>,
        /// The inserted line.
        value: Line,
    },
    /// An existing line was replaced wholesale (endpoints, route, parameters).
    LineUpdated {
        /// Stable id of the line.
        line: ObjId<Line>,
        /// The new value.
        value: Line,
    },
    /// A line was removed; its slot becomes vacant.
    LineRemoved {
        /// Stable id of the line.
        line: ObjId<Line>,
    },
    /// A net was inserted.
    NetInserted {
        /// Stable id of the net.
        net: ObjId<Net>,
        /// The inserted net.
        value: Net,
    },
    /// An existing net was replaced (a terminal connected or detached).
    NetUpdated {
        /// Stable id of the net.
        net: ObjId<Net>,
        /// The new value.
        value: Net,
    },
    /// A net was removed because it became empty.
    NetRemoved {
        /// Stable id of the net.
        net: ObjId<Net>,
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
