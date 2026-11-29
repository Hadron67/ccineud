//! Numeric sparse LU over a symbolic factorisation.
//!
//! The elimination order and the full fill pattern are fixed by
//! [`crate::linalg::symbolic::SymbolicLu`]; numeric values are then eliminated
//! without any row interchange. Pivots are chosen structurally (by a perfect
//! matching), so the same symbolic structure can serve any numeric matrix with
//! the same non-zero pattern. A vanishing numeric pivot is reported as a
//! factorisation error instead of producing a NaN.

use crate::field::Scalar;
use crate::linalg::sparse::Pattern;

/// Pivot vanished during numeric factorisation.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct FactorError {
    /// Elimination step (permuted row index) whose pivot was zero.
    pub step: u32,
}

/// Numeric LU factors of one matrix, reusing a symbolic structure.
#[derive(Clone, Debug)]
pub struct SparseLu<S> {
    pub(crate) n: u32,
    pub(crate) values: Vec<S>,
    pub(crate) filled: Pattern,
    pub(crate) col_order: Vec<u32>,
    pub(crate) pivot_row: Vec<u32>,
    pub(crate) pivot_slot: Vec<u32>,
    pub(crate) l_slots: Vec<Vec<u32>>,
    pub(crate) l_pos: Vec<Vec<u32>>,
    pub(crate) u_slots: Vec<Vec<u32>>,
    pub(crate) u_pos: Vec<Vec<u32>>,
    pub(crate) scratch: Vec<S>,
}

impl<S: Scalar> SparseLu<S> {
    /// Dimension of the factored system.
    #[inline]
    pub fn n(&self) -> u32 {
        self.n
    }

    /// Number of entries of the filled factorisation.
    #[inline]
    pub fn nnz(&self) -> usize {
        self.values.len()
    }

    /// Filled pattern of the factors.
    #[inline]
    pub fn filled_pattern(&self) -> &Pattern {
        &self.filled
    }

    /// Solves `K x = b` in place; `b` is indexed by the original row order.
    pub fn solve(&mut self, b: &mut [S]) {
        let n = self.n as usize;
        assert_eq!(b.len(), n, "rhs must have one entry per unknown");
        self.scratch.clear();
        self.scratch.resize(n, S::zero());
        for k in 0..n {
            self.scratch[k] = b[self.pivot_row[k] as usize];
        }
        // L z = P b, unit lower triangular in permuted order.
        for k in 0..n {
            let zk = self.scratch[k];
            if zk.is_zero() {
                continue;
            }
            let slots = &self.l_slots[k];
            let positions = &self.l_pos[k];
            for i in 0..slots.len() {
                let l = self.values[slots[i] as usize];
                let pos = positions[i] as usize;
                let updated = self.scratch[pos] - l * zk;
                self.scratch[pos] = updated;
            }
        }
        // U x = z, back substitution.
        for k in (0..n).rev() {
            let mut acc = self.scratch[k];
            let slots = &self.u_slots[k];
            let positions = &self.u_pos[k];
            for i in 0..slots.len() {
                acc -= self.values[slots[i] as usize] * self.scratch[positions[i] as usize];
            }
            self.scratch[k] = acc / self.values[self.pivot_slot[k] as usize];
        }
        for k in 0..n {
            b[self.col_order[k] as usize] = self.scratch[k];
        }
    }
}
