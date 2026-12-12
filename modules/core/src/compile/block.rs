//! Blocks: the (coupled cluster, channel) pair, the skip criterion and the
//! numbering of unknowns and equations.
//!
//! One block owns the unknowns of the cluster's islands on one channel:
//!
//! * node voltages (one per non-reference node),
//! * group currents (one per non-return terminal of each connection group),
//! * extra unknowns (declared by the elements),
//!
//! and the rows: one KCL row per node voltage, then the element equation rows.
//! KCL stamping is generated here from the group-current table, never declared
//! by an element.
//!
//! # Numbering
//!
//! The three segments are numbered in the order above, and the element rows
//! follow them. Node voltages are taken island by island in cluster order, and
//! nodes in ascending compiled order; group currents are taken element by
//! element in ascending `Id<Element>` order, then by ascending `connection_id`,
//! then by declaration order inside the group. The last terminal of a group is
//! the return terminal and gets no column. Extra unknowns follow the group
//! currents. Both channels have the same numbering, so group currents are shared
//! by the two channel blocks of a cluster.
//!
//! Because group currents are ordered by `connection_id`, a dynamic element
//! whose group ids are not in terminal order will see its `GroupCurrent`
//! variables reordered relative to its terminals. Built-in variants assign
//! group ids monotonically, so their order is the terminal order. The
//! `Layout` and measurement resolution use the group-current table, never the
//! assumption that the index equals the terminal index.
//!
//! # KCL
//!
//! A group current contributes `+1` to the KCL row of the node of its terminal
//! and `-1` to the row of the return node (a return node that is also a
//! reference node has no row). The group's current sum is therefore zero by
//! construction; no extra equation is needed. The [`GroupCurrent`] table is
//! populated here and stored on the block; `Layout` and measurement resolution
//! use the per-element slot data derived in the same numbering pass, so they do
//! not need a second description of the relation.
//!
//! # Skip criterion
//!
//! A block is skipped when none of its plans has a source column, no
//! measurement references it and the initial-value plan does not mark that
//! channel as possibly non-zero. The decision reads the netlist, the
//! declarations, the plans and the channel flags only — never a run-time value —
//! so `Compiled` stays a function of `(netlist, config)` and `reset` does not
//! need to recompile. The skipped block has no unknowns, rows or factorisation;
//! `Layout` leaves its slots `None` and the numeric product skips it.

use std::collections::BTreeMap;

use crate::model::{Channel, Element};
use ccineud_util::id::Id;

use super::topology::elements_by_cluster;
use super::{Builder, ClusterNumbering};

/// One group current: it flows in `terminal` and returns through
/// `return_terminal`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct GroupCurrent {
    /// Owning element.
    pub element: Id<Element>,
    /// Terminal carrying the current unknown.
    pub terminal: u32,
    /// Return terminal of the same connection group (no unknown).
    pub return_terminal: u32,
}

/// One KCL coefficient of the block's `K` matrix (local row / column).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct KclStamp {
    /// Local row (the node's KCL row).
    pub row: u32,
    /// Local column (the group current).
    pub col: u32,
    /// `+1` at the terminal node, `-1` at the return node.
    pub sign: f64,
}

/// One `Data` source column of the block.
#[derive(Copy, Clone, Debug)]
pub struct DataColumn {
    /// Owning element.
    pub element: Id<Element>,
    /// Channel (always the block's channel).
    pub channel: Channel,
    /// Index into the element plan's `rhs` list; the value is
    /// `Coefficients::e[rhs_slot]`.
    pub rhs_slot: u32,
    /// Local equation row.
    pub row: u32,
}

/// One `Interface` source column of the block.
#[derive(Copy, Clone, Debug)]
pub struct InterfaceColumn {
    /// Owning element.
    pub element: Id<Element>,
    /// Channel (always the block's channel).
    pub channel: Channel,
    /// Index into the element plan's `rhs` list.
    pub rhs_slot: u32,
    /// Local equation row.
    pub row: u32,
    /// Structural coefficient of the column.
    pub coeff: f64,
    /// Complex source slot (two real `z` slots).
    pub complex: bool,
    /// First global real `z` slot.
    pub z_slot: u32,
}

