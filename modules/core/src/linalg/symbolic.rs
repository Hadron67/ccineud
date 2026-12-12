//! Symbolic LU: structural pivots, elimination order and fill pattern.
//!
//! Static pivoting. Every column is paired with a pivot row so the elimination
//! needs no row interchange and the fill pattern is a function of the non-zero
//! pattern alone. That is what lets the two channels share one symbolic
//! factorisation and lets numeric re-factorisation reuse it when `R`, `L`, `C`,
//! `dt` or `omega` change. The fill pattern is computed by exact symbolic
//! elimination over sorted row sets, so it is correct for any pairing and any
//! order.
//!
//! Two strategies choose the pairing and order:
//!
//! * [`SymbolicLu::analyze_mna`] knows the circuit tableau
//!   $\begin{bmatrix}0&A\cr A^{\mathsf{T}}&D\end{bmatrix}$: node voltages first, then group currents and extra
//!   unknowns, with KCL rows first and element equation rows after them. It
//!   eliminates the element-local currents and extra unknowns first, pivoting
//!   on the element rows that define them (the branch laws), which condenses
//!   the tableau into the nodal matrix. The node voltages are then eliminated
//!   in nested-dissection order, pivoting on their own KCL rows, and finally
//!   the remaining current unknowns (ideal voltage sources and zero-impedance
//!   branches) are eliminated on the KCL rows left over. This mirrors the
//!   classic modified-nodal-analysis elimination: passive pivots are branch
//!   impedances, node pivots are condensed conductances, source-current pivots
//!   are condensed source equations. It keeps every pivot structurally sound,
//!   where a pattern-only matching mixes node voltages and branch currents and
//!   can produce exact cancellations on large uniform grids.
//! * [`SymbolicLu::analyze`] is the generic pattern-only fallback: a maximum
//!   matching on the pattern and a nested-dissection order of the whole
//!   symmetrised structure. It is used for matrices that are not in tableau
//!   form (tests, standalone callers).
//!
//! Both steps are compile-time work, not part of the simulation hot path.

use std::ops::Range;

use crate::field::Scalar;
use crate::linalg::columns::Columns;
use crate::linalg::numeric::{FactorError, SparseLu};
use crate::linalg::sparse::{Pattern, SparseMatrix};

/// One element-local block of the circuit tableau: the element's equation rows
/// and the group-current / extra-unknown columns it owns.
///
/// Used by [`SymbolicLu::analyze_mna`] to eliminate the branch laws before the
/// node voltages.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalBlock {
    /// Rows of the element's equations.
    pub rows: Range<u32>,
    /// Column ranges owned by the element: group currents first, then extra
    /// unknowns.
    pub columns: Vec<Range<u32>>,
}

/// Symbolic analysis failure.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SymbolicError {
    /// The matrix is not square.
    NotSquare,
    /// No stable column/row pairing exists: the pattern is structurally
    /// singular for the chosen elimination order.
    StructurallySingular,
}

/// Symbolic LU of one pattern.
///
/// The per-step access structure is kept in flat column tables (see
/// `Columns`): a factorisation appends into those buffers instead of
/// allocating one `Vec` per elimination step, and handing the structure to the
/// numeric factors is a bulk copy.
#[derive(Clone, Debug)]
pub struct SymbolicLu {
    n: u32,
    col_order: Vec<u32>,
    pivot_row: Vec<u32>,
    filled: Pattern,
    pivot_slot: Vec<u32>,
    l_rows: Columns,
    l_slots: Columns,
    l_pos: Columns,
    u_cols: Columns,
    u_slots: Columns,
    u_pos: Columns,
}

impl SymbolicLu {
    /// Dimension.
    #[inline]
    pub fn n(&self) -> u32 {
        self.n
    }

    /// Fill pattern of the factors, including fill-in.
    #[inline]
    pub fn filled_pattern(&self) -> &Pattern {
        &self.filled
    }

    /// Number of entries of the filled factorisation.
    #[inline]
    pub fn fill_nnz(&self) -> usize {
        self.filled.nnz()
    }

    /// Elimination order of the columns.
    #[inline]
    pub fn column_order(&self) -> &[u32] {
        &self.col_order
    }

    /// Pivot row of the elimination step `k` (tests only).
    #[cfg(test)]
    pub(crate) fn pivot_row(&self, k: u32) -> u32 {
        self.pivot_row[k as usize]
    }

    /// Analyses the non-zero pattern of a square matrix.
    pub fn analyze(pattern: &Pattern) -> Result<SymbolicLu, SymbolicError> {
        let pivot_of_col = maximum_matching(pattern).ok_or(SymbolicError::StructurallySingular)?;
        SymbolicLu::analyze_with_matching(pattern, pivot_of_col)
    }

    /// Analyses the pattern with a matching chosen from numeric magnitudes.
    ///
    /// `weights` is aligned with the pattern slots; larger magnitudes are
    /// preferred as pivots, which keeps the static-pivot LU away from exact
    /// cancellations on ill-scaled circuit matrices.
    pub fn analyze_weighted(
        pattern: &Pattern,
        weights: &[f64],
    ) -> Result<SymbolicLu, SymbolicError> {
        let pivot_of_col = maximum_matching_weighted(pattern, weights)
            .ok_or(SymbolicError::StructurallySingular)?;
        SymbolicLu::analyze_with_matching(pattern, pivot_of_col)
    }

    fn empty() -> SymbolicLu {
        SymbolicLu {
            n: 0,
            col_order: Vec::new(),
            pivot_row: Vec::new(),
            filled: Pattern::empty(0, 0),
            pivot_slot: Vec::new(),
            l_rows: Columns::default(),
            l_slots: Columns::default(),
            l_pos: Columns::default(),
            u_cols: Columns::default(),
            u_slots: Columns::default(),
            u_pos: Columns::default(),
        }
    }

    /// Analyses the pattern with an explicit column -> pivot row matching.
    ///
    /// The elimination order is the generic nested-dissection order of the
    /// symmetrised structure.
    pub fn analyze_with_matching(
        pattern: &Pattern,
        pivot_of_col: Vec<u32>,
    ) -> Result<SymbolicLu, SymbolicError> {
        if pattern.rows() != pattern.cols() {
            return Err(SymbolicError::NotSquare);
        }
        let n = pattern.rows() as usize;
        if n == 0 {
            return Ok(SymbolicLu::empty());
        }
        if pivot_of_col.len() != n {
            return Err(SymbolicError::StructurallySingular);
        }
        let col_order = generic_order(pattern);
        SymbolicLu::analyze_with_order(pattern, pivot_of_col, col_order)
    }

