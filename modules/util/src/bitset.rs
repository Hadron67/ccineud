//! Bitset with an inline window for small sets.
//!
//! [`BitSet`] keeps its first 128 bits in four inline words and only spills to
//! a heap buffer when a bit at index 128 or above is inserted. Tag sets are
//! expected to stay small, so the common case does not allocate.
//!
//! Bit `n` lives in word `n / 32` at offset `n % 32`, so iteration and the
//! binary operations visit bits in ascending index order. Setting a bit past
//! the current capacity grows the storage in whole words; clearing a bit never
//! shrinks it again, so alternating sets and clears do not reallocate.
//! [`BitSet::clear`] resets the set to the inline representation.
//!
//! Reads of bits outside the capacity return `false` rather than panicking.
//! Binary operations come both in place ([`BitSet::union_with`] and friends)
//! and allocating ([`BitSet::union`] and friends); [`PartialEq`] ignores
//! trailing zero words, so a value compares equal regardless of how far its
//! storage once grew.

use core::fmt;
use core::hash::{Hash, Hasher};

/// Number of words stored inline.
const INLINE_WORDS: usize = 4;
/// Number of bits addressable without allocating.
const INLINE_BITS: usize = INLINE_WORDS * 32;

/// Backing storage of a [`BitSet`].
#[derive(Clone)]
enum BitSetData {
    /// Inline storage for the first [`INLINE_BITS`] bits.
    Static([u32; INLINE_WORDS]),
    /// Heap storage, used once a bit at index [`INLINE_BITS`] or above is set.
    Dynamic(Vec<u32>),
}

/// A set of `u32` bit indices with inline storage for small sets.
///
/// See the [module documentation](self) for the storage and ordering rules.
/// The type does not implement [`Copy`]: the dynamic representation owns a
/// heap buffer.
#[derive(Clone)]
pub struct BitSet {
    data: BitSetData,
}

impl BitSet {
    /// Creates an empty set with inline capacity.
    pub const fn new() -> Self {
        BitSet {
            data: BitSetData::Static([0; INLINE_WORDS]),
        }
    }

    /// Creates an empty set with room for at least `bits` bits.
    ///
    /// The capacity is rounded up to whole 32-bit words; requests up to 128
    /// bits stay inline.
    pub fn with_capacity(bits: usize) -> Self {
        if bits <= INLINE_BITS {
            Self::new()
        } else {
            BitSet {
                data: BitSetData::Dynamic(vec![0; bits.div_ceil(32)]),
            }
        }
    }

    /// Number of addressable bits, always a multiple of 32.
    ///
    /// An inline set addresses 128 bits. The capacity only grows when a bit
    /// outside it is set (or through [`with_capacity`](Self::with_capacity)).
    #[inline]
    pub fn capacity(&self) -> usize {
        self.words().len() * 32
    }

    /// Number of set bits.
    #[inline]
    pub fn len(&self) -> usize {
        self.words()
            .iter()
            .map(|word| word.count_ones() as usize)
            .sum()
    }

