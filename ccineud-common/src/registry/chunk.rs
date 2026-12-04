//! Packed chunk storage: a paletted array on top of a bit-packed word array.
//!
//! A chunk is 32 × 32 tiles. Terrain is stored in three channels (tile type,
//! elevation, variant), each a [`PalettedArray`] that keeps 1024 items in a
//! [`PackedIntArray`] instead of a `Vec` of cells. Generation writes in a fixed
//! cell order, so the palette's first-use order is deterministic and a chunk
//! regenerates bit for bit.
//!
//! The first version only uses the local-palette form (a palette plus packed
//! indices) and the single-value form; the "direct mode" of the architecture
//! document is not needed because elevation is a `u8` (at most 256 distinct
//! values) and tile/variant counts are small. `compact` normalises a chunk for
//! bit-exact comparison.

use crate::registry::geometry::TileCell;
use crate::registry::Tile;
use ccineud_util::Id;

/// A tightly packed array of fixed-width unsigned integers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackedIntArray {
    /// Bits per item; `0` means a single value (or empty).
    pub bits: u8,
    /// Item count.
    pub len: u32,
    /// Packed words, low bits first; an item may straddle two words.
    pub words: Vec<u64>,
}

impl PackedIntArray {
    /// An empty array.
    pub fn new() -> PackedIntArray {
        PackedIntArray {
            bits: 0,
            len: 0,
            words: Vec::new(),
        }
    }

    /// A single-value array of `len` items all equal to `value`.
    pub fn filled(len: u32, value: u64) -> PackedIntArray {
        if len == 0 {
            return PackedIntArray::new();
        }
        // A single-value array stores its value in the first word and keeps
        // `bits = 0`; everything reads it back as the value.
        let words = if value == 0 { Vec::new() } else { vec![value] };
        PackedIntArray {
            bits: 0,
            len,
            words,
        }
    }

    /// Builds an array from a callback over the item index.
    pub fn from_fn(len: u32, bits: u8, mut f: impl FnMut(u32) -> u64) -> PackedIntArray {
        if len == 0 {
            return PackedIntArray::new();
        }
        let mut array = PackedIntArray {
            bits,
            len,
            words: vec![0; words_needed(bits, len)],
        };
        if bits == 0 {
            return array;
        }
        for i in 0..len {
            let value = f(i);
            array.set(i, value);
        }
        array
    }

    /// Item count.
    pub fn len(&self) -> u32 {
        self.len
    }

    /// Whether the array is empty.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Reads item `i`; out-of-range indices read as 0.
    pub fn get(&self, i: u32) -> u64 {
        if i >= self.len {
            return 0;
        }
        if self.bits == 0 {
            return self.words.first().copied().unwrap_or(0);
        }
        let bits = u64::from(self.bits);
        let start = u64::from(i) * bits;
        let word = (start / 64) as usize;
        let shift = start % 64;
        let mut value = self.words.get(word).copied().unwrap_or(0) >> shift;
        let consumed = 64 - shift;
        if consumed < bits {
            let next = self.words.get(word + 1).copied().unwrap_or(0);
            value |= next.checked_shl(consumed as u32).unwrap_or(0);
        }
        value & mask(self.bits)
    }

    /// Writes item `i`. Writing out of range is a no-op.
    pub fn set(&mut self, i: u32, value: u64) {
        if i >= self.len || self.bits == 0 {
            return;
        }
        let value = value & mask(self.bits);
        let bits = u64::from(self.bits);
        let start = u64::from(i) * bits;
        let word = (start / 64) as usize;
        let shift = start % 64;
        if word >= self.words.len() {
            self.words.resize(word + 2, 0);
        }
        self.words[word] &= !(mask(self.bits) << shift);
        self.words[word] |= value << shift;
        let consumed = 64 - shift;
        if consumed < bits {
            if self.words.len() <= word + 1 {
                self.words.resize(word + 2, 0);
            }
            let high_bits = self.bits - consumed as u8;
            self.words[word + 1] &= !mask(high_bits);
            self.words[word + 1] |= value >> consumed;
        }
    }

    /// Fills every item with `value`.
    pub fn fill(&mut self, value: u64) {
        *self = PackedIntArray::filled(self.len, value);
    }

    /// The value all items share, when it is a single-value array.
    pub fn uniform(&self) -> Option<u64> {
        if self.bits == 0 {
            return Some(self.words.first().copied().unwrap_or(0));
        }
        None
    }

