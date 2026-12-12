//! Palette-compressed integer arrays for chunk storage.
//!
//! [`PackedIntArray`] stores fixed-width unsigned integers tightly packed into
//! 64-bit words, low bits first; an item may straddle a word boundary. A
//! [`PalettedContainer`] wraps such an array with a palette and stores each
//! element either as an index into the palette or, once the palette overflows,
//! as the raw value.
//!
//! A container has three representations:
//!
//! * single value: `bits == 0` and a one-entry palette, so every cell reads
//!   back the same element without touching the packed words;
//! * local palette: `bits` is `ceil(log2(palette.len()))`, clamped to at least
//!   one, and every cell holds an index into the palette; new values are
//!   appended in first-appearance order;
//! * direct mode: the palette is empty and every cell holds the raw `u32`
//!   value.
//!
//! A write looks the value up in the palette first. When a local palette would
//! need a 257th entry, the container converts as a whole to direct mode; if a
//! later value needs more bits, the packed array grows. [`PalettedContainer::compact`]
//! normalises a container for export or byte-wise comparison: used values are
//! sorted ascending into the palette, unused palette entries are dropped, a
//! single-value container collapses to `bits == 0`, and direct mode shrinks to
//! the bits its largest value needs.

use core::fmt;
use core::marker::PhantomData;
use std::collections::HashMap;

use crate::id::Id;

/// Maximum number of entries in a local palette.
///
/// Palette indices must fit in the eight index bits of the local-palette form;
/// a 257th distinct value switches the container to direct mode.
pub const MAX_PALETTE_SIZE: usize = 256;

/// A fixed-width packed array of `u32` values.
///
/// Item `i` starts at bit `i * bits` and occupies `bits` consecutive bits of
/// the little-endian word stream, so an item can span two `u64` words when it
/// crosses a word boundary. Bit widths from 0 through 32 are supported; width
/// 0 is a constant-zero array that stores no words.
///
/// Reads and writes are bounds-checked and panic on an out-of-range index,
/// like slice indexing. Values that do not fit the configured width also
/// panic rather than being silently truncated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedIntArray {
    bits: u8,
    len: u32,
    words: Vec<u64>,
}

impl PackedIntArray {
    /// Creates a zero-filled array of `len` items with the given bit width.
    ///
    /// # Panics
    ///
    /// Panics when `bits` is greater than 32.
    pub fn new(bits: u8, len: u32) -> Self {
        assert!(bits <= 32, "packed width {bits} exceeds 32 bits");
        let words = words_for(len, bits);
        PackedIntArray {
            bits,
            len,
            words: vec![0; words],
        }
    }

    /// Builds an array by calling `f` once per item in ascending index order.
    ///
    /// # Panics
    ///
    /// Panics when `bits` is greater than 32 or a value returned by `f` does
    /// not fit the width.
    pub fn from_fn(bits: u8, len: u32, mut f: impl FnMut(u32) -> u32) -> Self {
        let mut array = PackedIntArray::new(bits, len);
        for index in 0..len {
            array.set(index, f(index));
        }
        array
    }

    /// Bit width of one item, `0..=32`.
    #[inline]
    pub const fn bits(&self) -> u8 {
        self.bits
    }

    /// Number of items.
    #[inline]
    pub const fn len(&self) -> u32 {
        self.len
    }

    /// Whether the array holds no item.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Raw little-endian words backing the array.
    ///
    /// Bits past the last item are always zero, so equal contents produce
    /// equal words.
    #[inline]
    pub fn words(&self) -> &[u64] {
        &self.words
    }

