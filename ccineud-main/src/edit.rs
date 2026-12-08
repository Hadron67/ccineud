//! Validation and application of client edit proposals.
//!
//! A client expresses edits as [`WorkspaceDeltaUpdate`] proposals. Main is the
//! only applier: it checks every proposal against the registry, the current
//! world and the document lifecycle, applies what it accepts to the
//! authoritative workspace, updates the circuit and bindings, and marks the
//! document dirty. Rejection leaves the world untouched and produces a
//! diagnostic for the originating session.
//!
//! ## Pipeline
//!
//! 1. resolve the target document; a vacant slot or a document still loading is
//!    rejected;
//! 2. validate the proposal: definition keys exist, handles are occupied,
//!    ports/waypoints are in range, parameter types and defaults are legal, a
//!    line's endpoints belong to different elements, an element is not removed
//!    while a line references it; authoritative fields such as lifecycle and
//!    status are not writable from a client;
//! 3. apply the change to the shared object world;
//! 4. update the affected bindings and core netlist (whole element, line group
//!    or net rebind) and commit the circuit;
//! 5. mark the document dirty and emit the accepted change, normalized by main
//!    when needed, as the authoritative delta;
//! 6. a running document is *not* paused by an edit: the next step uses the new
//!    netlist, which may produce a transient.
//!
//! Tile edits are not object deltas (a [`WorldDeltaUpdate`] has no tile
//! variant). They travel as [`TerrainEdit`] values and are applied to the
//! authoritative chunk map; only already loaded chunks accept them.
//!
//! ## Undo
//!
//! Only construction edits enter the undo stack. Parameter changes and switch
//! actions do not, because reverting a switch would change the simulated state
//! behind the user's back. The stack stores the inverse authoritative delta of
//! each accepted build edit.

use ccineud_common::proto::c2s::TerrainEdit;
use ccineud_common::proto::s2c::{DiagnosticWire, Severity};
use ccineud_common::proto::ObjectRef;
use ccineud_common::world::sync::{WorkspaceDeltaUpdate, WorldDeltaUpdate};
use ccineud_common::world::terrain::TerrainError;
use ccineud_common::world::WorldError;
use ccineud_common::world::{DocId, DocumentStatus};

use crate::assemble::AssemblyError;
use crate::world::{ServerWorkspace, WorkspaceError};

/// Failure of one proposal.
///
/// All variants are recoverable: the originating session receives a diagnostic,
/// the authoritative workspace stays as it was, and other sessions are not
/// disturbed.
#[derive(Debug)]
pub enum EditError {
    /// The document slot is vacant.
    DocVacant,
    /// The document is still loading or its runtime is missing.
    DocNotEditable,
    /// The delta targets a field the client may not write.
    ReadOnlyField(&'static str),
    /// The delta does not fit the document it names.
    MismatchedTarget(&'static str),
    /// A definition key does not exist in the registry.
    UnknownDefinition,
    /// The object handle addresses a vacant slot.
    ObjectVacant,
    /// A world-level structural check failed.
    World(WorldError),
    /// The affected circuit update failed.
    Assembly(AssemblyError),
    /// A tile edit addressed a chunk that is not loaded.
    Terrain(TerrainError),
    /// A workspace invariant would be violated.
    Workspace(WorkspaceError),
    /// No edit is available to undo or redo.
    NothingToUndo,
}

impl core::fmt::Display for EditError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            EditError::DocVacant => f.write_str("document does not exist"),
            EditError::DocNotEditable => f.write_str("document is not editable"),
            EditError::ReadOnlyField(field) => write!(f, "{field} cannot be edited by a client"),
            EditError::MismatchedTarget(message) => f.write_str(message),
            EditError::UnknownDefinition => f.write_str("definition is not in the registry"),
            EditError::ObjectVacant => f.write_str("object handle addresses a vacant slot"),
            EditError::World(error) => write!(f, "world edit rejected: {error}"),
            EditError::Assembly(error) => write!(f, "circuit update failed: {error}"),
            EditError::Terrain(error) => write!(f, "terrain edit rejected: {error}"),
            EditError::Workspace(error) => write!(f, "workspace error: {error}"),
            EditError::NothingToUndo => f.write_str("nothing to undo or redo"),
        }
    }
}