/// A `(cluster, channel)` block.
#[derive(Clone, Debug)]
pub struct Block {
    /// Channel.
    pub channel: Channel,
    /// Cluster index.
    pub cluster: u32,
    /// Number of rows.
    pub rows: u32,
    /// Global row of the first row.
    pub row_start: u32,
    /// Number of unknowns.
    pub x_len: u32,
    /// Global `x` index of the first unknown.
    pub x_start: u32,
    /// Global `x` index of the first node voltage.
    pub node_voltage_start: u32,
    /// Number of node-voltage unknowns.
    pub node_voltage_count: u32,
    /// Global `x` index of the first group current.
    pub group_current_start: u32,
    /// Number of group currents.
    pub group_current_count: u32,
    /// Global `x` index of the first extra unknown.
    pub extra_start: u32,
    /// Number of extra unknowns.
    pub extra_count: u32,
    /// Number of right-hand-side constants (bias slots).
    pub bias_count: u32,
    /// `Data` source columns.
    pub data_columns: Vec<DataColumn>,
    /// `Interface` source columns.
    pub interface_columns: Vec<InterfaceColumn>,
    /// Indices into `Compiled::measures`.
    pub measurements: Vec<u32>,
    /// KCL stamping (shared by both channels of the cluster).
    pub kcl_stamps: Vec<KclStamp>,
    /// Group currents of the block.
    pub group_currents: Vec<GroupCurrent>,
}

