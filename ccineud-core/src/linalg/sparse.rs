//! Sparse storage: CSC patterns and numeric matrices over a fixed pattern.
//!
//! The pattern is built once per coupled cluster by the compilation layer, and
//! numeric values are stamped into the fixed slots. Matrices are stored in
//! compressed sparse columns with sorted row indices inside each column, so
//! iteration order is deterministic and `find` is a binary search.

use crate::field::Scalar;

/// Compressed sparse column pattern.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern {
    rows: u32,
    cols: u32,
    col_ptr: Vec<u32>,
    row_idx: Vec<u32>,
}

impl Pattern {
    /// Empty pattern with the given dimensions.
    pub fn empty(rows: u32, cols: u32) -> Pattern {
        Pattern {
            rows,
            cols,
            col_ptr: vec![0; cols as usize + 1],
            row_idx: Vec::new(),
        }
    }

    /// Builds a pattern from `(row, col)` pairs.
    ///
    /// Pairs are sorted and deduplicated; rows out of range are a programming
    /// error. The pair order of the input never affects the result.
    pub fn from_pairs(rows: u32, cols: u32, mut pairs: Vec<(u32, u32)>) -> Pattern {
        for &(r, c) in &pairs {
            debug_assert!(r < rows && c < cols, "pattern entry out of range");
        }
        pairs.sort_unstable();
        pairs.dedup();
        // Column-major layout: rows ascend inside each column.
        pairs.sort_unstable_by_key(|&(r, c)| (c, r));
        let mut col_ptr = vec![0u32; cols as usize + 1];
        for &(_, c) in &pairs {
            col_ptr[c as usize + 1] += 1;
        }
        for c in 0..cols as usize {
            col_ptr[c + 1] += col_ptr[c];
        }
        let row_idx: Vec<u32> = pairs.iter().map(|&(r, _)| r).collect();
        Pattern {
            rows,
            cols,
            col_ptr,
            row_idx,
        }
    }

    /// Row count.
    #[inline]
    pub fn rows(&self) -> u32 {
        self.rows
    }

    /// Column count.
    #[inline]
    pub fn cols(&self) -> u32 {
        self.cols
    }

    /// Number of stored entries.
    #[inline]
    pub fn nnz(&self) -> usize {
        self.row_idx.len()
    }

    /// Whether the pattern has no entries.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.row_idx.is_empty()
    }

    /// Row indices of column `col`, ascending.
    #[inline]
    pub fn column_rows(&self, col: u32) -> &[u32] {
        let start = self.col_ptr[col as usize] as usize;
        let end = self.col_ptr[col as usize + 1] as usize;
        &self.row_idx[start..end]
    }

    /// Slot index (offset into the value array) of `(row, col)`.
    #[inline]
    pub fn find(&self, row: u32, col: u32) -> Option<u32> {
        if row >= self.rows || col >= self.cols {
            return None;
        }
        let rows = self.column_rows(col);
        match rows.binary_search(&row) {
            Ok(pos) => Some(self.col_ptr[col as usize] + pos as u32),
            Err(_) => None,
        }
    }

    /// Iterates over `(row, col, slot)` in column-major order.
    pub fn entries(&self) -> impl Iterator<Item = (u32, u32, u32)> + '_ {
        self.col_ptr
            .windows(2)
            .enumerate()
            .flat_map(move |(col, window)| {
                let start = window[0];
                (start..window[1]).map(move |slot| (self.row_idx[slot as usize], col as u32, slot))
            })
    }

    /// Iterates over the non-zero position of one column as `(row, slot)`.
    pub fn column_entries(&self, col: u32) -> impl Iterator<Item = (u32, u32)> + '_ {
        let start = self.col_ptr[col as usize];
        let end = self.col_ptr[col as usize + 1];
        (start..end).map(move |slot| (self.row_idx[slot as usize], slot))
    }
}

/// Numeric sparse matrix over a fixed [`Pattern`].
#[derive(Clone, Debug, PartialEq)]
pub struct SparseMatrix<S> {
    pattern: Pattern,
    values: Vec<S>,
}

impl<S: Scalar> SparseMatrix<S> {
    /// Zero matrix on `pattern`.
    pub fn zeroed(pattern: Pattern) -> SparseMatrix<S> {
        let mut values = Vec::with_capacity(pattern.nnz());
        values.resize(pattern.nnz(), S::zero());
        SparseMatrix { pattern, values }
    }

    /// Zero matrix on the same pattern.
    pub fn cleared(&self) -> SparseMatrix<S> {
        SparseMatrix::zeroed(self.pattern.clone())
    }