/// Result of applying one batch of proposals or commands.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ApplyOutcome {
    /// Accepted changes, in application order.
    ///
    /// These are authoritative values: they are broadcast to every ready
    /// session, and the originating client applies them exactly like any other
    /// authoritative change.
    pub applied: Vec<WorkspaceDeltaUpdate>,
    /// Diagnostics for the originating session, one per rejected item.
    pub diagnostics: Vec<DiagnosticWire>,
    /// Whether an accepted change modified a document's world.
    pub dirty: bool,
}

impl ApplyOutcome {
    /// Whether every proposed change was accepted.
    pub fn is_empty(&self) -> bool {
        self.applied.is_empty() && self.diagnostics.is_empty()
    }
}

/// One entry of the undo stack.
///
/// `inverse` reconstructs the state before the edit, expressed in the same
/// authoritative delta form the clients understand. It is applied like any other
/// authored change, so undo and redo need no special protocol path beyond the
/// command itself.
#[derive(Clone, Debug, PartialEq)]
pub struct UndoEntry {
    /// Document the edit belongs to.
    pub doc: DocId,
    /// Change that undoes the edit.
    pub inverse: Vec<WorkspaceDeltaUpdate>,
}

/// Bounded undo/redo history of construction edits.
///
/// The stack is shared by all documents; entries are ordered by application
/// time. Pushing a new entry truncates the redo branch. `cursor` is the number of
/// entries currently applied, so `entries[..cursor]` is undoable and
/// `entries[cursor..]` is redoable.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UndoStack {
    /// All entries, oldest first.
    pub entries: Vec<UndoEntry>,
    /// Number of entries currently applied.
    pub cursor: usize,
    /// Maximum number of retained entries; older ones are dropped.
    pub limit: usize,
}

impl UndoStack {
    /// Builds an empty stack with the given history limit.
    pub fn new(limit: usize) -> UndoStack {
        UndoStack {
            entries: Vec::new(),
            cursor: 0,
            limit,
        }
    }

    /// Records one accepted construction edit.
    ///
    /// The redo branch is discarded. An entry that would exceed the limit drops
    /// the oldest one.
    pub fn record(&mut self, doc: DocId, inverse: Vec<WorkspaceDeltaUpdate>) {
        let _ = (self, doc, inverse);
        todo!("truncate the redo branch and push the inverse")
    }

    /// Takes the latest applied entry and moves the cursor back.
    pub fn pop(&mut self) -> Option<UndoEntry> {
        let _ = self;
        todo!("move the cursor back and return the entry")
    }

    /// Takes the next redoable entry and moves the cursor forward.
    pub fn redo(&mut self) -> Option<UndoEntry> {
        let _ = self;
        todo!("move the cursor forward and return the entry")
    }

    /// Drops every entry of one document, used when the document closes.
    pub fn forget_document(&mut self, doc: DocId) {
        let _ = (self, doc);
        todo!("retain only entries of other documents and fix the cursor")
    }
}

/// Edit subsystem of the main loop.
///
/// The subsystem owns only the undo history. It borrows the authoritative
/// workspace for the duration of one call, applies one batch atomically, and
/// returns the authoritative deltas to broadcast.
#[derive(Debug)]
pub struct EditSystem {
    /// History of construction edits.
    pub undo: UndoStack,
}

impl Default for EditSystem {
    /// Builds the subsystem with the default history limit.
    fn default() -> EditSystem {
        EditSystem::new()
    }
}

impl EditSystem {
    /// Builds the subsystem with the default history limit.
    pub fn new() -> EditSystem {
        EditSystem {
            undo: UndoStack::new(256),
        }
    }

    /// Validates and applies one batch of client proposals to one document.
    ///
    /// The batch is applied item by item in order. An item that fails produces a
    /// diagnostic and is skipped; the changes accepted before it stay applied.
    /// This follows the protocol: main is the serialization point, and a failed
    /// proposal does not roll back an unrelated earlier one. The document is
    /// dirty if at least one item was accepted.
    pub fn apply_proposal(
        &mut self,
        workspace: &mut ServerWorkspace,
        doc: DocId,
        updates: &[WorkspaceDeltaUpdate],
    ) -> ApplyOutcome {
        let _ = (workspace, doc, updates);
        todo!("validate and apply the proposal batch item by item")
    }

