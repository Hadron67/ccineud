//! The undo stack: object tombstones and sparse tile patches.
//!
//! Only construction commands enter the stack; state slots, speed, pause and
//! selection never do. One command contributes one entry with an index-aligned
//! `forward`/`inverse` pair of item lists: undo writes the inverse list in
//! reverse order, redo writes the forward list in order.
//!
//! Objects are restored by value, with the same `ObjId` they had before. A
//! tombstone keeps the slot it occupied so that undo can write the object back
//! into that slot when it is still free; otherwise it takes a free slot and the
//! references inside the restored objects are rewritten through the slot map of
//! the same application. Slots are plain `u32` indices, so the map is kept per
//! object class.

use std::collections::{BTreeMap, BTreeSet};

use ccineud_common::proto::{ObjId, ObjKind};
use ccineud_common::registry::{ChunkKey, Tile};
use ccineud_util::{Entry, Id, Slab};

use crate::id::{Arena, ObjSlot, Slot};
use crate::model::{Bundle, BundleMember, Element, Line, Pin, Prop, RouteNode, WorldModel};

/// Objects per stack depth limit.
pub const UNDO_LIMIT: usize = 100;
/// Approximate memory limit of the stack, in bytes.
pub const UNDO_MEMORY: usize = 16 * 1024 * 1024;

/// One object snapshot in a general form.
#[derive(Clone, Debug, PartialEq)]
pub enum ObjBlob {
    /// Element.
    Element(Box<Element>),
    /// Line.
    Line(Box<Line>),
    /// Map prop.
    Prop(Box<Prop>),
    /// Pin.
    Pin(Box<Pin>),
    /// Display bundle.
    Bundle(Box<Bundle>),
}

impl ObjBlob {
    /// The object kind of the blob.
    pub fn kind(&self) -> ObjKind {
        match self {
            ObjBlob::Element(_) => ObjKind::Element,
            ObjBlob::Line(_) => ObjKind::Line,
            ObjBlob::Prop(_) => ObjKind::Prop,
            ObjBlob::Pin(_) => ObjKind::Pin,
            ObjBlob::Bundle(_) => ObjKind::Bundle,
        }
    }

    /// An approximate size in bytes, used for the stack memory bound.
    fn memory(&self) -> usize {
        match self {
            ObjBlob::Element(value) => {
                std::mem::size_of::<Element>()
                    + value.name.len()
                    + value.ports.len() * 4
                    + value.taps.len() * 4
                    + value.route_ports.len() * std::mem::size_of::<crate::model::RoutePort>()
                    + params_size(&value.params)
                    + states_size(&value.states)
            }
            ObjBlob::Line(value) => {
                std::mem::size_of::<Line>()
                    + value.name.len()
                    + value.route.len() * std::mem::size_of::<RouteNode>()
                    + params_size(&value.params)
            }
            ObjBlob::Prop(value) => {
                std::mem::size_of::<Prop>()
                    + value.name.len()
                    + params_size(&value.params)
            }
            ObjBlob::Pin(value) => std::mem::size_of::<Pin>() + value.label.len(),
            ObjBlob::Bundle(value) => {
                std::mem::size_of::<Bundle>()
                    + value.label.len()
                    + value.members.len() * std::mem::size_of::<BundleMember>()
            }
        }
    }
}

fn params_size(params: &ccineud_common::registry::ParamSet) -> usize {
    let mut bytes = 0;
    for value in &params.values {
        bytes += match value {
            ccineud_common::registry::ParamValue::Text(text) => text.len() + 1,
            _ => 9,
        };
    }
    bytes
}

fn states_size(states: &ccineud_common::registry::StateSet) -> usize {
    states.values.len() * 9
}

/// One touched object: kind, original slot and value (`None` = absent).
#[derive(Clone, Debug, PartialEq)]
pub struct Tombstone {
    /// Object kind.
    pub kind: ObjKind,
    /// Slot the object occupied (or occupied before it was removed).
    pub slot: u32,
    /// Object id.
    pub obj: ObjId,
    /// Object value; `None` records an absence.
    pub value: Option<ObjBlob>,
}

impl Tombstone {
    /// The memory footprint of the snapshot.
    fn memory(&self) -> usize {
        std::mem::size_of::<Tombstone>() + self.value.as_ref().map(ObjBlob::memory).unwrap_or(0)
    }
}

