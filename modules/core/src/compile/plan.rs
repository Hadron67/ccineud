//! Assembly-plan resolution: from element-local variable references to block
//! rows/columns, plus the `K`/`C` non-zero patterns and the symbolic
//! factorisation shared by both channels.
//!
//! Each element plan is written in local coordinates (`row` plus a
//! [`VarRef`]). Resolution maps those references to the block that owns the
//! element: a terminal voltage becomes the block's node-voltage column, a group
//! current becomes the column allocated by the group-current table, an extra
//! unknown becomes its element-local slot, and `Constant` becomes a right-hand
//! side bias. A term on a reference-node voltage contributes zero and is
//! dropped; it must not create a structural non-zero.
//!
//! The resolver produces one [`CompiledElementPlan`] per element and channel
//! (the raw plan plus the resolved positions and the indices of its `Data`/
//! `Interface` columns) and one [`Pattern`] for `K` and `C` per cluster. The
//! `K` pattern is shared by both channels; numeric values are stamped into the
//! pattern's slots later by the solve layer.
//!
//! After the patterns exist, the `K` pattern, the node-voltage count and the
//! element-local blocks are the complete input of the symbolic factorisation
//! ([`SymbolicLu::analyze_mna`]). Those three inputs are kept as a
//! `SymbolicKey` so a rebuild can tell whether a cluster's factorisation can
//! be taken over unchanged; global block starts are deliberately not part of
//! the key.
//!
//! All ordering here is by handle, cluster and declaration order. Nothing
//! depends on hash iteration or allocation addresses.

use crate::linalg::{LocalBlock, Pattern, SymbolicLu};
use crate::model::spec::{Origin, PlanTerm, VarRef};
use crate::model::{Channel, Element};
use ccineud_util::id::Id;

use super::block::{DataColumn, InterfaceColumn};
use super::topology::elements_by_cluster;
use super::{interface_z_slot, plan_interface_slots, Builder, ElementCompiled, SymbolicKey};

/// Position of one plan term in a local block matrix.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Position {
    /// Slot of the `K`/`C` pattern.
    Slot(u32),
    /// Right-hand-side constant slot (only meaningful for `K` entries).
    Bias(u32),
    /// The term falls on a reference-node voltage; it contributes zero and is
    /// not stamped.
    Dropped,
}

/// A plan resolved into block coordinates.
#[derive(Clone, Debug, Default)]
pub struct CompiledElementPlan {
    /// The raw plan: positions, source columns and edges as the element wrote
    /// them. `fill_coefficients` reads this.
    pub raw: crate::model::ElementPlan,
    /// Number of equation rows.
    pub rows: u32,
    /// `K` positions, aligned with the raw plan's `k_terms`.
    pub k_positions: Vec<Position>,
    /// `C` positions, aligned with the raw plan's `c_terms`.
    pub c_positions: Vec<Position>,
    /// Indices into the block's `data_columns`.
    pub data_columns: Vec<u32>,
    /// Indices into the block's `interface_columns`.
    pub interface_columns: Vec<u32>,
}

/// One resolved local position, before the pattern exists.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum LocalPosition {
    /// A local `(row, column)` pair.
    Slot { row: u32, col: u32 },
    /// A right-hand-side constant.
    Bias,
    /// Reference-node voltage: contributes zero.
    Dropped,
}

/// Local positions of one element plan.
#[derive(Clone, Debug, Default)]
pub(super) struct LocalPlan {
    /// `K` positions.
    pub k: Vec<LocalPosition>,
    /// `C` positions.
    pub c: Vec<LocalPosition>,
    /// Number of right-hand-side constants.
    pub bias_count: u32,
}

