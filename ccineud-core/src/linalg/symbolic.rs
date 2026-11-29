//! Symbolic LU: structural pivots, elimination order and fill pattern.
//!
//! Static pivoting. A perfect matching of columns to rows gives every column a
//! structurally non-zero pivot row, so the elimination needs no row
//! interchange and the fill pattern is a function of the non-zero pattern
//! alone. That is what lets the two channels share one symbolic factorisation
//! and lets numeric re-factorisation reuse it when `R`, `L`, `C`, `dt` or
//! `omega` change.
//!
//! The ordering is a deterministic greedy minimum degree on the symmetrised
//! structure. The fill pattern is then computed by exact symbolic elimination
//! over sorted row sets. Both steps are compile-time work, not part of the
//! simulation hot path.

use crate::field::Scalar;
use crate::linalg::numeric::{FactorError, SparseLu};
use crate::linalg::sparse::{Pattern, SparseMatrix};

/// Symbolic analysis failure.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SymbolicError {
    /// The matrix is not square.
    NotSquare,
    /// No perfect matching exists: the pattern is structurally singular.
    StructurallySingular,
}

/// Symbolic LU of one pattern.
#[derive(Clone, Debug)]
pub struct SymbolicLu {
    n: u32,
    col_order: Vec<u32>,
    pivot_row: Vec<u32>,
    filled: Pattern,
    pivot_slot: Vec<u32>,
    l_rows: Vec<Vec<u32>>,
    l_slots: Vec<Vec<u32>>,
    l_pos: Vec<Vec<u32>>,
    u_cols: Vec<Vec<u32>>,
    u_slots: Vec<Vec<u32>>,
    u_pos: Vec<Vec<u32>>,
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

    /// Pivot row of the elimination step `k`.
    #[inline]
    pub fn pivot_row(&self, k: u32) -> u32 {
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

    /// Analyses the pattern with an explicit column -> pivot row matching.
    pub fn analyze_with_matching(
        pattern: &Pattern,
        pivot_of_col: Vec<u32>,
    ) -> Result<SymbolicLu, SymbolicError> {
        if pattern.rows() != pattern.cols() {
            return Err(SymbolicError::NotSquare);
        }
        let n = pattern.rows() as usize;
        if n == 0 {
            return Ok(SymbolicLu {
                n: 0,
                col_order: Vec::new(),
                pivot_row: Vec::new(),
                filled: Pattern::empty(0, 0),
                pivot_slot: Vec::new(),
                l_rows: Vec::new(),
                l_slots: Vec::new(),
                l_pos: Vec::new(),
                u_cols: Vec::new(),
                u_slots: Vec::new(),
                u_pos: Vec::new(),
            });
        }

        // Row structure of the original matrix (ascending column indices).
        let mut row: Vec<Vec<u32>> = vec![Vec::new(); n];
        for c in 0..n {
            for &r in pattern.column_rows(c as u32) {
                row[r as usize].push(c as u32);
            }
        }

        // Minimum-degree ordering on the symmetrised structure. This is only a
        // heuristic; the fill pattern below is exact.
        let mut edges: Vec<(u32, u32)> = Vec::new();
        for cols in &row {
            for i in 0..cols.len() {
                for j in (i + 1)..cols.len() {
                    edges.push((cols[i], cols[j]));
                }
            }
        }
        for c in 0..n {
            let rows = pattern.column_rows(c as u32);
            for i in 0..rows.len() {
                for j in (i + 1)..rows.len() {
                    edges.push((rows[i], rows[j]));
                }
            }
        }
        let col_order = nested_dissection_order(n, edges);

        let mut col_pos = vec![0u32; n];
        for (k, &c) in col_order.iter().enumerate() {
            col_pos[c as usize] = k as u32;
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
        let mut l_rows: Vec<Vec<u32>> = Vec::with_capacity(n);
        let mut u_cols: Vec<Vec<u32>> = Vec::with_capacity(n);

        for k in 0..n {
            let c = col_order[k];
            let r = pivot_of_col[c as usize];
            pivot_row[k] = r;
            row_pos[r as usize] = k as u32;

            let pivot_cols_other: Vec<u32> = {
                let mut cols = row[r as usize].clone();
                debug_assert!(
                    cols.binary_search(&c).is_ok(),
                    "matched pivot entry must be structurally present"
                );
                let _ = remove_sorted(&mut cols, c);
                cols
            };

            let rows_c = core::mem::take(&mut col[c as usize]);
            let mut l_rows_k: Vec<u32> = Vec::new();

            for &r2 in &rows_c {
                if r2 == r {
                    continue;
                }
                l_rows_k.push(r2);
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
            row[r as usize].clear();

            l_rows.push(l_rows_k);
            u_cols.push(pivot_cols_other);
        }

        let filled = Pattern::from_pairs(n as u32, n as u32, pairs);

        let mut pivot_slot = vec![0u32; n];
        let mut l_slots: Vec<Vec<u32>> = Vec::with_capacity(n);
        let mut l_pos: Vec<Vec<u32>> = Vec::with_capacity(n);
        let mut u_slots: Vec<Vec<u32>> = Vec::with_capacity(n);
        let mut u_pos: Vec<Vec<u32>> = Vec::with_capacity(n);

        for k in 0..n {
            let c = col_order[k];
            let r = pivot_row[k];
            pivot_slot[k] = filled
                .find(r, c)
                .expect("pivot entry must be in the filled pattern");
            let mut lk = Vec::with_capacity(l_rows[k].len());
            let mut lpk = Vec::with_capacity(l_rows[k].len());
            for &r2 in &l_rows[k] {
                lk.push(
                    filled
                        .find(r2, c)
                        .expect("L entry must be in the filled pattern"),
                );
                lpk.push(row_pos[r2 as usize]);
            }
            let mut uk = Vec::with_capacity(u_cols[k].len());
            let mut upk = Vec::with_capacity(u_cols[k].len());
            for &c2 in &u_cols[k] {
                uk.push(
                    filled
                        .find(r, c2)
                        .expect("U entry must be in the filled pattern"),
                );
                upk.push(col_pos[c2 as usize]);
            }
            l_slots.push(lk);
            l_pos.push(lpk);
            u_slots.push(uk);
            u_pos.push(upk);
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
            let l_rows_k = &self.l_rows[k];
            for i in 0..l_rows_k.len() {
                let slot = self.l_slots[k][i] as usize;
                let l = values[slot] / pivot;
                values[slot] = l;
                if l.is_zero() {
                    continue;
                }
                let r2 = l_rows_k[i];
                let u_slots_k = &self.u_slots[k];
                for j in 0..u_slots_k.len() {
                    let u_slot = u_slots_k[j] as usize;
                    let c2 = self.u_cols[k][j];
                    let target = self
                        .filled
                        .find(r2, c2)
                        .expect("update target must be in the fill pattern");
                    values[target as usize] = values[target as usize] - l * values[u_slot];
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
    use super::*;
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
    fn empty_pattern_is_handled() {
        let pattern = Pattern::empty(0, 0);
        let symbolic = SymbolicLu::analyze(&pattern).unwrap();
        assert_eq!(symbolic.n(), 0);
        let lu = symbolic
            .factor(&SparseMatrix::<f64>::zeroed(pattern))
            .unwrap();
        assert_eq!(lu.n(), 0);
    }
}

#[cfg(test)]
mod complex_tests {
    use super::*;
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
