//! Slot arena with a free list.
//!
//! [`Slab`] owns the objects that [`Id`](crate::Id) handles index. Deleting an
//! object returns its slot to the free list, and the next insert reuses the
//! head of that list.

use core::fmt;

use ccineud_codec::{Decode, Decoder, Encode, Encoder, Error as CodecError};

/// One slot of a [`Slab`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry<T> {
    /// Free slot; `next` is the next free slot in the free list.
    Vacant {
        /// Next free slot, `None` at the end of the chain.
        next: Option<u32>,
    },
    /// Occupied slot.
    Occupied {
        /// Stored value.
        value: T,
    },
}

/// Error returned by [`Slab::insert_at`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlabError {
    /// The index is outside the allocated slot range.
    OutOfRange,
    /// The slot is already occupied.
    Occupied,
}

/// Arena indexed by `u32` slots (callers wrap them in [`Id`](crate::Id)), with
/// a free list for deleted slots.
///
/// The public API only hands out `u32` indices; the internal representation is
/// kept private so that the free-list invariant can never be broken from the
/// outside:
///
/// * `len` equals the number of occupied slots;
/// * the free list starting at `free_head` visits every vacant slot exactly
///   once and terminates with `None`.
#[derive(Clone, PartialEq, Eq)]
pub struct Slab<T> {
    entries: Vec<Entry<T>>,
    free_head: Option<u32>,
    len: u32,
}

impl<T> Default for Slab<T> {
    fn default() -> Self {
        Slab::new()
    }
}

impl<T: fmt::Debug> fmt::Debug for Slab<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Slab")
            .field("entries", &self.entries)
            .field("free_head", &self.free_head)
            .field("len", &self.len)
            .finish()
    }
}

impl<T> Slab<T> {
    /// Creates an empty slab.
    pub const fn new() -> Self {
        Slab {
            entries: Vec::new(),
            free_head: None,
            len: 0,
        }
    }

    /// Creates an empty slab with room for `capacity` slots.
    pub fn with_capacity(capacity: usize) -> Self {
        Slab {
            entries: Vec::with_capacity(capacity),
            free_head: None,
            len: 0,
        }
    }

    /// Number of occupied slots.
    #[inline]
    pub const fn len(&self) -> u32 {
        self.len
    }