    /// The pattern.
    #[inline]
    pub fn pattern(&self) -> &Pattern {
        &self.pattern
    }

    /// Numeric values, aligned with the pattern slots.
    #[inline]
    pub fn values(&self) -> &[S] {
        &self.values
    }

    /// Mutable numeric values, aligned with the pattern slots.
    #[inline]
    pub fn values_mut(&mut self) -> &mut [S] {
        &mut self.values
    }

    /// Number of stored entries.
    #[inline]
    pub fn nnz(&self) -> usize {
        self.values.len()
    }

    /// Slot of `(row, col)`, if structurally nonzero.
    #[inline]
    pub fn slot(&self, row: u32, col: u32) -> Option<u32> {
        self.pattern.find(row, col)
    }

    /// Value at `(row, col)`, zero if not in the pattern.
    #[inline]
    pub fn get(&self, row: u32, col: u32) -> S {
        match self.pattern.find(row, col) {
            Some(slot) => self.values[slot as usize],
            None => S::zero(),
        }
    }

    /// Overwrites `(row, col)`; returns `false` when the entry is not in the
    /// pattern.
    #[inline]
    pub fn set(&mut self, row: u32, col: u32, value: S) -> bool {
        match self.pattern.find(row, col) {
            Some(slot) => {
                self.values[slot as usize] = value;
                true
            }
            None => false,
        }
    }

    /// Adds to `(row, col)`; returns `false` when the entry is not in the
    /// pattern.
    #[inline]
    pub fn add(&mut self, row: u32, col: u32, value: S) -> bool {
        match self.pattern.find(row, col) {
            Some(slot) => {
                self.values[slot as usize] += value;
                true
            }
            None => false,
        }
    }

    /// Adds to a known slot.
    #[inline]
    pub fn add_slot(&mut self, slot: u32, value: S) {
        self.values[slot as usize] += value;
    }

    /// Overwrites a known slot.
    #[inline]
    pub fn set_slot(&mut self, slot: u32, value: S) {
        self.values[slot as usize] = value;
    }

    /// Zeroes all values, keeping the pattern.
    pub fn clear(&mut self) {
        for v in &mut self.values {
            *v = S::zero();
        }
    }

    /// `out = self * x`; `out` must have `rows` entries.
    pub fn mul_vec(&self, x: &[S], out: &mut [S]) {
        debug_assert_eq!(out.len(), self.pattern.rows() as usize);
        debug_assert_eq!(x.len(), self.pattern.cols() as usize);
        for v in out.iter_mut() {
            *v = S::zero();
        }
        self.mul_add_vec(x, out);
    }

    /// `out += self * x`.
    pub fn mul_add_vec(&self, x: &[S], out: &mut [S]) {
        debug_assert_eq!(out.len(), self.pattern.rows() as usize);
        debug_assert_eq!(x.len(), self.pattern.cols() as usize);
        for (col, window) in self.pattern.col_ptr.windows(2).enumerate() {
            let xv = x[col];
            if xv.is_zero() {
                continue;
            }
            for slot in window[0]..window[1] {
                let row = self.pattern.row_idx[slot as usize] as usize;
                out[row] += self.values[slot as usize] * xv;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Pattern, SparseMatrix};

    #[test]
    fn pattern_from_pairs_is_sorted_and_deduped() {
        let pattern = Pattern::from_pairs(3, 3, vec![(2, 1), (0, 1), (2, 1), (1, 0)]);
        assert_eq!(pattern.nnz(), 3);
        assert_eq!(pattern.column_rows(1), &[0, 2]);
        assert_eq!(pattern.find(0, 1), Some(1));
        assert_eq!(pattern.find(2, 1), Some(2));
        assert_eq!(pattern.find(1, 1), None);
        assert_eq!(pattern.find(3, 0), None);
        let entries: Vec<_> = pattern.entries().collect();
        assert_eq!(entries, vec![(1, 0, 0), (0, 1, 1), (2, 1, 2)]);
    }

    #[test]
    fn sparse_matrix_add_and_mul() {
        let pattern = Pattern::from_pairs(2, 2, vec![(0, 0), (0, 1), (1, 1)]);
        let mut a: SparseMatrix<f64> = SparseMatrix::zeroed(pattern);
        assert!(a.set(0, 0, 2.0));
        assert!(a.add(0, 1, 3.0));
        assert!(a.set(1, 1, 4.0));
        assert!(!a.set(1, 0, 9.0));
        let mut out = vec![0.0; 2];
        a.mul_vec(&[1.0, 2.0], &mut out);
        assert_eq!(out, vec![8.0, 8.0]);
    }
}