    /// Analyses the `K` pattern of a circuit tableau.
    ///
    /// `node_count` node voltages and their KCL rows come first; `blocks`
    /// describe the element-local equation rows and the group-current /
    /// extra-unknown columns each element owns. See the module documentation
    /// for the elimination strategy.
    pub fn analyze_mna(
        pattern: &Pattern,
        node_count: u32,
        blocks: &[LocalBlock],
    ) -> Result<SymbolicLu, SymbolicError> {
        if pattern.rows() != pattern.cols() {
            return Err(SymbolicError::NotSquare);
        }
        let n = pattern.rows() as usize;
        let nodes = node_count as usize;
        if n == 0 {
            return Ok(SymbolicLu::empty());
        }
        debug_assert!(nodes <= n, "node count exceeds the matrix order");

        // Original row structure (ascending columns per row).
        let mut rows_of: Vec<Vec<u32>> = vec![Vec::new(); n];
        for column in 0..n as u32 {
            for &row in pattern.column_rows(column) {
                rows_of[row as usize].push(column);
            }
        }

        let mut match_col: Vec<Option<u32>> = vec![None; n];
        let mut match_row: Vec<Option<u32>> = vec![None; n];
        let mut visited = vec![u32::MAX; n];
        let mut generation = 0u32;
        let mut local_matched = vec![false; n];

        // Phase 1: element-local branch laws. Each element's equations are
        // square in its own columns, so eliminating them first condenses the
        // tableau into the nodal matrix.
        for block in blocks {
            let rows = &block.rows;
            if rows.start >= rows.end || rows.end as usize > n {
                continue;
            }
            let mut columns: Vec<u32> = Vec::new();
            for range in &block.columns {
                for column in range.clone() {
                    if (column as usize) < n {
                        columns.push(column);
                    }
                }
            }
            columns.sort_unstable();
            columns.dedup();
            if columns.is_empty() {
                continue;
            }
            // Prefer the diagonal pairing: a branch law's own current (or extra
            // unknown) on its own row.
            let base = rows.start as i64 - columns[0] as i64;
            for &column in &columns {
                if match_col[column as usize].is_some() {
                    continue;
                }
                let preferred = base + column as i64;
                if preferred >= rows.start as i64 && preferred < rows.end as i64 {
                    let row = preferred as u32;
                    if match_row[row as usize].is_none() && pattern.find(row, column).is_some() {
                        match_col[column as usize] = Some(row);
                        match_row[row as usize] = Some(column);
                    }
                }
            }
            for &column in &columns {
                if match_col[column as usize].is_some() {
                    continue;
                }
                generation = generation.wrapping_add(1);
                augment_local(
                    column,
                    pattern,
                    rows,
                    &mut match_col,
                    &mut match_row,
                    &mut visited,
                    generation,
                );
            }
            for &column in &columns {
                if let Some(row) = match_col[column as usize] {
                    if rows.contains(&row) {
                        local_matched[column as usize] = true;
                    }
                }
            }
        }

        // Eliminating a phase-1 current that appears in KCL row `v` with a
        // pivot row that carries voltage `v` leaves a structural non-zero on
        // `(v, v)`: that is the condensed nodal diagonal which lets the node
        // voltage pivot on its own KCL row.
        let mut diagonal_fill = vec![false; nodes];
        for (column, &pivot_row) in match_col.iter().enumerate() {
            if !local_matched[column] {
                continue;
            }
            let Some(pivot_row) = pivot_row else { continue };
            let pivot_columns = &rows_of[pivot_row as usize];
            for &row in pattern.column_rows(column as u32) {
                if (row as usize) >= nodes {
                    continue;
                }
                if pivot_columns.binary_search(&row).is_ok() {
                    diagonal_fill[row as usize] = true;
                }
            }
        }

        // Phase 2: pair the remaining columns with the remaining rows.
        // Candidate rows are the pattern rows plus, for a node voltage, its own
        // KCL row when phase 1 left a diagonal there.
        let mut candidates: Vec<Vec<u32>> = vec![Vec::new(); n];
        for node in 0..nodes as u32 {
            if diagonal_fill[node as usize] {
                candidates[node as usize].push(node);
            }
            for &row in pattern.column_rows(node) {
                if (row as usize) >= nodes && match_row[row as usize].is_none() {
                    candidates[node as usize].push(row);
                }
            }
        }
        for column in nodes as u32..n as u32 {
            if local_matched[column as usize] {
                continue;
            }
            for &row in pattern.column_rows(column) {
                if match_row[row as usize].is_none() {
                    candidates[column as usize].push(row);
                }
            }
        }
        for node in 0..nodes as u32 {
            if match_col[node as usize].is_some() {
                continue;
            }
            generation = generation.wrapping_add(1);
            augment_candidates(
                node,
                &candidates,
                &mut match_col,
                &mut match_row,
                &mut visited,
                generation,
            );
        }
        for column in nodes as u32..n as u32 {
            if local_matched[column as usize] || match_col[column as usize].is_some() {
                continue;
            }
            generation = generation.wrapping_add(1);
            augment_candidates(
                column,
                &candidates,
                &mut match_col,
                &mut match_row,
                &mut visited,
                generation,
            );
        }

        let mut pivot_of_col = vec![0u32; n];
        for (column, value) in pivot_of_col.iter_mut().enumerate() {
            *value = match_col[column].ok_or(SymbolicError::StructurallySingular)?;
        }

        // Elimination order: branch laws first (ascending), then node voltages
        // by nested dissection of the voltage-difference graph, then the
        // remaining current unknowns.
        let mut col_order: Vec<u32> = Vec::with_capacity(n);
        for column in nodes as u32..n as u32 {
            if local_matched[column as usize] {
                col_order.push(column);
            }
        }
        let mut node_edges: Vec<(u32, u32)> = Vec::new();
        for row in nodes..n {
            let node_columns: Vec<u32> = rows_of[row]
                .iter()
                .copied()
                .filter(|&column| (column as usize) < nodes)
                .collect();
            for i in 0..node_columns.len() {
                for j in (i + 1)..node_columns.len() {
                    node_edges.push((node_columns[i], node_columns[j]));
                }
            }
        }
        col_order.extend(nested_dissection_order(nodes, node_edges));
        for column in nodes as u32..n as u32 {
            if !local_matched[column as usize] {
                col_order.push(column);
            }
        }
        debug_assert_eq!(col_order.len(), n);
        SymbolicLu::analyze_with_order(pattern, pivot_of_col, col_order)
    }