    /// Applies tile edits to the authoritative terrain of one document.
    ///
    /// The document must exist and be editable. Each edit is applied in order;
    /// an edit that fails (unknown state, chunk not loaded) is reported and the
    /// remaining edits still run. Accepted edits are recorded in the chunk map's
    /// pending list for the terrain stream; the returned `applied` list is always
    /// empty, because tile changes never enter the object delta stream.
    pub fn apply_terrain_edits(
        &mut self,
        workspace: &mut ServerWorkspace,
        doc: DocId,
        edits: &[TerrainEdit],
    ) -> ApplyOutcome {
        let _ = (workspace, doc, edits);
        todo!("validate the tile states and paint the authoritative chunks")
    }

    /// Undoes the latest accepted construction edit of one document.
    ///
    /// Entries of other documents are skipped but not removed; the stack is
    /// global so the user gets a single chronological history. Nothing to undo
    /// yields a diagnostic.
    pub fn undo(&mut self, workspace: &mut ServerWorkspace, doc: DocId) -> ApplyOutcome {
        let _ = (workspace, doc);
        todo!("find the latest entry of the document and apply its inverse")
    }

    /// Reapplies the most recently undone edit of one document.
    pub fn redo(&mut self, workspace: &mut ServerWorkspace, doc: DocId) -> ApplyOutcome {
        let _ = (workspace, doc);
        todo!("find the next redoable entry of the document and apply it")
    }

    /// Marks a document dirty and updates its shared tab metadata.
    ///
    /// Called after an accepted edit. The returned delta is the
    /// `DocumentUpdated` that every session must apply; the caller broadcasts it
    /// together with the world changes.
    pub fn mark_dirty(
        &mut self,
        workspace: &mut ServerWorkspace,
        doc: DocId,
    ) -> Option<WorkspaceDeltaUpdate> {
        let _ = (workspace, doc);
        todo!("set the dirty flag and build the shared update")
    }

    /// Checks the document lifecycle before any edit.
    ///
    /// A vacant slot, a loading document or a document without a runtime is not
    /// editable. A faulted document remains editable: `Faulted` only means the
    /// simulation cannot continue.
    pub fn ensure_editable(
        workspace: &ServerWorkspace,
        doc: DocId,
    ) -> Result<&ccineud_common::world::SharedDocumentPart, EditError> {
        let _ = (workspace, doc);
        todo!("resolve the document and check its status")
    }

    /// Validates one world-level delta against the registry and the current
    /// world.
    ///
    /// Insertions must land in a vacant slot, updates on an occupied one, and
    /// removals must not leave a line or waypoint referencing the removed
    /// object. The check is non-recursive and reads the world only; it is the
    /// single place that decides what a client may change.
    pub fn validate_world_update(
        world: &ccineud_common::world::World,
        update: &WorldDeltaUpdate,
    ) -> Result<(), EditError> {
        let _ = (world, update);
        todo!("check the handle, the definition reference and the structural preconditions")
    }

    /// Converts one edit error into a wire diagnostic.
    ///
    /// The message is a fallback: clients localize by the stable code. The
    /// `target` is the object the client should highlight, when known.
    pub fn diagnostic(error: &EditError, target: Option<ObjectRef>, time: f64) -> DiagnosticWire {
        let _ = (error, target);
        DiagnosticWire {
            severity: Severity::Alarm,
            code: 0,
            message: error.to_string().into_boxed_str(),
            target,
            time,
        }
    }

    /// Marks a document's shared simulation status.
    ///
    /// Kept here because an edit may fault or repair a document; the returned
    /// delta is broadcast by the sync phase.
    pub fn set_status(
        workspace: &mut ServerWorkspace,
        doc: DocId,
        status: DocumentStatus,
    ) -> Option<WorkspaceDeltaUpdate> {
        let _ = (workspace, doc, status);
        todo!("update the shared status and build the delta")
    }
}