    /// Drops unused trailing words.
    pub fn compact(&mut self) {
        while self.words.last() == Some(&0) {
            self.words.pop();
        }
    }
}

fn mask(bits: u8) -> u64 {
    if bits >= 64 {
        u64::MAX
    } else if bits == 0 {
        0
    } else {
        (1u64 << bits) - 1
    }
}

fn words_needed(bits: u8, len: u32) -> usize {
    if bits == 0 || len == 0 {
        return 0;
    }
    let total = u64::from(bits) * u64::from(len);
    ((total + 63) / 64) as usize
}

fn ceil_log2(n: u32) -> u8 {
    if n <= 1 {
        return 0;
    }
    let mut bits = 0u8;
    let mut v = n - 1;
    while v > 0 {
        bits += 1;
        v >>= 1;
    }
    bits
}

/// A paletted array: a palette plus packed indices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PalettedArray<T> {
    /// Palette; at most one distinct value keeps `data.bits = 0`.
    pub palette: Vec<T>,
    /// Packed palette indices.
    pub data: PackedIntArray,
}

impl<T: Copy + Ord> Default for PalettedArray<T> {
    fn default() -> Self {
        PalettedArray {
            palette: Vec::new(),
            data: PackedIntArray::new(),
        }
    }
}

impl<T: Copy + Ord + Default> PalettedArray<T> {
    /// An empty array.
    pub fn new() -> PalettedArray<T> {
        PalettedArray::default()
    }

    /// A single-value array.
    pub fn filled(len: u32, value: T) -> PalettedArray<T> {
        PalettedArray {
            palette: if len == 0 { Vec::new() } else { vec![value] },
            data: PackedIntArray {
                bits: 0,
                len,
                words: Vec::new(),
            },
        }
    }

    /// Builds an array from values in cell order.
    pub fn from_values(values: impl IntoIterator<Item = T>) -> PalettedArray<T> {
        let values: Vec<T> = values.into_iter().collect();
        let len = values.len() as u32;
        if len == 0 {
            return PalettedArray::new();
        }
        let first = values[0];
        if values.iter().all(|v| *v == first) {
            return PalettedArray::filled(len, first);
        }
        let mut palette: Vec<T> = Vec::new();
        let mut indices: Vec<u64> = Vec::with_capacity(values.len());
        for value in &values {
            let index = match palette.iter().position(|v| v == value) {
                Some(index) => index,
                None => {
                    palette.push(*value);
                    palette.len() - 1
                }
            };
            indices.push(index as u64);
        }
        let bits = ceil_log2(palette.len() as u32).max(1);
        let data = PackedIntArray::from_fn(len, bits, |i| indices[i as usize]);
        PalettedArray { palette, data }
    }

    /// Item count.
    pub fn len(&self) -> u32 {
        self.data.len
    }

    /// Whether the array is empty.
    pub fn is_empty(&self) -> bool {
        self.data.len == 0
    }

    /// Reads item `i`; out-of-range reads return the first palette entry.
    pub fn get(&self, i: u32) -> T {
        if self.palette.is_empty() {
            return T::default();
        }
        if i >= self.data.len {
            return self.palette[0];
        }
        if self.data.bits == 0 {
            return self.palette[0];
        }
        let index = self.data.get(i) as usize;
        self.palette
            .get(index)
            .copied()
            .unwrap_or(self.palette[0])
    }

    /// Writes item `i`, growing the palette when needed.
    pub fn set(&mut self, i: u32, value: T) {
        if i >= self.data.len {
            return;
        }
        if self.palette.is_empty() {
            self.palette.push(value);
            self.data.bits = 0;
            return;
        }
        let index = match self.palette.iter().position(|v| *v == value) {
            Some(index) => index,
            None => {
                self.palette.push(value);
                self.palette.len() - 1
            }
        };
        let bits = ceil_log2(self.palette.len() as u32).max(1);
        if bits > self.data.bits {
            // Re-pack with the wider index width.
            let old_bits = self.data.bits;
            let old = self.data.clone();
            self.data = PackedIntArray::from_fn(self.data.len, bits, |k| {
                if old_bits == 0 {
                    0
                } else {
                    old.get(k)
                }
            });
        }
        self.data.set(i, index as u64);
    }