    /// Reads the item at `index`.
    ///
    /// # Panics
    ///
    /// Panics when `index` is out of range.
    pub fn get(&self, index: u32) -> u32 {
        assert!(
            index < self.len,
            "packed array index {index} out of range (len {})",
            self.len
        );
        if self.bits == 0 {
            return 0;
        }
        let (word, shift) = bit_position(index, self.bits);
        let mask = value_mask(self.bits);
        let low = self.words[word] >> shift;
        if shift + u32::from(self.bits) <= 64 {
            (low & mask) as u32
        } else {
            // The remaining bits live in the low end of the next word.
            let high = self.words[word + 1] << (64 - shift);
            ((low | high) & mask) as u32
        }
    }

    /// Writes `value` to the item at `index`.
    ///
    /// # Panics
    ///
    /// Panics when `index` is out of range or `value` does not fit the bit
    /// width.
    pub fn set(&mut self, index: u32, value: u32) {
        assert!(
            index < self.len,
            "packed array index {index} out of range (len {})",
            self.len
        );
        if self.bits == 0 {
            assert_eq!(
                value, 0,
                "cannot store a non-zero value in a zero-width packed array"
            );
            return;
        }
        let mask = value_mask(self.bits);
        assert!(
            u64::from(value) <= mask,
            "value {value} does not fit in {} bits",
            self.bits
        );
        let (word, shift) = bit_position(index, self.bits);
        let value = u64::from(value);
        self.words[word] &= !(mask << shift);
        self.words[word] |= value << shift;
        if shift + u32::from(self.bits) > 64 {
            let high_bits = 64 - shift;
            let high_mask = mask >> high_bits;
            self.words[word + 1] &= !high_mask;
            self.words[word + 1] |= value >> high_bits;
        }
    }

    /// Sets every item to `value`.
    ///
    /// # Panics
    ///
    /// Panics when `value` does not fit the bit width.
    pub fn fill(&mut self, value: u32) {
        for index in 0..self.len {
            self.set(index, value);
        }
    }

    /// Re-packs the array at a wider bit width, preserving every value.
    ///
    /// # Panics
    ///
    /// Panics when `bits` is smaller than the current width or greater than
    /// 32.
    fn resize_bits(&mut self, bits: u8) {
        assert!(
            bits >= self.bits,
            "cannot shrink packed width from {} to {bits} bits",
            self.bits
        );
        if bits == self.bits {
            return;
        }
        let len = self.len;
        let mut resized = PackedIntArray::new(bits, len);
        for index in 0..len {
            resized.set(index, self.get(index));
        }
        *self = resized;
    }
}

/// Maps element values to dense palette indices.
///
/// A palette is either empty (direct mode, no lookup table) or holds up to
/// [`MAX_PALETTE_SIZE`] distinct values in insertion order. The two
/// directions of the mapping are kept in sync by all mutating methods.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    data_to_palette: HashMap<u32, u32>,
    palette_to_data: Vec<u32>,
}

impl Palette {
    /// Creates an empty palette.
    pub fn new() -> Self {
        Palette {
            data_to_palette: HashMap::new(),
            palette_to_data: Vec::new(),
        }
    }

    /// Builds a palette from distinct, ascending values.
    fn from_sorted(values: &[u32]) -> Self {
        let mut palette = Palette::new();
        for &value in values {
            let inserted = palette.insert(value);
            debug_assert!(inserted.is_some(), "sorted palette fits the capacity");
        }
        palette
    }

    /// Number of entries in the palette.
    #[inline]
    pub fn len(&self) -> usize {
        self.palette_to_data.len()
    }