    /// Whether the set holds no bit.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.words().iter().all(|&word| word == 0)
    }

    /// Whether `bit` is set.
    ///
    /// Bits outside the capacity are clear.
    #[inline]
    pub fn contains(&self, bit: u32) -> bool {
        let index = (bit / 32) as usize;
        match self.words().get(index) {
            Some(&word) => word & (1u32 << (bit % 32)) != 0,
            None => false,
        }
    }

    /// Sets `bit`, returning whether it was previously clear.
    ///
    /// Grows the storage when `bit` lies outside the current capacity.
    pub fn insert(&mut self, bit: u32) -> bool {
        let index = (bit / 32) as usize;
        self.ensure_words(index + 1);
        let mask = 1u32 << (bit % 32);
        let word = &mut self.words_mut()[index];
        let was_set = *word & mask != 0;
        *word |= mask;
        !was_set
    }

    /// Clears `bit`, returning whether it was previously set.
    ///
    /// Bits outside the capacity are already clear, so removing one returns
    /// `false` and does not allocate. The backing storage is not shrunk.
    pub fn remove(&mut self, bit: u32) -> bool {
        let index = (bit / 32) as usize;
        let mask = 1u32 << (bit % 32);
        match self.words_mut().get_mut(index) {
            Some(word) => {
                let was_set = *word & mask != 0;
                *word &= !mask;
                was_set
            }
            None => false,
        }
    }

    /// Removes every bit and releases dynamic storage.
    ///
    /// The capacity returns to 128 bits, mirroring
    /// [`Slab::clear`](crate::Slab::clear).
    pub fn clear(&mut self) {
        self.data = BitSetData::Static([0; INLINE_WORDS]);
    }

    /// Iterates over the set bit indices in ascending order.
    pub fn iter(&self) -> impl Iterator<Item = u32> + '_ {
        self.words()
            .iter()
            .enumerate()
            .flat_map(|(index, &word)| WordBits {
                word,
                base: (index as u32) * 32,
            })
    }

    /// Adds every bit of `other` to `self`, growing it when necessary.
    pub fn union_with(&mut self, other: &Self) {
        let other_words = other.words();
        if other_words.len() > self.words().len() {
            self.ensure_words(other_words.len());
        }
        for (word, &other_word) in self.words_mut().iter_mut().zip(other_words) {
            *word |= other_word;
        }
    }

    /// Returns the union of `self` and `other`.
    pub fn union(&self, other: &Self) -> Self {
        let mut result = self.clone();
        result.union_with(other);
        result
    }

    /// Keeps only the bits also present in `other`.
    ///
    /// The storage size does not change, so words of `self` beyond the
    /// capacity of `other` are cleared but kept allocated.
    pub fn intersection_with(&mut self, other: &Self) {
        let other_words = other.words();
        let words = self.words_mut();
        let shared = words.len().min(other_words.len());
        for (word, &other_word) in words[..shared].iter_mut().zip(&other_words[..shared]) {
            *word &= other_word;
        }
        for word in &mut words[shared..] {
            *word = 0;
        }
    }

    /// Returns the intersection of `self` and `other`.
    pub fn intersection(&self, other: &Self) -> Self {
        let mut result = self.clone();
        result.intersection_with(other);
        result
    }

    /// Removes every bit of `other` from `self`.
    pub fn difference_with(&mut self, other: &Self) {
        let other_words = other.words();
        for (word, &other_word) in self.words_mut().iter_mut().zip(other_words) {
            *word &= !other_word;
        }
    }

    /// Returns the bits of `self` that are not in `other`.
    pub fn difference(&self, other: &Self) -> Self {
        let mut result = self.clone();
        result.difference_with(other);
        result
    }

    /// Whether every bit of `self` is also set in `other`.
    ///
    /// The empty set is a subset of every set, including itself.
    pub fn is_subset(&self, other: &Self) -> bool {
        let other_words = other.words();
        self.words()
            .iter()
            .enumerate()
            .all(|(index, &word)| word & !other_words.get(index).copied().unwrap_or(0) == 0)
    }

    /// Whether `self` and `other` share at least one set bit.
    pub fn intersects(&self, other: &Self) -> bool {
        self.words()
            .iter()
            .zip(other.words())
            .any(|(&word, &other_word)| word & other_word != 0)
    }

    /// Whether `self` and `other` share no set bit.
    #[inline]
    pub fn is_disjoint(&self, other: &Self) -> bool {
        !self.intersects(other)
    }

    /// Borrows the backing words.
    #[inline]
    fn words(&self) -> &[u32] {
        match &self.data {
            BitSetData::Static(words) => words,
            BitSetData::Dynamic(words) => words,
        }
    }

    /// Mutably borrows the backing words.
    #[inline]
    fn words_mut(&mut self) -> &mut [u32] {
        match &mut self.data {
            BitSetData::Static(words) => words,
            BitSetData::Dynamic(words) => words,
        }
    }

    /// Grows the storage to at least `words` words, zero-filling the new ones.
    fn ensure_words(&mut self, words: usize) {
        if words <= self.words().len() {
            return;
        }
        match &mut self.data {
            BitSetData::Static(inline) => {
                let mut buffer = Vec::with_capacity(words);
                buffer.extend_from_slice(inline);
                buffer.resize(words, 0);
                self.data = BitSetData::Dynamic(buffer);
            }
            BitSetData::Dynamic(dynamic) => dynamic.resize(words, 0),
        }
    }

    /// Words up to the last non-zero one, the canonical form used by
    /// [`PartialEq`] and [`Hash`].
    fn significant_words(&self) -> &[u32] {
        let words = self.words();
        let len = words
            .iter()
            .rposition(|&word| word != 0)
            .map_or(0, |index| index + 1);
        &words[..len]
    }
}