impl Builder<'_> {
    /// Resolves every element's plan into local block coordinates and builds
    /// the `K`/`C` patterns and the symbolic factorisation of each cluster.
    pub(super) fn build_patterns(&mut self) {
        let topology = self
            .topology
            .clone()
            .expect("topology is built before patterns");
        let cluster_elements = elements_by_cluster(&self.elements, self.clusters.len());

        for cluster_index in 0..self.clusters.len() {
            let Some(number) = self.numbering[cluster_index].as_ref() else {
                continue;
            };
            let chosen = if self.clusters[cluster_index].blocks[Channel::Dc.index()].is_some() {
                Channel::Dc
            } else if self.clusters[cluster_index].blocks[Channel::Ac.index()].is_some() {
                Channel::Ac
            } else {
                continue;
            };
            let rows = number.rows;
            let x_len = number.x_len;
            let node_count = number.node_voltage_count;
            let mut k_pairs: Vec<(u32, u32)> = number
                .kcl
                .iter()
                .map(|(row, col, _)| (*row, *col))
                .collect();
            let mut c_pairs: Vec<(u32, u32)> = Vec::new();
            let mut local_blocks: Vec<LocalBlock> = Vec::new();

            for element in &cluster_elements[cluster_index] {
                let index = element.index() as usize;
                let raw = match self.raw_plans[index].as_ref() {
                    Some(raw) => raw,
                    None => continue,
                };
                let compiled = match self.elements[index].as_ref() {
                    Some(compiled) => compiled,
                    None => continue,
                };
                // The element-local block used to pick stable pivots: its own
                // equation rows and its own group-current / extra-unknown
                // columns.
                let plan_rows = raw[chosen.index()].rows;
                let group_current_count = compiled
                    .terminal_current_local
                    .iter()
                    .filter(|value| value.is_some())
                    .count() as u32;
                let extra_count = self.specs[index]
                    .as_ref()
                    .map(|spec| spec.extra_unknowns)
                    .unwrap_or(0);
                let mut columns = Vec::new();
                if group_current_count > 0 {
                    let start = compiled.group_current_local_start;
                    columns.push(start..start + group_current_count);
                }
                if extra_count > 0 {
                    let start = compiled.extra_local_start;
                    columns.push(start..start + extra_count);
                }
                if plan_rows > 0 || !columns.is_empty() {
                    local_blocks.push(LocalBlock {
                        rows: compiled.row_local_start..compiled.row_local_start + plan_rows,
                        columns,
                    });
                }
                let mut local = [LocalPlan::default(), LocalPlan::default()];
                for channel in Channel::iter() {
                    let plan = &raw[channel.index()];
                    let mut result = LocalPlan::default();
                    for term in &plan.k_terms {
                        let position = resolve_term(
                            &topology,
                            &self.node_local,
                            compiled,
                            *element,
                            term,
                            rows,
                            x_len,
                        );
                        if matches!(position, LocalPosition::Bias) {
                            result.bias_count += 1;
                        }
                        result.k.push(position);
                    }
                    for term in &plan.c_terms {
                        result.c.push(resolve_term(
                            &topology,
                            &self.node_local,
                            compiled,
                            *element,
                            term,
                            rows,
                            x_len,
                        ));
                    }
                    local[channel.index()] = result;
                }
                for position in &local[chosen.index()].k {
                    if let LocalPosition::Slot { row, col } = position {
                        k_pairs.push((*row, *col));
                    }
                }
                for position in &local[chosen.index()].c {
                    if let LocalPosition::Slot { row, col } = position {
                        c_pairs.push((*row, *col));
                    }
                }
                self.local_plans[index] = Some(local);
            }

            let k_pattern = Pattern::from_pairs(rows, x_len, k_pairs);
            let c_pattern = Pattern::from_pairs(rows, x_len, c_pairs);
            let key = SymbolicKey {
                node_count,
                local_blocks,
            };
            // An unchanged cluster hands its factorisation over; the analysis
            // is a pure function of the pattern and the key, so the inherited
            // factor is bit-identical to a fresh one. The value itself stays in
            // the previous product until the caller accepts this one.
            let symbolic = match self.reusable_partner(&k_pattern, &key) {
                Some(previous_cluster) => {
                    self.claimed[previous_cluster] = true;
                    self.transfers.push((cluster_index, previous_cluster));
                    None
                }
                None => Some(
                    SymbolicLu::analyze_mna(&k_pattern, node_count, &key.local_blocks)
                        .unwrap_or_else(|_| {
                            panic!(
                                "cluster {cluster_index} has a structurally singular K pattern                                  (elements: {:?}); the structural checks should have rejected it",
                                cluster_elements[cluster_index]
                            )
                        }),
                ),
            };
            self.clusters[cluster_index].k_pattern = Some(k_pattern);
            self.clusters[cluster_index].c_pattern = Some(c_pattern);
            self.clusters[cluster_index].symbolic = symbolic;
            self.clusters[cluster_index].symbolic_key = Some(key);
        }
    }

    /// Previous cluster whose factorisation still applies to the cluster being
    /// built, if any.
    ///
    /// [`SymbolicLu::analyze_mna`] is a pure function of the `K` pattern, the
    /// node-voltage count and the element-local blocks, so equality of those
    /// three makes the previous factorisation exactly the one a fresh analysis
    /// would build; comparing the pattern itself (rather than a hash) keeps the
    /// test exact. Global `x`/row slots never reach the analysis, so a rebuild
    /// that only shifts other clusters still matches. Clusters that are
    /// structurally identical must pair up one to one, because taking a
    /// factorisation over is destructive.
    fn reusable_partner(&self, k_pattern: &Pattern, key: &SymbolicKey) -> Option<usize> {
        let previous = self.previous?;
        previous
            .clusters
            .iter()
            .enumerate()
            .find(|(index, cluster)| {
                !self.claimed[*index]
                    && cluster.symbolic.is_some()
                    && cluster.symbolic_key.as_ref() == Some(key)
                    && cluster.k_pattern.as_ref() == Some(k_pattern)
            })
            .map(|(index, _)| index)
    }

    /// Maps the local positions onto pattern slots and builds the `Data` /
    /// `Interface` column tables of the blocks.
    pub(super) fn resolve_plans(&mut self) {
        let cluster_elements = elements_by_cluster(&self.elements, self.clusters.len());

        for cluster_index in 0..self.clusters.len() {
            let k_pattern = match self.clusters[cluster_index].k_pattern.clone() {
                Some(pattern) => pattern,
                None => continue,
            };
            let c_pattern = self.clusters[cluster_index]
                .c_pattern
                .clone()
                .unwrap_or_else(|| Pattern::empty(0, 0));

            for channel in Channel::iter() {
                let Some(block_index) = self.clusters[cluster_index].blocks[channel.index()] else {
                    continue;
                };
                let mut bias_cursor = 0u32;

                for element in &cluster_elements[cluster_index] {
                    let index = element.index() as usize;
                    let Some(raw) = self.raw_plans[index].as_ref() else {
                        continue;
                    };
                    let plan = raw[channel.index()].clone();
                    let local = match self.local_plans[index]
                        .as_ref()
                        .map(|local| local[channel.index()].clone())
                    {
                        Some(local) => local,
                        None => continue,
                    };
                    let z_range = self.elements[index]
                        .as_ref()
                        .map(|compiled| compiled.slots.z.clone())
                        .unwrap_or(0..0);
                    let dc_plan = &raw[Channel::Dc.index()];
                    let dc_interface_slots = plan_interface_slots(dc_plan);
                    let z_slots =
                        interface_z_slot(&plan, channel, dc_interface_slots, z_range.start);

                    let mut compiled_plan = CompiledElementPlan {
                        raw: plan.clone(),
                        rows: plan.rows,
                        k_positions: Vec::with_capacity(local.k.len()),
                        c_positions: Vec::with_capacity(local.c.len()),
                        data_columns: Vec::new(),
                        interface_columns: Vec::new(),
                    };
                    for position in &local.k {
                        let mapped = match *position {
                            LocalPosition::Slot { row, col } => match k_pattern.find(row, col) {
                                Some(slot) => Position::Slot(slot),
                                None => Position::Dropped,
                            },
                            LocalPosition::Bias => {
                                let slot = bias_cursor;
                                bias_cursor += 1;
                                Position::Bias(slot)
                            }
                            LocalPosition::Dropped => Position::Dropped,
                        };
                        compiled_plan.k_positions.push(mapped);
                    }
                    for position in &local.c {
                        let mapped = match *position {
                            LocalPosition::Slot { row, col } => match c_pattern.find(row, col) {
                                Some(slot) => Position::Slot(slot),
                                None => Position::Dropped,
                            },
                            LocalPosition::Bias | LocalPosition::Dropped => Position::Dropped,
                        };
                        compiled_plan.c_positions.push(mapped);
                    }

                    let mut z_index = 0usize;
                    for (rhs_slot, rhs) in plan.rhs.iter().enumerate() {
                        let row = self.elements[index]
                            .as_ref()
                            .map(|compiled| compiled.row_local_start)
                            .unwrap_or(0)
                            + rhs.row;
                        match rhs.origin {
                            Origin::Data => {
                                let column = DataColumn {
                                    element: *element,
                                    channel,
                                    rhs_slot: rhs_slot as u32,
                                    row,
                                };
                                let block = &mut self.blocks[block_index as usize];
                                let position = block.data_columns.len() as u32;
                                block.data_columns.push(column);
                                compiled_plan.data_columns.push(position);
                            }
                            Origin::Interface => {
                                let z_slot = z_slots.get(z_index).copied().unwrap_or(0);
                                z_index += 1;
                                let column = InterfaceColumn {
                                    element: *element,
                                    channel,
                                    rhs_slot: rhs_slot as u32,
                                    row,
                                    coeff: rhs.coeff,
                                    complex: rhs.complex,
                                    z_slot,
                                };
                                let block = &mut self.blocks[block_index as usize];
                                let position = block.interface_columns.len() as u32;
                                block.interface_columns.push(column);
                                compiled_plan.interface_columns.push(position);
                            }
                        }
                    }

                    if let Some(compiled) = self.elements[index].as_mut() {
                        compiled.plans[channel.index()] = Some(compiled_plan);
                    }
                }

                self.blocks[block_index as usize].bias_count = bias_cursor;
            }
        }
    }
}

