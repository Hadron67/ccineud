//! Flat column storage for the LU access structures.
//!
//! The symbolic factors and the numeric factors keep one `u32` slice per
//! elimination step: the row indices of `L`, and for `L`/`U` the slot of every
//! entry plus the permuted position it targets. Stored as `Vec<Vec<u32>>` those
//! columns cost one heap allocation each, so every factorisation paid `O(n)`
//! small allocations, and copying the structure into the numeric factors paid
//! them again.
//!
//! [`Columns`] keeps all columns in one flat buffer plus a prefix-sum offset
//! table: appending is a push into that buffer, and copying is a bulk `memcpy`
//! per buffer.

/// A row-major-of-columns table of `u32`: column `k` is
/// `values[offsets[k]..offsets[k + 1]]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Columns {
    /// Start offset of every column; `offsets.last()` is `values.len()`.
    offsets: Vec<u32>,
    values: Vec<u32>,
}

impl Columns {
    /// Storage for `n` columns, with room for `capacity` entries in total.
    pub(super) fn with_capacity(n: usize, capacity: usize) -> Columns {
        Columns {
            offsets: vec![0; n + 1],
            values: Vec::with_capacity(capacity),
        }
    }

    /// Starts column `k`. Columns must be started in ascending order, and no
    /// column may receive entries after the next one has been started.
    pub(super) fn begin_column(&mut self, k: usize) {
        debug_assert!(k + 1 < self.offsets.len(), "column out of range");
        debug_assert_eq!(
            self.offsets[k] as usize,
            self.values.len(),
            "columns must be built in order"
        );
        self.offsets[k + 1] = self.values.len() as u32;
    }

    /// Appends one entry to column `k`.
    pub(super) fn push(&mut self, k: usize, value: u32) {
        debug_assert!(k + 1 < self.offsets.len(), "column out of range");
        debug_assert_eq!(
            self.offsets[k + 1] as usize,
            self.values.len(),
            "entries must be appended to the column being built"
        );
        self.values.push(value);
        self.offsets[k + 1] = self.values.len() as u32;
    }

    /// Column `k` as a slice.
    #[inline]
    pub(super) fn column(&self, k: usize) -> &[u32] {
        let start = self.offsets[k] as usize;
        let end = self.offsets[k + 1] as usize;
        &self.values[start..end]
    }

    /// Total number of entries over all columns.
    #[inline]
    pub(super) fn len(&self) -> usize {
        self.values.len()
    }

    /// Column count.
    #[inline]
    pub(super) fn columns(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }
}

#[cfg(test)]
mod tests {
    use super::Columns;

    #[test]
    fn columns_are_slices_of_one_buffer() {
        let mut columns = Columns::with_capacity(3, 5);
        assert_eq!(columns.columns(), 3);
        columns.begin_column(0);
        columns.push(0, 7);
        columns.push(0, 8);
        columns.begin_column(1);
        columns.begin_column(2);
        columns.push(2, 9);
        assert_eq!(columns.column(0), &[7, 8]);
        assert_eq!(columns.column(1), &[] as &[u32]);
        assert_eq!(columns.column(2), &[9]);
        assert_eq!(columns.len(), 3);
        assert_eq!(columns.clone().column(2), &[9]);
        assert_eq!(Columns::default().columns(), 0);
    }
}
