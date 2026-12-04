//! The workspace: the open documents, the active tab and `DocId` allocation.
//!
//! The workspace owns document lifetime and activation only; it never
//! interprets a world. Tab order is renderer state and does not live here: the
//! documents iterate in `DocId` order, and closing the active document picks
//! the next one by the fixed rule (smallest larger id, else largest smaller id,
//! else none).

use std::collections::BTreeMap;

use ccineud_common::proto::{DocId, DocInfo, DocState, EditorKind, FileId, FileKind};
use ccineud_util::{Id, Slab};

use crate::loading::LoadingJob;
use crate::session::GameSession;

/// The body of a document: either a construction job or a live session.
///
/// The session is much larger than a loading job; keeping it inline matches the
/// document's shape and avoids an extra indirection on every access.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum DocBody {
    /// The document is being built; its construction output lives in the job.
    Loading {
        /// The construction job.
        job: LoadingJob,
    },
    /// The document is loaded.
    Loaded {
        /// Its session.
        session: GameSession,
    },
}

impl DocBody {
    /// Whether the document is loaded.
    pub fn is_loaded(&self) -> bool {
        matches!(self, DocBody::Loaded { .. })
    }

    /// The session, when loaded.
    pub fn session(&self) -> Option<&GameSession> {
        match self {
            DocBody::Loaded { session } => Some(session),
            DocBody::Loading { .. } => None,
        }
    }

    /// The session mutably, when loaded.
    pub fn session_mut(&mut self) -> Option<&mut GameSession> {
        match self {
            DocBody::Loaded { session } => Some(session),
            DocBody::Loading { .. } => None,
        }
    }

    /// The construction job, when loading.
    pub fn job(&self) -> Option<&LoadingJob> {
        match self {
            DocBody::Loading { job } => Some(job),
            DocBody::Loaded { .. } => None,
        }
    }

    /// The construction job mutably, when loading.
    pub fn job_mut(&mut self) -> Option<&mut LoadingJob> {
        match self {
            DocBody::Loading { job } => Some(job),
            DocBody::Loaded { .. } => None,
        }
    }
}

/// One open document = one tab = one file.
#[derive(Debug)]
pub struct Document {
    /// Open-instance identity, allocated by the workspace.
    pub id: DocId,
    /// File kind.
    pub kind: FileKind,
    /// Editor that opened it.
    pub editor: EditorKind,
    /// Display title.
    pub title: String,
    /// Bound file; `None` for an unnamed document.
    pub file: Option<FileId>,
    /// Document state.
    pub state: DocState,
    /// Epoch bumped by every successful persistent change.
    pub dirty_epoch: u64,
    /// Epoch captured by the last successful write.
    pub saved_epoch: u64,
    /// Renderer UI blob cached for this document.
    pub ui_blob: Vec<u8>,
    /// Loading job or session.
    pub body: DocBody,
}

impl Document {
    /// Whether the document has unsaved changes.
    pub fn dirty(&self) -> bool {
        self.dirty_epoch != self.saved_epoch
    }

    /// Marks a persistent change.
    pub fn touch(&mut self) {
        self.dirty_epoch = self.dirty_epoch.wrapping_add(1);
    }

    /// The session, when loaded.
    pub fn session(&self) -> Option<&GameSession> {
        self.body.session()
    }

    /// The session mutably, when loaded.
    pub fn session_mut(&mut self) -> Option<&mut GameSession> {
        self.body.session_mut()
    }

    /// The glass `DocInfo` sent to the renderer.
    pub fn info(&self) -> DocInfo {
        DocInfo {
            doc: self.id,
            kind: self.kind,
            editor: self.editor,
            title: self.title.clone(),
            file: self.file,
            state: self.state,
            dirty: self.dirty(),
        }
    }
}

/// The open documents of the process.
#[derive(Debug)]
pub struct Workspace {
    docs: Slab<Document>,
    by_id: BTreeMap<DocId, Id<Document>>,
    active: Option<Id<Document>>,
    next_doc: u64,
}

impl Default for Workspace {
    fn default() -> Workspace {
        Workspace::new()
    }
}