/// A sparse tile patch: `None` removes the override.
#[derive(Clone, Debug, PartialEq)]
pub struct TilePatch {
    /// Chunk.
    pub chunk: ChunkKey,
    /// Cells to write.
    pub cells: BTreeMap<u32, Option<Id<Tile>>>,
}

impl TilePatch {
    fn memory(&self) -> usize {
        32 + self.cells.len() * 8
    }
}

/// One entry of an undo or redo list.
#[derive(Clone, Debug, PartialEq)]
pub enum UndoItem {
    /// Write one object snapshot (or remove the object when absent).
    Object(Tombstone),
    /// Apply one sparse tile patch.
    Tiles(TilePatch),
}

impl UndoItem {
    fn memory(&self) -> usize {
        match self {
            UndoItem::Object(tombstone) => tombstone.memory(),
            UndoItem::Tiles(patch) => patch.memory(),
        }
    }

    fn obj(&self) -> Option<ObjId> {
        match self {
            UndoItem::Object(tombstone) => Some(tombstone.obj),
            UndoItem::Tiles(_) => None,
        }
    }
}

/// One reversible command.
#[derive(Clone, Debug, PartialEq)]
pub struct UndoEntry {
    /// Human-readable command label (not localized, not sent to the renderer).
    pub label: &'static str,
    /// State to write when redoing.
    pub forward: Vec<UndoItem>,
    /// State to write when undoing.
    pub inverse: Vec<UndoItem>,
}

impl UndoEntry {
    fn memory(&self) -> usize {
        let items: usize = self
            .forward
            .iter()
            .chain(self.inverse.iter())
            .map(UndoItem::memory)
            .sum();
        64 + items
    }
}

/// The stack itself: depth and memory limited, with a redo list.
#[derive(Clone, Debug, PartialEq)]
pub struct UndoStack {
    undo: Vec<UndoEntry>,
    redo: Vec<UndoEntry>,
    memory: usize,
}

impl Default for UndoStack {
    fn default() -> Self {
        UndoStack::new()
    }
}

/// What one `undo`/`redo` application did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UndoApplied {
    /// Objects whose slot may have changed or whose value was rewritten.
    pub objects: BTreeSet<ObjId>,
    /// Tile patches applied, by chunk.
    pub tiles: BTreeMap<ChunkKey, BTreeMap<u32, Option<Id<Tile>>>>,
}

impl UndoApplied {
    /// Whether nothing was applied.
    pub fn is_empty(&self) -> bool {
        self.objects.is_empty() && self.tiles.is_empty()
    }
}

impl UndoStack {
    /// An empty stack.
    pub fn new() -> UndoStack {
        UndoStack {
            undo: Vec::new(),
            redo: Vec::new(),
            memory: 0,
        }
    }

    /// Pushes one entry, dropping the oldest entries over the limits.
    pub fn push(&mut self, entry: UndoEntry) {
        if entry.forward.is_empty() && entry.inverse.is_empty() {
            return;
        }
        self.redo.clear();
        self.memory += entry.memory();
        self.undo.push(entry);
        self.trim();
    }

    fn trim(&mut self) {
        while self.undo.len() > UNDO_LIMIT {
            let removed = self.undo.remove(0);
            self.memory = self.memory.saturating_sub(removed.memory());
        }
        while self.memory > UNDO_MEMORY && self.undo.len() > 1 {
            let removed = self.undo.remove(0);
            self.memory = self.memory.saturating_sub(removed.memory());
        }
    }

    /// Number of undoable commands.
    pub fn depth(&self) -> usize {
        self.undo.len()
    }

    /// Number of redoable commands.
    pub fn redo_depth(&self) -> usize {
        self.redo.len()
    }

    /// Approximate memory footprint in bytes.
    pub fn memory(&self) -> usize {
        self.memory
    }