    /// Whether the palette is empty, which means the container is in direct
    /// mode.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.palette_to_data.is_empty()
    }

    /// Index of `value`, if the palette already holds it.
    #[inline]
    pub fn get_index(&self, value: u32) -> Option<u32> {
        self.data_to_palette.get(&value).copied()
    }

    /// Value stored at `index`, if the index is in range.
    #[inline]
    pub fn value(&self, index: u32) -> Option<u32> {
        self.palette_to_data.get(index as usize).copied()
    }

    /// Returns the index of `value`, appending it when it is new.
    ///
    /// Returns `None` when the value is new and the palette already holds
    /// [`MAX_PALETTE_SIZE`] entries; the palette is left unchanged in that
    /// case.
    pub fn insert(&mut self, value: u32) -> Option<u32> {
        if let Some(&index) = self.data_to_palette.get(&value) {
            return Some(index);
        }
        if self.palette_to_data.len() >= MAX_PALETTE_SIZE {
            return None;
        }
        let index = self.palette_to_data.len() as u32;
        self.palette_to_data.push(value);
        self.data_to_palette.insert(value, index);
        Some(index)
    }

    /// Palette values in index order.
    #[inline]
    pub fn values(&self) -> &[u32] {
        &self.palette_to_data
    }

    /// Removes every entry, switching the owner to direct mode.
    pub fn clear(&mut self) {
        self.data_to_palette.clear();
        self.palette_to_data.clear();
    }
}

impl Default for Palette {
    fn default() -> Self {
        Palette::new()
    }
}

/// Element type storable in a [`PalettedContainer`].
///
/// The conversion must be lossless in both directions for the values the type
/// can hold: the container stores palettes and packed cells as `u32` and maps
/// them back with [`from_u32`](Self::from_u32).
// `as_u32` consumes a `Copy`-like element; the convention lint prefers a
// borrowing accessor, which does not fit an element that is read out by value.
#[allow(clippy::wrong_self_convention)]
pub trait PalettedContainerElem {
    /// The element as a raw `u32`.
    fn as_u32(self) -> u32;

    /// Rebuilds the element from a raw `u32` previously produced by
    /// [`as_u32`](Self::as_u32).
    fn from_u32(val: u32) -> Self;
}

impl PalettedContainerElem for u8 {
    #[inline]
    fn as_u32(self) -> u32 {
        u32::from(self)
    }

    #[inline]
    fn from_u32(val: u32) -> Self {
        val as u8
    }
}

impl PalettedContainerElem for u16 {
    #[inline]
    fn as_u32(self) -> u32 {
        u32::from(self)
    }

    #[inline]
    fn from_u32(val: u32) -> Self {
        val as u16
    }
}

impl PalettedContainerElem for u32 {
    #[inline]
    fn as_u32(self) -> u32 {
        self
    }

    #[inline]
    fn from_u32(val: u32) -> Self {
        val
    }
}

impl<T: PalettedContainerElem> PalettedContainerElem for Option<T> {
    fn as_u32(self) -> u32 {
        match self {
            None => 0,
            Some(n) => n.as_u32() - 1,
        }
    }

    fn from_u32(val: u32) -> Self {
        if val == 0 {
            None
        } else {
            Some(T::from_u32(val))
        }
    }
}

impl<T> PalettedContainerElem for Id<T> {
    #[inline]
    fn as_u32(self) -> u32 {
        self.index()
    }

    #[inline]
    fn from_u32(val: u32) -> Self {
        Id::new(val)
    }
}

/// A fixed-length array of `T` stored through a palette and packed indices.
///
/// See the [module documentation](self) for the three representations. Cells
/// are indexed by `u32` in `0..len`; reads and writes panic on an out-of-range
/// index.
///
/// Equality compares the representation, not just the element sequence: two
/// containers holding the same elements in different representations are not
/// equal. Call [`compact`](Self::compact) first to compare canonical forms.
pub struct PalettedContainer<T> {
    palette: Palette,
    data: PackedIntArray,
    _marker: PhantomData<T>,
}

impl<T> Clone for PalettedContainer<T> {
    fn clone(&self) -> Self {
        PalettedContainer {
            palette: self.palette.clone(),
            data: self.data.clone(),
            _marker: PhantomData,
        }
    }
}

impl<T> PartialEq for PalettedContainer<T> {
    fn eq(&self, other: &Self) -> bool {
        self.palette == other.palette && self.data == other.data
    }
}

impl<T> Eq for PalettedContainer<T> {}