impl Default for BitSet {
    #[inline]
    fn default() -> Self {
        BitSet::new()
    }
}

impl PartialEq for BitSet {
    fn eq(&self, other: &Self) -> bool {
        self.significant_words() == other.significant_words()
    }
}

impl Eq for BitSet {}

impl Hash for BitSet {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.significant_words().hash(state);
    }
}

impl fmt::Debug for BitSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// Yields the set bits of one word in ascending order.
struct WordBits {
    word: u32,
    base: u32,
}

impl Iterator for WordBits {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        if self.word == 0 {
            return None;
        }
        let offset = self.word.trailing_zeros();
        self.word &= self.word - 1;
        Some(self.base + offset)
    }
}

#[cfg(test)]
mod tests {
    use super::BitSet;
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    fn bits(values: &[u32]) -> BitSet {
        let mut set = BitSet::new();
        for &bit in values {
            set.insert(bit);
        }
        set
    }

    fn collected(set: &BitSet) -> Vec<u32> {
        set.iter().collect()
    }

    fn hash_of(set: &BitSet) -> u64 {
        let mut hasher = DefaultHasher::new();
        set.hash(&mut hasher);
        hasher.finish()
    }

    #[test]
    fn new_set_is_empty_and_inline() {
        let set = BitSet::new();
        assert!(set.is_empty());
        assert_eq!(set.len(), 0);
        assert_eq!(set.capacity(), 128);
        assert!(!set.contains(0));
        assert!(!set.contains(127));
        assert!(!set.contains(128));
        assert_eq!(collected(&set), Vec::new());
    }

    #[test]
    fn insert_and_remove_report_the_previous_state() {
        let mut set = BitSet::new();
        assert!(set.insert(3));
        assert!(!set.insert(3));
        assert!(set.contains(3));
        assert_eq!(set.len(), 1);
        assert!(!set.is_empty());

        assert!(set.remove(3));
        assert!(!set.remove(3));
        assert!(!set.contains(3));
        assert!(set.is_empty());
        assert_eq!(set.len(), 0);
    }

    #[test]
    fn reads_and_removals_outside_capacity_are_false() {
        let mut set = BitSet::new();
        assert!(!set.contains(u32::MAX));
        assert!(!set.remove(u32::MAX));
        assert!(set.is_empty());
        assert_eq!(set.capacity(), 128);
    }

    #[test]
    fn bits_are_independent_within_a_word() {
        let mut set = BitSet::new();
        for bit in 0..64 {
            assert!(set.insert(bit));
        }
        assert_eq!(set.len(), 64);

        for bit in (0..64).step_by(2) {
            assert!(set.remove(bit));
        }
        for bit in 0..64 {
            assert_eq!(set.contains(bit), bit % 2 == 1);
        }
        assert_eq!(set.len(), 32);
    }

    #[test]
    fn iteration_is_ascending_across_words() {
        let set = bits(&[64, 0, 31, 32, 33, 127, 5]);
        assert_eq!(collected(&set), vec![0, 5, 31, 32, 33, 64, 127]);
    }

    #[test]
    fn the_full_inline_range_is_addressable() {
        let mut set = BitSet::new();
        for bit in 0..128 {
            assert!(set.insert(bit));
        }
        assert_eq!(set.capacity(), 128);
        assert_eq!(set.len(), 128);
        assert_eq!(collected(&set), (0..128).collect::<Vec<u32>>());
    }

    #[test]
    fn crossing_the_inline_boundary_keeps_old_bits() {
        let mut set = BitSet::new();
        set.insert(1);
        set.insert(127);
        assert_eq!(set.capacity(), 128);

        assert!(set.insert(128));
        assert_eq!(set.capacity(), 160);
        assert_eq!(collected(&set), vec![1, 127, 128]);

        set.remove(128);
        assert_eq!(set.capacity(), 160, "removal must not shrink the storage");
        assert_eq!(collected(&set), vec![1, 127]);
    }

