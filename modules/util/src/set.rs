//! Small sorted set.
//!
//! `Set` is used where iteration order has to be part of the result: the
//! terminals of a node, for instance. A sorted `Vec` gives a fixed traversal
//! order without hashing, matching the determinism rule of the architecture
//! document.

use core::iter::FromIterator;

use ccineud_codec::{Decode, Decoder, Encode, Encoder, Error};

/// Sorted set backed by a `Vec`; iteration order is ascending.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Set<T> {
    items: Vec<T>,
}

impl<T> Set<T> {
    /// Creates an empty set.
    pub const fn new() -> Self {
        Set { items: Vec::new() }
    }

    /// Number of elements.
    #[inline]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the set is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Removes every element.
    #[inline]
    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Elements in ascending order.
    #[inline]
    pub fn as_slice(&self) -> &[T] {
        &self.items
    }

    /// Iterates in ascending order.
    pub fn iter(&self) -> core::slice::Iter<'_, T> {
        self.items.iter()
    }
}

impl<T: Ord> Set<T> {
    /// Inserts an element; returns whether it was newly inserted.
    pub fn insert(&mut self, item: T) -> bool {
        match self.items.binary_search(&item) {
            Ok(_) => false,
            Err(pos) => {
                self.items.insert(pos, item);
                true
            }
        }
    }

    /// Removes an element; returns whether it was present.
    pub fn remove(&mut self, item: &T) -> bool {
        match self.items.binary_search(item) {
            Ok(pos) => {
                self.items.remove(pos);
                true
            }
            Err(_) => false,
        }
    }

    /// Whether the set contains `item`.
    pub fn contains(&self, item: &T) -> bool {
        self.items.binary_search(item).is_ok()
    }

    /// Re-sorts the set; used after bulk rewrites of the stored keys.
    pub fn sort(&mut self) {
        self.items.sort();
        self.items.dedup();
    }
}

impl<T: Encode<C> + Ord, C: ?Sized> Encode<C> for Set<T> {
    fn encode<E: Encoder>(&self, encoder: &mut E, ctx: &mut C) -> Result<(), Error<E::Source>> {
        encoder.begin_seq(self.items.len())?;
        for item in &self.items {
            item.encode(encoder, ctx)?;
        }
        encoder.end_seq()
    }
}

impl<T: Decode<C> + Ord, C: ?Sized> Decode<C> for Set<T> {
    fn decode<D: Decoder>(decoder: &mut D, ctx: &mut C) -> Result<Self, Error<D::Source>> {
        let len = decoder.begin_seq()?;
        let mut set = Set::new();
        for _ in 0..len {
            set.insert(decoder.decode::<T, C>(ctx)?);
        }
        decoder.end_seq()?;
        Ok(set)
    }
}

impl<T: Ord> FromIterator<T> for Set<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let mut items: Vec<T> = iter.into_iter().collect();
        items.sort();
        items.dedup();
        Set { items }
    }
}

impl<'a, T: Ord + 'a> IntoIterator for &'a Set<T> {
    type Item = &'a T;
    type IntoIter = core::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.iter()
    }
}

impl<T> IntoIterator for Set<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::Set;

    #[test]
    fn set_stays_sorted_and_unique() {
        let mut set = Set::new();
        assert!(set.insert(3));
        assert!(set.insert(1));
        assert!(!set.insert(3));
        assert!(set.insert(2));
        assert_eq!(set.as_slice(), &[1, 2, 3]);
        assert!(set.contains(&2));
        assert!(!set.contains(&4));
        assert!(set.remove(&2));
        assert!(!set.remove(&2));
        assert_eq!(set.iter().copied().collect::<Vec<_>>(), vec![1, 3]);
        let rebuilt: Set<_> = [3, 3, 1, 2].into_iter().collect();
        assert_eq!(rebuilt.as_slice(), &[1, 2, 3]);
    }
}