impl<T> fmt::Debug for PalettedContainer<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PalettedContainer")
            .field("palette", &self.palette)
            .field("data", &self.data)
            .finish()
    }
}

impl<T: PalettedContainerElem> PalettedContainer<T> {
    /// Creates a container of `len` cells that all hold `initial`.
    ///
    /// The result is a single-value container: a one-entry palette and a
    /// zero-width packed array. A zero-length container is empty and has no
    /// palette entry.
    pub fn new(len: u32, initial: T) -> Self {
        let mut palette = Palette::new();
        if len > 0 {
            let inserted = palette.insert(initial.as_u32());
            debug_assert!(inserted.is_some(), "an empty palette accepts a value");
        }
        PalettedContainer {
            palette,
            data: PackedIntArray::new(0, len),
            _marker: PhantomData,
        }
    }

    /// Builds a container by calling `f` once per cell in ascending index
    /// order.
    ///
    /// A zero-length container is empty and holds no palette entry; `f` is not
    /// called.
    pub fn from_fn(len: u32, mut f: impl FnMut(u32) -> T) -> Self {
        if len == 0 {
            return PalettedContainer {
                palette: Palette::new(),
                data: PackedIntArray::new(0, 0),
                _marker: PhantomData,
            };
        }
        let mut container = PalettedContainer::new(len, f(0));
        for index in 1..len {
            container.set(index, f(index));
        }
        container
    }

    /// Number of cells.
    #[inline]
    pub fn len(&self) -> u32 {
        self.data.len()
    }

    /// Whether the container has no cell.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Bit width of one packed cell, `0` for a single-value container.
    #[inline]
    pub fn bits(&self) -> u8 {
        self.data.bits()
    }

    /// Whether the container is in direct mode, where cells hold raw values
    /// instead of palette indices.
    #[inline]
    pub fn is_direct(&self) -> bool {
        self.palette.is_empty()
    }

    /// Palette of the container, empty in direct mode.
    #[inline]
    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    /// Packed cells of the container.
    #[inline]
    pub fn data(&self) -> &PackedIntArray {
        &self.data
    }

    /// Reads the cell at `index`.
    ///
    /// # Panics
    ///
    /// Panics when `index` is out of range.
    pub fn get(&self, index: u32) -> T {
        T::from_u32(self.raw_value(index))
    }

    /// Writes `value` to the cell at `index`.
    ///
    /// Appends the value to the palette when needed, widens the packed array
    /// when the palette grows, and converts the whole container to direct mode
    /// when the palette is full.
    ///
    /// # Panics
    ///
    /// Panics when `index` is out of range.
    pub fn set(&mut self, index: u32, value: T) {
        let value = value.as_u32();
        assert!(
            index < self.data.len(),
            "paletted container index {index} out of range (len {})",
            self.data.len()
        );

        if self.palette.is_empty() {
            // Direct mode: widen the packed array if the value needs more
            // bits, then store it as is.
            let needed = value_bits(value);
            if needed > self.data.bits() {
                self.data.resize_bits(needed);
            }
            self.data.set(index, value);
            return;
        }

        if self.data.bits() == 0 {
            // Single-value container: a second distinct value turns it into a
            // one-bit local palette.
            let first = self
                .palette
                .value(0)
                .expect("a single-value container has one palette entry");
            if first == value {
                return;
            }
            let second = self
                .palette
                .insert(value)
                .expect("a one-entry palette accepts a second value");
            self.data.resize_bits(1);
            self.data.set(index, second);
            return;
        }

        // Local palette mode.
        if let Some(palette_index) = self.palette.get_index(value) {
            self.data.set(index, palette_index);
            return;
        }
        match self.palette.insert(value) {
            Some(palette_index) => {
                let bits = palette_bits(self.palette.len());
                if bits > self.data.bits() {
                    self.data.resize_bits(bits);
                }
                self.data.set(index, palette_index);
            }
            None => self.convert_to_direct(index, value),
        }
    }

