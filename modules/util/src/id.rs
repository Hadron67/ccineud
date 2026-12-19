//! Typed slot handles.

use core::cmp::Ordering;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::marker::PhantomData;

use ccineud_codec_macros::{Decode as DeriveDecode, Encode as DeriveEncode};

/// A typed slot index into a [`Slab`](crate::Slab).
///
/// The payload is a plain `u32` without a generation counter. `T` is only a
/// type tag: it keeps handles of different objects from being mixed up, but it
/// neither owns nor borrows the object, and it imposes no bounds on `T`.
///
/// Two handles are equal exactly when their indices are equal, so the derives
/// one would expect of an integer (`Copy`, `Ord`, `Hash`, …) are implemented
/// by hand and hold for every `T`.
#[repr(transparent)]
#[derive(DeriveEncode, DeriveDecode)]
#[codec(transparent)]
pub struct Id<T> {
    index: u32,
    #[codec(skip)]
    marker: PhantomData<fn() -> T>,
}

impl<T> Id<T> {
    /// Builds a handle from a raw slot index.
    #[inline]
    pub const fn new(index: u32) -> Self {
        Id {
            index,
            marker: PhantomData,
        }
    }

    /// Raw slot index.
    #[inline]
    pub const fn index(self) -> u32 {
        self.index
    }
}

impl<T> Clone for Id<T> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Id<T> {}

impl<T> Default for Id<T> {
    #[inline]
    fn default() -> Self {
        Id::new(0)
    }
}

impl<T> PartialEq for Id<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
    }
}

impl<T> Eq for Id<T> {}

impl<T> PartialOrd for Id<T> {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<T> Ord for Id<T> {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        self.index.cmp(&other.index)
    }
}

impl<T> Hash for Id<T> {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.index.hash(state);
    }
}

impl<T> fmt::Debug for Id<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Id").field(&self.index).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// Deliberately implements nothing: `Id<Marker>` must still be `Copy`,
    /// comparable and hashable.
    struct Marker;

    #[test]
    fn index_round_trips() {
        assert_eq!(Id::<Marker>::new(0).index(), 0);
        assert_eq!(Id::<Marker>::new(7).index(), 7);
        assert_eq!(Id::<Marker>::new(u32::MAX).index(), u32::MAX);
    }

    #[test]
    fn default_is_slot_zero() {
        assert_eq!(Id::<Marker>::default(), Id::new(0));
    }

    #[test]
    fn handles_order_by_index() {
        let mut ids = vec![Id::<Marker>::new(2), Id::new(0), Id::new(1)];
        ids.sort();
        assert_eq!(ids, vec![Id::new(0), Id::new(1), Id::new(2)]);
        assert!(Id::<Marker>::new(1) < Id::new(2));
    }

    #[test]
    fn handles_are_hashable_and_copyable() {
        let mut map = BTreeMap::new();
        map.insert(Id::<Marker>::new(5), "five");
        let id = Id::<Marker>::new(5);
        let copy = id;
        assert_eq!(map.get(&copy), Some(&"five"));
        assert_eq!(id, copy.clone());
    }

    #[test]
    fn debug_prints_the_index() {
        assert_eq!(format!("{:?}", Id::<Marker>::new(3)), "Id(3)");
    }

    #[test]
    fn the_wire_form_is_the_raw_u32_index() {
        use ccineud_codec::binary::{BinaryDecode, BinaryEncode};
        let id = Id::<Marker>::new(7);
        let bytes = id.to_bytes().expect("id encodes");
        assert_eq!(bytes, 7u32.to_bytes().expect("u32 encodes"));
        assert_eq!(Id::<Marker>::from_bytes(&bytes).expect("id decodes"), id);
    }
}