    /// Builds the factors from a pivot pairing and an elimination order.
    ///
    /// The pivot entry of a column may be structural fill created by earlier
    /// eliminations (a node voltage pivoting on its KCL row); the exact
    /// symbolic elimination below materialises it, and a missing entry means
    /// the pairing is not realisable for this pattern.
    fn analyze_with_order(
        pattern: &Pattern,
        pivot_of_col: Vec<u32>,
        col_order: Vec<u32>,
    ) -> Result<SymbolicLu, SymbolicError> {
        let n = pattern.rows() as usize;
        if n == 0 {
            return Ok(SymbolicLu::empty());
        }
        debug_assert_eq!(pivot_of_col.len(), n);
        debug_assert_eq!(col_order.len(), n);

        let mut col_pos = vec![0u32; n];
        for (k, &c) in col_order.iter().enumerate() {
            col_pos[c as usize] = k as u32;
        }

        // Row structure of the original matrix (ascending column indices).
        let mut row: Vec<Vec<u32>> = vec![Vec::new(); n];
        for c in 0..n as u32 {
            for &r in pattern.column_rows(c) {
                row[r as usize].push(c);
            }
        }

        let mut col: Vec<Vec<u32>> = (0..n)
            .map(|c| pattern.column_rows(c as u32).to_vec())
            .collect();
        let mut pairs: Vec<(u32, u32)> = Vec::with_capacity(pattern.nnz() * 2);
        for (r, c, _) in pattern.entries() {
            pairs.push((r, c));
        }

        let mut pivot_row = vec![0u32; n];
        let mut row_pos = vec![0u32; n];
        // The two factor columns are appended to flat buffers as the
        // elimination proceeds: no per-step `Vec` is created for them.
        let mut l_rows = Columns::with_capacity(n, pattern.nnz());
        let mut u_cols = Columns::with_capacity(n, pattern.nnz());

        for k in 0..n {
            let c = col_order[k];
            let r = pivot_of_col[c as usize];
            if r as usize >= n {
                return Err(SymbolicError::StructurallySingular);
            }
            pivot_row[k] = r;
            row_pos[r as usize] = k as u32;

            // The pivot row is consumed: it becomes the column of `U`, so it
            // must not be read in place afterwards (it is eliminated).
            let mut pivot_cols_other = core::mem::take(&mut row[r as usize]);
            if !remove_sorted(&mut pivot_cols_other, c) {
                // The pivot may be structural fill that earlier eliminations
                // were expected to create; its absence means this pairing is
                // not realisable for this pattern.
                return Err(SymbolicError::StructurallySingular);
            }

            let rows_c = core::mem::take(&mut col[c as usize]);
            l_rows.begin_column(k);

            for &r2 in &rows_c {
                if r2 == r {
                    continue;
                }
                l_rows.push(k, r2);
                remove_sorted(&mut row[r2 as usize], c);
                for &c2 in &pivot_cols_other {
                    if insert_sorted(&mut row[r2 as usize], c2) {
                        pairs.push((r2, c2));
                        insert_sorted(&mut col[c2 as usize], r2);
                    }
                }
            }

            for &c2 in &pivot_cols_other {
                remove_sorted(&mut col[c2 as usize], r);
            }

            u_cols.begin_column(k);
            for &c2 in &pivot_cols_other {
                u_cols.push(k, c2);
            }
        }

        let filled = Pattern::from_pairs(n as u32, n as u32, pairs);

        let mut pivot_slot = vec![0u32; n];
        let mut l_slots = Columns::with_capacity(n, filled.nnz());
        let mut l_pos = Columns::with_capacity(n, filled.nnz());
        let mut u_slots = Columns::with_capacity(n, filled.nnz());
        let mut u_pos = Columns::with_capacity(n, filled.nnz());

        for k in 0..n {
            let c = col_order[k];
            let r = pivot_row[k];
            pivot_slot[k] = filled
                .find(r, c)
                .expect("pivot entry must be in the filled pattern");
            l_slots.begin_column(k);
            l_pos.begin_column(k);
            for &r2 in l_rows.column(k) {
                l_slots.push(
                    k,
                    filled
                        .find(r2, c)
                        .expect("L entry must be in the filled pattern"),
                );
                l_pos.push(k, row_pos[r2 as usize]);
            }
            u_slots.begin_column(k);
            u_pos.begin_column(k);
            for &c2 in u_cols.column(k) {
                u_slots.push(
                    k,
                    filled
                        .find(r, c2)
                        .expect("U entry must be in the filled pattern"),
                );
                u_pos.push(k, col_pos[c2 as usize]);
            }
        }

        Ok(SymbolicLu {
            n: n as u32,
            col_order,
            pivot_row,
            filled,
            pivot_slot,
            l_rows,
            l_slots,
            l_pos,
            u_cols,
            u_slots,
            u_pos,
        })
    }

    /// Numerically factorises `matrix`; its pattern must match the analysed
    /// pattern, and the result reuses this symbolic structure.
    pub fn factor<S: Scalar>(&self, matrix: &SparseMatrix<S>) -> Result<SparseLu<S>, FactorError> {
        let n = self.n as usize;
        debug_assert_eq!(matrix.pattern().nnz(), matrix.nnz());
        debug_assert_eq!(self.l_rows.columns(), n);
        debug_assert_eq!(self.l_slots.columns(), n);
        debug_assert_eq!(
            self.l_slots.len() + self.u_slots.len() + n,
            self.filled.nnz(),
            "pivots, L and U must partition the filled pattern"
        );
        let mut values = vec![S::zero(); self.filled.nnz()];
        for (row, col, slot) in matrix.pattern().entries() {
            let target = self
                .filled
                .find(row, col)
                .expect("matrix entry must be in the fill pattern");
            values[target as usize] = matrix.values()[slot as usize];
        }

        for k in 0..n {
            let pivot = values[self.pivot_slot[k] as usize];
            if !(pivot.magnitude() > 0.0) || !pivot.is_scalar_finite() {
                return Err(FactorError { step: k as u32 });
            }
            let l_rows_k = self.l_rows.column(k);
            let l_slots_k = self.l_slots.column(k);
            let u_cols_k = self.u_cols.column(k);
            let u_slots_k = self.u_slots.column(k);
            debug_assert_eq!(l_rows_k.len(), l_slots_k.len());
            debug_assert_eq!(u_cols_k.len(), u_slots_k.len());
            for (&r2, &l_slot) in l_rows_k.iter().zip(l_slots_k) {
                let slot = l_slot as usize;
                let l = values[slot] / pivot;
                values[slot] = l;
                if l.is_zero() {
                    continue;
                }
                for (&c2, &u_slot) in u_cols_k.iter().zip(u_slots_k) {
                    let target = self
                        .filled
                        .find(r2, c2)
                        .expect("update target must be in the fill pattern");
                    values[target as usize] = values[target as usize] - l * values[u_slot as usize];
                }
            }
        }

        Ok(SparseLu {
            n: self.n,
            values,
            filled: self.filled.clone(),
            col_order: self.col_order.clone(),
            pivot_row: self.pivot_row.clone(),
            pivot_slot: self.pivot_slot.clone(),
            l_slots: self.l_slots.clone(),
            l_pos: self.l_pos.clone(),
            u_slots: self.u_slots.clone(),
            u_pos: self.u_pos.clone(),
            scratch: Vec::new(),
        })
    }
}