    /// Sets every cell to `value`, collapsing the container to the
    /// single-value form.
    ///
    /// A zero-length container stays empty and holds no palette entry.
    pub fn fill(&mut self, value: T) {
        let value = value.as_u32();
        let len = self.data.len();
        self.data = PackedIntArray::new(0, len);
        self.palette = Palette::new();
        if len > 0 {
            let inserted = self.palette.insert(value);
            debug_assert!(inserted.is_some(), "an empty palette accepts a value");
        }
    }

    /// Iterates over the cells in ascending index order.
    pub fn iter(&self) -> impl Iterator<Item = T> + '_ {
        (0..self.data.len()).map(|index| self.get(index))
    }

    /// Rewrites the container into its canonical representation.
    ///
    /// Only the values currently in use are kept, the palette is sorted
    /// ascending by value, a container whose cells are all equal collapses to
    /// `bits == 0`, and direct mode keeps only the bits its largest value
    /// needs. The element sequence is unchanged. Running `compact` twice gives
    /// the same representation, so compacted containers of equal contents are
    /// equal and export to the same bytes.
    pub fn compact(&mut self) {
        let len = self.data.len();
        if len == 0 {
            self.palette = Palette::new();
            self.data = PackedIntArray::new(0, 0);
            return;
        }

        let mut raw = Vec::with_capacity(len as usize);
        for index in 0..len {
            raw.push(self.raw_value(index));
        }
        let mut distinct = raw.clone();
        distinct.sort_unstable();
        distinct.dedup();

        if distinct.len() <= MAX_PALETTE_SIZE {
            let bits = palette_bits(distinct.len());
            let palette = Palette::from_sorted(&distinct);
            let mut data = PackedIntArray::new(bits, len);
            for (index, &value) in raw.iter().enumerate() {
                let palette_index = palette
                    .get_index(value)
                    .expect("every used value is in the compacted palette");
                data.set(index as u32, palette_index);
            }
            self.palette = palette;
            self.data = data;
        } else {
            let bits = value_bits(*distinct.last().expect("distinct is non-empty"));
            let mut data = PackedIntArray::new(bits, len);
            for (index, &value) in raw.iter().enumerate() {
                data.set(index as u32, value);
            }
            self.palette = Palette::new();
            self.data = data;
        }
    }

    /// Raw value stored at `index`, resolved through the palette.
    fn raw_value(&self, index: u32) -> u32 {
        let raw = self.data.get(index);
        if self.palette.is_empty() {
            raw
        } else {
            self.palette
                .value(raw)
                .expect("packed cell holds a valid palette index")
        }
    }

    /// Converts a full local palette to direct mode and writes one cell.
    ///
    /// The packed array is rebuilt at the width its largest value needs, so
    /// the resulting representation is canonical for the concrete values.
    fn convert_to_direct(&mut self, index: u32, value: u32) {
        let len = self.data.len();
        let mut max = value;
        for cell in 0..len {
            let stored = self.raw_value(cell);
            if stored > max {
                max = stored;
            }
        }
        let bits = value_bits(max);
        let mut data = PackedIntArray::new(bits, len);
        for cell in 0..len {
            let stored = if cell == index {
                value
            } else {
                self.raw_value(cell)
            };
            data.set(cell, stored);
        }
        self.palette = Palette::new();
        self.data = data;
    }
}

/// Bit offset and word index of item `index` at width `bits`.
#[inline]
fn bit_position(index: u32, bits: u8) -> (usize, u32) {
    let bit = u64::from(index) * u64::from(bits);
    ((bit / 64) as usize, (bit % 64) as u32)
}

/// Number of 64-bit words needed for `len` items of `bits` bits.
#[inline]
fn words_for(len: u32, bits: u8) -> usize {
    if bits == 0 || len == 0 {
        return 0;
    }
    (u64::from(len) * u64::from(bits)).div_ceil(64) as usize
}