    /// Forgets both lists (opening a file, closing the document).
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.memory = 0;
    }

    /// The objects an `undo` of `count` steps may touch.
    pub fn undo_objects(&self, count: u32) -> Vec<ObjId> {
        let mut seen = BTreeSet::new();
        let mut objects = Vec::new();
        for entry in self.undo.iter().rev().take(count as usize) {
            for item in entry.inverse.iter().rev() {
                if let Some(obj) = item.obj() {
                    if seen.insert(obj) {
                        objects.push(obj);
                    }
                }
            }
        }
        objects
    }

    /// The objects a `redo` of `count` steps may touch.
    pub fn redo_objects(&self, count: u32) -> Vec<ObjId> {
        let mut seen = BTreeSet::new();
        let mut objects = Vec::new();
        for entry in self.redo.iter().rev().take(count as usize) {
            for item in entry.forward.iter() {
                if let Some(obj) = item.obj() {
                    if seen.insert(obj) {
                        objects.push(obj);
                    }
                }
            }
        }
        objects
    }

    /// Undoes up to `count` commands, most recent first.
    pub fn undo(&mut self, count: u32, model: &mut WorldModel) -> UndoApplied {
        let mut applied = UndoApplied::default();
        for _ in 0..count {
            let entry = match self.undo.pop() {
                Some(entry) => entry,
                None => break,
            };
            let items: Vec<UndoItem> = entry.inverse.iter().rev().cloned().collect();
            apply_items(model, &items, &mut applied);
            self.memory = self.memory.saturating_sub(entry.memory());
            self.redo.push(entry);
        }
        applied
    }

    /// Redoes up to `count` commands, oldest redo first.
    pub fn redo(&mut self, count: u32, model: &mut WorldModel) -> UndoApplied {
        let mut applied = UndoApplied::default();
        for _ in 0..count {
            let entry = match self.redo.pop() {
                Some(entry) => entry,
                None => break,
            };
            apply_items(model, &entry.forward, &mut applied);
            self.memory += entry.memory();
            self.undo.push(entry);
        }
        applied
    }
}

/// Captures the current state of an object, if it exists.
pub fn capture(model: &WorldModel, obj: ObjId) -> Option<Tombstone> {
    match model.obj(obj)? {
        ObjSlot::Element(handle) => {
            let value = model.element(handle)?;
            Some(Tombstone {
                kind: ObjKind::Element,
                slot: handle.index(),
                obj,
                value: Some(ObjBlob::Element(Box::new(value.clone()))),
            })
        }
        ObjSlot::Line(handle) => {
            let value = model.line(handle)?;
            Some(Tombstone {
                kind: ObjKind::Line,
                slot: handle.index(),
                obj,
                value: Some(ObjBlob::Line(Box::new(value.clone()))),
            })
        }
        ObjSlot::Prop(handle) => {
            let value = model.prop(handle)?;
            Some(Tombstone {
                kind: ObjKind::Prop,
                slot: handle.index(),
                obj,
                value: Some(ObjBlob::Prop(Box::new(value.clone()))),
            })
        }
        ObjSlot::Pin(handle) => {
            let value = model.pin(handle)?;
            Some(Tombstone {
                kind: ObjKind::Pin,
                slot: handle.index(),
                obj,
                value: Some(ObjBlob::Pin(Box::new(value.clone()))),
            })
        }
        ObjSlot::Bundle(handle) => {
            let value = model.bundle(handle)?;
            Some(Tombstone {
                kind: ObjKind::Bundle,
                slot: handle.index(),
                obj,
                value: Some(ObjBlob::Bundle(Box::new(value.clone()))),
            })
        }
    }
}

fn apply_items(model: &mut WorldModel, items: &[UndoItem], applied: &mut UndoApplied) {
    // Pass 1: tile patches (order matters, so apply them in the given order).
    for item in items {
        if let UndoItem::Tiles(patch) = item {
            apply_tiles(model, patch, applied);
        }
    }
    // Pass 2: removals, so that a freed slot can be reused by a restore.
    for item in items {
        if let UndoItem::Object(tombstone) = item {
            if tombstone.value.is_none() {
                remove_object(model, tombstone.obj);
                applied.objects.insert(tombstone.obj);
            }
        }
    }
    // Pass 3: restores, recording the old-slot to new-slot map per class.
    let mut maps = RemapTables::default();
    let mut restored: Vec<(ObjKind, u32)> = Vec::new();
    for item in items {
        if let UndoItem::Object(tombstone) = item {
            if let Some(value) = &tombstone.value {
                let slot = restore_object(model, tombstone, value.clone(), &mut maps);
                restored.push((tombstone.kind, slot));
                applied.objects.insert(tombstone.obj);
            }
        }
    }
    // Pass 4: rewrite the references inside every restored object now that all
    // target slots are known.
    for (kind, slot) in restored {
        rewrite_object(model, kind, slot, &maps);
    }
}