/// Resolves one plan term to a local block position.
fn resolve_term(
    topology: &super::topology::Topology,
    node_local: &[Option<u32>],
    compiled: &ElementCompiled,
    element: Id<Element>,
    term: &PlanTerm,
    rows: u32,
    x_len: u32,
) -> LocalPosition {
    let row = compiled.row_local_start + term.row;
    // `check_plans` rejects every out-of-range row/term before plans are
    // resolved; only a reference-node coefficient may be dropped.
    debug_assert!(row < rows, "an out-of-range plan row reached resolution");
    if row >= rows {
        return LocalPosition::Dropped;
    }
    let col = match term.var {
        VarRef::TerminalVoltage(terminal) => {
            let Some(node) = topology.node_of_terminal(element, terminal) else {
                return LocalPosition::Dropped;
            };
            debug_assert_eq!(
                compiled.cluster,
                Some(topology.nodes[node as usize].cluster),
                "a plan term left the element's cluster"
            );
            match node_local[node as usize] {
                Some(local) => local,
                // Reference node: the coefficient multiplies zero.
                None => return LocalPosition::Dropped,
            }
        }
        VarRef::GroupCurrent(terminal) => {
            let local = compiled
                .terminal_current_local
                .get(terminal as usize)
                .copied()
                .flatten();
            match local {
                Some(local) => compiled.group_current_local_start + local,
                None => return LocalPosition::Dropped,
            }
        }
        VarRef::Extra(index) => compiled.extra_local_start + index,
        VarRef::Constant => return LocalPosition::Bias,
    };
    debug_assert!(
        col < x_len,
        "an out-of-range plan column reached resolution"
    );
    if col >= x_len {
        return LocalPosition::Dropped;
    }
    LocalPosition::Slot { row, col }
}