/// Mask of the low `bits` bits.
#[inline]
fn value_mask(bits: u8) -> u64 {
    if bits == 0 {
        0
    } else {
        (1u64 << bits) - 1
    }
}

/// Number of bits needed to represent `value`; zero for zero.
#[inline]
fn value_bits(value: u32) -> u8 {
    (32 - value.leading_zeros()) as u8
}

/// Number of bits needed to index `len` palette entries.
///
/// A palette with zero or one entry needs no index bits; otherwise this is
/// `ceil(log2(len))`, capped at 8 by [`MAX_PALETTE_SIZE`].
#[inline]
fn palette_bits(len: usize) -> u8 {
    if len <= 1 {
        0
    } else {
        (usize::BITS - (len - 1).leading_zeros()) as u8
    }
}

#[cfg(test)]
mod tests {
    use super::{PackedIntArray, Palette, PalettedContainer, MAX_PALETTE_SIZE};
    use crate::id::Id;

    #[test]
    fn packed_round_trips_every_width() {
        for bits in 1u8..=32 {
            let len = 137u32;
            let mask = if bits == 32 {
                u64::from(u32::MAX)
            } else {
                (1u64 << bits) - 1
            };
            let mut array = PackedIntArray::new(bits, len);
            for index in 0..len {
                let value = ((u64::from(index) * 2_654_435_761) & mask) as u32;
                array.set(index, value);
            }
            for index in 0..len {
                let expected = ((u64::from(index) * 2_654_435_761) & mask) as u32;
                assert_eq!(array.get(index), expected, "width {bits} index {index}");
            }
        }
    }

    #[test]
    fn packed_words_cover_exactly_the_items() {
        // 5 * 13 = 65 bits, so the last item straddles two words.
        let array = PackedIntArray::new(5, 13);
        assert_eq!(array.words().len(), 2);
        // 32 * 2 = 64 bits fill one word exactly.
        assert_eq!(PackedIntArray::new(32, 2).words().len(), 1);
        assert_eq!(PackedIntArray::new(0, 100).words().len(), 0);
        assert_eq!(PackedIntArray::new(7, 0).words().len(), 0);
    }

    #[test]
    fn packed_cross_word_values() {
        // Width 31: item 1 ends at bit 62, item 2 spans bits 62..93.
        let mut array = PackedIntArray::new(31, 3);
        array.set(0, 0);
        array.set(1, 0x7fff_ffff);
        array.set(2, 0x1234_5678 & 0x7fff_ffff);
        assert_eq!(array.get(0), 0);
        assert_eq!(array.get(1), 0x7fff_ffff);
        assert_eq!(array.get(2), 0x1234_5678 & 0x7fff_ffff);
    }

    #[test]
    fn packed_from_fn_and_fill() {
        let array = PackedIntArray::from_fn(7, 200, |index| index % 100);
        for index in 0..200u32 {
            assert_eq!(array.get(index), index % 100);
        }

        let mut filled = PackedIntArray::new(9, 200);
        filled.fill(511);
        for index in 0..200u32 {
            assert_eq!(filled.get(index), 511);
        }
    }

    #[test]
    fn packed_zero_width_stays_zero() {
        let mut array = PackedIntArray::new(0, 10);
        for index in 0..10 {
            assert_eq!(array.get(index), 0);
            array.set(index, 0);
        }
    }

    #[test]
    #[should_panic(expected = "does not fit")]
    fn packed_rejects_oversized_values() {
        let mut array = PackedIntArray::new(3, 4);
        array.set(0, 8);
    }

    #[test]
    #[should_panic(expected = "out of range")]
    fn packed_get_rejects_out_of_range_index() {
        let array = PackedIntArray::new(4, 4);
        array.get(4);
    }