    #[test]
    fn with_capacity_rounds_up_to_words() {
        assert_eq!(BitSet::with_capacity(0).capacity(), 128);
        assert_eq!(BitSet::with_capacity(128).capacity(), 128);
        assert_eq!(BitSet::with_capacity(129).capacity(), 160);
        assert_eq!(BitSet::with_capacity(256).capacity(), 256);

        let mut set = BitSet::with_capacity(129);
        assert!(set.is_empty());
        assert!(set.insert(128));
        assert!(!set.insert(128));
        assert_eq!(set.len(), 1);
        assert_eq!(set.capacity(), 160);
    }

    #[test]
    fn clear_releases_dynamic_storage() {
        let mut set = BitSet::with_capacity(1024);
        set.insert(700);
        assert_eq!(set.capacity(), 1024);

        set.clear();
        assert!(set.is_empty());
        assert_eq!(set.len(), 0);
        assert_eq!(set.capacity(), 128);
        assert!(!set.contains(700));
    }

    #[test]
    fn equality_and_hash_ignore_trailing_zero_words() {
        let mut inline = bits(&[1, 70]);
        let mut grown = BitSet::with_capacity(512);
        grown.insert(1);
        grown.insert(70);
        assert_eq!(inline, grown);
        assert_eq!(hash_of(&inline), hash_of(&grown));

        inline.insert(400);
        assert_ne!(inline, grown);
        inline.remove(400);
        assert_eq!(inline, grown);

        assert_ne!(bits(&[1]), bits(&[2]));
    }

    #[test]
    fn union_intersection_and_difference() {
        let a = bits(&[0, 31, 128, 300]);
        let b = bits(&[31, 128, 200]);

        assert_eq!(collected(&a.union(&b)), vec![0, 31, 128, 200, 300]);
        assert_eq!(collected(&a.intersection(&b)), vec![31, 128]);
        assert_eq!(collected(&a.difference(&b)), vec![0, 300]);
        assert_eq!(collected(&b.difference(&a)), vec![200]);
        assert_eq!(collected(&a.intersection(&bits(&[]))), Vec::new());
    }

    #[test]
    fn in_place_operations_grow_and_mask() {
        let other = bits(&[64, 65, 200]);

        let mut union = bits(&[1, 64]);
        union.union_with(&other);
        assert_eq!(collected(&union), vec![1, 64, 65, 200]);
        assert_eq!(union.capacity(), 224);

        let mut intersection = bits(&[1, 64, 200]);
        intersection.intersection_with(&other);
        assert_eq!(collected(&intersection), vec![64, 200]);
        assert_eq!(intersection.capacity(), 224);

        let mut difference = bits(&[1, 64, 200]);
        difference.difference_with(&other);
        assert_eq!(collected(&difference), vec![1]);
    }

    #[test]
    fn subset_and_intersection_checks() {
        let empty = BitSet::new();
        let small = bits(&[1, 5]);
        let large = bits(&[1, 5, 200]);

        assert!(empty.is_subset(&empty));
        assert!(empty.is_subset(&small));
        assert!(small.is_subset(&small));
        assert!(small.is_subset(&large));
        assert!(!large.is_subset(&small));
        assert!(!bits(&[2]).is_subset(&large));

        assert!(empty.is_disjoint(&large));
        assert!(small.intersects(&large));
        assert!(!small.is_disjoint(&large));
        assert!(!small.intersects(&bits(&[2, 3])));
        assert!(small.is_disjoint(&bits(&[2, 3])));
    }

    #[test]
    fn debug_lists_the_set_bits_in_order() {
        assert_eq!(format!("{:?}", bits(&[33, 0])), "[0, 33]");
        assert_eq!(format!("{:?}", BitSet::new()), "[]");
    }

    #[test]
    fn clone_owns_its_storage() {
        let mut original = bits(&[3, 200]);
        let clone = original.clone();
        original.remove(200);
        assert!(clone.contains(200));
        assert!(!original.contains(200));
        assert_ne!(original, clone);
    }
}