impl Workspace {
    /// An empty workspace (the start page).
    pub fn new() -> Workspace {
        Workspace {
            docs: Slab::new(),
            by_id: BTreeMap::new(),
            active: None,
            next_doc: 0,
        }
    }

    /// Allocates the next document id.
    pub fn alloc_id(&mut self) -> DocId {
        let id = DocId(self.next_doc);
        self.next_doc = self.next_doc.saturating_add(1);
        id
    }

    /// Inserts a document (its `id` must come from [`Workspace::alloc_id`]).
    pub fn insert(&mut self, document: Document) -> Id<Document> {
        let id = document.id;
        let handle = Id::new(self.docs.insert(document));
        self.by_id.insert(id, handle);
        handle
    }

    /// The document handle of an id.
    pub fn handle(&self, id: DocId) -> Option<Id<Document>> {
        self.by_id.get(&id).copied()
    }

    /// A document by id.
    pub fn get(&self, id: DocId) -> Option<&Document> {
        self.by_id.get(&id).and_then(|h| self.docs.get(h.index()))
    }

    /// A document by id, mutably.
    pub fn get_mut(&mut self, id: DocId) -> Option<&mut Document> {
        let handle = self.handle(id)?;
        self.docs.get_mut(handle.index())
    }

    /// A document by handle.
    pub fn by_handle(&self, handle: Id<Document>) -> Option<&Document> {
        self.docs.get(handle.index())
    }

    /// A document by handle, mutably.
    pub fn by_handle_mut(&mut self, handle: Id<Document>) -> Option<&mut Document> {
        self.docs.get_mut(handle.index())
    }

    /// Number of open documents.
    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    /// Whether the workspace is empty (the start page).
    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    /// Documents in `DocId` order.
    pub fn iter(&self) -> impl Iterator<Item = (DocId, &Document)> + '_ {
        self.by_id
            .iter()
            .filter_map(move |(id, handle)| self.docs.get(handle.index()).map(|doc| (*id, doc)))
    }

    /// Document ids in ascending order.
    pub fn ids(&self) -> Vec<DocId> {
        self.by_id.keys().copied().collect()
    }

    /// The `DocInfo` list for a `Workspace` message, in `DocId` order.
    pub fn infos(&self) -> Vec<DocInfo> {
        self.iter().map(|(_, doc)| doc.info()).collect()
    }

    /// The active document id.
    pub fn active(&self) -> Option<DocId> {
        self.active
            .and_then(|handle| self.docs.get(handle.index()))
            .map(|doc| doc.id)
    }

    /// The active document.
    pub fn active_doc(&self) -> Option<&Document> {
        self.active.and_then(|handle| self.docs.get(handle.index()))
    }

    /// The active document, mutably.
    pub fn active_doc_mut(&mut self) -> Option<&mut Document> {
        let handle = self.active?;
        self.docs.get_mut(handle.index())
    }

    /// Makes a document active; returns whether it exists.
    pub fn activate(&mut self, id: DocId) -> bool {
        match self.handle(id) {
            Some(handle) => {
                self.active = Some(handle);
                true
            }
            None => false,
        }
    }

    /// Removes a document and reactivates by the fixed rule.
    pub fn remove(&mut self, id: DocId) -> Option<Document> {
        let handle = self.handle(id)?;
        self.by_id.remove(&id);
        let removed = self.docs.remove(handle.index());
        if self.active == Some(handle) {
            self.active = self.next_active(id);
        }
        removed
    }

    /// The next active document after removing `removed`: the smallest larger
    /// id, else the largest smaller id, else none.
    fn next_active(&self, removed: DocId) -> Option<Id<Document>> {
        if let Some((_, handle)) = self.by_id.range(removed..).next() {
            return Some(*handle);
        }
        self.by_id
            .range(..removed)
            .next_back()
            .map(|(_, handle)| *handle)
    }

    /// Whether any open document has unsaved changes.
    pub fn any_dirty(&self) -> bool {
        self.iter().any(|(_, doc)| doc.dirty())
    }
}