impl Builder<'_> {
    /// Decides which `(cluster, channel)` blocks are structurally zero.
    ///
    /// A block is skipped when none of its plans has a source column, no
    /// measurement references it, and the initial-value plan does not declare
    /// that the channel may carry a non-zero initial value.
    pub(super) fn decide_skips(&mut self) {
        let cluster_elements = elements_by_cluster(&self.elements, self.clusters.len());
        for cluster in 0..self.clusters.len() {
            for channel in Channel::iter() {
                let mut skip = !self.init_channels[channel.index()];
                if skip {
                    for element in &cluster_elements[cluster] {
                        if let Some(plans) = self.raw_plans[element.index() as usize].as_ref() {
                            if plans[channel.index()].has_source_columns() {
                                skip = false;
                                break;
                            }
                        }
                    }
                }
                if skip {
                    for measure in &self.measures_pending {
                        if measure.channel != channel {
                            continue;
                        }
                        let cluster_of_element = self.elements[measure.element.index() as usize]
                            .as_ref()
                            .and_then(|element| element.cluster);
                        if cluster_of_element == Some(cluster as u32) {
                            skip = false;
                            break;
                        }
                    }
                }
                self.skip[cluster][channel.index()] = skip;
            }
        }
    }

    /// Numbers the unknowns and rows of every cluster, then assigns the global
    /// starts of the blocks that exist.
    pub(super) fn number_clusters(&mut self) {
        let topology = self
            .topology
            .clone()
            .expect("topology is built before numbering");
        let cluster_elements = elements_by_cluster(&self.elements, self.clusters.len());
        let mut numbering: Vec<Option<ClusterNumbering>> = vec![None; self.clusters.len()];

        for (cluster_index, cluster) in self.clusters.iter().enumerate() {
            let mut number = ClusterNumbering::default();

            // Node voltages: islands in cluster order, nodes ascending without
            // the reference node.
            for &island in &cluster.islands {
                let info = &topology.islands[island as usize];
                for &node in &info.nodes {
                    if node == info.reference {
                        continue;
                    }
                    self.node_local[node as usize] = Some(number.node_voltage_count);
                    number.nodes.push(node);
                    number.node_voltage_count += 1;
                }
            }

            let mut row_cursor = number.node_voltage_count;
            let mut extra_cursor = 0u32;
            let node_count = number.node_voltage_count;

            for element in &cluster_elements[cluster_index] {
                let index = element.index() as usize;
                let Some(spec) = self.specs[index].as_ref() else {
                    continue;
                };
                let element_terminal_count = self
                    .netlist
                    .elements
                    .get(index as u32)
                    .map(|value| value.terminals.len())
                    .unwrap_or(0);
                let spec_terminal_count = spec.terminals.len().min(element_terminal_count);
                let spec_extra = spec.extra_unknowns;
                let Some(compiled) = self.elements[index].as_mut() else {
                    continue;
                };
                compiled.group_current_local_start = number.group_current_count;
                compiled.extra_local_start = extra_cursor;
                compiled.row_local_start = row_cursor;
                compiled.terminal_current_local = vec![None; spec_terminal_count];

                // Connection groups, ordered by connection id; terminals of a
                // group keep declaration order, the last one is the return.
                let mut groups: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
                for terminal in 0..spec_terminal_count as u32 {
                    let group = spec.terminals[terminal as usize].connection_id;
                    groups.entry(group).or_default().push(terminal);
                }
                for (_, terminals) in groups {
                    let return_terminal = *terminals.last().expect("non-empty group");
                    for &terminal in &terminals[..terminals.len() - 1] {
                        let local = number.group_current_count;
                        compiled.terminal_current_local[terminal as usize] =
                            Some(local - compiled.group_current_local_start);
                        let node = topology.terminal_node[index][terminal as usize];
                        let return_node = topology.terminal_node[index][return_terminal as usize];
                        debug_assert_eq!(
                            topology.nodes[node as usize].cluster, cluster_index as u32,
                            "a group current cannot leave its element's cluster"
                        );
                        debug_assert_eq!(
                            topology.nodes[return_node as usize].cluster, cluster_index as u32,
                            "a group current cannot leave its element's cluster"
                        );
                        if let Some(row) = self.node_local[node as usize] {
                            number.kcl.push((row, node_count + local, 1.0));
                        }
                        if let Some(row) = self.node_local[return_node as usize] {
                            number.kcl.push((row, node_count + local, -1.0));
                        }
                        number.group_currents.push((
                            Id::<Element>::new(index as u32),
                            terminal,
                            return_terminal,
                        ));
                        number.group_current_count += 1;
                    }
                }

                extra_cursor += spec_extra;
                let rows = self.raw_plans[index]
                    .as_ref()
                    .map(|plans| {
                        plans[Channel::Dc.index()]
                            .rows
                            .max(plans[Channel::Ac.index()].rows)
                    })
                    .unwrap_or(0);
                row_cursor += rows;
            }

            // Element offsets were collected segment-relative; make them
            // block-local so that plan resolution and slot assignment share one
            // convention.
            for element in &cluster_elements[cluster_index] {
                if let Some(compiled) = self.elements[element.index() as usize].as_mut() {
                    compiled.group_current_local_start += node_count;
                    compiled.extra_local_start += node_count + number.group_current_count;
                }
            }

            number.extra_count = extra_cursor;
            number.rows = row_cursor;
            number.x_len = number.node_voltage_count + number.group_current_count + extra_cursor;
            numbering[cluster_index] = Some(number);
        }

        self.numbering = numbering;
        self.assign_global_starts();
    }

    /// Assigns block/`x`/row starts to the blocks that exist and records the
    /// per-channel slot ranges of nodes and elements.
    fn assign_global_starts(&mut self) {
        let cluster_elements = elements_by_cluster(&self.elements, self.clusters.len());
        for cluster_index in 0..self.clusters.len() {
            let Some(number) = self.numbering[cluster_index].clone() else {
                continue;
            };
            for channel in Channel::iter() {
                if self.skip[cluster_index][channel.index()] {
                    continue;
                }
                let block_index = self.blocks.len() as u32;
                let x_start = self.x_len[channel.index()];
                let row_start = self.row_len[channel.index()];
                let block = Block {
                    channel,
                    cluster: cluster_index as u32,
                    rows: number.rows,
                    row_start,
                    x_len: number.x_len,
                    x_start,
                    node_voltage_start: x_start,
                    node_voltage_count: number.node_voltage_count,
                    group_current_start: x_start + number.node_voltage_count,
                    group_current_count: number.group_current_count,
                    extra_start: x_start + number.node_voltage_count + number.group_current_count,
                    extra_count: number.extra_count,
                    bias_count: 0,
                    data_columns: Vec::new(),
                    interface_columns: Vec::new(),
                    measurements: Vec::new(),
                    kcl_stamps: number
                        .kcl
                        .iter()
                        .map(|(row, col, sign)| KclStamp {
                            row: *row,
                            col: *col,
                            sign: *sign,
                        })
                        .collect(),
                    group_currents: number
                        .group_currents
                        .iter()
                        .map(|(element, terminal, return_terminal)| GroupCurrent {
                            element: *element,
                            terminal: *terminal,
                            return_terminal: *return_terminal,
                        })
                        .collect(),
                };
                self.blocks.push(block);
                self.clusters[cluster_index].blocks[channel.index()] = Some(block_index);
                self.x_len[channel.index()] += number.x_len;
                self.row_len[channel.index()] += number.rows;

                for &node in &number.nodes {
                    let local = self.node_local[node as usize].expect("numbered node");
                    self.node_voltage_index[node as usize][channel.index()] = Some(x_start + local);
                }

                for element in &cluster_elements[cluster_index] {
                    let index = element.index() as usize;
                    let Some(compiled) = self.elements[index].as_mut() else {
                        continue;
                    };
                    let group_current_count = compiled
                        .terminal_current_local
                        .iter()
                        .filter(|value| value.is_some())
                        .count() as u32;
                    let extra_count = self.specs[index]
                        .as_ref()
                        .map(|spec| spec.extra_unknowns)
                        .unwrap_or(0);
                    let plan_rows = self.raw_plans[index]
                        .as_ref()
                        .map(|plans| plans[channel.index()].rows)
                        .unwrap_or(0);
                    let group_current_start = x_start + compiled.group_current_local_start;
                    let extra_start = x_start + compiled.extra_local_start;
                    compiled.slots.per_channel[channel.index()] =
                        Some(super::ElementChannelSlots {
                            block: block_index,
                            group_current: group_current_start
                                ..group_current_start + group_current_count,
                            extra: extra_start..extra_start + extra_count,
                            rows: row_start + compiled.row_local_start
                                ..row_start + compiled.row_local_start + plan_rows,
                        });
                }
            }
        }
    }
}