    #[test]
    fn palette_keeps_insertion_order_and_rejects_overflow() {
        let mut palette = Palette::new();
        assert_eq!(palette.insert(7), Some(0));
        assert_eq!(palette.insert(3), Some(1));
        assert_eq!(palette.insert(7), Some(0));
        assert_eq!(palette.get_index(3), Some(1));
        assert_eq!(palette.value(0), Some(7));
        assert_eq!(palette.value(1), Some(3));
        assert_eq!(palette.values(), &[7, 3]);

        let mut full = Palette::new();
        for value in 0..MAX_PALETTE_SIZE as u32 {
            assert_eq!(full.insert(value), Some(value));
        }
        assert_eq!(full.len(), MAX_PALETTE_SIZE);
        assert_eq!(full.insert(1000), None);
        assert_eq!(full.len(), MAX_PALETTE_SIZE);
    }

    #[test]
    fn container_starts_single_valued() {
        let container = PalettedContainer::new(16u32, 5u8);
        assert_eq!(container.len(), 16);
        assert_eq!(container.bits(), 0);
        assert!(!container.is_direct());
        assert_eq!(container.palette().values(), &[5]);
        for index in 0..16 {
            assert_eq!(container.get(index), 5);
        }
    }

    #[test]
    fn container_grows_from_single_value_to_local_palette() {
        let mut container = PalettedContainer::new(16u32, 5u8);
        container.set(3, 9);
        assert_eq!(container.bits(), 1);
        assert_eq!(container.palette().values(), &[5, 9]);
        assert_eq!(container.get(0), 5);
        assert_eq!(container.get(3), 9);

        // Add values at fresh cells until the palette index needs three bits.
        container.set(4, 1u8);
        container.set(5, 2);
        container.set(6, 3);
        container.set(7, 4);
        assert_eq!(container.bits(), 3);
        assert_eq!(container.get(3), 9);
        assert_eq!(container.get(4), 1);
        assert_eq!(container.get(7), 4);
    }

    #[test]
    fn container_converts_to_direct_mode() {
        // 300 distinct values exceed the 256-entry palette.
        let mut container = PalettedContainer::new(300u32, 0u16);
        for index in 0..300u32 {
            container.set(index, (index * 3) as u16);
        }
        assert!(container.is_direct());
        assert_eq!(container.palette().len(), 0);
        for index in 0..300u32 {
            assert_eq!(container.get(index), (index * 3) as u16);
        }

        // A larger value widens the direct array without losing cells.
        container.set(0, u16::MAX);
        assert_eq!(container.bits(), 16);
        assert_eq!(container.get(0), u16::MAX);
        assert_eq!(container.get(1), 3);
        assert_eq!(container.get(299), (299 * 3) as u16);
    }

    #[test]
    fn container_compacts_local_palette() {
        let mut container = PalettedContainer::new(8u32, 5u8);
        container.set(0, 9);
        container.set(1, 9);
        container.set(2, 2);
        container.set(3, 5);
        container.set(4, 9);
        assert_eq!(container.palette().values(), &[5, 9, 2]);

        container.compact();
        assert_eq!(container.palette().values(), &[2, 5, 9]);
        assert!(!container.is_direct());
        let expected = [9, 9, 2, 5, 9, 5, 5, 5];
        for (index, &value) in expected.iter().enumerate() {
            assert_eq!(container.get(index as u32), value);
        }

        let canonical = container.clone();
        container.compact();
        assert_eq!(container, canonical);
    }

    #[test]
    fn container_compact_collapses_single_value() {
        let mut container = PalettedContainer::new(8u32, 5u8);
        container.set(0, 9);
        container.set(1, 2);
        container.fill(7);
        assert_eq!(container.bits(), 0);
        assert_eq!(container.palette().values(), &[7]);
        container.compact();
        assert_eq!(container.bits(), 0);
        assert_eq!(container.palette().values(), &[7]);
        for index in 0..8 {
            assert_eq!(container.get(index), 7);
        }
    }