    /// Normalises the array: sorts the palette by value, remaps indices and
    /// collapses a single-value array to `bits = 0`.
    pub fn compact(&mut self) {
        if self.palette.len() <= 1 {
            if self.palette.is_empty() {
                *self = PalettedArray::default();
                return;
            }
            let value = self.palette[0];
            *self = PalettedArray::filled(self.data.len, value);
            return;
        }
        let mut sorted = self.palette.clone();
        sorted.sort();
        sorted.dedup();
        if sorted.len() == 1 {
            *self = PalettedArray::filled(self.data.len, sorted[0]);
            return;
        }
        let mapping: Vec<u64> = (0..self.palette.len())
            .map(|i| {
                sorted
                    .iter()
                    .position(|v| *v == self.palette[i])
                    .unwrap_or(0) as u64
            })
            .collect();
        let len = self.data.len;
        let raw: Vec<u64> = (0..len)
            .map(|i| mapping[self.data.get(i) as usize])
            .collect();
        self.palette = sorted;
        self.data = PackedIntArray::from_fn(len, ceil_log2(self.palette.len() as u32).max(1), |i| {
            raw[i as usize]
        });
    }

    /// The value of every cell in cell order.
    pub fn to_values(&self) -> Vec<T> {
        (0..self.data.len).map(|i| self.get(i)).collect()
    }
}

/// Terrain of one chunk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkTerrain {
    /// Tile types.
    pub tiles: PalettedArray<Id<Tile>>,
    /// Elevation in meters.
    pub elevation: PalettedArray<u8>,
    /// Appearance variants.
    pub variant: PalettedArray<u8>,
}

impl ChunkTerrain {
    /// Number of cells.
    pub fn len(&self) -> u32 {
        self.tiles.len()
    }

    /// Whether the chunk is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Decodes the terrain into cells for the `Terrain` message.
    pub fn cells(&self) -> Vec<TileCell> {
        (0..self.tiles.len())
            .map(|i| TileCell {
                tile: self.tiles.get(i),
                elevation: self.elevation.get(i),
                variant: self.variant.get(i),
            })
            .collect()
    }

    /// Normalises every channel for bit-exact comparison and export.
    pub fn compact(&mut self) {
        self.tiles.compact();
        self.elevation.compact();
        self.variant.compact();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_round_trip_across_word_boundaries() {
        for bits in [1u8, 3, 5, 7, 8, 9, 16] {
            let len = 1000u32;
            let mask = mask(bits);
            let mut array = PackedIntArray::from_fn(len, bits, |i| (u64::from(i) * 7) & mask);
            for i in 0..len {
                assert_eq!(array.get(i), (u64::from(i) * 7) & mask, "bits={bits} i={i}");
            }
            array.compact();
            for i in 0..len {
                assert_eq!(array.get(i), (u64::from(i) * 7) & mask);
            }
        }
    }

    #[test]
    fn uniform_fill_is_single_valued() {
        let array = PackedIntArray::filled(1024, 5);
        assert_eq!(array.bits, 0);
        assert_eq!(array.get(0), 5);
        assert_eq!(array.get(1023), 5);
        assert_eq!(PackedIntArray::filled(10, 0).words.len(), 0);
    }

    #[test]
    fn paletted_compact_is_canonical() {
        let values = vec![3u8, 1, 3, 2, 1, 3];
        let mut array = PalettedArray::from_values(values.clone());
        array.compact();
        assert_eq!(array.palette, vec![1, 2, 3]);
        let mut again = PalettedArray::from_values(values.clone());
        again.compact();
        assert_eq!(array, again);
        let decoded: Vec<u8> = (0..array.len()).map(|i| array.get(i)).collect();
        assert_eq!(decoded, values);
    }

    #[test]
    fn single_value_collapses() {
        let mut array = PalettedArray::from_values(vec![7u8; 32]);
        array.compact();
        assert_eq!(array.palette, vec![7]);
        assert_eq!(array.data.bits, 0);
        assert_eq!(array.get(31), 7);
    }

    #[test]
    fn set_grows_the_palette() {
        let mut array = PalettedArray::from_values(vec![0u8; 4]);
        array.set(2, 9);
        assert_eq!(array.get(2), 9);
        assert_eq!(array.get(1), 0);
        assert_eq!(array.palette.len(), 2);
    }
}