fn insert_sorted(values: &mut Vec<u32>, value: u32) -> bool {
    match values.binary_search(&value) {
        Ok(_) => false,
        Err(pos) => {
            values.insert(pos, value);
            true
        }
    }
}

fn remove_sorted(values: &mut Vec<u32>, value: u32) -> bool {
    match values.binary_search(&value) {
        Ok(pos) => {
            values.remove(pos);
            true
        }
        Err(_) => false,
    }
}

/// Generic fill-reducing order: nested dissection on the symmetrised structure.
fn generic_order(pattern: &Pattern) -> Vec<u32> {
    let n = pattern.rows() as usize;
    if n == 0 {
        return Vec::new();
    }
    let mut edges: Vec<(u32, u32)> = Vec::new();
    let mut row: Vec<Vec<u32>> = vec![Vec::new(); n];
    for c in 0..n as u32 {
        for &r in pattern.column_rows(c) {
            row[r as usize].push(c);
        }
    }
    for cols in &row {
        for i in 0..cols.len() {
            for j in (i + 1)..cols.len() {
                edges.push((cols[i], cols[j]));
            }
        }
    }
    for c in 0..n as u32 {
        let rows = pattern.column_rows(c);
        for i in 0..rows.len() {
            for j in (i + 1)..rows.len() {
                edges.push((rows[i], rows[j]));
            }
        }
    }
    nested_dissection_order(n, edges)
}

/// Augmenting-path search inside one element-local block.
fn augment_local(
    root: u32,
    pattern: &Pattern,
    block_rows: &Range<u32>,
    match_col: &mut [Option<u32>],
    match_row: &mut [Option<u32>],
    visited: &mut [u32],
    generation: u32,
) -> bool {
    let mut path: Vec<u32> = vec![root];
    let mut chosen: Vec<u32> = vec![0];
    let mut next: Vec<usize> = vec![0];
    while let Some(&current) = path.last() {
        let rows = pattern.column_rows(current);
        let depth = path.len() - 1;
        let mut advanced = false;
        while next[depth] < rows.len() {
            let row = rows[next[depth]];
            next[depth] += 1;
            if !block_rows.contains(&row) || visited[row as usize] == generation {
                continue;
            }
            visited[row as usize] = generation;
            chosen[depth] = row;
            match match_row[row as usize] {
                None => {
                    for level in (0..=depth).rev() {
                        let column = path[level];
                        let matched_row = chosen[level];
                        match_col[column as usize] = Some(matched_row);
                        match_row[matched_row as usize] = Some(column);
                    }
                    return true;
                }
                Some(next_column) => {
                    path.push(next_column);
                    chosen.push(0);
                    next.push(0);
                    advanced = true;
                    break;
                }
            }
        }
        if !advanced {
            path.pop();
            chosen.pop();
            next.pop();
        }
    }
    false
}

/// Augmenting-path search over precomputed candidate rows.
fn augment_candidates(
    root: u32,
    candidates: &[Vec<u32>],
    match_col: &mut [Option<u32>],
    match_row: &mut [Option<u32>],
    visited: &mut [u32],
    generation: u32,
) -> bool {
    let mut path: Vec<u32> = vec![root];
    let mut chosen: Vec<u32> = vec![0];
    let mut next: Vec<usize> = vec![0];
    while let Some(&current) = path.last() {
        let rows = &candidates[current as usize];
        let depth = path.len() - 1;
        let mut advanced = false;
        while next[depth] < rows.len() {
            let row = rows[next[depth]];
            next[depth] += 1;
            if visited[row as usize] == generation {
                continue;
            }
            visited[row as usize] = generation;
            chosen[depth] = row;
            match match_row[row as usize] {
                None => {
                    for level in (0..=depth).rev() {
                        let column = path[level];
                        let matched_row = chosen[level];
                        match_col[column as usize] = Some(matched_row);
                        match_row[matched_row as usize] = Some(column);
                    }
                    return true;
                }
                Some(next_column) => {
                    path.push(next_column);
                    chosen.push(0);
                    next.push(0);
                    advanced = true;
                    break;
                }
            }
        }
        if !advanced {
            path.pop();
            chosen.pop();
            next.pop();
        }
    }
    false
}

/// Whether the pattern is structurally symmetric.
fn pattern_is_symmetric(pattern: &Pattern) -> bool {
    for (row, column, _) in pattern.entries() {
        if pattern.find(column, row).is_none() {
            return false;
        }
    }
    true
}

/// Maximum bipartite matching with a magnitude preference: candidate rows are
/// tried in descending `|weight|`.
fn maximum_matching_weighted(pattern: &Pattern, weights: &[f64]) -> Option<Vec<u32>> {
    let n = pattern.cols() as usize;
    let mut candidates: Vec<Vec<u32>> = Vec::with_capacity(n);
    let mut magnitude: Vec<Vec<f64>> = Vec::with_capacity(n);
    for column in 0..n as u32 {
        let mut rows: Vec<u32> = pattern.column_rows(column).to_vec();
        rows.sort_by(|a, b| {
            let wa = weights[pattern.find(*a, column).expect("pattern row") as usize].abs();
            let wb = weights[pattern.find(*b, column).expect("pattern row") as usize].abs();
            wb.total_cmp(&wa).then(a.cmp(b))
        });
        let values = rows
            .iter()
            .map(|row| weights[pattern.find(*row, column).expect("pattern row") as usize].abs())
            .collect();
        candidates.push(rows);
        magnitude.push(values);
    }
    let mut match_row: Vec<Option<u32>> = vec![None; n];
    let mut match_col: Vec<Option<u32>> = vec![None; n];
    for root in 0..n as u32 {
        if !augment_weighted(
            root,
            &candidates,
            &magnitude,
            &mut match_row,
            &mut match_col,
        ) {
            return None;
        }
    }
    let mut result = vec![0u32; n];
    for column in 0..n {
        result[column] = match_col[column]?;
    }
    Some(result)
}