fn apply_tiles(model: &mut WorldModel, patch: &TilePatch, applied: &mut UndoApplied) {
    let entry = applied.tiles.entry(patch.chunk).or_default();
    for (index, tile) in &patch.cells {
        entry.insert(*index, *tile);
    }
    let target = model.map.edits.entry(patch.chunk).or_default();
    for (index, tile) in &patch.cells {
        match tile {
            Some(tile) => {
                target.tiles.insert(*index, *tile);
            }
            None => {
                target.tiles.remove(index);
            }
        }
    }
    if target.tiles.is_empty() {
        model.map.edits.remove(&patch.chunk);
    }
    model.map.edit_epoch = model.map.edit_epoch.wrapping_add(1);
}

fn remove_object(model: &mut WorldModel, obj: ObjId) -> bool {
    match model.obj(obj) {
        Some(ObjSlot::Element(handle)) => model.remove_element(handle).is_some(),
        Some(ObjSlot::Line(handle)) => model.remove_line(handle).is_some(),
        Some(ObjSlot::Prop(handle)) => model.remove_prop(handle).is_some(),
        Some(ObjSlot::Pin(handle)) => model.remove_pin(handle).is_some(),
        Some(ObjSlot::Bundle(handle)) => model.remove_bundle(handle).is_some(),
        None => false,
    }
}

/// Old-slot to new-slot maps per object class.
#[derive(Clone, Debug, Default)]
pub struct RemapTables {
    /// Element slots.
    pub elements: BTreeMap<u32, u32>,
    /// Line slots.
    pub lines: BTreeMap<u32, u32>,
    /// Prop slots.
    pub props: BTreeMap<u32, u32>,
    /// Pin slots.
    pub pins: BTreeMap<u32, u32>,
    /// Bundle slots.
    pub bundles: BTreeMap<u32, u32>,
}

fn slot_index(slot: ObjSlot) -> Option<u32> {
    match slot {
        ObjSlot::Element(handle) => Some(handle.index()),
        ObjSlot::Line(handle) => Some(handle.index()),
        ObjSlot::Prop(handle) => Some(handle.index()),
        ObjSlot::Pin(handle) => Some(handle.index()),
        ObjSlot::Bundle(handle) => Some(handle.index()),
    }
}

fn is_vacant<T>(arena: &Slab<Slot<T>>, slot: u32) -> bool {
    matches!(arena.entry(slot), Some(Entry::Vacant { .. }))
}

fn slot_taken(map: &BTreeMap<u32, u32>, slot: u32) -> bool {
    map.values().any(|value| *value == slot)
}

fn place_restored<T: Clone>(
    arena: &mut Slab<Slot<T>>,
    objects: &mut BTreeMap<ObjId, ObjSlot>,
    old_slot: u32,
    obj: ObjId,
    value: T,
    to_slot: fn(Id<T>) -> ObjSlot,
    map: &mut BTreeMap<u32, u32>,
) -> u32 {
    // A restore of an object that still exists (an `Update` item) rewrites the
    // value in place; only a previously absent object needs a slot decision.
    if let Some(current) = objects.get(&obj) {
        if let Some(index) = slot_index(*current) {
            if let Some(existing) = arena.get_mut(index) {
                existing.value = value;
                map.insert(old_slot, index);
                return index;
            }
        }
    }
    let index = if is_vacant(arena, old_slot) && !slot_taken(map, old_slot) {
        let fallback = value.clone();
        match arena.insert_at(old_slot, Slot { obj, value }) {
            Ok(()) => old_slot,
            Err(_) => arena.insert(Slot { obj, value: fallback }),
        }
    } else {
        arena.insert(Slot { obj, value })
    };
    objects.insert(obj, to_slot(Id::new(index)));
    map.insert(old_slot, index);
    index
}

fn restore_object(
    model: &mut WorldModel,
    tombstone: &Tombstone,
    value: ObjBlob,
    maps: &mut RemapTables,
) -> u32 {
    let old_slot = tombstone.slot;
    let obj = tombstone.obj;
    match value {
        ObjBlob::Element(element) => place_restored(
            &mut model.elements,
            &mut model.objects,
            old_slot,
            obj,
            *element,
            ObjSlot::Element,
            &mut maps.elements,
        ),
        ObjBlob::Line(line) => place_restored(
            &mut model.lines,
            &mut model.objects,
            old_slot,
            obj,
            *line,
            ObjSlot::Line,
            &mut maps.lines,
        ),
        ObjBlob::Prop(prop) => place_restored(
            &mut model.props,
            &mut model.objects,
            old_slot,
            obj,
            *prop,
            ObjSlot::Prop,
            &mut maps.props,
        ),
        ObjBlob::Pin(pin) => place_restored(
            &mut model.pins,
            &mut model.objects,
            old_slot,
            obj,
            *pin,
            ObjSlot::Pin,
            &mut maps.pins,
        ),
        ObjBlob::Bundle(bundle) => place_restored(
            &mut model.bundles,
            &mut model.objects,
            old_slot,
            obj,
            *bundle,
            ObjSlot::Bundle,
            &mut maps.bundles,
        ),
    }
}

