//! Edit commands, their validation and the undo stack.
//!
//! A `Cmd` message is one command batch: the operations are applied in order,
//! the first failure stops the batch (already applied operations are kept), and
//! the batch is committed once (`finish_edits`). Only construction commands
//! enter the undo stack; runtime operations never do.
//!
//! The batch records, per touched object, the state before and after. That
//! summary produces the `WorldDelta` (one operation per object, in first-touch
//! order) and the per-command undo entries (one entry per successful command,
//! with an index-aligned forward/inverse pair).

pub mod clipboard;
pub mod place;
pub mod undo;

pub use clipboard::Clipboard;

use std::collections::{BTreeMap, BTreeSet};

use ccineud_common::proto::{
    CmdOp, LogKind, ObjId, ObjKind, ObjRef, RouteNodeWire, RuntimeOp,
};
use ccineud_common::registry::{
    ChunkKey, ConductorType, Dims, GroupId, ParamSet, Registry, Role, StateSet, StateValue, Tile,
    TileRect,
};
use ccineud_core::diag::Diagnostics;
use ccineud_core::world::World;
use ccineud_util::Id;

use crate::assemble::{self, AssembleError, Assembly};
use crate::error::ErrorCode;
use crate::game::SolverState;
use crate::model::create::{self, ElementSpec, LineSpec, PropSpec};
use crate::model::{
    layout, line_groups, params, Bundle, BundleMember, Element, Line, Pin, PortRef, RouteNode,
    WorldModel,
};
use crate::session::GameSession;

use undo::{capture, ObjBlob, TilePatch, Tombstone, UndoEntry, UndoItem, UndoStack};

/// One failed command: the batch stops here.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct EditFailure {
    /// Index inside the batch.
    pub cmd_index: u32,
    /// Stable error code.
    pub code: ErrorCode,
}

/// The kind of a model change reported to the renderer.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    /// Object added.
    Add,
    /// Object removed.
    Remove,
    /// Object updated.
    Update,
}

/// One model change of a committed batch.
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectChange {
    /// Object kind.
    pub kind: ObjKind,
    /// Object id.
    pub obj: ObjId,
    /// What happened.
    pub change: ChangeKind,
    /// Full object on add/update.
    pub blob: Option<ObjBlob>,
}

/// The result of one finished command batch.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EditOutcome {
    /// The first failing command, if any.
    pub error: Option<EditFailure>,
    /// Model version after the commit.
    pub version: u64,
    /// Model changes in first-touch order.
    pub changes: Vec<ObjectChange>,
    /// Chunks whose terrain the renderer must refresh.
    pub tile_chunks: Vec<ChunkKey>,
    /// Whether an object/assembly change was committed.
    pub model_changed: bool,
    /// Whether tile overrides changed.
    pub tiles_changed: bool,
    /// Whether the derived document state changed (solver state).
    pub state_changed: bool,
}

impl EditOutcome {
    /// The objects created by the batch, in change order.
    pub fn created(&self) -> Vec<ObjRef> {
        self.changes
            .iter()
            .filter(|change| change.change == ChangeKind::Add)
            .map(|change| ObjRef {
                kind: change.kind,
                obj: change.obj,
            })
            .collect()
    }
}

/// The result of one finished runtime-operation batch.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OpsOutcome {
    /// The first failing operation, if any.
    pub error: Option<EditFailure>,
    /// Model version after the commit.
    pub version: u64,
    /// Model changes (state writes only).
    pub changes: Vec<ObjectChange>,
    /// Whether a state slot was written.
    pub state_changed: bool,
    /// Whether speed/pause/load level changed.
    pub run_changed: bool,
    /// Whether the derived document state changed.
    pub doc_state_changed: bool,
}

/// One object state before and after a batch.
struct StatePair {
    first: Option<Tombstone>,
    last: Option<Tombstone>,
}

/// The recording scratchpad of one batch.
#[derive(Default)]
struct Batch {
    /// First-touch order.
    order: Vec<ObjId>,
    /// State before/after per object.
    states: BTreeMap<ObjId, StatePair>,
    /// Elements whose core unit must be rebuilt.
    rebuild: BTreeSet<Id<Element>>,
    /// Lines/pins/groups changed: re-identify and refresh group units.
    assembly_dirty: bool,
    /// Chunks with changed tiles.
    tiles: BTreeSet<ChunkKey>,
    /// A construction command was accepted even though it changed no field
    /// (moving an object to the same place): it still bumps the model version
    /// and pushes one undo entry, unlike a state no-op.
    forced: bool,
}

impl Batch {
    fn observe(&mut self, obj: ObjId, before: Option<Tombstone>, after: Option<Tombstone>) {
        let entry = self.states.entry(obj).or_insert_with(|| {
            self.order.push(obj);
            StatePair {
                first: before.clone(),
                last: None,
            }
        });
        entry.last = after;
    }

    fn changed(&self) -> bool {
        self.forced || self.states.values().any(|state| state.first != state.last)
    }

    fn elements(&self) -> BTreeSet<Id<Element>> {
        let mut elements = self.rebuild.clone();
        for state in self.states.values() {
            if state
                .first
                .as_ref()
                .map(|tombstone| tombstone.kind)
                .or_else(|| state.last.as_ref().map(|tombstone| tombstone.kind))
                != Some(ObjKind::Element)
            {
                continue;
            }
            if let Some(tombstone) = &state.last {
                if tombstone.value.is_some() {
                    elements.insert(Id::new(tombstone.slot));
                }
            }
            if let Some(tombstone) = &state.first {
                if tombstone.value.is_some() {
                    elements.insert(Id::new(tombstone.slot));
                }
            }
        }
        elements
    }

    fn changes(&self) -> Vec<ObjectChange> {
        let mut changes = Vec::new();
        for obj in &self.order {
            let state = match self.states.get(obj) {
                Some(state) => state,
                None => continue,
            };
            if state.first == state.last {
                continue;
            }
            match (&state.first, &state.last) {
                (None, Some(after)) => changes.push(ObjectChange {
                    kind: after.kind,
                    obj: *obj,
                    change: ChangeKind::Add,
                    blob: after.value.clone(),
                }),
                (Some(before), None) => changes.push(ObjectChange {
                    kind: before.kind,
                    obj: *obj,
                    change: ChangeKind::Remove,
                    blob: None,
                }),
                (Some(before), Some(after)) => {
                    if before.value == after.value {
                        continue;
                    }
                    changes.push(ObjectChange {
                        kind: after.kind,
                        obj: *obj,
                        change: ChangeKind::Update,
                        blob: after.value.clone(),
                    });
                }
                (None, None) => {}
            }
        }
        changes
    }
}

/// What one operation applied, before the batch summary is built.
struct Applied {
    /// Tile patch: `(before, after)`.
    tiles: Option<(TilePatch, TilePatch)>,
}

impl Applied {
    fn none() -> Applied {
        Applied { tiles: None }
    }
}

/// The editing context of one session.
#[derive(Debug)]
pub struct EditCtx<'a> {
    /// The model.
    pub model: &'a mut WorldModel,
    /// Content.
    pub registry: &'a Registry,
    /// Core world.
    pub core: &'a mut World,
    /// Assembly map.
    pub assembly: &'a mut Assembly,
    /// Undo stack.
    pub undo: &'a mut UndoStack,
    /// Clipboard.
    pub clipboard: &'a mut Clipboard,
    /// Current solver state, read before and written back by the session.
    pub solver: SolverState,
    /// Last commit diagnostics; written when `finish_edits` rejects the batch.
    pub diagnostics: &'a mut Diagnostics,
    /// Objects created by the operation currently running. Kept on the context
    /// so a partially applied command (paste) still records what it created.
    created: Vec<ObjId>,
    /// One-shot commit injections (testkit only).
    #[cfg(feature = "testkit")]
    pub overrides: &'a mut crate::testkit::TestOverrides,
}