fn augment_weighted(
    root: u32,
    candidates: &[Vec<u32>],
    _magnitude: &[Vec<f64>],
    match_row: &mut [Option<u32>],
    match_col: &mut [Option<u32>],
) -> bool {
    let n = candidates.len();
    let mut visited = vec![false; n];
    let mut path: Vec<u32> = vec![root];
    let mut chosen: Vec<u32> = vec![0];
    let mut next_row: Vec<usize> = vec![0];
    while let Some(&current) = path.last() {
        let rows = &candidates[current as usize];
        let depth = path.len() - 1;
        let mut advanced = false;
        while next_row[depth] < rows.len() {
            let row = rows[next_row[depth]];
            next_row[depth] += 1;
            if visited[row as usize] {
                continue;
            }
            visited[row as usize] = true;
            chosen[depth] = row;
            match match_row[row as usize] {
                None => {
                    for level in (0..=depth).rev() {
                        let column = path[level];
                        let matched_row = chosen[level];
                        match_col[column as usize] = Some(matched_row);
                        match_row[matched_row as usize] = Some(column);
                    }
                    return true;
                }
                Some(next_column) => {
                    path.push(next_column);
                    chosen.push(0);
                    next_row.push(0);
                    advanced = true;
                    break;
                }
            }
        }
        if !advanced {
            path.pop();
            chosen.pop();
            next_row.pop();
        }
    }
    false
}

/// Maximum bipartite matching of columns to rows.
///
/// Iterative augmenting-path search: no recursion, deterministic by column
/// order. Returns the matched row for every column, or `None` when no perfect
/// matching exists.
fn maximum_matching(pattern: &Pattern) -> Option<Vec<u32>> {
    let n = pattern.cols() as usize;
    let mut match_row: Vec<Option<u32>> = vec![None; n];
    let mut match_col: Vec<Option<u32>> = vec![None; n];

    // For structurally symmetric systems (SPD-like mass/stiffness matrices)
    // keep the diagonal pivots: it avoids gratuitous cancellation in the
    // static-pivoting LU. Circuit tableau matrices are not symmetric and are
    // matched structurally instead.
    if pattern_is_symmetric(pattern) {
        for diagonal in 0..n as u32 {
            if pattern.find(diagonal, diagonal).is_some() {
                match_col[diagonal as usize] = Some(diagonal);
                match_row[diagonal as usize] = Some(diagonal);
            }
        }
    }

    for root in 0..n as u32 {
        if match_col[root as usize].is_some() {
            continue;
        }
        if !augment(root, pattern, &mut match_row, &mut match_col) {
            return None;
        }
    }

    let mut result = vec![0u32; n];
    for c in 0..n {
        result[c] = match_col[c]?;
    }
    Some(result)
}

fn augment(
    root: u32,
    pattern: &Pattern,
    match_row: &mut [Option<u32>],
    match_col: &mut [Option<u32>],
) -> bool {
    let n = pattern.cols() as usize;
    let mut visited = vec![false; n];
    // Path of columns, and the row chosen to descend from each of them.
    let mut path: Vec<u32> = vec![root];
    let mut chosen: Vec<u32> = vec![0];
    let mut next_row: Vec<usize> = vec![0];

    while let Some(&current) = path.last() {
        let rows = pattern.column_rows(current);
        let depth = path.len() - 1;
        let mut advanced = false;
        while next_row[depth] < rows.len() {
            let row = rows[next_row[depth]];
            next_row[depth] += 1;
            let ri = row as usize;
            if visited[ri] {
                continue;
            }
            visited[ri] = true;
            chosen[depth] = row;
            match match_row[ri] {
                None => {
                    // Augmenting path found: walk back assigning rows.
                    for level in (0..=depth).rev() {
                        let col = path[level];
                        let matched_row = chosen[level];
                        match_col[col as usize] = Some(matched_row);
                        match_row[matched_row as usize] = Some(col);
                    }
                    return true;
                }
                Some(next_col) => {
                    path.push(next_col);
                    chosen.push(0);
                    next_row.push(0);
                    advanced = true;
                    break;
                }
            }
        }
        if !advanced {
            path.pop();
            chosen.pop();
            next_row.pop();
        }
    }
    false
}