    /// Whether the slab holds no object.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Number of allocated slots, occupied or vacant.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.entries.len()
    }

    /// Borrows the value at `index`, if the slot exists and is occupied.
    #[inline]
    pub fn get(&self, index: u32) -> Option<&T> {
        match self.entries.get(index as usize) {
            Some(Entry::Occupied { value }) => Some(value),
            _ => None,
        }
    }

    /// Mutably borrows the value at `index`, if the slot exists and is occupied.
    #[inline]
    pub fn get_mut(&mut self, index: u32) -> Option<&mut T> {
        match self.entries.get_mut(index as usize) {
            Some(Entry::Occupied { value }) => Some(value),
            _ => None,
        }
    }

    /// Whether `index` exists and is occupied.
    #[inline]
    pub fn contains(&self, index: u32) -> bool {
        self.get(index).is_some()
    }

    /// Inserts a value, reusing a free slot when one is available.
    ///
    /// Returns the slot index. The index space is `u32`, so at most
    /// `u32::MAX` slots can ever exist; exceeding it is a programming error,
    /// not a netlist error.
    pub fn insert(&mut self, value: T) -> u32 {
        match self.free_head {
            Some(index) => {
                let next = match self.entries[index as usize] {
                    Entry::Vacant { next } => next,
                    Entry::Occupied { .. } => unreachable!("free list points at an occupied slot"),
                };
                self.entries[index as usize] = Entry::Occupied { value };
                self.free_head = next;
                self.len += 1;
                index
            }
            None => {
                let index = self.entries.len();
                assert!(
                    index <= u32::MAX as usize,
                    "slab slot index must fit in u32"
                );
                self.entries.push(Entry::Occupied { value });
                self.len += 1;
                index as u32
            }
        }
    }

    /// Inserts a value into a specific vacant slot.
    ///
    /// Used by undo/redo to write an object back into its original slot when
    /// that slot has not been taken by another object. `index` must exist and
    /// be vacant; the slot is unlinked from the free list. The free-list
    /// invariant is preserved, so later [`insert`](Self::insert) calls skip
    /// the newly occupied slot.
    pub fn insert_at(&mut self, index: u32, value: T) -> Result<(), SlabError> {
        let next = match self.entries.get(index as usize) {
            None => return Err(SlabError::OutOfRange),
            Some(Entry::Occupied { .. }) => return Err(SlabError::Occupied),
            Some(Entry::Vacant { next }) => *next,
        };
        if self.free_head == Some(index) {
            self.free_head = next;
        } else {
            let mut cursor = self.free_head;
            loop {
                let current = match cursor {
                    Some(current) => current,
                    None => unreachable!("free list does not contain the vacant slot"),
                };
                let after = match self.entries[current as usize] {
                    Entry::Vacant { next } => next,
                    Entry::Occupied { .. } => {
                        unreachable!("free list points at an occupied slot")
                    }
                };
                if after == Some(index) {
                    self.entries[current as usize] = Entry::Vacant { next };
                    break;
                }
                cursor = after;
            }
        }
        self.entries[index as usize] = Entry::Occupied { value };
        self.len += 1;
        Ok(())
    }

    /// Removes and returns the value at `index`.
    pub fn remove(&mut self, index: u32) -> Option<T> {
        match self.entries.get_mut(index as usize) {
            Some(slot @ Entry::Occupied { .. }) => {
                let old = core::mem::replace(
                    slot,
                    Entry::Vacant {
                        next: self.free_head,
                    },
                );
                self.free_head = Some(index);
                self.len -= 1;
                match old {
                    Entry::Occupied { value } => Some(value),
                    Entry::Vacant { .. } => unreachable!(),
                }
            }
            _ => None,
        }
    }

    /// Removes every object and every slot.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.free_head = None;
        self.len = 0;
    }

    /// Iterates over occupied slots in ascending index order.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &T)> + '_ {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| match e {
                Entry::Occupied { value } => Some((i as u32, value)),
                Entry::Vacant { .. } => None,
            })
    }

    /// Iterates mutably over occupied slots in ascending index order.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (u32, &mut T)> + '_ {
        self.entries
            .iter_mut()
            .enumerate()
            .filter_map(|(i, e)| match e {
                Entry::Occupied { value } => Some((i as u32, value)),
                Entry::Vacant { .. } => None,
            })
    }

    /// Iterates over occupied slot indices in ascending order.
    pub fn keys(&self) -> impl Iterator<Item = u32> + '_ {
        self.iter().map(|(i, _)| i)
    }

    /// Iterates over vacant slot indices in ascending order.
    pub fn vacant_indices(&self) -> impl Iterator<Item = u32> + '_ {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| match e {
                Entry::Vacant { .. } => Some(i as u32),
                Entry::Occupied { .. } => None,
            })
    }

    /// First vacant slot index, if any.
    #[inline]
    pub fn first_vacant(&self) -> Option<u32> {
        self.free_head
    }

    /// Borrows the raw slot at `index` (occupied or vacant), for invariant
    /// checks and serialization.
    #[inline]
    pub fn entry(&self, index: u32) -> Option<&Entry<T>> {
        self.entries.get(index as usize)
    }

    /// Rebuilds a slab from raw entries (used by decoders).
    ///
    /// The free list is recomputed from the vacant entries, so the encoded
    /// `next` pointers do not have to match.
    pub fn from_entries(mut entries: Vec<Entry<T>>) -> Slab<T> {
        let len = entries
            .iter()
            .filter(|entry| matches!(entry, Entry::Occupied { .. }))
            .count() as u32;
        let mut free_head = None;
        for index in (0..entries.len()).rev() {
            if let Entry::Vacant { next } = &mut entries[index] {
                *next = free_head;
                free_head = Some(index as u32);
            }
        }
        Slab {
            entries,
            free_head,
            len,
        }
    }

    /// Compacts the slab so that occupied slots occupy `0..len` in their
    /// current index order.
    ///
    /// Returns the old-index -> new-index map (`None` for vacant slots). This
    /// is the raw slot compaction; handle remapping is layered on top of it by
    /// the netlist.
    pub fn compact(&mut self) -> Vec<Option<u32>> {
        let old_len = self.entries.len();
        let mut map = vec![None; old_len];
        let mut new_entries = Vec::with_capacity(self.len as usize);
        let mut next = 0u32;
        for (index, entry) in self.entries.drain(..).enumerate() {
            if let Entry::Occupied { value } = entry {
                map[index] = Some(next);
                new_entries.push(Entry::Occupied { value });
                next += 1;
            }
        }
        self.entries = new_entries;
        self.free_head = None;
        self.len = next;
        map
    }
}

impl<T, C: ?Sized> Encode<C> for Slab<T>
where
    T: Encode<C>,
{
    fn encode<E: Encoder>(
        &self,
        encoder: &mut E,
        ctx: &mut C,
    ) -> Result<(), CodecError<E::Source>> {
        let count = u32::try_from(self.capacity())
            .map_err(|_| CodecError::unsupported("slab capacity exceeds u32"))?;
        encoder.begin_seq(count as usize)?;
        for index in 0..count {
            let slot = match self.entry(index) {
                Some(Entry::Occupied { value }) => Some(value),
                Some(Entry::Vacant { .. }) => None,
                None => return Err(CodecError::invalid("slab slot is missing")),
            };
            slot.encode(encoder, ctx)?;
        }
        encoder.end_seq()
    }
}