impl EditCtx<'_> {
    /// Applies one batch and commits it once.
    pub fn apply(&mut self, ops: &[CmdOp]) -> EditOutcome {
        let mut batch = Batch::default();
        let mut error = None;
        for (index, op) in ops.iter().enumerate() {
            match self.run_op(op, &mut batch) {
                Ok(()) => {}
                Err(code) => {
                    error = Some(EditFailure {
                        cmd_index: index as u32,
                        code,
                    });
                    break;
                }
            }
        }
        let mut outcome = EditOutcome {
            error,
            ..EditOutcome::default()
        };
        let (skip_commit, reject_commit) = self.take_overrides();
        if batch.assembly_dirty || !batch.rebuild.is_empty() {
            let elements: Vec<Id<Element>> = batch.elements().into_iter().collect();
            let result = assemble::rebuild_dirty(
                self.model,
                self.registry,
                self.core,
                self.assembly,
                &elements,
            );
            let committed = if reject_commit {
                false
            } else if skip_commit {
                // The model and the netlist are edited; the commit stays
                // pending, so `export_state` reports `EditsPending`.
                result.is_ok()
            } else {
                match result {
                    Ok(()) => match self.core.finish_edits() {
                        Ok(_) => {
                            self.diagnostics.clear();
                            true
                        }
                        Err(diagnostics) => {
                            *self.diagnostics = diagnostics;
                            false
                        }
                    },
                    Err(AssembleError::Core(diagnostics)) => {
                        *self.diagnostics = diagnostics;
                        false
                    }
                    Err(AssembleError::Code(ErrorCode::CORE_INVALID))
                    | Err(AssembleError::Code(_)) => false,
                }
            };
            self.finish_commit(batch.changed(), committed, skip_commit, &mut outcome, &batch);
        } else if batch.changed() {
            // Object-only changes (rename, group, bundles) still bump the model
            // version, without touching the netlist.
            self.model.bump_version();
            self.assembly.binding.world_version = self.model.version;
            outcome.version = self.model.version;
            outcome.model_changed = true;
            outcome.changes = batch.changes();
        }
        outcome.tiles_changed = !batch.tiles.is_empty();
        outcome.tile_chunks = batch.tiles.iter().copied().collect();
        outcome
    }

    fn finish_commit(
        &mut self,
        changed: bool,
        committed: bool,
        skip_commit: bool,
        outcome: &mut EditOutcome,
        batch: &Batch,
    ) {
        if changed {
            self.model.bump_version();
            outcome.version = self.model.version;
            outcome.model_changed = true;
        }
        self.assembly.binding.world_version = self.model.version;
        if skip_commit {
            // Pending edits are not a solver failure.
        } else if committed {
            if matches!(self.run_solver(), SolverState::CoreInvalid) {
                self.set_solver(SolverState::Ok);
                outcome.state_changed = true;
            }
        } else if changed {
            self.set_solver(SolverState::CoreInvalid);
            outcome.state_changed = true;
        }
        outcome.changes = batch.changes();
    }

    fn run_solver(&self) -> SolverState {
        self.solver
    }

    #[cfg(feature = "testkit")]
    fn take_overrides(&mut self) -> (bool, bool) {
        let overrides = &mut *self.overrides;
        let result = (overrides.skip_commit, overrides.reject_commit);
        overrides.skip_commit = false;
        overrides.reject_commit = false;
        result
    }

    #[cfg(not(feature = "testkit"))]
    fn take_overrides(&mut self) -> (bool, bool) {
        (false, false)
    }

    fn set_solver(&mut self, state: SolverState) {
        self.solver = state;
    }

    // ---- operation dispatch ----

    fn run_op(&mut self, op: &CmdOp, batch: &mut Batch) -> Result<(), ErrorCode> {
        match op {
            CmdOp::Undo { count } => self.apply_undo(*count, batch),
            CmdOp::Redo { count } => self.apply_redo(*count, batch),
            _ => {
                let touched = self.touched(op)?;
                let before: Vec<(ObjId, Option<Tombstone>)> = touched
                    .iter()
                    .map(|obj| (*obj, capture(self.model, *obj)))
                    .collect();
                let label = label_of(op);
                self.created.clear();
                let result = self.apply_one(op, batch);
                let created = std::mem::take(&mut self.created);
                let applied = match result {
                    Ok(applied) => applied,
                    Err(code) => {
                        self.record_applied(batch, &before, created, Applied::none(), label);
                        return Err(code);
                    }
                };
                let mut forward = Vec::new();
                let mut inverse = Vec::new();
                for (obj, previous) in &before {
                    let obj = *obj;
                    let current = capture(self.model, obj);
                    if *previous != current {
                        batch.observe(obj, previous.clone(), current.clone());
                        let kind = current
                            .as_ref()
                            .or(previous.as_ref())
                            .map(|tombstone| tombstone.kind)
                            .unwrap_or(ObjKind::Prop);
                        forward.push(UndoItem::Object(tombstone_of(&current, obj, kind)));
                        inverse.push(UndoItem::Object(tombstone_of(previous, obj, kind)));
                    }
                }
                for obj in created {
                    let current = capture(self.model, obj);
                    if let Some(tombstone) = current.clone() {
                        batch.observe(obj, None, Some(tombstone.clone()));
                        inverse.push(UndoItem::Object(Tombstone {
                            kind: tombstone.kind,
                            slot: tombstone.slot,
                            obj,
                            value: None,
                        }));
                        forward.push(UndoItem::Object(tombstone));
                    }
                }
                if let Some((old, new)) = applied.tiles {
                    batch.tiles.insert(old.chunk);
                    forward.push(UndoItem::Tiles(new));
                    inverse.push(UndoItem::Tiles(old));
                }
                // Construction commands count as edits even when every field
                // keeps its value; runtime operations do not.
                if forward.is_empty() && forces_change(op) && !before.is_empty() {
                    batch.forced = true;
                    for (obj, previous) in &before {
                        let obj = *obj;
                        let current = capture(self.model, obj);
                        batch.observe(obj, previous.clone(), current.clone());
                        let kind = current
                            .as_ref()
                            .or(previous.as_ref())
                            .map(|tombstone| tombstone.kind)
                            .unwrap_or(ObjKind::Prop);
                        forward.push(UndoItem::Object(tombstone_of(&current, obj, kind)));
                        inverse.push(UndoItem::Object(tombstone_of(previous, obj, kind)));
                    }
                }
                if !forward.is_empty() || !inverse.is_empty() {
                    self.undo.push(UndoEntry {
                        label,
                        forward,
                        inverse,
                    });
                }
                Ok(())
            }
        }
    }

    /// Records the changes of a partially applied command for the batch
    /// summary and the undo stack (no tile patch).
    fn record_applied(
        &mut self,
        batch: &mut Batch,
        before: &[(ObjId, Option<Tombstone>)],
        created: Vec<ObjId>,
        applied: Applied,
        label: &'static str,
    ) {
        let mut forward = Vec::new();
        let mut inverse = Vec::new();
        for (obj, previous) in before {
            let current = capture(self.model, *obj);
            if *previous != current {
                batch.observe(*obj, previous.clone(), current.clone());
                let kind = current
                    .as_ref()
                    .or(previous.as_ref())
                    .map(|tombstone| tombstone.kind)
                    .unwrap_or(ObjKind::Prop);
                forward.push(UndoItem::Object(tombstone_of(&current, *obj, kind)));
                inverse.push(UndoItem::Object(tombstone_of(previous, *obj, kind)));
            }
        }
        for obj in created {
            let current = capture(self.model, obj);
            if let Some(tombstone) = current.clone() {
                batch.observe(obj, None, Some(tombstone.clone()));
                inverse.push(UndoItem::Object(Tombstone {
                    kind: tombstone.kind,
                    slot: tombstone.slot,
                    obj,
                    value: None,
                }));
                forward.push(UndoItem::Object(tombstone));
            }
        }
        if let Some((old, new)) = applied.tiles {
            batch.tiles.insert(old.chunk);
            forward.push(UndoItem::Tiles(new));
            inverse.push(UndoItem::Tiles(old));
        }
        if !forward.is_empty() || !inverse.is_empty() {
            self.undo.push(UndoEntry {
                label,
                forward,
                inverse,
            });
        }
    }

    fn apply_undo(&mut self, count: u32, batch: &mut Batch) -> Result<(), ErrorCode> {
        let objects = self.undo.undo_objects(count);
        let before: Vec<(ObjId, Option<Tombstone>)> = objects
            .iter()
            .map(|obj| (*obj, capture(self.model, *obj)))
            .collect();
        let applied = self.undo.undo(count, self.model);
        self.record_undo_apply(&objects, before, &applied, batch);
        Ok(())
    }

    fn apply_redo(&mut self, count: u32, batch: &mut Batch) -> Result<(), ErrorCode> {
        let objects = self.undo.redo_objects(count);
        let before: Vec<(ObjId, Option<Tombstone>)> = objects
            .iter()
            .map(|obj| (*obj, capture(self.model, *obj)))
            .collect();
        let applied = self.undo.redo(count, self.model);
        self.record_undo_apply(&objects, before, &applied, batch);
        Ok(())
    }

    fn record_undo_apply(
        &mut self,
        objects: &[ObjId],
        before: Vec<(ObjId, Option<Tombstone>)>,
        applied: &undo::UndoApplied,
        batch: &mut Batch,
    ) {
        if applied.is_empty() {
            return;
        }
        batch.assembly_dirty = true;
        // Undo and redo always commit: even an entry that restores identical
        // values counts as a model change (a no-op move still has an entry).
        batch.forced = true;
        for (obj, previous) in before {
            let current = capture(self.model, obj);
            if previous != current {
                batch.observe(obj, previous, current);
            }
        }
        let _ = objects;
        for chunk in applied.tiles.keys() {
            batch.tiles.insert(*chunk);
        }
    }


    // ---- the touched-object pre-scan ----

    /// Objects a command may change: captured before it runs, compared after.
    ///
    /// The pre-scan walks every cascade and cross-reference so that undo sees
    /// the complete before state, not just the object the command names.
    fn touched(&self, op: &CmdOp) -> Result<Vec<ObjId>, ErrorCode> {
        let mut ids = Touched::default();
        match op {
            CmdOp::Place { .. }
            | CmdOp::DrawLine { .. }
            | CmdOp::SetMapEdit { .. }
            | CmdOp::CopySelection { .. }
            | CmdOp::Paste { .. }
            | CmdOp::Undo { .. }
            | CmdOp::Redo { .. } => {}
            CmdOp::Remove { obj } => self.touch_removal(&mut ids, *obj)?,
            CmdOp::MoveDiagram { obj, .. } => {
                let handle = self.element_handle(*obj)?;
                self.touch_element_pins(&mut ids, handle);
            }
            CmdOp::MoveMap { obj, .. } => match self.model.obj(*obj) {
                Some(crate::id::ObjSlot::Element(handle)) => {
                    self.touch_element_graph(&mut ids, handle);
                }
                Some(crate::id::ObjSlot::Prop(_)) => {
                    ids.push(*obj);
                }
                Some(_) => return Err(ErrorCode::ROLE_MISMATCH),
                None => return Err(ErrorCode::UNKNOWN_OBJECT),
            },
            CmdOp::SetParams { obj, .. } => {
                let handle = self.element_handle(*obj)?;
                self.touch_element_graph(&mut ids, handle);
            }
            CmdOp::SetLineParams { line, .. }
            | CmdOp::SetLineRoute { line, .. }
            | CmdOp::SetLineEnds { line, .. } => {
                let handle = self.line_handle(*line)?;
                ids.push_obj(self.model.line_id(handle));
            }
            CmdOp::Rename { obj, .. } => {
                ids.push(*obj);
            }
            CmdOp::SetGroup { members, .. } => {
                for member in members {
                    let obj = self.resolve_ref(member)?;
                    match self.model.obj(obj) {
                        Some(crate::id::ObjSlot::Element(_)) => ids.push(obj),
                        _ => return Err(ErrorCode::ROLE_MISMATCH),
                    }
                }
            }
            CmdOp::AddTap { element, .. } => {
                let handle = self.element_handle(*element)?;
                ids.push_obj(self.model.element_id(handle));
            }
            CmdOp::RemoveTap { tap } => {
                let handle = self.pin_handle(*tap)?;
                self.touch_pin_removal(&mut ids, handle);
            }
            CmdOp::RemoveLine { line } => {
                let handle = self.line_handle(*line)?;
                let obj = self.model.line_id(handle).ok_or(ErrorCode::UNKNOWN_OBJECT)?;
                ids.push(obj);
                self.touch_bundles_of(&mut ids, obj);
            }
            CmdOp::MakeBundle { members, .. } => {
                for member in members {
                    let obj = self.resolve_ref(member)?;
                    ids.push(obj);
                    self.touch_bundles_of(&mut ids, obj);
                }
            }
            CmdOp::SetBundleExpanded { bundle, .. } => {
                ids.push_obj(self.bundle_obj(*bundle)?);
            }
            CmdOp::DissolveBundle { bundle } => {
                let handle = self.bundle_handle(*bundle)?;
                ids.push_obj(self.model.bundle_id(handle));
                self.touch_bundle_members(&mut ids, handle);
            }
        }
        Ok(ids.into_vec())
    }

    fn touch_element_pins(&self, ids: &mut Touched, handle: Id<Element>) {
        let element = match self.model.element(handle) {
            Some(element) => element,
            None => return,
        };
        ids.push_obj(self.model.element_id(handle));
        for pin in element.ports.iter().chain(element.taps.iter()) {
            ids.push_obj(self.model.pin_id(*pin));
        }
    }

    fn touch_element_graph(&self, ids: &mut Touched, handle: Id<Element>) {
        let element = match self.model.element(handle) {
            Some(element) => element.clone(),
            None => return,
        };
        ids.push_obj(self.model.element_id(handle));
        let mut lines = BTreeSet::new();
        for pin in element.ports.iter().chain(element.taps.iter()).copied() {
            ids.push_obj(self.model.pin_id(pin));
            for line in self.model.lines_on_pin(pin) {
                lines.insert(line);
            }
        }
        for (line_handle, line) in self.model.lines() {
            let routed = line.route.iter().any(|node| {
                matches!(node, RouteNode::Tower { tower, .. } if *tower == handle)
            });
            if routed {
                lines.insert(line_handle);
            }
        }
        for line in lines {
            ids.push_obj(self.model.line_id(line));
            self.touch_bundles_of_line(ids, line);
        }
        if let Some(obj) = self.model.element_id(handle) {
            self.touch_bundles_of(ids, obj);
        }
    }

    fn touch_pin_removal(&self, ids: &mut Touched, handle: Id<Pin>) {
        let pin = match self.model.pin(handle) {
            Some(pin) => pin.clone(),
            None => return,
        };
        ids.push_obj(self.model.pin_id(handle));
        ids.push_obj(self.model.element_id(pin.owner));
        for line in self.model.lines_on_pin(handle) {
            ids.push_obj(self.model.line_id(line));
            self.touch_bundles_of_line(ids, line);
        }
        let pin_obj = self.model.pin_id(handle);
        if let Some(pin_obj) = pin_obj {
            self.touch_bundles_of(ids, pin_obj);
        }
    }

    fn touch_removal(&self, ids: &mut Touched, obj: ObjId) -> Result<(), ErrorCode> {
        match self.model.obj(obj) {
            Some(crate::id::ObjSlot::Element(handle)) => {
                self.touch_element_graph(ids, handle);
                Ok(())
            }
            Some(crate::id::ObjSlot::Line(handle)) => {
                ids.push(obj);
                self.touch_bundles_of_line(ids, handle);
                Ok(())
            }
            Some(crate::id::ObjSlot::Prop(_)) => {
                ids.push(obj);
                Ok(())
            }
            Some(crate::id::ObjSlot::Pin(handle)) => {
                self.touch_pin_removal(ids, handle);
                Ok(())
            }
            Some(crate::id::ObjSlot::Bundle(handle)) => {
                ids.push(obj);
                self.touch_bundle_members(ids, handle);
                Ok(())
            }
            None => Err(ErrorCode::UNKNOWN_OBJECT),
        }
    }

    fn touch_bundles_of(&self, ids: &mut Touched, obj: ObjId) {
        for (handle, bundle) in self.model.bundles() {
            let member = match self.model.obj(obj) {
                Some(crate::id::ObjSlot::Element(handle)) => Some(BundleMember::Element(handle)),
                Some(crate::id::ObjSlot::Line(handle)) => Some(BundleMember::Line(handle)),
                Some(crate::id::ObjSlot::Pin(handle)) => Some(BundleMember::Pin(handle)),
                _ => None,
            };
            match member {
                Some(member) if bundle.members.contains(&member) => {
                    ids.push_obj(self.model.bundle_id(handle));
                }
                _ => {}
            }
        }
    }

    fn touch_bundles_of_line(&self, ids: &mut Touched, line: Id<Line>) {
        for (handle, bundle) in self.model.bundles() {
            if bundle.members.contains(&BundleMember::Line(line)) {
                ids.push_obj(self.model.bundle_id(handle));
            }
        }
    }

    fn touch_bundle_members(&self, ids: &mut Touched, handle: Id<Bundle>) {
        let members = match self.model.bundle(handle) {
            Some(bundle) => bundle.members.clone(),
            None => return,
        };
        for member in members {
            match member {
                BundleMember::Element(handle) => {
                    ids.push_obj(self.model.element_id(handle));
                }
                BundleMember::Line(handle) => {
                    ids.push_obj(self.model.line_id(handle));
                }
                BundleMember::Pin(handle) => {
                    ids.push_obj(self.model.pin_id(handle));
                }
            }
        }
    }

    // ---- operation application ----

    fn apply_one(&mut self, op: &CmdOp, batch: &mut Batch) -> Result<Applied, ErrorCode> {
        match op {
            CmdOp::Place {
                def,
                preset,
                diagram,
                map,
                dims,
                params,
                states,
                group,
                name,
            } => self.place(
                *def,
                *preset,
                *diagram,
                *map,
                dims,
                params,
                states,
                *group,
                name,
                batch,
            ),
            CmdOp::Remove { obj } => {
                self.remove(*obj, batch)?;
                Ok(Applied::none())
            }
            CmdOp::MoveDiagram { obj, pos, rot } => {
                self.move_diagram(*obj, *pos, *rot, batch)?;
                Ok(Applied::none())
            }
            CmdOp::MoveMap { obj, tiles, rot } => {
                self.move_map(*obj, *tiles, *rot, batch)?;
                Ok(Applied::none())
            }
            CmdOp::SetMapEdit { chunk, set, clear } => self.set_map_edit(*chunk, set, clear, batch),
            CmdOp::Rename { obj, name } => {
                self.rename(*obj, name)?;
                Ok(Applied::none())
            }
            CmdOp::SetParams { obj, params } => {
                self.set_params(*obj, params, batch)?;
                Ok(Applied::none())
            }
            CmdOp::SetGroup { members, group } => {
                self.set_group(members, *group)?;
                Ok(Applied::none())
            }
            CmdOp::AddTap { element, net, pos } => self.add_tap(*element, *net, *pos, batch),
            CmdOp::RemoveTap { tap } => {
                self.remove_tap(*tap, batch)?;
                Ok(Applied::none())
            }
            CmdOp::DrawLine {
                a,
                b,
                def,
                conductor,
                route,
                params,
            } => self.draw_line(*a, *b, *def, *conductor, route, params, batch),
            CmdOp::RemoveLine { line } => {
                self.remove_line_op(*line, batch)?;
                Ok(Applied::none())
            }
            CmdOp::SetLineParams { line, params } => {
                self.set_line_params(*line, params)?;
                Ok(Applied::none())
            }
            CmdOp::SetLineRoute { line, route } => {
                self.set_line_route(*line, route, batch)?;
                Ok(Applied::none())
            }
            CmdOp::SetLineEnds { line, a, b } => {
                self.set_line_ends(*line, *a, *b, batch)?;
                Ok(Applied::none())
            }
            CmdOp::CopySelection { members } => {
                self.copy_selection(members)?;
                Ok(Applied::none())
            }
            CmdOp::Paste { at, at_map } => {
                // A partially applied paste still created objects.
                batch.assembly_dirty = true;
                self.paste(*at, *at_map)?;
                Ok(Applied::none())
            }
            CmdOp::MakeBundle { members, expanded } => self.make_bundle(members, *expanded),
            CmdOp::SetBundleExpanded { bundle, expanded } => {
                self.set_bundle_expanded(*bundle, *expanded)?;
                Ok(Applied::none())
            }
            CmdOp::DissolveBundle { bundle } => {
                self.dissolve_bundle(*bundle)?;
                Ok(Applied::none())
            }
            CmdOp::Undo { .. } | CmdOp::Redo { .. } => Ok(Applied::none()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn place(
        &mut self,
        def: Id<ccineud_common::registry::ElementDef>,
        preset: u16,
        diagram: Option<(ccineud_common::registry::DiagramPos, u8)>,
        map: (TileRect, u8),
        dims: &Dims,
        params: &ParamSet,
        states: &StateSet,
        group: Option<GroupId>,
        name: &str,
        batch: &mut Batch,
    ) -> Result<Applied, ErrorCode> {
        let definition = self
            .registry
            .element_def(def)
            .ok_or(ErrorCode::UNKNOWN_ELEMENT_DEF)?;
        if preset as usize >= definition.presets.len() {
            return Err(ErrorCode::UNKNOWN_PRESET);
        }
        match definition.role {
            Role::Element => {
                if definition.is_structure() {
                    if diagram.is_some() {
                        return Err(ErrorCode::PLACEMENT_FORBIDDEN);
                    }
                } else if diagram.is_none() {
                    return Err(ErrorCode::PLACEMENT_MISSING);
                }
                place::check_placement(
                    self.model,
                    self.registry,
                    definition,
                    map.0,
                    map.1,
                    None,
                )?;
                let handle = create::place_element(
                    self.model,
                    self.registry,
                    ElementSpec {
                        def,
                        preset,
                        name: name.to_owned(),
                        dims: dims.clone(),
                        params: params.clone(),
                        states: states.clone(),
                        placement: crate::model::Placement {
                            diagram,
                            map,
                        },
                        group,
                    },
                )?;
                batch.rebuild.insert(handle);
                batch.assembly_dirty = true;
                if let Some(element) = self.model.element(handle) {
                    if let Some(obj) = self.model.element_id(handle) {
                        self.created.push(obj);
                    }
                    let pins: Vec<Id<Pin>> =
                        element.ports.iter().chain(element.taps.iter()).copied().collect();
                    for pin in pins {
                        if let Some(obj) = self.model.pin_id(pin) {
                            self.created.push(obj);
                        }
                    }
                }
                Ok(Applied::none())
            }
            Role::Prop => {
                if diagram.is_some() {
                    return Err(ErrorCode::PLACEMENT_FORBIDDEN);
                }
                if group.is_some() {
                    return Err(ErrorCode::ROLE_MISMATCH);
                }
                params::validate_states(definition, states)?;
                place::check_placement(
                    self.model,
                    self.registry,
                    definition,
                    map.0,
                    map.1,
                    None,
                )?;
                let handle = create::place_prop(
                    self.model,
                    self.registry,
                    PropSpec {
                        def,
                        name: name.to_owned(),
                        placement: map,
                        params: params.clone(),
                    },
                )?;
                if let Some(obj) = self.model.prop_id(handle) {
                    self.created.push(obj);
                }
                Ok(Applied::none())
            }
            Role::Line => Err(ErrorCode::BAD_LINE_DEF),
        }
    }

    fn remove(&mut self, obj: ObjId, batch: &mut Batch) -> Result<(), ErrorCode> {
        match self.model.obj(obj) {
            Some(crate::id::ObjSlot::Element(handle)) => self.delete_element(handle, batch),
            Some(crate::id::ObjSlot::Line(handle)) => {
                self.delete_line(handle);
                batch.assembly_dirty = true;
                Ok(())
            }
            Some(crate::id::ObjSlot::Prop(handle)) => {
                self.model.remove_prop(handle);
                Ok(())
            }
            Some(crate::id::ObjSlot::Bundle(handle)) => {
                self.delete_bundle(handle);
                Ok(())
            }
            Some(crate::id::ObjSlot::Pin(_)) => Err(ErrorCode::ROLE_MISMATCH),
            None => Err(ErrorCode::UNKNOWN_OBJECT),
        }
    }

    fn delete_element(&mut self, handle: Id<Element>, batch: &mut Batch) -> Result<(), ErrorCode> {
        let element = match self.model.element(handle) {
            Some(element) => element.clone(),
            None => return Err(ErrorCode::UNKNOWN_OBJECT),
        };
        let pins: Vec<Id<Pin>> = element
            .ports
            .iter()
            .chain(element.taps.iter())
            .copied()
            .collect();
        let mut lines = BTreeSet::new();
        for pin in &pins {
            for line in self.model.lines_on_pin(*pin) {
                lines.insert(line);
            }
        }
        for line in lines {
            self.delete_line(line);
        }
        // Lines routed through this tower keep existing; the tower node is
        // stripped and the length recomputed.
        let routed: Vec<Id<Line>> = self
            .model
            .lines()
            .filter(|(_, line)| {
                line.route.iter().any(|node| {
                    matches!(node, RouteNode::Tower { tower, .. } if *tower == handle)
                })
            })
            .map(|(line, _)| line)
            .collect();
        for line in routed {
            if let Some(value) = self.model.line_mut(line) {
                value.route.retain(|node| {
                    !matches!(node, RouteNode::Tower { tower, .. } if *tower == handle)
                });
            }
            let length = self
                .model
                .line(line)
                .and_then(|line| line_groups::line_length(self.model, line, self.registry));
            if let Some(length) = length {
                if let Some(value) = self.model.line_mut(line) {
                    value.length_km = length;
                }
            }
        }
        for pin in pins {
            self.model.remove_pin(pin);
            self.detach_member(BundleMember::Pin(pin));
        }
        self.model.remove_element(handle);
        self.detach_member(BundleMember::Element(handle));
        batch.assembly_dirty = true;
        Ok(())
    }

    fn delete_line(&mut self, handle: Id<Line>) {
        self.model.remove_line(handle);
        self.detach_member(BundleMember::Line(handle));
    }

    fn delete_bundle(&mut self, handle: Id<Bundle>) {
        self.clear_bundle_refs(handle);
        self.model.remove_bundle(handle);
    }

    fn clear_bundle_refs(&mut self, handle: Id<Bundle>) {
        for (_, element) in crate::id::iter_mut(&mut self.model.elements) {
            if element.bundle == Some(handle) {
                element.bundle = None;
            }
        }
        for (_, line) in crate::id::iter_mut(&mut self.model.lines) {
            if line.bundle == Some(handle) {
                line.bundle = None;
            }
        }
    }

    fn detach_member(&mut self, member: BundleMember) {
        let mut emptied = Vec::new();
        for (handle, bundle) in crate::id::iter_mut(&mut self.model.bundles) {
            let before = bundle.members.len();
            bundle.members.retain(|candidate| *candidate != member);
            if before != bundle.members.len() && bundle.members.is_empty() {
                emptied.push(handle);
            }
        }
        for handle in emptied {
            self.model.remove_bundle(handle);
        }
    }

    fn move_diagram(
        &mut self,
        obj: ObjId,
        pos: ccineud_common::registry::DiagramPos,
        rot: u8,
        batch: &mut Batch,
    ) -> Result<(), ErrorCode> {
        let handle = self.element_handle(obj)?;
        let definition = self.element_def(handle)?;
        if !definition.is_electrical() {
            return Err(ErrorCode::PLACEMENT_FORBIDDEN);
        }
        params::validate_rotation(rot, definition.place.rotate)?;
        {
            let element = self
                .model
                .element_mut(handle)
                .ok_or(ErrorCode::UNKNOWN_OBJECT)?;
            if element.placement.diagram.is_none() {
                return Err(ErrorCode::PLACEMENT_FORBIDDEN);
            }
            element.placement.diagram = Some((pos, rot));
        }
        layout::refresh_element(self.model, self.registry, handle)?;
        batch.rebuild.insert(handle);
        batch.assembly_dirty = true;
        Ok(())
    }

    fn move_map(
        &mut self,
        obj: ObjId,
        tiles: TileRect,
        rot: u8,
        batch: &mut Batch,
    ) -> Result<(), ErrorCode> {
        match self.model.obj(obj) {
            Some(crate::id::ObjSlot::Element(handle)) => {
                let definition = self.element_def(handle)?.clone();
                params::validate_rotation(rot, definition.place.rotate)?;
                place::check_placement(
                    self.model,
                    self.registry,
                    &definition,
                    tiles,
                    rot,
                    Some(obj),
                )?;
                if let Some(element) = self.model.element_mut(handle) {
                    element.placement.map = (tiles, rot);
                }
                layout::refresh_element(self.model, self.registry, handle)?;
                batch.rebuild.insert(handle);
                batch.assembly_dirty = true;
                Ok(())
            }
            Some(crate::id::ObjSlot::Prop(handle)) => {
                let definition = {
                    let prop = self.model.prop(handle).ok_or(ErrorCode::UNKNOWN_OBJECT)?;
                    self.registry
                        .element_def(prop.def)
                        .ok_or(ErrorCode::UNKNOWN_ELEMENT_DEF)?
                        .clone()
                };
                params::validate_rotation(rot, definition.place.rotate)?;
                place::check_placement(
                    self.model,
                    self.registry,
                    &definition,
                    tiles,
                    rot,
                    Some(obj),
                )?;
                if let Some(prop) = self.model.prop_mut(handle) {
                    prop.placement = (tiles, rot);
                }
                Ok(())
            }
            Some(_) => Err(ErrorCode::ROLE_MISMATCH),
            None => Err(ErrorCode::UNKNOWN_OBJECT),
        }
    }

    fn set_map_edit(
        &mut self,
        chunk: ChunkKey,
        set: &[(u32, Id<Tile>)],
        clear: &[u32],
        batch: &mut Batch,
    ) -> Result<Applied, ErrorCode> {
        place::check_tile_patch(self.registry, set, clear)?;
        let mut affected = BTreeSet::new();
        affected.extend(clear.iter().copied());
        affected.extend(set.iter().map(|(index, _)| *index));
        let mut before = TilePatch {
            chunk,
            cells: BTreeMap::new(),
        };
        let mut after = TilePatch {
            chunk,
            cells: BTreeMap::new(),
        };
        let existing = self.model.map.edits.get(&chunk).cloned().unwrap_or_default();
        for index in &affected {
            before
                .cells
                .insert(*index, existing.tiles.get(index).copied());
            after.cells.insert(*index, None);
        }
        for index in clear {
            after.cells.insert(*index, None);
        }
        for (index, tile) in set {
            after.cells.insert(*index, Some(*tile));
        }
        let target = self.model.map.edits.entry(chunk).or_default();
        for index in clear {
            target.tiles.remove(index);
        }
        for (index, tile) in set {
            target.tiles.insert(*index, *tile);
        }
        if target.tiles.is_empty() {
            self.model.map.edits.remove(&chunk);
        }
        self.model.map.edit_epoch = self.model.map.edit_epoch.wrapping_add(1);
        batch.tiles.insert(chunk);
        Ok(Applied {
            tiles: Some((before, after)),
        })
    }

    fn rename(&mut self, obj: ObjId, name: &str) -> Result<(), ErrorCode> {
        params::validate_name(name)?;
        match self.model.obj(obj) {
            Some(crate::id::ObjSlot::Element(handle)) => {
                if let Some(element) = self.model.element_mut(handle) {
                    element.name = name.to_owned();
                }
            }
            Some(crate::id::ObjSlot::Line(handle)) => {
                if let Some(line) = self.model.line_mut(handle) {
                    line.name = name.to_owned();
                }
            }
            Some(crate::id::ObjSlot::Prop(handle)) => {
                if let Some(prop) = self.model.prop_mut(handle) {
                    prop.name = name.to_owned();
                }
            }
            Some(_) => return Err(ErrorCode::ROLE_MISMATCH),
            None => return Err(ErrorCode::UNKNOWN_OBJECT),
        }
        Ok(())
    }

    fn set_params(
        &mut self,
        obj: ObjId,
        new_params: &ParamSet,
        batch: &mut Batch,
    ) -> Result<(), ErrorCode> {
        let handle = self.element_handle(obj)?;
        let definition = self.element_def(handle)?;
        params::validate_params(definition, new_params)?;
        if let Some(element) = self.model.element_mut(handle) {
            element.params = new_params.clone();
        }
        layout::refresh_element(self.model, self.registry, handle)?;
        batch.rebuild.insert(handle);
        batch.assembly_dirty = true;
        Ok(())
    }

    fn set_group(&mut self, members: &[ObjRef], group: Option<GroupId>) -> Result<(), ErrorCode> {
        let mut seen = BTreeSet::new();
        let mut handles = Vec::new();
        for member in members {
            let obj = self.resolve_ref(member)?;
            match self.model.obj(obj) {
                Some(crate::id::ObjSlot::Element(handle)) => {
                    if seen.insert(handle) {
                        handles.push(handle);
                    }
                }
                _ => return Err(ErrorCode::ROLE_MISMATCH),
            }
        }
        for handle in handles {
            if let Some(element) = self.model.element_mut(handle) {
                element.group = group;
            }
        }
        Ok(())
    }

    fn add_tap(
        &mut self,
        element: ObjId,
        net: u16,
        pos: ccineud_common::registry::DiagramPos,
        batch: &mut Batch,
    ) -> Result<Applied, ErrorCode> {
        let handle = self.element_handle(element)?;
        let definition = self.element_def(handle)?.clone();
        if usize::from(net) >= definition.build.nets.len() {
            return Err(ErrorCode::TAP_NET_OUT_OF_RANGE);
        }
        if !definition.taps.contains(&net) {
            return Err(ErrorCode::TAP_NOT_DECLARED);
        }
        let pin = layout::create_tap(self.model, handle, net, pos)?;
        batch.rebuild.insert(handle);
        batch.assembly_dirty = true;
        if let Some(obj) = self.model.pin_id(pin) {
            self.created.push(obj);
        }
        Ok(Applied::none())
    }

    fn remove_tap(&mut self, tap: ObjId, batch: &mut Batch) -> Result<(), ErrorCode> {
        let handle = self.pin_handle(tap)?;
        let (owner, is_tap) = match self.model.pin(handle) {
            Some(pin) => (pin.owner, matches!(pin.at, PortRef::TapNet(_))),
            None => return Err(ErrorCode::UNKNOWN_OBJECT),
        };
        if !is_tap {
            return Err(ErrorCode::ROLE_MISMATCH);
        }
        for line in self.model.lines_on_pin(handle) {
            self.delete_line(line);
        }
        if let Some(element) = self.model.element_mut(owner) {
            element.taps.retain(|candidate| *candidate != handle);
        }
        self.model.remove_pin(handle);
        self.detach_member(BundleMember::Pin(handle));
        batch.rebuild.insert(owner);
        batch.assembly_dirty = true;
        Ok(())
    }

    fn draw_line(
        &mut self,
        a: ObjId,
        b: ObjId,
        def: Id<ccineud_common::registry::ElementDef>,
        conductor: ConductorType,
        route: &[RouteNodeWire],
        params: &ParamSet,
        batch: &mut Batch,
    ) -> Result<Applied, ErrorCode> {
        let pin_a = self.pin_handle(a)?;
        let pin_b = self.pin_handle(b)?;
        let route = self.route_nodes(route)?;
        let handle = create::draw_line(
            self.model,
            self.registry,
            LineSpec {
                def,
                name: String::new(),
                a: pin_a,
                b: pin_b,
                conductor,
                route,
                params: params.clone(),
            },
        )?;
        batch.assembly_dirty = true;
        if let Some(obj) = self.model.line_id(handle) {
            self.created.push(obj);
        }
        Ok(Applied::none())
    }

    fn route_nodes(&self, route: &[RouteNodeWire]) -> Result<Vec<RouteNode>, ErrorCode> {
        let mut towers = Vec::new();
        let mut nodes = Vec::with_capacity(route.len());
        for node in route {
            match node {
                RouteNodeWire::Waypoint(pos) => nodes.push(RouteNode::Waypoint(*pos)),
                RouteNodeWire::Tower { tower, route_port } => {
                    let handle = self.element_handle(*tower)?;
                    let element = self
                        .model
                        .element(handle)
                        .ok_or(ErrorCode::UNKNOWN_OBJECT)?;
                    let definition = self
                        .registry
                        .element_def(element.def)
                        .ok_or(ErrorCode::UNKNOWN_ELEMENT_DEF)?;
                    if !definition.is_structure() {
                        return Err(ErrorCode::ROLE_MISMATCH);
                    }
                    if *route_port as usize >= element.route_ports.len() {
                        return Err(ErrorCode::BAD_ROUTE_PORT);
                    }
                    if towers.contains(&handle) {
                        return Err(ErrorCode::DUPLICATE_TOWER);
                    }
                    towers.push(handle);
                    nodes.push(RouteNode::Tower {
                        tower: handle,
                        route_port: *route_port,
                    });
                }
            }
        }
        Ok(nodes)
    }

    fn remove_line_op(&mut self, line: ObjId, batch: &mut Batch) -> Result<(), ErrorCode> {
        let handle = self.line_handle(line)?;
        self.delete_line(handle);
        batch.assembly_dirty = true;
        Ok(())
    }

    fn set_line_params(&mut self, line: ObjId, params: &ParamSet) -> Result<(), ErrorCode> {
        let handle = self.line_handle(line)?;
        let definition = {
            let value = self.model.line(handle).ok_or(ErrorCode::UNKNOWN_OBJECT)?;
            self.registry
                .element_def(value.def)
                .ok_or(ErrorCode::UNKNOWN_ELEMENT_DEF)?
                .clone()
        };
        params::validate_params(&definition, params)?;
        if let Some(value) = self.model.line_mut(handle) {
            value.params = params.clone();
        }
        Ok(())
    }

    fn set_line_route(
        &mut self,
        line: ObjId,
        route: &[RouteNodeWire],
        batch: &mut Batch,
    ) -> Result<(), ErrorCode> {
        let handle = self.line_handle(line)?;
        let nodes = self.route_nodes(route)?;
        if let Some(value) = self.model.line_mut(handle) {
            value.route = nodes;
        }
        let length = self
            .model
            .line(handle)
            .and_then(|line| line_groups::line_length(self.model, line, self.registry));
        if let Some(length) = length {
            if let Some(value) = self.model.line_mut(handle) {
                value.length_km = length;
            }
        }
        batch.assembly_dirty = true;
        Ok(())
    }

    fn set_line_ends(
        &mut self,
        line: ObjId,
        a: ObjId,
        b: ObjId,
        batch: &mut Batch,
    ) -> Result<(), ErrorCode> {
        let handle = self.line_handle(line)?;
        let pin_a = self.pin_handle(a)?;
        let pin_b = self.pin_handle(b)?;
        if pin_a == pin_b {
            return Err(ErrorCode::LINE_SAME_PIN);
        }
        let owner_a = self
            .model
            .pin(pin_a)
            .map(|pin| pin.owner)
            .ok_or(ErrorCode::UNKNOWN_OBJECT)?;
        let owner_b = self
            .model
            .pin(pin_b)
            .map(|pin| pin.owner)
            .ok_or(ErrorCode::UNKNOWN_OBJECT)?;
        if owner_a == owner_b {
            return Err(ErrorCode::LINE_SAME_ELEMENT);
        }
        if let Some(value) = self.model.line_mut(handle) {
            value.a = pin_a;
            value.b = pin_b;
        }
        let length = self
            .model
            .line(handle)
            .and_then(|line| line_groups::line_length(self.model, line, self.registry));
        if let Some(length) = length {
            if let Some(value) = self.model.line_mut(handle) {
                value.length_km = length;
            }
        }
        batch.assembly_dirty = true;
        Ok(())
    }

    fn make_bundle(&mut self, members: &[ObjRef], expanded: bool) -> Result<Applied, ErrorCode> {
        let mut resolved: Vec<BundleMember> = Vec::new();
        for member in members {
            let obj = self.resolve_ref(member)?;
            let value = match self.model.obj(obj) {
                Some(crate::id::ObjSlot::Element(handle)) => BundleMember::Element(handle),
                Some(crate::id::ObjSlot::Line(handle)) => BundleMember::Line(handle),
                Some(crate::id::ObjSlot::Pin(handle)) => BundleMember::Pin(handle),
                Some(_) => return Err(ErrorCode::ROLE_MISMATCH),
                None => return Err(ErrorCode::UNKNOWN_OBJECT),
            };
            if !resolved.contains(&value) {
                resolved.push(value);
            }
        }
        if resolved.is_empty() {
            return Err(ErrorCode::BAD_REQUEST);
        }
        for member in &resolved {
            self.detach_member(*member);
        }
        let obj = self.model.alloc_obj()?;
        self.created.push(obj);
        let handle = self.model.insert_bundle(
            obj,
            Bundle {
                label: String::new(),
                expanded,
                members: resolved.clone(),
            },
        );
        for member in &resolved {
            match member {
                BundleMember::Element(member_handle) => {
                    if let Some(element) = self.model.element_mut(*member_handle) {
                        element.bundle = Some(handle);
                    }
                }
                BundleMember::Line(member_handle) => {
                    if let Some(line) = self.model.line_mut(*member_handle) {
                        line.bundle = Some(handle);
                    }
                }
                BundleMember::Pin(_) => {}
            }
        }
        Ok(Applied::none())
    }

    fn set_bundle_expanded(&mut self, bundle: ObjId, expanded: bool) -> Result<(), ErrorCode> {
        let handle = self.bundle_handle(bundle)?;
        if let Some(value) = self.model.bundle_mut(handle) {
            value.expanded = expanded;
        }
        Ok(())
    }

    fn dissolve_bundle(&mut self, bundle: ObjId) -> Result<(), ErrorCode> {
        let handle = self.bundle_handle(bundle)?;
        self.delete_bundle(handle);
        Ok(())
    }

    // ---- resolution helpers ----

    fn resolve_ref(&self, reference: &ObjRef) -> Result<ObjId, ErrorCode> {
        let slot = self
            .model
            .obj(reference.obj)
            .ok_or(ErrorCode::UNKNOWN_OBJECT)?;
        let kind = match slot {
            crate::id::ObjSlot::Element(_) => ObjKind::Element,
            crate::id::ObjSlot::Line(_) => ObjKind::Line,
            crate::id::ObjSlot::Prop(_) => ObjKind::Prop,
            crate::id::ObjSlot::Pin(_) => ObjKind::Pin,
            crate::id::ObjSlot::Bundle(_) => ObjKind::Bundle,
        };
        if kind != reference.kind {
            return Err(ErrorCode::OBJ_KIND_MISMATCH);
        }
        Ok(reference.obj)
    }

    fn element_handle(&self, obj: ObjId) -> Result<Id<Element>, ErrorCode> {
        match self.model.obj(obj) {
            Some(crate::id::ObjSlot::Element(handle)) => Ok(handle),
            Some(_) => Err(ErrorCode::OBJ_KIND_MISMATCH),
            None => Err(ErrorCode::UNKNOWN_OBJECT),
        }
    }

    fn line_handle(&self, obj: ObjId) -> Result<Id<Line>, ErrorCode> {
        match self.model.obj(obj) {
            Some(crate::id::ObjSlot::Line(handle)) => Ok(handle),
            Some(_) => Err(ErrorCode::OBJ_KIND_MISMATCH),
            None => Err(ErrorCode::UNKNOWN_OBJECT),
        }
    }

    fn pin_handle(&self, obj: ObjId) -> Result<Id<Pin>, ErrorCode> {
        match self.model.obj(obj) {
            Some(crate::id::ObjSlot::Pin(handle)) => Ok(handle),
            Some(_) => Err(ErrorCode::OBJ_KIND_MISMATCH),
            None => Err(ErrorCode::UNKNOWN_OBJECT),
        }
    }

    fn bundle_handle(&self, obj: ObjId) -> Result<Id<Bundle>, ErrorCode> {
        match self.model.obj(obj) {
            Some(crate::id::ObjSlot::Bundle(handle)) => Ok(handle),
            Some(_) => Err(ErrorCode::OBJ_KIND_MISMATCH),
            None => Err(ErrorCode::UNKNOWN_OBJECT),
        }
    }

    fn bundle_obj(&self, obj: ObjId) -> Result<Option<ObjId>, ErrorCode> {
        match self.model.obj(obj) {
            Some(crate::id::ObjSlot::Bundle(_)) => Ok(Some(obj)),
            Some(_) => Err(ErrorCode::OBJ_KIND_MISMATCH),
            None => Err(ErrorCode::UNKNOWN_OBJECT),
        }
    }

    fn element_def(
        &self,
        handle: Id<Element>,
    ) -> Result<&ccineud_common::registry::ElementDef, ErrorCode> {
        let element = self
            .model
            .element(handle)
            .ok_or(ErrorCode::UNKNOWN_OBJECT)?;
        self.registry
            .element_def(element.def)
            .ok_or(ErrorCode::UNKNOWN_ELEMENT_DEF)
    }
}

/// Builds the tombstone of one side of a diff (`None` = absent). An absent
/// side only needs the object id (applying it removes the object); the kind is
/// carried for diagnostics.
fn tombstone_of(value: &Option<Tombstone>, obj: ObjId, fallback: ObjKind) -> Tombstone {
    match value {
        Some(tombstone) => tombstone.clone(),
        None => Tombstone {
            kind: fallback,
            slot: 0,
            obj,
            value: None,
        },
    }
}

/// Whether an accepted command counts as an edit even when it changes no
/// field. Moving to the same position, renaming to the same name and writing
/// the same parameters still bump the model version and push one undo entry;
/// state writes, speed, pause, selection and empty grouping do not.
fn forces_change(op: &CmdOp) -> bool {
    match op {
        CmdOp::MoveDiagram { .. }
        | CmdOp::MoveMap { .. }
        | CmdOp::Rename { .. }
        | CmdOp::SetParams { .. }
        | CmdOp::SetLineParams { .. }
        | CmdOp::SetLineRoute { .. }
        | CmdOp::SetLineEnds { .. } => true,
        CmdOp::SetGroup { members, .. } => !members.is_empty(),
        _ => false,
    }
}

fn label_of(op: &CmdOp) -> &'static str {
    match op {
        CmdOp::Place { .. } => "place",
        CmdOp::Remove { .. } => "remove",
        CmdOp::MoveDiagram { .. } => "move-diagram",
        CmdOp::MoveMap { .. } => "move-map",
        CmdOp::SetMapEdit { .. } => "tiles",
        CmdOp::Rename { .. } => "rename",
        CmdOp::SetParams { .. } => "params",
        CmdOp::SetGroup { .. } => "group",
        CmdOp::AddTap { .. } => "add-tap",
        CmdOp::RemoveTap { .. } => "remove-tap",
        CmdOp::DrawLine { .. } => "draw-line",
        CmdOp::RemoveLine { .. } => "remove-line",
        CmdOp::SetLineParams { .. } => "line-params",
        CmdOp::SetLineRoute { .. } => "line-route",
        CmdOp::SetLineEnds { .. } => "line-ends",
        CmdOp::CopySelection { .. } => "copy",
        CmdOp::Paste { .. } => "paste",
        CmdOp::MakeBundle { .. } => "make-bundle",
        CmdOp::SetBundleExpanded { .. } => "bundle-expanded",
        CmdOp::DissolveBundle { .. } => "dissolve-bundle",
        CmdOp::Undo { .. } => "undo",
        CmdOp::Redo { .. } => "redo",
    }
}

/// An ordered, deduplicated object list used by the pre-scan.
#[derive(Default)]
struct Touched {
    seen: BTreeSet<ObjId>,
    order: Vec<ObjId>,
}

impl Touched {
    fn push(&mut self, obj: ObjId) {
        if self.seen.insert(obj) {
            self.order.push(obj);
        }
    }

    fn push_obj(&mut self, obj: Option<ObjId>) {
        if let Some(obj) = obj {
            self.push(obj);
        }
    }

    fn into_vec(self) -> Vec<ObjId> {
        self.order
    }
}

impl GameSession {
    /// Applies one command batch through the shared edit path.
    pub fn apply_cmd_batch(&mut self, ops: &[CmdOp]) -> EditOutcome {
        if ops.is_empty() {
            return EditOutcome {
                error: Some(EditFailure {
                    cmd_index: 0,
                    code: ErrorCode::BAD_REQUEST,
                }),
                ..EditOutcome::default()
            };
        }
        let solver = self.world.run.solver;
        let mut ctx = EditCtx {
            model: &mut self.world.model,
            registry: &self.registry,
            core: &mut self.world.sim.core,
            assembly: &mut self.world.sim.assembly,
            undo: &mut self.world.run.undo,
            clipboard: &mut self.clipboard,
            solver,
            diagnostics: &mut self.world.sim.diagnostics,
            created: Vec::new(),
            #[cfg(feature = "testkit")]
            overrides: &mut self.overrides,
        };
        let mut outcome = ctx.apply(ops);
        self.world.run.solver = ctx.solver;
        if outcome.error.is_none() {
            if outcome.model_changed
                && !matches!(self.world.run.solver, SolverState::CoreInvalid)
            {
                self.rebuild_scene();
            }
            self.world.sim.injector.force();
        }
        let state_changed = outcome.state_changed;
        outcome.state_changed = state_changed;
        if !outcome.changes.is_empty() || outcome.tiles_changed {
            let subjects = outcome.changes.iter().map(|change| change.obj).collect();
            self.log(LogKind::Edit, subjects, None);
        }
        outcome
    }

    /// Applies one runtime-operation batch. State writes are model changes but
    /// never enter the undo stack.
    pub fn apply_ops(&mut self, ops: &[RuntimeOp]) -> OpsOutcome {
        if ops.is_empty() {
            return OpsOutcome {
                error: Some(EditFailure {
                    cmd_index: 0,
                    code: ErrorCode::BAD_REQUEST,
                }),
                ..OpsOutcome::default()
            };
        }
        let mut outcome = OpsOutcome::default();
        let mut written: BTreeMap<ObjId, ()> = BTreeMap::new();
        for (index, op) in ops.iter().enumerate() {
            let result = match op {
                RuntimeOp::SetState { obj, slot, value } => {
                    self.apply_state(*obj, *slot, value).map(|changed| {
                        if changed {
                            written.insert(*obj, ());
                        }
                    })
                }
                RuntimeOp::SetSpeed { speed } => self.apply_speed(*speed).map(|()| {
                    outcome.run_changed = true;
                }),
                RuntimeOp::SetPaused { paused } => self.apply_paused(*paused).map(|()| {
                    outcome.run_changed = true;
                }),
                RuntimeOp::SetLoadLevel { scale } => self.apply_load_level(*scale).map(|()| {
                    outcome.run_changed = true;
                }),
            };
            match result {
                Ok(()) => {}
                Err(code) => {
                    outcome.error = Some(EditFailure {
                        cmd_index: index as u32,
                        code,
                    });
                    break;
                }
            }
        }
        if !written.is_empty() {
            let topo_before = self.world.sim.core.state().topo_epoch;
            let elements: Vec<Id<Element>> = written
                .keys()
                .filter_map(|obj| match self.world.model.obj(*obj) {
                    Some(crate::id::ObjSlot::Element(handle)) => Some(handle),
                    _ => None,
                })
                .collect();
            let mut failed = false;
            for element in &elements {
                if assemble::update_element(
                    &self.world.model,
                    &self.registry,
                    &mut self.world.sim.core,
                    &mut self.world.sim.assembly,
                    *element,
                )
                .is_err()
                {
                    failed = true;
                    break;
                }
            }
            let mut committed = false;
            if !failed {
                match self.world.sim.core.finish_edits() {
                    Ok(_) => {
                        self.world.sim.diagnostics.clear();
                        committed = true;
                    }
                    Err(diagnostics) => {
                        self.world.sim.diagnostics = diagnostics;
                        failed = true;
                    }
                }
            }
            if committed {
                // A state write is a numeric discontinuity (switch positions,
                // tap positions, unit commitment). The trapezoidal rule rings
                // on those, so ask the core for a short implicit-Euler window.
                // A rejection here is non-fatal: the commit itself succeeded.
                let _ = self.world.sim.core.set_scheme_window(
                    ccineud_core::scheme::Scheme::ImplicitEuler,
                    crate::sim::IMPLICIT_EULER_WINDOW,
                );
            }
            self.world.model.bump_version();
            self.world.sim.assembly.binding.world_version = self.world.model.version;
            let before = self.world.run.solver;
            self.world.run.solver = if failed {
                SolverState::CoreInvalid
            } else if matches!(self.world.run.solver, SolverState::CoreInvalid) {
                SolverState::Ok
            } else {
                self.world.run.solver
            };
            outcome.doc_state_changed = before != self.world.run.solver;
            if !failed && self.world.sim.core.state().topo_epoch != topo_before {
                // A state write whose numeric change crossed a structural
                // predicate renumbered the core; the resolved scene rows point
                // at the old layout, so rebuild them.
                self.rebuild_scene();
            }
            self.world.sim.injector.force();
            outcome.version = self.world.model.version;
            outcome.state_changed = true;
            for obj in written.keys() {
                if let Some(blob) = undo::capture(&self.world.model, *obj) {
                    outcome.changes.push(ObjectChange {
                        kind: blob.kind,
                        obj: *obj,
                        change: ChangeKind::Update,
                        blob: blob.value,
                    });
                }
            }
        }
        if !outcome.changes.is_empty() || outcome.run_changed || outcome.state_changed {
            let subjects = outcome.changes.iter().map(|change| change.obj).collect();
            self.log(LogKind::Op, subjects, None);
        }
        outcome
    }

    fn apply_state(
        &mut self,
        obj: ObjId,
        slot: u16,
        value: &StateValue,
    ) -> Result<bool, ErrorCode> {
        let handle = match self.world.model.obj(obj) {
            Some(crate::id::ObjSlot::Element(handle)) => handle,
            Some(_) => return Err(ErrorCode::OBJ_KIND_MISMATCH),
            None => return Err(ErrorCode::UNKNOWN_OBJECT),
        };
        let definition = {
            let element = self
                .world
                .model
                .element(handle)
                .ok_or(ErrorCode::UNKNOWN_OBJECT)?;
            self.registry
                .element_def(element.def)
                .ok_or(ErrorCode::UNKNOWN_ELEMENT_DEF)?
                .clone()
        };
        params::validate_state_slot(&definition, slot, value)?;
        let changed = {
            let element = self
                .world
                .model
                .element_mut(handle)
                .ok_or(ErrorCode::UNKNOWN_OBJECT)?;
            match element.states.values.get_mut(slot as usize) {
                Some(current) => {
                    if *current == *value {
                        false
                    } else {
                        *current = (*value).clone();
                        true
                    }
                }
                None => return Err(ErrorCode::STATE_SLOT_OUT_OF_RANGE),
            }
        };
        if !changed {
            return Ok(false);
        }
        layout::refresh_element(&mut self.world.model, &self.registry, handle)?;
        Ok(true)
    }

    fn apply_speed(&mut self, speed: u16) -> Result<(), ErrorCode> {
        if !matches!(speed, 0 | 1 | 10 | 60 | 600) {
            return Err(ErrorCode::BAD_REQUEST);
        }
        self.world.run.speed = speed;
        Ok(())
    }

    fn apply_paused(&mut self, paused: bool) -> Result<(), ErrorCode> {
        self.world.run.paused = paused;
        Ok(())
    }

    fn apply_load_level(&mut self, scale: f64) -> Result<(), ErrorCode> {
        if !scale.is_finite() || !(0.5..=2.0).contains(&scale) {
            return Err(ErrorCode::BAD_REQUEST);
        }
        self.world.run.load_level = scale as f32;
        Ok(())
    }
}