/// Deterministic fill-reducing ordering by nested dissection.
///
/// The order only reduces fill; correctness never depends on it (the exact
/// fill pattern is computed by the symbolic elimination below). Each partition
/// is split by a middle BFS level, which is a vertex separator for BFS levels,
/// then the two halves are ordered recursively and the separator last. This is
/// a good fit for the grid-like structures of a power network and is much
/// cheaper than an exact minimum-degree ordering, whose fill-graph clique
/// update dominates the compile time even at a thousand unknowns. The whole
/// traversal is an explicit stack, so deep partitions cannot overflow the
/// native stack.
fn nested_dissection_order(n: usize, edges: Vec<(u32, u32)>) -> Vec<u32> {
    use std::collections::VecDeque;

    if n == 0 {
        return Vec::new();
    }
    let mut adjacency: Vec<Vec<u32>> = vec![Vec::new(); n];
    for (a, b) in edges {
        if a == b {
            continue;
        }
        adjacency[a as usize].push(b);
        adjacency[b as usize].push(a);
    }
    for neighbours in &mut adjacency {
        neighbours.sort_unstable();
        neighbours.dedup();
    }
    let degree: Vec<u32> = adjacency.iter().map(|list| list.len() as u32).collect();

    // Connected components first, so each partition below is connected.
    let mut seen = vec![false; n];
    let mut components: Vec<Vec<u32>> = Vec::new();
    let mut queue: VecDeque<u32> = VecDeque::new();
    for root in 0..n {
        if seen[root] {
            continue;
        }
        let mut component = Vec::new();
        seen[root] = true;
        queue.push_back(root as u32);
        while let Some(node) = queue.pop_front() {
            component.push(node);
            for &neighbour in &adjacency[node as usize] {
                if !seen[neighbour as usize] {
                    seen[neighbour as usize] = true;
                    queue.push_back(neighbour);
                }
            }
        }
        components.push(component);
    }

    enum Frame {
        Partition(Vec<u32>),
        Append(Vec<u32>),
    }

    let mut order: Vec<u32> = Vec::with_capacity(n);
    let mut stack: Vec<Frame> = Vec::new();
    let mut mark = vec![u32::MAX; n];
    let mut generation: u32 = 0;
    let mut visit_mark = vec![u32::MAX; n];
    let mut visit_generation: u32 = 0;
    let mut level = vec![u32::MAX; n];

    for component in components {
        stack.push(Frame::Partition(component));
        while let Some(frame) = stack.pop() {
            match frame {
                Frame::Append(mut nodes) => {
                    nodes.sort_unstable();
                    order.extend(nodes);
                }
                Frame::Partition(nodes) => {
                    if nodes.len() <= 8 {
                        order.extend(nodes.iter().copied());
                        continue;
                    }
                    generation += 1;
                    for &node in &nodes {
                        mark[node as usize] = generation;
                    }
                    let start = peripheral_start_in(
                        &nodes,
                        &adjacency,
                        &degree,
                        &mark,
                        generation,
                        &mut visit_mark,
                        &mut visit_generation,
                    );
                    let mut reached: Vec<u32> = Vec::new();
                    let mut max_level = 0u32;
                    for &node in &nodes {
                        level[node as usize] = u32::MAX;
                    }
                    mark[node_index(start)] = generation;
                    queue.clear();
                    queue.push_back(start);
                    level[node_index(start)] = 0;
                    while let Some(node) = queue.pop_front() {
                        let node_level = level[node_index(node)];
                        reached.push(node);
                        max_level = max_level.max(node_level);
                        for &neighbour in &adjacency[node_index(node)] {
                            if mark[neighbour as usize] == generation
                                && level[neighbour as usize] == u32::MAX
                            {
                                level[neighbour as usize] = node_level + 1;
                                queue.push_back(neighbour);
                            }
                        }
                    }
                    if reached.len() < nodes.len() {
                        // Disconnected partition: order the reached component
                        // first, then handle the remainder.
                        let mut remaining = Vec::new();
                        for &node in &nodes {
                            if level[node as usize] == u32::MAX {
                                remaining.push(node);
                            }
                        }
                        stack.push(Frame::Partition(remaining));
                        stack.push(Frame::Partition(reached));
                        continue;
                    }
                    if max_level <= 2 {
                        let mut sorted = nodes;
                        sorted.sort_unstable();
                        order.extend(sorted);
                        continue;
                    }
                    let low = (max_level / 3).max(1);
                    let high = ((max_level * 2) / 3).min(max_level - 1);
                    let mut counts = vec![0u32; max_level as usize + 1];
                    for &node in &nodes {
                        counts[level[node as usize] as usize] += 1;
                    }
                    let mut separator_level = low;
                    let mut best = u32::MAX;
                    for candidate in low..=high {
                        if counts[candidate as usize] < best {
                            best = counts[candidate as usize];
                            separator_level = candidate;
                        }
                    }
                    let mut left = Vec::new();
                    let mut right = Vec::new();
                    let mut separator = Vec::new();
                    for &node in &nodes {
                        let node_level = level[node as usize];
                        if node_level < separator_level {
                            left.push(node);
                        } else if node_level > separator_level {
                            right.push(node);
                        } else {
                            separator.push(node);
                        }
                    }
                    stack.push(Frame::Append(separator));
                    if !right.is_empty() {
                        stack.push(Frame::Partition(right));
                    }
                    if !left.is_empty() {
                        stack.push(Frame::Partition(left));
                    }
                }
            }
        }
    }
    order
}

#[inline]
fn node_index(node: u32) -> usize {
    node as usize
}

/// Picks a peripheral start of one partition: two BFS passes within the
/// marked partition, then the smallest-degree node of the last level.
fn peripheral_start_in(
    nodes: &[u32],
    adjacency: &[Vec<u32>],
    degree: &[u32],
    mark: &[u32],
    generation: u32,
    visit_mark: &mut [u32],
    visit_generation: &mut u32,
) -> u32 {
    use std::collections::VecDeque;

    let start = nodes[0];
    *visit_generation = visit_generation.wrapping_add(1);
    let visit = *visit_generation;
    let mut queue = VecDeque::new();
    visit_mark[node_index(start)] = visit;
    queue.push_back(start);
    let mut last_level = Vec::new();
    run_bfs_levels(
        &mut queue,
        adjacency,
        mark,
        generation,
        visit_mark,
        visit,
        &mut last_level,
    );
    last_level
        .into_iter()
        .min_by_key(|node| (degree[node_index(*node)], *node))
        .unwrap_or(start)
}