impl<T, C: ?Sized> Decode<C> for Slab<T>
where
    T: Decode<C>,
{
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, CodecError<D::Source>> {
        let count = decoder.begin_seq()?;
        let mut entries = Vec::with_capacity(count.min(4096));
        for _ in 0..count {
            match decoder.decode::<Option<T>, C>(ctx)? {
                Some(value) => entries.push(Entry::Occupied { value }),
                None => entries.push(Entry::Vacant { next: None }),
            }
        }
        decoder.end_seq()?;
        Ok(Slab::from_entries(entries))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_free_list<T>(slab: &Slab<T>) {
        let mut seen = vec![false; slab.capacity()];
        let mut cursor = slab.free_head;
        let mut visited = 0usize;
        while let Some(index) = cursor {
            assert!(
                (index as usize) < slab.capacity(),
                "free index out of range"
            );
            assert!(!seen[index as usize], "free list contains a cycle");
            seen[index as usize] = true;
            visited += 1;
            match slab.entry(index) {
                Some(Entry::Vacant { next }) => cursor = *next,
                _ => panic!("free list points at an occupied slot"),
            }
        }
        let vacant = slab.capacity() - slab.len() as usize;
        assert_eq!(visited, vacant, "free list must cover every vacant slot");
    }

    #[test]
    fn insert_remove_reuses_slots() {
        let mut slab = Slab::new();
        let a = slab.insert("a");
        let b = slab.insert("b");
        let c = slab.insert("c");
        assert_eq!((a, b, c), (0, 1, 2));
        assert_eq!(slab.len(), 3);
        check_free_list(&slab);
        assert_eq!(slab.remove(b), Some("b"));
        assert_eq!(slab.len(), 2);
        check_free_list(&slab);
        let d = slab.insert("d");
        assert_eq!(d, b, "free slot must be reused at the head of the chain");
        check_free_list(&slab);
        assert_eq!(slab.get(b), Some(&"d"));
        assert_eq!(slab.remove(99), None);
        assert_eq!(slab.remove(b), Some("d"));
        check_free_list(&slab);
        assert_eq!(slab.keys().collect::<Vec<_>>(), vec![a, c]);
    }

    #[test]
    fn insert_at_restores_a_vacant_slot() {
        let mut slab = Slab::new();
        let a = slab.insert("a");
        let b = slab.insert("b");
        let c = slab.insert("c");
        assert_eq!(slab.remove(b), Some("b"));
        check_free_list(&slab);

        assert_eq!(slab.insert_at(b, "B"), Ok(()));
        assert_eq!(slab.get(b), Some(&"B"));
        assert_eq!(slab.len(), 3);
        check_free_list(&slab);

        // The restored slot is no longer in the free list.
        assert_eq!(slab.insert("d"), 3);
        assert_eq!(slab.keys().collect::<Vec<_>>(), vec![a, b, c, 3]);
        check_free_list(&slab);
    }

    #[test]
    fn insert_at_rejects_occupied_and_out_of_range_slots() {
        let mut slab = Slab::new();
        assert_eq!(slab.insert_at(0, "x"), Err(SlabError::OutOfRange));

        let a = slab.insert("a");
        assert_eq!(slab.insert_at(a, "b"), Err(SlabError::Occupied));
        assert_eq!(slab.get(a), Some(&"a"));
        assert_eq!(slab.len(), 1);
        check_free_list(&slab);
    }

    #[test]
    fn insert_at_unlinks_head_middle_and_tail_of_the_free_list() {
        let mut slab = Slab::new();
        for i in 0..4 {
            slab.insert(i);
        }
        // Free list is LIFO: remove 0, then 2, then 3 -> 3 -> 2 -> 0.
        slab.remove(0);
        slab.remove(2);
        slab.remove(3);
        check_free_list(&slab);

        assert_eq!(slab.insert_at(2, 20), Ok(())); // middle
        check_free_list(&slab);
        assert_eq!(slab.insert_at(0, 10), Ok(())); // tail
        check_free_list(&slab);
        assert_eq!(slab.insert_at(3, 30), Ok(())); // head
        check_free_list(&slab);

        assert_eq!(slab.len(), 4);
        assert_eq!(slab.keys().collect::<Vec<_>>(), vec![0, 1, 2, 3]);
        assert_eq!(slab.insert(40), 4);
        check_free_list(&slab);
    }

    #[test]
    fn compact_renumbers_in_index_order() {
        let mut slab = Slab::new();
        let a = slab.insert(1);
        let b = slab.insert(2);
        let c = slab.insert(3);
        slab.remove(a);
        slab.remove(c);
        let map = slab.compact();
        assert_eq!(map.len(), 3);
        assert_eq!(map[0], None);
        assert_eq!(map[1], Some(0));
        assert_eq!(map[2], None);
        assert_eq!(slab.len(), 1);
        assert_eq!(slab.get(0), Some(&2));
        assert_eq!(slab.capacity(), 1);
        check_free_list(&slab);
        let _ = b;
    }

    #[test]
    fn clear_empties_the_slab() {
        let mut slab = Slab::new();
        slab.insert(1);
        slab.insert(2);
        slab.clear();
        assert!(slab.is_empty());
        assert_eq!(slab.capacity(), 0);
        check_free_list(&slab);
    }
}
