//! Object ids, slots and the per-object-class arenas.
//!
//! Handles are [`ccineud_util::Id`] slot indices without generation counters;
//! cross-crate identity is the protocol's `ObjId`, allocated from the model's
//! monotonic high-water mark and never reused.

use std::collections::BTreeMap;

use ccineud_common::proto::ObjId;
use ccineud_util::{Id, Slab};

use crate::error::ErrorCode;

/// The reverse index entry of an object id.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ObjSlot {
    /// Element.
    Element(Id<crate::model::Element>),
    /// Line.
    Line(Id<crate::model::Line>),
    /// Prop.
    Prop(Id<crate::model::Prop>),
    /// Pin.
    Pin(Id<crate::model::Pin>),
    /// Display bundle.
    Bundle(Id<crate::model::Bundle>),
}

/// Arena payload: the object id plus its value.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot<T> {
    /// Id assigned to the object.
    pub obj: ObjId,
    /// The object.
    pub value: T,
}

/// The per-class arena type.
pub type Arena<T> = Slab<Slot<T>>;

/// Allocates a new object id (`u64::MAX` is not allocatable).
pub fn alloc_obj(next: &mut u64) -> Result<ObjId, ErrorCode> {
    if *next == u64::MAX {
        return Err(ErrorCode::ID_EXHAUSTED);
    }
    let id = ObjId(*next);
    *next += 1;
    Ok(id)
}

/// Inserts a value into an arena and registers its reverse index.
pub fn insert<T>(
    arena: &mut Arena<T>,
    objects: &mut BTreeMap<ObjId, ObjSlot>,
    obj: ObjId,
    value: T,
    to_slot: fn(Id<T>) -> ObjSlot,
) -> Id<T> {
    let index = arena.insert(Slot { obj, value });
    let handle = Id::new(index);
    objects.insert(obj, to_slot(handle));
    handle
}

/// Removes a value and its reverse index entry.
pub fn remove<T>(
    arena: &mut Arena<T>,
    objects: &mut BTreeMap<ObjId, ObjSlot>,
    handle: Id<T>,
) -> Option<Slot<T>> {
    let removed = arena.remove(handle.index())?;
    objects.remove(&removed.obj);
    Some(removed)
}

/// Looks up a value.
pub fn get<T>(arena: &Arena<T>, handle: Id<T>) -> Option<&T> {
    arena.get(handle.index()).map(|slot| &slot.value)
}

/// Looks up a value mutably.
pub fn get_mut<T>(arena: &mut Arena<T>, handle: Id<T>) -> Option<&mut T> {
    arena.get_mut(handle.index()).map(|slot| &mut slot.value)
}

/// The id of the object in a slot.
pub fn obj_of<T>(arena: &Arena<T>, handle: Id<T>) -> Option<ObjId> {
    arena.get(handle.index()).map(|slot| slot.obj)
}

/// Iterates over occupied slots in ascending index order.
pub fn iter<T>(arena: &Arena<T>) -> impl Iterator<Item = (Id<T>, &T)> + '_ {
    arena.iter().map(|(index, slot)| (Id::new(index), &slot.value))
}

/// Iterates mutably over occupied slots in ascending index order.
pub fn iter_mut<T>(arena: &mut Arena<T>) -> impl Iterator<Item = (Id<T>, &mut T)> + '_ {
    arena
        .iter_mut()
        .map(|(index, slot)| (Id::new(index), &mut slot.value))
}

/// Occupied slot count.
pub fn occupied<T>(arena: &Arena<T>) -> u32 {
    arena.keys().count() as u32
}