fn run_bfs_levels(
    queue: &mut std::collections::VecDeque<u32>,
    adjacency: &[Vec<u32>],
    mark: &[u32],
    generation: u32,
    visit_mark: &mut [u32],
    visit: u32,
    last_level: &mut Vec<u32>,
) {
    while !queue.is_empty() {
        let count = queue.len();
        last_level.clear();
        for _ in 0..count {
            let node = queue.pop_front().expect("non-empty level");
            last_level.push(node);
            for &neighbour in &adjacency[node_index(node)] {
                if mark[neighbour as usize] == generation
                    && visit_mark[node_index(neighbour)] != visit
                {
                    visit_mark[node_index(neighbour)] = visit;
                    queue.push_back(neighbour);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LocalBlock, Pattern, SparseMatrix, SymbolicError, SymbolicLu};
    use crate::linalg::dense::{DenseLu, Mat};

    /// Deterministic LCG, so the tests need no external rand crate.
    struct Lcg(u64);

    impl Lcg {
        fn new(seed: u64) -> Self {
            Lcg(seed)
        }
        fn next_u32(&mut self) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) as u32
        }
        fn next_f64(&mut self) -> f64 {
            (self.next_u32() as f64) / (u32::MAX as f64) * 2.0 - 1.0
        }
    }

    fn solve_dense(matrix: &[(u32, u32, f64)], n: u32, b: &[f64]) -> Option<Vec<f64>> {
        let mut dense = Mat::zeros(n, n);
        for &(r, c, v) in matrix {
            dense.add_at(r as usize, c as usize, v);
        }
        let lu = DenseLu::factor(&dense).ok()?;
        let mut x = b.to_vec();
        lu.solve(&mut x).ok()?;
        Some(x)
    }

    fn build(matrix: &[(u32, u32, f64)], n: u32) -> SparseMatrix<f64> {
        let pairs: Vec<(u32, u32)> = matrix.iter().map(|&(r, c, _)| (r, c)).collect();
        let pattern = Pattern::from_pairs(n, n, pairs);
        let mut sparse = SparseMatrix::<f64>::zeroed(pattern);
        for &(r, c, v) in matrix {
            assert!(sparse.add(r, c, v));
        }
        sparse
    }

    fn assert_close(got: &[f64], want: &[f64]) {
        for (i, (a, b)) in got.iter().zip(want).enumerate() {
            assert!(
                (a - b).abs() <= 1e-8 * (1.0 + a.abs().max(b.abs())),
                "entry {i}: got {a}, want {b}"
            );
        }
    }

    #[test]
    fn handles_zero_diagonal() {
        // [[0, 1], [1, 0]] x = [1, 2] -> x = [2, 1].
        let matrix = [(0, 1, 1.0), (1, 0, 1.0)];
        let a = build(&matrix, 2);
        let symbolic = SymbolicLu::analyze(a.pattern()).unwrap();
        let mut lu = symbolic.factor(&a).unwrap();
        let mut b = vec![1.0, 2.0];
        lu.solve(&mut b);
        assert_close(&b, &[2.0, 1.0]);
    }

    #[test]
    fn solves_random_sparse_systems() {
        let mut rng = Lcg::new(0x5eed);
        let n = 24u32;
        for _trial in 0..8 {
            let mut matrix: Vec<(u32, u32, f64)> = Vec::new();
            for r in 0..n {
                for c in 0..n {
                    let linked = r == c || rng.next_u32() % 9 == 0;
                    if !linked {
                        continue;
                    }
                    let mut v = rng.next_f64();
                    if v.abs() < 1e-3 {
                        v = 0.5;
                    }
                    matrix.push((r, c, v));
                }
            }
            // Strengthen the diagonal so the matrix is definitely invertible.
            let mut seen_diag = std::collections::BTreeSet::new();
            for &(r, c, _) in &matrix {
                if r == c {
                    seen_diag.insert(r);
                }
            }
            for r in 0..n {
                if !seen_diag.contains(&r) {
                    matrix.push((r, r, 3.0));
                }
            }
            let b: Vec<f64> = (0..n).map(|_| rng.next_f64() * 10.0).collect();
            let want = solve_dense(&matrix, n, &b).expect("dense reference");

            let a = build(&matrix, n);
            let symbolic = SymbolicLu::analyze(a.pattern()).expect("symbolic");
            let mut lu = symbolic.factor(&a).expect("numeric");
            let mut got = b.clone();
            lu.solve(&mut got);
            assert_close(&got, &want);
        }
    }

    #[test]
    fn reuses_symbolic_across_numeric_values() {
        let n = 8u32;
        let mut rng = Lcg::new(17);
        let pairs: Vec<(u32, u32)> = (0..n)
            .flat_map(|r| {
                (0..n)
                    .filter(move |&c| c == r || (r + c) % 3 == 0)
                    .map(move |c| (r, c))
            })
            .collect();
        let pattern = Pattern::from_pairs(n, n, pairs);
        let symbolic = SymbolicLu::analyze(&pattern).unwrap();

        for trial in 0..4 {
            let mut a = SparseMatrix::<f64>::zeroed(pattern.clone());
            let mut matrix = Vec::new();
            for (r, c, _) in pattern.entries() {
                let v = if r == c {
                    5.0 + trial as f64
                } else {
                    rng.next_f64()
                };
                a.set(r, c, v);
                matrix.push((r, c, v));
            }
            let b: Vec<f64> = (0..n).map(|_| rng.next_f64()).collect();
            let want = solve_dense(&matrix, n, &b).unwrap();
            let mut lu = symbolic.factor(&a).unwrap();
            let mut got = b.clone();
            lu.solve(&mut got);
            assert_close(&got, &want);
        }
    }

    #[test]
    fn reports_structural_singularity() {
        // Column 0 has no entries at all.
        let pairs = vec![(0, 1), (1, 1)];
        let pattern = Pattern::from_pairs(2, 2, pairs);
        assert!(matches!(
            SymbolicLu::analyze(&pattern),
            Err(SymbolicError::StructurallySingular)
        ));
    }

    #[test]
    fn reports_numeric_singularity() {
        // [[1, 2], [2, 4]] is singular; both pivot choices must hit a zero.
        let pairs = vec![(0, 0), (0, 1), (1, 0), (1, 1)];
        let pattern = Pattern::from_pairs(2, 2, pairs);
        let symbolic = SymbolicLu::analyze(&pattern).unwrap();
        let mut a = SparseMatrix::<f64>::zeroed(pattern);
        a.set(0, 0, 1.0);
        a.set(0, 1, 2.0);
        a.set(1, 0, 2.0);
        a.set(1, 1, 4.0);
        assert!(symbolic.factor(&a).is_err());
    }

    #[test]
    fn solves_grid_shaped_system() {
        // A 10x10 five-point stencil creates a lot of fill; check against dense.
        let side = 10u32;
        let n = side * side;
        let mut rng = Lcg::new(99);
        let mut matrix: Vec<(u32, u32, f64)> = Vec::new();
        for r in 0..side {
            for c in 0..side {
                let index = r * side + c;
                matrix.push((index, index, 4.0 + rng.next_f64() * 0.1));
                if r + 1 < side {
                    let other = (r + 1) * side + c;
                    matrix.push((index, other, -1.0));
                    matrix.push((other, index, -1.0));
                }
                if c + 1 < side {
                    let other = index + 1;
                    matrix.push((index, other, -1.0));
                    matrix.push((other, index, -1.0));
                }
            }
        }
        let b: Vec<f64> = (0..n).map(|_| rng.next_f64()).collect();
        let want = solve_dense(&matrix, n, &b).expect("dense reference");
        let a = build(&matrix, n);
        let symbolic = SymbolicLu::analyze(a.pattern()).expect("symbolic");
        let mut lu = symbolic.factor(&a).expect("numeric");
        let mut got = b.clone();
        lu.solve(&mut got);
        assert_close(&got, &want);
    }

    #[test]
    fn flat_factor_columns_agree_with_the_filled_pattern() {
        // Every filled entry is exactly one pivot, one `L` entry or one `U`
        // entry, and the flat column tables keep one slice per step.
        for side in [2u32, 5, 9] {
            let mut matrix: Vec<(u32, u32, f64)> = Vec::new();
            for row in 0..side {
                for col in 0..side {
                    let index = row * side + col;
                    matrix.push((index, index, 4.0));
                    if row + 1 < side {
                        let other = (row + 1) * side + col;
                        matrix.push((index, other, -1.0));
                        matrix.push((other, index, -1.0));
                    }
                    if col + 1 < side {
                        let other = index + 1;
                        matrix.push((index, other, -1.0));
                        matrix.push((other, index, -1.0));
                    }
                }
            }
            let n = (side * side) as usize;
            let a = build(&matrix, n as u32);
            let symbolic = SymbolicLu::analyze(a.pattern()).expect("symbolic");
            assert_eq!(symbolic.l_rows.columns(), n);
            assert_eq!(symbolic.u_cols.columns(), n);
            assert_eq!(symbolic.l_slots.columns(), n);
            assert_eq!(
                symbolic.l_rows.len() + symbolic.u_cols.len() + n,
                symbolic.filled.nnz(),
                "L, U and the pivots must partition the filled pattern"
            );
            for step in 0..n {
                let c = symbolic.col_order[step];
                let r = symbolic.pivot_row[step];
                assert_eq!(
                    symbolic.filled.find(r, c),
                    Some(symbolic.pivot_slot[step]),
                    "pivot slot of step {step}"
                );
                let l_rows = symbolic.l_rows.column(step);
                let l_slots = symbolic.l_slots.column(step);
                assert_eq!(l_rows.len(), l_slots.len());
                assert_eq!(l_rows.len(), symbolic.l_pos.column(step).len());
                for (&r2, &slot) in l_rows.iter().zip(l_slots) {
                    assert_eq!(symbolic.filled.find(r2, c), Some(slot));
                }
                let u_cols = symbolic.u_cols.column(step);
                let u_slots = symbolic.u_slots.column(step);
                assert_eq!(u_cols.len(), u_slots.len());
                assert_eq!(u_cols.len(), symbolic.u_pos.column(step).len());
                for (&c2, &slot) in u_cols.iter().zip(u_slots) {
                    assert_eq!(symbolic.filled.find(r, c2), Some(slot));
                }
            }
        }
    }

    #[test]
    fn empty_pattern_is_handled() {
        let pattern = Pattern::empty(0, 0);
        let symbolic = SymbolicLu::analyze(&pattern).unwrap();
        assert_eq!(symbolic.n(), 0);
        let lu = symbolic
            .factor(&SparseMatrix::<f64>::zeroed(pattern))
            .unwrap();
        assert_eq!(lu.n(), 0);
    }

    #[test]
    fn mna_analysis_eliminates_branch_laws_before_nodes() {
        // One node voltage (column 0), one branch current (column 1); the
        // tableau is [[0, 1], [1, -R]] with `R = 1`. The branch law must be
        // eliminated first, and the node voltage pivots on the KCL row, whose
        // diagonal appears as fill.
        let pattern = Pattern::from_pairs(2, 2, vec![(0, 1), (1, 0), (1, 1)]);
        let columns = std::iter::once(1..2).collect();
        let blocks = vec![LocalBlock {
            rows: 1..2,
            columns,
        }];
        let symbolic = SymbolicLu::analyze_mna(&pattern, 1, &blocks).expect("mna analysis");
        assert_eq!(symbolic.column_order(), &[1, 0]);
        assert_eq!(symbolic.pivot_row(0), 1);
        assert_eq!(symbolic.pivot_row(1), 0);

        let mut a = SparseMatrix::<f64>::zeroed(pattern);
        a.set(0, 1, 1.0);
        a.set(1, 0, 1.0);
        a.set(1, 1, -1.0);
        let mut lu = symbolic.factor(&a).expect("factors");
        // K [v, i]^T = [1, 0.5]^T gives i = 1, v = 1.5.
        let mut b = vec![1.0, 0.5];
        lu.solve(&mut b);
        assert_close(&b, &[1.5, 1.0]);
    }

    #[test]
    fn mna_analysis_handles_a_branch_without_a_local_pivot() {
        // Ideal voltage source: KCL row 0 has the current, the source row 1 has
        // the voltage, so the pairing falls back to the phase-2 graph.
        let pattern = Pattern::from_pairs(2, 2, vec![(0, 1), (1, 0)]);
        let columns = std::iter::once(1..2).collect();
        let blocks = vec![LocalBlock {
            rows: 1..2,
            columns,
        }];
        let symbolic = SymbolicLu::analyze_mna(&pattern, 1, &blocks).expect("mna analysis");
        assert_eq!(symbolic.column_order(), &[0, 1]);

        let mut a = SparseMatrix::<f64>::zeroed(pattern);
        a.set(0, 1, 1.0);
        a.set(1, 0, 1.0);
        let mut lu = symbolic.factor(&a).expect("factors");
        // [[0, 1], [1, 0]] [v, i]^T = [1, 0.5]^T -> v = 0.5, i = 1.
        let mut b = vec![1.0, 0.5];
        lu.solve(&mut b);
        assert_close(&b, &[0.5, 1.0]);
    }
}

#[cfg(test)]
mod complex_tests {
    use super::{Pattern, SparseMatrix, SymbolicLu};
    use crate::field::Complex64;

    #[test]
    fn solves_complex_system() {
        // A small complex system with structural zeros on the diagonal.
        let entries: [(u32, u32, Complex64); 9] = [
            (0, 1, Complex64::new(1.0, 1.0)),
            (0, 2, Complex64::new(2.0, -1.0)),
            (1, 0, Complex64::new(3.0, 0.5)),
            (1, 2, Complex64::new(-1.0, 2.0)),
            (2, 0, Complex64::new(0.0, -2.0)),
            (2, 1, Complex64::new(1.0, 0.0)),
            (2, 2, Complex64::new(4.0, 1.0)),
            (0, 0, Complex64::new(2.0, 0.0)),
            (1, 1, Complex64::new(3.0, -1.0)),
        ];
        let pairs: Vec<(u32, u32)> = entries.iter().map(|&(r, c, _)| (r, c)).collect();
        let pattern = Pattern::from_pairs(3, 3, pairs);
        let mut a = SparseMatrix::<Complex64>::zeroed(pattern.clone());
        for &(r, c, v) in &entries {
            assert!(a.add(r, c, v));
        }
        let symbolic = SymbolicLu::analyze(&pattern).unwrap();
        let mut lu = symbolic.factor(&a).unwrap();
        let mut b = [
            Complex64::new(1.0, 0.0),
            Complex64::new(0.0, 1.0),
            Complex64::new(2.0, 2.0),
        ];
        lu.solve(&mut b);

        // Residual check: K x must reproduce the right-hand side.
        let b0 = [
            Complex64::new(1.0, 0.0),
            Complex64::new(0.0, 1.0),
            Complex64::new(2.0, 2.0),
        ];
        let mut residual = [Complex64::ZERO; 3];
        a.mul_vec(&b, &mut residual);
        for i in 0..3 {
            let dr = residual[i].re - b0[i].re;
            let di = residual[i].im - b0[i].im;
            assert!(
                dr.abs() < 1e-9 && di.abs() < 1e-9,
                "residual {i}: {residual:?}"
            );
        }
    }
}