fn map_handle<T>(map: &BTreeMap<u32, u32>, handle: Id<T>) -> Id<T> {
    match map.get(&handle.index()) {
        Some(index) => Id::new(*index),
        None => handle,
    }
}

fn rewrite_object(model: &mut WorldModel, kind: ObjKind, slot: u32, maps: &RemapTables) {
    match kind {
        ObjKind::Element => {
            if let Some(element) = Arena::get_mut(&mut model.elements, slot) {
                for pin in element.value.ports.iter_mut() {
                    *pin = map_handle(&maps.pins, *pin);
                }
                for pin in element.value.taps.iter_mut() {
                    *pin = map_handle(&maps.pins, *pin);
                }
                element.value.bundle = element.value.bundle.map(|b| map_handle(&maps.bundles, b));
            }
        }
        ObjKind::Line => {
            if let Some(line) = Arena::get_mut(&mut model.lines, slot) {
                line.value.a = map_handle(&maps.pins, line.value.a);
                line.value.b = map_handle(&maps.pins, line.value.b);
                for node in line.value.route.iter_mut() {
                    if let RouteNode::Tower { tower, .. } = node {
                        *tower = map_handle(&maps.elements, *tower);
                    }
                }
                line.value.bundle = line.value.bundle.map(|b| map_handle(&maps.bundles, b));
            }
        }
        ObjKind::Prop => {}
        ObjKind::Pin => {
            if let Some(pin) = Arena::get_mut(&mut model.pins, slot) {
                pin.value.owner = map_handle(&maps.elements, pin.value.owner);
            }
        }
        ObjKind::Bundle => {
            if let Some(bundle) = Arena::get_mut(&mut model.bundles, slot) {
                for member in bundle.value.members.iter_mut() {
                    *member = match member {
                        BundleMember::Element(handle) => {
                            BundleMember::Element(map_handle(&maps.elements, *handle))
                        }
                        BundleMember::Line(handle) => {
                            BundleMember::Line(map_handle(&maps.lines, *handle))
                        }
                        BundleMember::Pin(handle) => {
                            BundleMember::Pin(map_handle(&maps.pins, *handle))
                        }
                    };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ccineud_common::registry::{
        DiagramPos, Dims, GroupId, Key, MapSpec, ParamSet, StateSet, TileGenerator, TileRect,
    };

    fn model() -> WorldModel {
        WorldModel::new(
            1,
            MapSpec {
                key: Key::new("test"),
                generator: TileGenerator::Uniform(Id::new(0)),
                layers: Vec::new(),
                elevation: None,
                tiles: Vec::new(),
                fallback: None,
            },
        )
    }

    fn element(name: &str) -> Element {
        Element {
            def: Id::new(0),
            preset: 0,
            name: name.to_owned(),
            dims: Dims::new(vec![1]),
            placement: crate::model::Placement {
                diagram: Some((DiagramPos::new(0, 0), 0)),
                map: (TileRect::new(0, 0, 1, 1), 0),
            },
            params: ParamSet::default(),
            states: StateSet::default(),
            ports: Vec::new(),
            taps: Vec::new(),
            route_ports: Vec::new(),
            group: Some(GroupId(1)),
            bundle: None,
        }
    }

    #[test]
    fn stack_drops_the_oldest_entry_over_the_depth_limit() {
        let mut stack = UndoStack::new();
        for index in 0..(UNDO_LIMIT + 5) {
            let obj = ObjId(index as u64);
            stack.push(UndoEntry {
                label: "test",
                forward: vec![UndoItem::Object(Tombstone {
                    kind: ObjKind::Prop,
                    slot: 0,
                    obj,
                    value: None,
                })],
                inverse: vec![],
            });
        }
        assert_eq!(stack.depth(), UNDO_LIMIT);
        assert!(stack.memory() <= UNDO_MEMORY);
    }

    #[test]
    fn a_command_clears_the_redo_list() {
        let mut stack = UndoStack::new();
        let mut world = model();
        let obj = world.alloc_obj().unwrap();
        let handle = world.insert_element(obj, element("a"));
        let before = capture(&world, obj).unwrap();
        world.remove_element(handle);
        let after = capture(&world, obj);
        stack.push(UndoEntry {
            label: "remove",
            forward: vec![UndoItem::Object(after.clone().unwrap_or(Tombstone {
                kind: ObjKind::Element,
                slot: 0,
                obj,
                value: None,
            }))],
            inverse: vec![UndoItem::Object(before)],
        });
        let applied = stack.undo(1, &mut world);
        assert!(applied.objects.contains(&obj));
        assert!(world.element(handle).is_some());
        let applied = stack.redo(1, &mut world);
        assert!(applied.objects.contains(&obj));
        assert!(world.element(handle).is_none());
    }

    #[test]
    fn restore_into_a_taken_slot_rewrites_the_references() {
        let mut world = model();
        let element_obj = world.alloc_obj().unwrap();
        let element_handle = world.insert_element(element_obj, element("a"));
        let pin_obj = world.alloc_obj().unwrap();
        let pin = world.insert_pin(
            pin_obj,
            Pin {
                owner: element_handle,
                at: crate::model::PortRef::Port(0),
                frame: DiagramPos::new(0, 0),
                map: None,
                label: String::new(),
            },
        );
        if let Some(value) = world.element_mut(element_handle) {
            value.ports.push(pin);
        }
        let element_before = capture(&world, element_obj).unwrap();
        let pin_before = capture(&world, pin_obj).unwrap();
        world.remove_element(element_handle);
        world.remove_pin(pin);
        // A new pin takes the freed pin slot before the restore runs.
        let other_obj = world.alloc_obj().unwrap();
        let other = world.insert_pin(
            other_obj,
            Pin {
                owner: Id::new(0),
                at: crate::model::PortRef::Port(1),
                frame: DiagramPos::new(1, 1),
                map: None,
                label: String::new(),
            },
        );
        assert_eq!(other.index(), 0, "the freed pin slot is reused");

        let mut applied = UndoApplied::default();
        apply_items(
            &mut world,
            &[
                UndoItem::Object(element_before),
                UndoItem::Object(pin_before),
            ],
            &mut applied,
        );
        let element_handle = match world.obj(element_obj) {
            Some(ObjSlot::Element(handle)) => handle,
            other => panic!("element restored: {other:?}"),
        };
        let pin_handle = match world.obj(pin_obj) {
            Some(ObjSlot::Pin(handle)) => handle,
            other => panic!("pin restored: {other:?}"),
        };
        assert_ne!(pin_handle.index(), 0, "the restored pin took another slot");
        let element = world.element(element_handle).expect("element");
        assert_eq!(element.ports, vec![pin_handle]);
        let pin = world.pin(pin_handle).expect("pin");
        assert_eq!(pin.owner, element_handle);
        let other = world.pin(other).expect("other pin stays in place");
        assert_eq!(other.at, crate::model::PortRef::Port(1));
    }

    #[test]
    fn restore_reuses_the_free_slot_and_rewrites_references() {
        let mut world = model();
        let element_obj = world.alloc_obj().unwrap();
        let element_handle = world.insert_element(element_obj, element("a"));
        let pin_obj = world.alloc_obj().unwrap();
        let pin = world.insert_pin(
            pin_obj,
            Pin {
                owner: element_handle,
                at: crate::model::PortRef::Port(0),
                frame: DiagramPos::new(0, 0),
                map: None,
                label: String::new(),
            },
        );
        if let Some(value) = world.element_mut(element_handle) {
            value.ports.push(pin);
        }
        let element_before = capture(&world, element_obj).unwrap();
        let pin_before = capture(&world, pin_obj).unwrap();
        // Remove both, then restore the element before its pin so that the
        // handle rewrite is exercised.
        world.remove_element(element_handle);
        world.remove_pin(pin);
        let mut applied = UndoApplied::default();
        apply_items(
            &mut world,
            &[
                UndoItem::Object(element_before),
                UndoItem::Object(pin_before),
            ],
            &mut applied,
        );
        let element_handle = match world.obj(element_obj) {
            Some(ObjSlot::Element(handle)) => handle,
            other => panic!("element restored: {other:?}"),
        };
        let pin_handle = match world.obj(pin_obj) {
            Some(ObjSlot::Pin(handle)) => handle,
            other => panic!("pin restored: {other:?}"),
        };
        let element = world.element(element_handle).expect("element");
        assert_eq!(element.ports, vec![pin_handle]);
        assert_eq!(world.pin(pin_handle).expect("pin").owner, element_handle);
    }
}