    #[test]
    fn container_compact_shrinks_direct_mode() {
        // 300 distinct large values need 16 bits in direct mode.
        let mut container = PalettedContainer::new(300u32, 0u16);
        for index in 0..300u32 {
            container.set(index, 60000 + index as u16);
        }
        assert!(container.is_direct());
        assert_eq!(container.bits(), 16);

        // Overwriting every cell with 0..=299 keeps 300 distinct values, so
        // the container stays direct but only needs 9 bits.
        for index in 0..300u32 {
            container.set(index, index as u16);
        }
        assert_eq!(container.bits(), 16);
        let before: Vec<u16> = container.iter().collect();
        container.compact();
        assert!(container.is_direct());
        assert_eq!(container.palette().len(), 0);
        assert_eq!(container.bits(), 9);
        let after: Vec<u16> = container.iter().collect();
        assert_eq!(before, after);
    }

    #[test]
    fn container_from_fn_and_iter() {
        let container = PalettedContainer::from_fn(32u32, |index| (index % 5) as u8);
        let values: Vec<u8> = container.iter().collect();
        let expected: Vec<u8> = (0..32u32).map(|index| (index % 5) as u8).collect();
        assert_eq!(values, expected);
    }

    #[test]
    fn empty_container() {
        let container = PalettedContainer::<u8>::from_fn(0, |_| unreachable!());
        assert!(container.is_empty());
        assert_eq!(container.len(), 0);
        assert!(container.is_direct());

        let mut container = PalettedContainer::new(0u32, 5u8);
        assert!(container.is_empty());
        assert!(container.is_direct());
        container.fill(7);
        assert!(container.is_empty());
        assert!(container.is_direct());
        container.compact();
        assert!(container.is_empty());
    }

    #[test]
    fn container_matches_vec_under_random_writes() {
        const LEN: u32 = 1024;
        let mut container = PalettedContainer::new(LEN, 0u16);
        let mut model = vec![0u16; LEN as usize];
        let mut state = 0x1234_5678_9abc_def0u64;
        for step in 0..20_000u32 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let index = ((state >> 33) as u32) % LEN;
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            // The first half draws from a small alphabet (local palette), the
            // second half from a wide one (direct mode).
            let value = if step < 10_000 {
                ((state >> 40) % 8) as u16
            } else {
                ((state >> 40) % 60_000) as u16
            };
            container.set(index, value);
            model[index as usize] = value;
            if step % 1000 == 0 {
                let got: Vec<u16> = container.iter().collect();
                assert_eq!(got, model, "after step {step}");
            }
        }
        assert!(container.is_direct());
        let got: Vec<u16> = container.iter().collect();
        assert_eq!(got, model);

        container.compact();
        let got: Vec<u16> = container.iter().collect();
        assert_eq!(got, model);
        let canonical = container.clone();
        container.compact();
        assert_eq!(container, canonical);
    }

    #[test]
    fn container_of_handles() {
        let mut container = PalettedContainer::new(4u32, Id::<u8>::new(9));
        assert_eq!(container.get(2).index(), 9);
        container.set(1, Id::new(4));
        assert_eq!(container.get(0).index(), 9);
        assert_eq!(container.get(1).index(), 4);
        container.compact();
        assert_eq!(container.palette().values(), &[4, 9]);
    }

    #[test]
    fn container_equality_is_representation_sensitive() {
        let mut with_unused_entry = PalettedContainer::new(2u32, 0u8);
        with_unused_entry.set(0, 1);
        with_unused_entry.set(0, 0);
        // The palette still holds the value 1 even though no cell uses it.
        assert_eq!(with_unused_entry.palette().values(), &[0, 1]);

        let single = PalettedContainer::new(2u32, 0u8);
        assert_ne!(with_unused_entry, single);

        let mut compacted = with_unused_entry.clone();
        compacted.compact();
        assert_eq!(compacted, single);
    }
}
