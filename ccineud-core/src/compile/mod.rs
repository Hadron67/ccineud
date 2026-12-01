//! Compilation layer: islands, reference nodes, clusters, blocks, numbering,
//! assembly plans and the structural checks.
//!
//! `compile` turns a netlist into a [`Compiled`] product. Everything in it is a
//! function of the netlist and the initial-plan channel flags, never of the
//! run-time state, so a rebuild is deterministic and `H_y`/`K` can be reused
//! until a structural edit invalidates them.

pub mod block;
pub mod check;
pub mod plan;
pub mod topology;

pub use block::{Block, DataColumn, GroupCurrent, InterfaceColumn, KclStamp};
pub use plan::{CompiledElementPlan, Position};
pub use topology::{CompiledNode, Island, Topology};

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use crate::diag::{has_error, Diagnostics};
use crate::ids::ElementId;
use crate::linalg::{LocalBlock, Pattern, SymbolicLu};
use crate::model::spec::{
    ColumnSpec, ElementPlan, FreqReport, InterfaceUnknown, MeasureTarget, Origin,
};
use crate::model::{Channel, ElementOp, ElementSpec, Netlist, PlanCtx};

use plan::LocalPlan;

/// One cluster: islands merged by the elements that own them, with the shared
/// symbolic factorisation.
///
/// Islands are joined when they carry terminals of the same element, so an
/// element's equations, group currents and extra unknowns all live in one
/// block. Islands that only interact through interface equations (the AC and DC
/// sides of a converter) stay separate islands with their own reference nodes,
/// but they share a cluster.
#[derive(Debug)]
pub struct Cluster {
    /// Islands of this cluster, ascending.
    pub islands: Vec<u32>,
    /// Block index per channel; `None` when the block is skipped.
    pub blocks: [Option<u32>; 2],
    /// `K` non-zero pattern, shared by both channels.
    pub k_pattern: Option<Pattern>,
    /// `C` non-zero pattern, shared by both channels.
    pub c_pattern: Option<Pattern>,
    /// Symbolic LU of the `K` pattern, shared by both channels.
    ///
    /// A structural rebuild moves this value out of the previous product when
    /// the cluster did not change; it is owned, never shared.
    pub symbolic: Option<SymbolicLu>,
    /// Inputs of the symbolic analysis besides the `K` pattern itself, kept so
    /// that a rebuild can tell whether this cluster's factorisation still
    /// applies; see [`PendingCompiled`].
    pub(crate) symbolic_key: Option<SymbolicKey>,
}

/// Everything the symbolic analysis reads besides the `K` pattern.
///
/// [`SymbolicLu::analyze_mna`] is a pure function of the pattern, the number of
/// node-voltage columns and the element-local blocks ([`LocalBlock`]), so two
/// clusters with equal keys and equal patterns have bit-identical
/// factorisations. The global block slots are not part of it: their numbering
/// never reaches the analysis.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SymbolicKey {
    /// Number of node-voltage columns (the leading tableau columns/rows).
    node_count: u32,
    /// Element-local equation blocks, in numbering order.
    local_blocks: Vec<LocalBlock>,
}

/// A product whose unchanged clusters have not received their symbolic LU yet.
///
/// Handing a factorisation over is destructive for the previous product (it is
/// moved, not copied or shared), so it may only happen once every fallible step
/// of the caller succeeded — in particular the initial-value-plan validation,
/// which runs *after* compilation. This type makes that order mandatory: the
/// [`Compiled`] can only be obtained through [`PendingCompiled::into_compiled`],
/// which performs the transfer.
#[derive(Debug)]
pub(crate) struct PendingCompiled {
    compiled: Compiled,
    /// `(new cluster, previous cluster)` pairs whose factorisation is still
    /// owned by the previous product.
    transfers: Vec<(usize, usize)>,
}

impl PendingCompiled {
    /// The product being built, without the transferred factorisations.
    ///
    /// Everything that runs before finalisation (the initial-value-plan check
    /// and the state carry-over) only reads numbering, slots and measurements,
    /// never the symbolic LU, so a missing factorisation is not observable
    /// there.
    pub(crate) fn compiled(&self) -> &Compiled {
        &self.compiled
    }

    /// Clusters whose factorisation still lives in the previous product.
    ///
    /// Tests only.
    #[cfg(test)]
    pub(crate) fn transfers(&self) -> &[(usize, usize)] {
        &self.transfers
    }

    /// Stamps the numbering version before the product leaves the builder.
    #[must_use]
    pub(crate) fn with_numbering_version(mut self, version: u32) -> PendingCompiled {
        self.compiled.numbering_version = version;
        self
    }

    /// Moves the pending factorisations out of `previous` and returns the
    /// product.
    ///
    /// `previous` must be the product this compilation matched against. The
    /// transfer runs after the caller accepted the product, so a failed
    /// compilation or a failed plan check never emptied the old one.
    pub(crate) fn into_compiled(mut self, previous: &mut Compiled) -> Compiled {
        let transfers = core::mem::take(&mut self.transfers);
        for (new_cluster, old_cluster) in &transfers {
            let symbolic = previous
                .clusters
                .get_mut(*old_cluster)
                .and_then(|cluster| cluster.symbolic.take())
                .expect("the previous product still owns the transferred symbolic LU");
            self.compiled.clusters[*new_cluster].symbolic = Some(symbolic);
        }
        self.compiled.symbolic_reuses = transfers.len() as u32;
        debug_assert!(
            self.compiled
                .clusters
                .iter()
                .all(|cluster| cluster.blocks == [None, None] || cluster.symbolic.is_some()),
            "every live block needs a symbolic LU after the transfer"
        );
        self.compiled
    }
}

/// Interface slots of one element (`u`, `z`, `y` and its snapshot columns).
#[derive(Clone, Debug)]
pub struct ElementSlots {
    /// Global real interface-unknown slots.
    pub u: Range<u32>,
    /// Global real interface source slots (DC first, then AC).
    pub z: Range<u32>,
    /// Global real measurement slots.
    pub y: Range<u32>,
    /// Global snapshot column slots.
    pub snapshot: Range<u32>,
    /// Per-channel block slots.
    pub per_channel: [Option<ElementChannelSlots>; 2],
}

/// Block slots of one element on one channel.
#[derive(Clone, Debug)]
pub struct ElementChannelSlots {
    /// Block index.
    pub block: u32,
    /// Global `x` range of the element's group currents.
    pub group_current: Range<u32>,
    /// Global `x` range of the element's extra unknowns.
    pub extra: Range<u32>,
    /// Global row range of the element's equations.
    pub rows: Range<u32>,
}

/// Everything compiled about one element.
#[derive(Clone, Debug)]
pub struct ElementCompiled {
    /// Interface and snapshot slots.
    pub slots: ElementSlots,
    /// Cluster the element belongs to; `None` when it declares no terminals.
    pub cluster: Option<u32>,
    /// For every terminal, its local group-current index (or `None` for a
    /// return terminal / a group of size one).
    pub terminal_current_local: Vec<Option<u32>>,
    /// Local start of the element's group currents in the block's segment.
    pub group_current_local_start: u32,
    /// Local start of the element's extra unknowns in the block's segment.
    pub extra_local_start: u32,
    /// Local start of the element's equation rows in the block's row segment.
    pub row_local_start: u32,
    /// Resolved per-channel plan.
    pub plans: [Option<CompiledElementPlan>; 2],
    /// Snapshot column declarations, in declaration order.
    pub columns: Vec<ColumnSpec>,
    /// Real slot offset of each measurement inside the element's `y` range,
    /// in declaration order (used by the frequency reports).
    pub measure_y_offsets: Vec<u32>,
    /// Interface unknown declarations (kind and default rule).
    pub unknowns: Vec<InterfaceUnknown>,
    /// Optional frequency report.
    pub freq: Option<FreqReport>,
}

/// One compiled measurement.
#[derive(Clone, Debug)]
pub struct CompiledMeasure {
    /// Element that declared the measurement.
    pub element: ElementId,
    /// Channel.
    pub channel: Channel,
    /// Block index.
    pub block: u32,
    /// Complex measurement (two `y` rows).
    pub complex: bool,
    /// First global real `y` slot.
    pub y_slot: u32,
    /// Linear combination of local `x` entries.
    pub terms: Vec<MeasureTerm>,
}

/// One term of a measurement.
#[derive(Copy, Clone, Debug)]
pub struct MeasureTerm {
    /// Local `x` index inside the block.
    pub x_local: u32,
    /// Sign of the term.
    pub sign: f64,
}

/// One Newton component of the interface: elements that share at least one
/// block (read through measurements, write through interface source columns).
#[derive(Clone, Debug)]
pub struct InterfaceComponent {
    /// Interface elements of the component, ascending.
    pub elements: Vec<ElementId>,
    /// `u` range of each element, aligned with `elements`.
    pub u_ranges: Vec<Range<u32>>,
    /// Total number of real `u` slots.
    pub u_len: u32,
    /// Local component slot -> global `u` slot.
    pub u_global: Vec<u32>,
}

/// Snapshot layout: handle -> dense SoA index.
///
/// It only changes when `topo_epoch` changes, so the UI can fetch it once per
/// structural change.
#[derive(Clone, Debug, Default)]
pub struct Layout {
    /// Version of the netlist structure this layout belongs to.
    pub topo_epoch: u32,
    /// Per `NodeId` index.
    pub nodes: Vec<Option<NodeLayout>>,
    /// Per `ElementId` index.
    pub elements: Vec<Option<ElementLayout>>,
    /// Length of the snapshot `nodes` segment.
    pub n_nodes: u32,
    /// Length of the snapshot `branches` segment.
    pub n_branches: u32,
    /// Length of the snapshot `columns` segment.
    pub n_columns: u32,
    /// Length of `u`.
    pub n_u: u32,
    /// Length of `z`.
    pub n_z: u32,
    /// Length of `y`.
    pub n_y: u32,
}

/// Snapshot slots of one node.
#[derive(Copy, Clone, Debug)]
pub struct NodeLayout {
    /// Dense index in the snapshot `nodes` segment.
    pub snapshot: u32,
    /// `x` index per channel; `None` for a reference node or a skipped block.
    pub voltage: [Option<u32>; 2],
}

/// Snapshot slots of one element.
#[derive(Clone, Debug, Default)]
pub struct ElementLayout {
    /// Dense index range in the snapshot `branches` segment.
    pub branch: Option<Range<u32>>,
    /// `x` range of the group currents per channel.
    pub group_current: [Option<Range<u32>>; 2],
    /// `x` range of the extra unknowns per channel.
    pub extra: [Option<Range<u32>>; 2],
    /// Interface-unknown range.
    pub u: Option<Range<u32>>,
    /// Interface-source range.
    pub z: Option<Range<u32>>,
    /// Measurement range.
    pub y: Option<Range<u32>>,
    /// Snapshot-column range.
    pub columns: Option<Range<u32>>,
}

/// The compiled product: everything that is a function of netlist + config.
#[derive(Debug)]
pub struct Compiled {
    /// Structural version the product belongs to.
    pub topo_epoch: u32,
    /// Numbering version the product was built for. A `State` may only be
    /// advanced with the `Compiled` product carrying the same version; see
    /// [`crate::run::State::numbering_version`].
    pub numbering_version: u32,
    /// Densified node table, islands and clusters.
    pub topology: Topology,
    /// Clusters in ascending order.
    pub clusters: Vec<Cluster>,
    /// Blocks (cluster, channel) in ascending order.
    pub blocks: Vec<Block>,
    /// Compiled element data, indexed by `ElementId` slot.
    pub elements: Vec<Option<ElementCompiled>>,
    /// Measurements in `y` order.
    pub measures: Vec<CompiledMeasure>,
    /// Snapshot layout.
    pub layout: Layout,
    /// `x` length per channel.
    pub x_len: [u32; 2],
    /// Row length per channel.
    pub row_len: [u32; 2],
    /// Number of real interface source slots.
    pub n_z: u32,
    /// Number of real interface unknown slots.
    pub n_u: u32,
    /// Non-error diagnostics produced while compiling.
    pub warnings: Diagnostics,
    /// Number of skipped blocks.
    pub skipped_blocks: u32,
    /// Interface Newton components.
    pub interface_components: Vec<InterfaceComponent>,
    /// Number of cluster symbolic factorisations taken over from the previous
    /// product during this compilation (diagnostics/tests only).
    pub symbolic_reuses: u32,
}

impl Compiled {
    /// A deterministic empty product: no nodes, elements, blocks or unknowns.
    ///
    /// This is the product of the empty netlist. `World::new` uses it as an
    /// explicit fallback so the constructor has no panic path even if the
    /// empty-netlist pipeline ever regresses.
    pub fn empty(topo_epoch: u32, numbering_version: u32) -> Compiled {
        Compiled {
            topo_epoch,
            numbering_version,
            topology: Topology::default(),
            clusters: Vec::new(),
            blocks: Vec::new(),
            elements: Vec::new(),
            measures: Vec::new(),
            layout: Layout {
                topo_epoch,
                ..Layout::default()
            },
            x_len: [0; 2],
            row_len: [0; 2],
            n_z: 0,
            n_u: 0,
            warnings: Vec::new(),
            skipped_blocks: 0,
            interface_components: Vec::new(),
            symbolic_reuses: 0,
        }
    }

    /// Block of `(cluster, channel)`, if it exists.
    pub fn block(&self, cluster: u32, channel: Channel) -> Option<&Block> {
        self.clusters.get(cluster as usize)?.blocks[channel.index()]
            .and_then(|index| self.blocks.get(index as usize))
    }

    /// Compiled element, if the handle is alive.
    pub fn element(&self, element: ElementId) -> Option<&ElementCompiled> {
        self.elements.get(element.index as usize)?.as_ref()
    }

    /// `x` length of one channel.
    #[inline]
    pub fn x_len(&self, channel: Channel) -> u32 {
        self.x_len[channel.index()]
    }

    /// Row length of one channel.
    #[inline]
    pub fn row_len(&self, channel: Channel) -> u32 {
        self.row_len[channel.index()]
    }

    /// Tags the product with the numbering version of the state it pairs with.
    ///
    /// `compile` is a pure function of the netlist, so it cannot know the
    /// state's version; the `World` stamps the product right after building.
    #[must_use]
    pub fn with_numbering_version(mut self, version: u32) -> Compiled {
        self.numbering_version = version;
        self
    }
}

/// Channel flags of the initial-value plan: whether a channel may carry a
/// non-zero initial value (used by the block-skip criterion).
pub type InitChannels = [bool; Channel::COUNT];

/// A measurement declaration captured while filling specs, before blocks and
/// numbering exist.
#[derive(Clone, Debug)]
pub(crate) struct MeasureMeta {
    pub element: ElementId,
    pub channel: Channel,
    pub target: MeasureTarget,
    pub complex: bool,
    pub y_slot: u32,
}

/// Compiles a netlist.
///
/// Returns `Err` when a structural error was found; warnings are attached to
/// the product instead.
pub fn compile(
    netlist: &Netlist,
    init_channels: InitChannels,
    topo_epoch: u32,
) -> Result<Compiled, Diagnostics> {
    let (compiled, transfers) = compile_inner(netlist, init_channels, topo_epoch, None)?;
    debug_assert!(
        transfers.is_empty(),
        "a fresh compilation cannot inherit a factorisation"
    );
    Ok(compiled)
}

/// Recompiles a netlist, taking the symbolic LU of the clusters that the change
/// did not touch over from `previous`.
///
/// A cluster's factorisation still applies when its `K` pattern and the
/// analysis inputs (node-voltage count and element-local blocks) are unchanged,
/// so the product is bit-identical to a fresh [`compile`]; only the analysis
/// work is skipped. Global `x`/row slots may shift: they never reach the
/// analysis.
///
/// The result is a [`PendingCompiled`]: the factorisations still live in
/// `previous` until [`PendingCompiled::into_compiled`] moves them over, which
/// must happen *after* the caller's own checks (see the type documentation).
pub(crate) fn compile_reusing(
    netlist: &Netlist,
    init_channels: InitChannels,
    topo_epoch: u32,
    previous: &Compiled,
) -> Result<PendingCompiled, Diagnostics> {
    let (compiled, transfers) = compile_inner(netlist, init_channels, topo_epoch, Some(previous))?;
    Ok(PendingCompiled {
        compiled,
        transfers,
    })
}

fn compile_inner(
    netlist: &Netlist,
    init_channels: InitChannels,
    topo_epoch: u32,
    previous: Option<&Compiled>,
) -> Result<(Compiled, Vec<(usize, usize)>), Diagnostics> {
    let mut builder = Builder::new(netlist, init_channels, topo_epoch, previous);
    builder.fill_specs();
    builder.check_basic();
    if has_error(&builder.diags) {
        return Err(builder.diags);
    }
    builder.compile_plans();
    builder.check_plans();
    if has_error(&builder.diags) {
        return Err(builder.diags);
    }
    builder.build_topology();
    builder.decide_skips();
    builder.number_clusters();
    builder.check_topology();
    if has_error(&builder.diags) {
        return Err(builder.diags);
    }
    builder.build_patterns();
    if has_error(&builder.diags) {
        return Err(builder.diags);
    }
    builder.resolve_plans();
    builder.resolve_measures();
    builder.build_interface_components();
    builder.finish()
}

/// Structural check of a netlist without keeping the compiled product.
///
/// Uses the empty initial-value plan; use [`check_with`] to run the same
/// pipeline the `World` will run when loading with a real plan.
pub fn check(netlist: &Netlist) -> Diagnostics {
    check_with(netlist, [false, false])
}

/// Structural check with the initial-value plan's channel flags.
///
/// The block-skip criterion depends on `init_channels`, so a check that hard
/// codes them can skip a block that [`compile`] would actually build.
pub fn check_with(netlist: &Netlist, init_channels: InitChannels) -> Diagnostics {
    match compile(netlist, init_channels, 0) {
        Ok(compiled) => compiled.warnings,
        Err(diagnostics) => diagnostics,
    }
}

/// Intermediate builder shared by the pipeline steps.
///
/// Submodules of `compile` implement their step as an inherent method on it;
/// the fields are crate-visible so that they can cooperate without a second
/// layer of wrapper types.
pub(crate) struct Builder<'a> {
    pub netlist: &'a Netlist,
    pub init_channels: InitChannels,
    pub topo_epoch: u32,
    /// Product this compilation may hand unchanged symbolic factorisations
    /// over from.
    pub previous: Option<&'a Compiled>,
    /// Previous clusters whose factorisation is already claimed by this build;
    /// twins must pair up one to one, because the transfer is destructive.
    pub claimed: Vec<bool>,
    /// `(new cluster, previous cluster)` transfers, executed once the caller
    /// accepts the product.
    pub transfers: Vec<(usize, usize)>,
    pub diags: Diagnostics,
    pub specs: Vec<Option<ElementSpec>>,
    pub elements: Vec<Option<ElementCompiled>>,
    pub raw_plans: Vec<Option<[ElementPlan; 2]>>,
    pub local_plans: Vec<Option<[LocalPlan; 2]>>,
    pub measures_pending: Vec<MeasureMeta>,
    pub measures: Vec<CompiledMeasure>,
    pub topology: Option<Topology>,
    pub clusters: Vec<Cluster>,
    pub blocks: Vec<Block>,
    pub numbering: Vec<Option<ClusterNumbering>>,
    pub skip: Vec<[bool; 2]>,
    /// `x` index per compiled node and channel (`None` for reference nodes).
    pub node_voltage_index: Vec<[Option<u32>; 2]>,
    /// Local node-voltage index inside its cluster's block.
    pub node_local: Vec<Option<u32>>,
    pub x_len: [u32; 2],
    pub row_len: [u32; 2],
    pub n_u: u32,
    pub n_z: u32,
    pub n_y: u32,
    pub n_columns: u32,
    pub interface_components: Vec<InterfaceComponent>,
}

/// Local numbering of one cluster.
#[derive(Clone, Debug, Default)]
pub(crate) struct ClusterNumbering {
    /// Nodes of the cluster in numbering order (islands, then node index).
    pub nodes: Vec<u32>,
    pub node_voltage_count: u32,
    pub group_current_count: u32,
    pub extra_count: u32,
    pub rows: u32,
    pub x_len: u32,
    /// Local `(row, column, sign)` KCL stamps.
    pub kcl: Vec<(u32, u32, f64)>,
    /// Local `(element slot, terminal, return terminal)` of each group current.
    pub group_currents: Vec<(ElementId, u32, u32)>,
}

impl<'a> Builder<'a> {
    fn new(
        netlist: &'a Netlist,
        init_channels: InitChannels,
        topo_epoch: u32,
        previous: Option<&'a Compiled>,
    ) -> Builder<'a> {
        let slots = netlist.elements.capacity();
        let claims = previous.map_or(0, |previous| previous.clusters.len());
        Builder {
            netlist,
            init_channels,
            topo_epoch,
            previous,
            claimed: vec![false; claims],
            transfers: Vec::new(),
            diags: Vec::new(),
            specs: vec![None; slots],
            elements: vec![None; slots],
            raw_plans: vec![None; slots],
            local_plans: vec![None; slots],
            measures_pending: Vec::new(),
            measures: Vec::new(),
            topology: None,
            clusters: Vec::new(),
            blocks: Vec::new(),
            numbering: Vec::new(),
            skip: Vec::new(),
            node_voltage_index: Vec::new(),
            node_local: Vec::new(),
            x_len: [0, 0],
            row_len: [0, 0],
            n_u: 0,
            n_z: 0,
            n_y: 0,
            n_columns: 0,
            interface_components: Vec::new(),
        }
    }

    /// Fills every element's declaration and assigns `u`/`y`/snapshot slots.
    fn fill_specs(&mut self) {
        let mut u_cursor = 0u32;
        let mut y_cursor = 0u32;
        let mut snapshot_cursor = 0u32;
        for (index, element) in self.netlist.elements.iter() {
            let id = ElementId::new(index);
            let mut spec = ElementSpec::new();
            element.data.fill_element_spec(&mut spec);
            let terminals = element.terminals.len();
            let u_slots = spec.interface_slots();
            let y_slots = spec.measure_slots();
            let snapshot_slots = spec.snapshot_slots();
            let slots = ElementSlots {
                u: u_cursor..u_cursor + u_slots,
                z: 0..0,
                y: y_cursor..y_cursor + y_slots,
                snapshot: snapshot_cursor..snapshot_cursor + snapshot_slots,
                per_channel: [None, None],
            };
            let mut next_y = y_cursor;
            let mut measure_y_offsets = Vec::with_capacity(spec.measures.len());
            for measure in &spec.measures {
                measure_y_offsets.push(next_y - y_cursor);
                self.measures_pending.push(MeasureMeta {
                    element: id,
                    channel: measure.channel,
                    target: measure.target,
                    complex: measure.complex,
                    y_slot: next_y,
                });
                next_y += measure.slots();
            }
            u_cursor += u_slots;
            y_cursor += y_slots;
            snapshot_cursor += snapshot_slots;
            let columns = spec.snapshot.clone();
            let unknowns = spec.unknowns.clone();
            let freq = spec.freq;
            self.specs[index as usize] = Some(spec);
            self.elements[index as usize] = Some(ElementCompiled {
                slots,
                cluster: None,
                terminal_current_local: vec![None; terminals],
                group_current_local_start: 0,
                extra_local_start: 0,
                row_local_start: 0,
                plans: [None, None],
                columns,
                unknowns,
                freq,
                measure_y_offsets,
            });
        }
        self.n_u = u_cursor;
        self.n_y = y_cursor;
        self.n_columns = snapshot_cursor;
    }

    /// Generates both channel plans of every element and assigns `z` slots.
    fn compile_plans(&mut self) {
        let mut z_cursor = 0u32;
        for (index, element) in self.netlist.elements.iter() {
            let spec = match self.specs[index as usize].as_ref() {
                Some(spec) => spec,
                None => continue,
            };
            let mut plans: [ElementPlan; 2] = [ElementPlan::new(), ElementPlan::new()];
            for channel in Channel::iter() {
                let ctx = PlanCtx { channel, spec };
                element
                    .data
                    .compile_plan(spec, ctx, &mut plans[channel.index()]);
            }
            let dc_slots: u32 = plans[Channel::Dc.index()]
                .rhs
                .iter()
                .filter(|rhs| rhs.origin == Origin::Interface)
                .map(|rhs| if rhs.complex { 2 } else { 1 })
                .sum();
            let ac_slots: u32 = plans[Channel::Ac.index()]
                .rhs
                .iter()
                .filter(|rhs| rhs.origin == Origin::Interface)
                .map(|rhs| if rhs.complex { 2 } else { 1 })
                .sum();
            if let Some(compiled) = self.elements[index as usize].as_mut() {
                compiled.slots.z = z_cursor..z_cursor + dc_slots + ac_slots;
            }
            z_cursor += dc_slots + ac_slots;
            self.raw_plans[index as usize] = Some(plans);
        }
        self.n_z = z_cursor;
    }

    /// Builds the densified topology after the declaration checks passed.
    fn build_topology(&mut self) {
        let topology = Topology::build(self.netlist, &self.specs);
        for index in 0..self.elements.len() {
            if self.elements[index].is_none() {
                continue;
            }
            // `Topology::build` merges all islands touched by one element into
            // one cluster, so any terminal names the element's cluster; private
            // nodes of unconnected terminals count too. An element without
            // terminals belongs to no block.
            let mapping = &topology.terminal_node[index];
            let cluster = mapping
                .first()
                .map(|node| topology.nodes[*node as usize].cluster);
            debug_assert!(
                mapping
                    .iter()
                    .all(|node| Some(topology.nodes[*node as usize].cluster) == cluster),
                "all terminals of an element share one cluster"
            );
            if let Some(compiled) = self.elements[index].as_mut() {
                compiled.cluster = cluster;
            }
        }
        self.node_voltage_index = vec![[None, None]; topology.nodes.len()];
        self.node_local = vec![None; topology.nodes.len()];
        self.clusters = topology
            .cluster_islands
            .iter()
            .map(|islands| Cluster {
                islands: islands.clone(),
                blocks: [None, None],
                k_pattern: None,
                c_pattern: None,
                symbolic: None,
                symbolic_key: None,
            })
            .collect();
        self.skip = vec![[false, false]; self.clusters.len()];
        self.numbering = vec![None; self.clusters.len()];
        self.topology = Some(topology);
    }

    /// Resolves measurements into local `x` terms after the plans are final.
    fn resolve_measures(&mut self) {
        let topology = self.topology.clone().expect("topology built");
        let pending = self.measures_pending.clone();
        for meta in pending {
            let Some(compiled) = self.elements[meta.element.index as usize].as_ref() else {
                continue;
            };
            let Some(cluster) = compiled.cluster else {
                continue;
            };
            let Some(block_index) = self.clusters[cluster as usize].blocks[meta.channel.index()]
            else {
                continue;
            };
            let mut terms = Vec::new();
            match meta.target {
                MeasureTarget::Voltage { a, b } => {
                    for (terminal, sign) in [(a, 1.0), (b, -1.0)] {
                        if let Some(node) = topology.node_of_terminal(meta.element, terminal) {
                            if let Some(local) = self.node_local[node as usize] {
                                terms.push(MeasureTerm {
                                    x_local: local,
                                    sign,
                                });
                            }
                        }
                    }
                }
                MeasureTarget::GroupCurrent { terminal } => {
                    if let Some(Some(local)) =
                        compiled.terminal_current_local.get(terminal as usize)
                    {
                        terms.push(MeasureTerm {
                            x_local: compiled.group_current_local_start + local,
                            sign: 1.0,
                        });
                    }
                }
            }
            let index = self.measures.len() as u32;
            self.measures.push(CompiledMeasure {
                element: meta.element,
                channel: meta.channel,
                block: block_index,
                complex: meta.complex,
                y_slot: meta.y_slot,
                terms,
            });
            self.blocks[block_index as usize].measurements.push(index);
        }
    }

    /// Groups the interface elements into Newton components.
    ///
    /// Two interface elements are coupled when they read or write the same
    /// block: measurements read blocks, interface source columns write them.
    fn build_interface_components(&mut self) {
        let interface_elements: Vec<usize> = (0..self.elements.len())
            .filter(|&index| {
                self.elements[index]
                    .as_ref()
                    .map(|element| !element.unknowns.is_empty())
                    .unwrap_or(false)
            })
            .collect();
        if interface_elements.is_empty() {
            self.interface_components.clear();
            return;
        }
        let mut parent: Vec<u32> = (0..self.elements.len() as u32).collect();
        fn find(parent: &mut [u32], mut value: u32) -> u32 {
            while parent[value as usize] != value {
                let grandparent = parent[parent[value as usize] as usize];
                parent[value as usize] = grandparent;
                value = grandparent;
            }
            value
        }
        fn union(parent: &mut [u32], a: u32, b: u32) {
            let root_a = find(parent, a);
            let root_b = find(parent, b);
            if root_a != root_b {
                parent[root_b as usize] = root_a;
            }
        }

        let mut owner: BTreeMap<u32, u32> = BTreeMap::new();
        for &index in &interface_elements {
            let element = self.elements[index].as_ref().expect("interface element");
            let mut blocks: BTreeSet<u32> = BTreeSet::new();
            for measure in &self.measures {
                if measure.element.index as usize == index {
                    blocks.insert(measure.block);
                }
            }
            for channel in Channel::iter() {
                let Some(slots) = element.slots.per_channel[channel.index()].as_ref() else {
                    continue;
                };
                let Some(plan) = element.plans[channel.index()].as_ref() else {
                    continue;
                };
                if !plan.interface_columns.is_empty() {
                    blocks.insert(slots.block);
                }
            }
            for block in blocks {
                match owner.get(&block) {
                    Some(&other) => union(&mut parent, other, index as u32),
                    None => {
                        owner.insert(block, index as u32);
                    }
                }
            }
        }

        let mut groups: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
        for &index in &interface_elements {
            let root = find(&mut parent, index as u32);
            groups.entry(root).or_default().push(index);
        }
        let mut group_list: Vec<Vec<usize>> = groups.into_values().collect();
        group_list.sort_by_key(|list| *list.first().expect("non-empty component"));
        let mut components = Vec::with_capacity(group_list.len());
        for list in group_list {
            let mut elements = Vec::with_capacity(list.len());
            let mut u_ranges = Vec::with_capacity(list.len());
            let mut u_global: Vec<u32> = Vec::new();
            for index in list {
                let element = self.elements[index].as_ref().expect("interface element");
                elements.push(ElementId::new(index as u32));
                u_ranges.push(element.slots.u.clone());
                u_global.extend(element.slots.u.clone());
            }
            components.push(InterfaceComponent {
                elements,
                u_ranges,
                u_len: u_global.len() as u32,
                u_global,
            });
        }
        self.interface_components = components;
    }

    /// Builds the snapshot layout and returns the product plus the pending
    /// factorisation transfers.
    fn finish(mut self) -> Result<(Compiled, Vec<(usize, usize)>), Diagnostics> {
        let topology = self.topology.take().expect("topology built");
        let transfers = core::mem::take(&mut self.transfers);
        let mut layout = Layout {
            topo_epoch: self.topo_epoch,
            nodes: vec![None; self.netlist.nodes.capacity()],
            elements: vec![None; self.netlist.elements.capacity()],
            n_nodes: 0,
            n_branches: 0,
            n_columns: self.n_columns,
            n_u: self.n_u,
            n_z: self.n_z,
            n_y: self.n_y,
        };
        for node in &topology.participating_nodes {
            if let Some(id) = topology.nodes[*node as usize].id {
                let snapshot = layout.n_nodes;
                layout.n_nodes += 1;
                layout.nodes[id.index as usize] = Some(NodeLayout {
                    snapshot,
                    voltage: self.node_voltage_index[*node as usize],
                });
            }
        }
        for (index, compiled) in self.elements.iter().enumerate() {
            let Some(compiled) = compiled else { continue };
            let mut element_layout = ElementLayout {
                branch: None,
                group_current: [None, None],
                extra: [None, None],
                u: range_option(&compiled.slots.u),
                z: range_option(&compiled.slots.z),
                y: range_option(&compiled.slots.y),
                columns: range_option(&compiled.slots.snapshot),
            };
            let branch_count = compiled
                .terminal_current_local
                .iter()
                .filter(|value| value.is_some())
                .count() as u32;
            if branch_count > 0 {
                let start = layout.n_branches;
                layout.n_branches += branch_count;
                element_layout.branch = Some(start..start + branch_count);
            }
            for channel in Channel::iter() {
                if let Some(slots) = &compiled.slots.per_channel[channel.index()] {
                    element_layout.group_current[channel.index()] =
                        range_option(&slots.group_current);
                    element_layout.extra[channel.index()] = range_option(&slots.extra);
                }
            }
            layout.elements[index] = Some(element_layout);
        }

        let warnings: Diagnostics = self
            .diags
            .into_iter()
            .filter(|diagnostic| !diagnostic.is_error())
            .collect();
        let skipped_blocks = self
            .skip
            .iter()
            .map(|blocks| blocks.iter().filter(|skipped| **skipped).count() as u32)
            .sum();
        Ok((
            Compiled {
                topo_epoch: self.topo_epoch,
                numbering_version: 0,
                topology,
                clusters: self.clusters,
                blocks: self.blocks,
                elements: self.elements,
                measures: self.measures,
                layout,
                x_len: self.x_len,
                row_len: self.row_len,
                n_z: self.n_z,
                n_u: self.n_u,
                warnings,
                skipped_blocks,
                interface_components: self.interface_components,
                symbolic_reuses: 0,
            },
            transfers,
        ))
    }
}

fn range_option(range: &Range<u32>) -> Option<Range<u32>> {
    if range.start == range.end {
        None
    } else {
        Some(range.clone())
    }
}

/// Interface-source `z` slots of a plan, in allocation order.
pub(crate) fn interface_z_slot(
    plan: &ElementPlan,
    channel: Channel,
    dc_slots: u32,
    z_start: u32,
) -> Vec<u32> {
    let mut result = Vec::new();
    let mut offset = match channel {
        Channel::Dc => 0,
        Channel::Ac => dc_slots,
    };
    for rhs in &plan.rhs {
        if rhs.origin != Origin::Interface {
            continue;
        }
        result.push(z_start + offset);
        offset += if rhs.complex { 2 } else { 1 };
    }
    result
}

/// Counts the real interface slots of the `Interface` columns of a plan.
pub(crate) fn plan_interface_slots(plan: &ElementPlan) -> u32 {
    plan.rhs
        .iter()
        .filter(|rhs| rhs.origin == Origin::Interface)
        .map(|rhs| if rhs.complex { 2 } else { 1 })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::Code;
    use crate::ids::ElementId;
    use crate::ids::NodeId;
    use crate::linalg::SymbolicLu;
    use crate::model::{ElementData, Generator, Vsc, Waveform};

    fn codes(diagnostics: &Diagnostics) -> Vec<Code> {
        diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect()
    }

    fn reference_node(netlist: &mut Netlist) -> NodeId {
        let node = netlist.add_node();
        netlist.set_preferred_reference(node, true).unwrap();
        node
    }

    /// Two independent voltage dividers. The second one has a parallel branch,
    /// so the two clusters carry different patterns and can be told apart.
    ///
    /// Returns `(a, b)` of each divider (the midpoint relayed to `b`) and one
    /// element per divider, used to look the cluster index up.
    fn two_dividers() -> (Netlist, Vec<(NodeId, NodeId)>, Vec<ElementId>) {
        let mut netlist = Netlist::new();
        let mut nodes = Vec::new();
        let mut elements = Vec::new();
        for extra_branch in [false, true] {
            let g = reference_node(&mut netlist);
            let a = netlist.add_node();
            let b = netlist.add_node();
            let source = netlist.add_element(ElementData::voltage_source(
                Some(Waveform::Const(0.0)),
                None,
            ));
            netlist.connect(source, 0, a).unwrap();
            netlist.connect(source, 1, g).unwrap();
            let r1 = netlist.add_element(ElementData::resistor(1.0));
            netlist.connect(r1, 0, a).unwrap();
            netlist.connect(r1, 1, b).unwrap();
            let r2 = netlist.add_element(ElementData::resistor(2.0));
            netlist.connect(r2, 0, b).unwrap();
            netlist.connect(r2, 1, g).unwrap();
            if extra_branch {
                let r3 = netlist.add_element(ElementData::resistor(3.0));
                netlist.connect(r3, 0, b).unwrap();
                netlist.connect(r3, 1, g).unwrap();
            }
            nodes.push((a, b));
            elements.push(r1);
        }
        (netlist, nodes, elements)
    }

    fn cluster_of(compiled: &Compiled, element: ElementId) -> usize {
        compiled
            .element(element)
            .expect("element")
            .cluster
            .expect("cluster") as usize
    }

    /// Two symbolic factorisations are interchangeable only if every field the
    /// numeric factor reads matches.
    fn assert_same_symbolic(left: &SymbolicLu, right: &SymbolicLu) {
        assert_eq!(left.n(), right.n());
        assert_eq!(left.filled_pattern(), right.filled_pattern());
        assert_eq!(left.column_order(), right.column_order());
        assert_eq!(left.fill_nnz(), right.fill_nnz());
        for step in 0..left.n() {
            assert_eq!(left.pivot_row(step), right.pivot_row(step), "pivot {step}");
        }
    }

    #[test]
    fn a_structural_rebuild_reuses_the_unchanged_cluster_symbolic() {
        let (mut netlist, nodes, elements) = two_dividers();
        let mut before = compile(&netlist, [false, false], 1).expect("compiles");
        assert_eq!(before.clusters.len(), 2);
        assert_eq!(before.symbolic_reuses, 0);
        let changed_before = cluster_of(&before, elements[0]);
        let unchanged_before = cluster_of(&before, elements[1]);
        assert_ne!(changed_before, unchanged_before);

        // A new branch in the first cluster: its pattern gains a row/column.
        let (a, b) = nodes[0];
        let extra = netlist.add_element(ElementData::resistor(4.0));
        netlist.connect(extra, 0, a).unwrap();
        netlist.connect(extra, 1, b).unwrap();

        let pending = compile_reusing(&netlist, [false, false], 2, &before).expect("compiles");
        let changed = cluster_of(pending.compiled(), elements[0]);
        let unchanged = cluster_of(pending.compiled(), elements[1]);
        // Only the untouched cluster is taken over; the edited one is analysed
        // again (its pattern changed). The transferred value is still owned by
        // the previous product at this point.
        assert_eq!(pending.transfers(), &[(unchanged, unchanged_before)]);
        assert!(!pending.transfers().iter().any(|(new, _)| *new == changed));
        assert!(pending.compiled().clusters[changed].symbolic.is_some());
        assert!(pending.compiled().clusters[unchanged].symbolic.is_none());
        assert!(before.clusters[unchanged_before].symbolic.is_some());

        let rebuilt = pending.into_compiled(&mut before);
        assert_eq!(rebuilt.symbolic_reuses, 1);
        // The factorisation changed hands: the old product no longer owns it.
        assert!(before.clusters[unchanged_before].symbolic.is_none());
        assert!(rebuilt.clusters[unchanged].symbolic.is_some());

        // The whole product matches a compilation without any reuse.
        let fresh = compile(&netlist, [false, false], 2).expect("compiles");
        for index in 0..rebuilt.clusters.len() {
            assert_same_symbolic(
                rebuilt.clusters[index].symbolic.as_ref().expect("symbolic"),
                fresh.clusters[index].symbolic.as_ref().expect("symbolic"),
            );
        }
        assert_eq!(rebuilt.topo_epoch, 2);
    }

    #[test]
    fn a_structural_change_that_keeps_the_pattern_reuses_every_symbolic() {
        let (mut netlist, _, _) = two_dividers();
        let mut before = compile(&netlist, [false, false], 1).expect("compiles");
        // A free node is a structural change (a new `NodeId`), but it carries no
        // terminal: clusters, numbers and patterns stay the same.
        netlist.add_node();
        let pending = compile_reusing(&netlist, [false, false], 2, &before).expect("compiles");
        assert_eq!(pending.compiled().clusters.len(), before.clusters.len());
        assert_eq!(pending.transfers().len(), before.clusters.len());
        assert!(pending
            .compiled()
            .clusters
            .iter()
            .all(|cluster| cluster.symbolic.is_none()));

        let rebuilt = pending.into_compiled(&mut before);
        assert_eq!(rebuilt.symbolic_reuses, before.clusters.len() as u32);
        assert!(before
            .clusters
            .iter()
            .all(|cluster| cluster.symbolic.is_none()));
        assert!(rebuilt
            .clusters
            .iter()
            .all(|cluster| cluster.symbolic.is_some()));
    }

    #[test]
    fn empty_netlist_compiles() {
        let netlist = Netlist::new();
        let compiled = compile(&netlist, [false, false], 3).expect("empty netlist compiles");
        assert!(compiled.blocks.is_empty());
        assert_eq!(compiled.x_len, [0, 0]);
        assert_eq!(compiled.topo_epoch, 3);
        assert_eq!(compiled.layout.n_nodes, 0);
    }

    #[test]
    fn voltage_source_and_resistor() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(
            Some(Waveform::Const(10.0)),
            None,
        ));
        netlist.connect(source, 0, a).unwrap();
        netlist.connect(source, 1, g).unwrap();
        let resistor = netlist.add_element(ElementData::resistor(5.0));
        netlist.connect(resistor, 0, a).unwrap();
        netlist.connect(resistor, 1, g).unwrap();

        let compiled = compile(&netlist, [false, false], 1).expect("circuit compiles");
        assert_eq!(compiled.topology.islands.len(), 1);
        assert_eq!(compiled.topology.nodes.len(), 2);
        // Only the DC block has a source column; the AC block is skipped.
        assert_eq!(compiled.blocks.len(), 1);
        assert_eq!(compiled.blocks[0].channel, Channel::Dc);
        assert_eq!(compiled.skipped_blocks, 1);
        assert_eq!(compiled.x_len[0], 3, "one node voltage + two currents");
        assert_eq!(compiled.row_len[0], 3, "one KCL row + two equations");

        let g_layout = compiled.layout.nodes[g.index as usize].unwrap();
        assert_eq!(
            g_layout.voltage[0], None,
            "reference has no voltage unknown"
        );
        let a_layout = compiled.layout.nodes[a.index as usize].unwrap();
        assert!(a_layout.voltage[0].is_some());
        assert_eq!(a_layout.voltage[1], None, "skipped channel has no slots");

        let compiled_resistor = compiled.element(resistor).unwrap();
        let plan = compiled_resistor.plans[Channel::Dc.index()]
            .as_ref()
            .expect("DC plan");
        assert_eq!(plan.rows, 1);
        assert_eq!(plan.k_positions.len(), 3);
        // The terminal connected to the reference node is dropped (voltage 0).
        let slots = plan
            .k_positions
            .iter()
            .filter(|position| matches!(position, Position::Slot(_)))
            .count();
        let dropped = plan
            .k_positions
            .iter()
            .filter(|position| matches!(position, Position::Dropped))
            .count();
        assert_eq!((slots, dropped), (2, 1));
        let slots = &compiled_resistor.slots;
        assert_eq!(
            slots.per_channel[0].as_ref().unwrap().group_current.len(),
            1
        );
        assert_eq!(slots.per_channel[0].as_ref().unwrap().extra.len(), 0);
        assert!(slots.per_channel[1].is_none());
        assert_eq!(compiled.blocks[0].kcl_stamps.len(), 2);
    }

    #[test]
    fn both_channels_when_source_has_both_waveforms() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(
            Some(Waveform::Const(1.0)),
            Some(Waveform::Const(2.0)),
        ));
        netlist.connect(source, 0, a).unwrap();
        netlist.connect(source, 1, g).unwrap();
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a).unwrap();
        netlist.connect(resistor, 1, g).unwrap();

        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        assert_eq!(compiled.blocks.len(), 2);
        assert_eq!(compiled.skipped_blocks, 0);
        // Independent sources fill `Data` columns (`E`), so there is no
        // interface source slot at all.
        assert_eq!(compiled.n_z, 0);
        let dc = &compiled.blocks[0];
        let ac = &compiled.blocks[1];
        assert_eq!(dc.channel, Channel::Dc);
        assert_eq!(ac.channel, Channel::Ac);
        assert_eq!(dc.data_columns.len(), 1);
        assert_eq!(ac.data_columns.len(), 1);
        assert!(!dc.data_columns[0].channel.is_ac());
        assert!(ac.data_columns[0].channel.is_ac());
    }

    #[test]
    fn blocks_without_sources_are_skipped() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a).unwrap();
        netlist.connect(resistor, 1, g).unwrap();
        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        assert_eq!(compiled.blocks.len(), 0);
        assert_eq!(compiled.skipped_blocks, 2);
        assert_eq!(compiled.x_len, [0, 0]);
        assert_eq!(
            compiled.layout.nodes[a.index as usize].unwrap().voltage,
            [None, None]
        );
    }

    #[test]
    fn unconnected_terminal_gets_a_private_node() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(
            Some(Waveform::Const(1.0)),
            None,
        ));
        netlist.connect(source, 0, a).unwrap();
        netlist.connect(source, 1, g).unwrap();
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a).unwrap();
        // Terminal 1 stays unconnected: a private node is instantiated.

        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        assert_eq!(compiled.topology.nodes.len(), 3);
        assert!(compiled.topology.nodes[2].id.is_none());
        // node voltages: a and the private node; currents: source and resistor.
        assert_eq!(compiled.x_len[0], 4);
        assert_eq!(
            compiled.layout.n_nodes, 2,
            "private nodes stay out of the layout"
        );
    }

    #[test]
    fn floating_node_with_only_a_current_source_is_rejected() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let source = netlist.add_element(ElementData::current_source(
            Some(Waveform::Const(1.0)),
            None,
        ));
        netlist.connect(source, 0, a).unwrap();
        netlist.connect(source, 1, g).unwrap();
        let diagnostics = compile(&netlist, [false, false], 1).unwrap_err();
        assert!(codes(&diagnostics).contains(&Code::PotentialNotConnected));
    }

    #[test]
    fn ideal_voltage_source_loop_is_rejected() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        for value in [1.0, 2.0] {
            let source = netlist.add_element(ElementData::voltage_source(
                Some(Waveform::Const(value)),
                None,
            ));
            netlist.connect(source, 0, a).unwrap();
            netlist.connect(source, 1, g).unwrap();
        }
        let diagnostics = compile(&netlist, [false, false], 1).unwrap_err();
        assert!(codes(&diagnostics).contains(&Code::IdealVoltageSourceLoop));
    }

    #[test]
    fn zero_impedance_loop_is_rejected() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let b = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(
            Some(Waveform::Const(1.0)),
            None,
        ));
        netlist.connect(source, 0, a).unwrap();
        netlist.connect(source, 1, g).unwrap();
        for _ in 0..2 {
            let resistor = netlist.add_element(ElementData::resistor(0.0));
            netlist.connect(resistor, 0, a).unwrap();
            netlist.connect(resistor, 1, b).unwrap();
        }
        let diagnostics = compile(&netlist, [false, false], 1).unwrap_err();
        assert!(codes(&diagnostics).contains(&Code::ZeroImpedanceLoop));
    }

    #[test]
    fn reverse_index_inconsistency_is_reported() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a).unwrap();
        netlist.connect(resistor, 1, g).unwrap();
        netlist.nodes.get_mut(a.index).unwrap().terminals.clear();
        let diagnostics = check(&netlist);
        assert!(codes(&diagnostics).contains(&Code::IndexMismatch));
    }

    #[test]
    fn plan_row_mismatch_is_reported() {
        use crate::diag::Diagnostics;
        use crate::model::ctx::{OutputCtx, ResidualCtx, SourceCtx};
        use crate::model::spec::{
            Coefficients, ElementPlan, ElementSpec, PlanCtx, StampCtx, TerminalSpec,
        };
        use crate::model::ElementOp;

        #[derive(Debug)]
        struct BadElement;
        impl ElementOp for BadElement {
            fn fill_element_spec(&self, spec: &mut ElementSpec) {
                spec.clear();
                spec.name = "bad".into();
                spec.terminals.push(TerminalSpec::new("a", 0));
                spec.terminals.push(TerminalSpec::new("b", 0));
            }
            fn compile_plan(&self, _spec: &ElementSpec, _ctx: PlanCtx<'_>, plan: &mut ElementPlan) {
                plan.clear();
                // Two terminals, one group -> one current, but two rows.
                plan.rows = 2;
            }
            fn fill_coefficients(
                &self,
                _ctx: StampCtx,
                plan: &ElementPlan,
                out: &mut Coefficients,
            ) {
                out.prepare(plan);
            }
            fn sources<'a>(&self, _ctx: SourceCtx<'a>) -> (&'a [f64], &'a crate::linalg::Mat) {
                (&[], &crate::model::ctx::EMPTY_MAT)
            }
            fn residual<'a>(
                &self,
                _ctx: ResidualCtx<'a>,
            ) -> (&'a [f64], &'a crate::linalg::Mat, &'a crate::linalg::Mat) {
                (
                    &[],
                    &crate::model::ctx::EMPTY_MAT,
                    &crate::model::ctx::EMPTY_MAT,
                )
            }
            fn outputs<'a>(&self, _ctx: OutputCtx<'a>) -> (&'a [f64], &'a [Code]) {
                (&[], &[])
            }
            fn clone_box(&self) -> Box<dyn ElementOp> {
                Box::new(BadElement)
            }
        }

        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let bad = netlist.add_element(ElementData::dynamic(Box::new(BadElement)));
        netlist.connect(bad, 0, a).unwrap();
        netlist.connect(bad, 1, g).unwrap();
        let diagnostics = compile(&netlist, [false, false], 1).unwrap_err();
        assert!(codes(&diagnostics).contains(&Code::PlanRowMismatch));
        let _: Diagnostics = diagnostics;
    }

    #[test]
    fn declared_parameter_bounds_are_enforced() {
        fn vsc(beta: f64, tau_i: f64) -> ElementData {
            ElementData::vsc(Vsc {
                n: 1,
                beta,
                k_i: 1.0,
                tau_i,
                p_max: 1.0e6,
                i_max: 1.0e3,
                p_loss: 0.0,
                u_dc_ref: 1000.0,
                q_ref: 0.0,
                k_aw: 1.0,
            })
        }

        // `tau_i` is declared with `MIN_POSITIVE` as its lower bound.
        let mut netlist = Netlist::new();
        reference_node(&mut netlist);
        netlist.add_element(vsc(1.0, 0.0));
        let found = codes(&check(&netlist));
        assert!(found.contains(&Code::ParamOutOfRange), "{found:?}");

        // Finiteness comes from the same declaration.
        let mut netlist = Netlist::new();
        reference_node(&mut netlist);
        netlist.add_element(vsc(f64::NAN, 1.0e-3));
        let found = codes(&check(&netlist));
        assert!(found.contains(&Code::ParamNonFinite), "{found:?}");

        // `p` is declared with `1` as its lower bound (pole pairs) and no
        // upper cap.
        let mut netlist = Netlist::new();
        reference_node(&mut netlist);
        netlist.add_element(ElementData::generator(Generator::new(
            1, 1.0, 0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        )));
        let found = codes(&check(&netlist));
        assert!(found.contains(&Code::ParamOutOfRange), "{found:?}");

        let mut netlist = Netlist::new();
        reference_node(&mut netlist);
        netlist.add_element(ElementData::generator(Generator::new(
            1, 1.0, 513, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        )));
        let found = codes(&check(&netlist));
        assert!(!found.contains(&Code::ParamOutOfRange), "{found:?}");
    }

    #[test]
    fn out_of_range_plan_terms_and_edges_are_reported() {
        use crate::diag::Diagnostics;
        use crate::model::ctx::{OutputCtx, ResidualCtx, SourceCtx};
        use crate::model::spec::{
            Coefficients, ElementPlan, ElementSpec, PlanCtx, PlanTerm, SourceColumn, StampCtx,
            TerminalSpec, VarRef, VoltageEdge,
        };
        use crate::model::ElementOp;

        #[derive(Debug)]
        struct BadPlan;
        impl ElementOp for BadPlan {
            fn fill_element_spec(&self, spec: &mut ElementSpec) {
                spec.clear();
                spec.name = "bad_plan".into();
                spec.terminals.push(TerminalSpec::new("a", 0));
                spec.terminals.push(TerminalSpec::new("b", 1));
            }
            fn compile_plan(&self, _spec: &ElementSpec, _ctx: PlanCtx<'_>, plan: &mut ElementPlan) {
                plan.clear();
                plan.rows = 1;
                // A term on a terminal that does not exist...
                plan.k_terms
                    .push(PlanTerm::new(0, VarRef::TerminalVoltage(7)));
                // ... and a voltage edge with an out-of-range endpoint.
                plan.edges.push(VoltageEdge::between(0, 9, false, false));
                plan.rhs.push(SourceColumn::data(0, 1.0));
            }
            fn fill_coefficients(
                &self,
                _ctx: StampCtx,
                plan: &ElementPlan,
                out: &mut Coefficients,
            ) {
                out.prepare(plan);
            }
            fn sources<'a>(&self, _ctx: SourceCtx<'a>) -> (&'a [f64], &'a crate::linalg::Mat) {
                (&[], &crate::model::ctx::EMPTY_MAT)
            }
            fn residual<'a>(
                &self,
                _ctx: ResidualCtx<'a>,
            ) -> (&'a [f64], &'a crate::linalg::Mat, &'a crate::linalg::Mat) {
                (
                    &[],
                    &crate::model::ctx::EMPTY_MAT,
                    &crate::model::ctx::EMPTY_MAT,
                )
            }
            fn outputs<'a>(&self, _ctx: OutputCtx<'a>) -> (&'a [f64], &'a [Code]) {
                (&[], &[])
            }
            fn clone_box(&self) -> Box<dyn ElementOp> {
                Box::new(BadPlan)
            }
        }

        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let bad = netlist.add_element(ElementData::dynamic(Box::new(BadPlan)));
        netlist.connect(bad, 0, a).unwrap();
        netlist.connect(bad, 1, g).unwrap();
        let diagnostics = compile(&netlist, [false, false], 1).unwrap_err();
        let found = codes(&diagnostics);
        let out_of_range = found
            .iter()
            .filter(|code| **code == Code::PlanSlotOutOfRange)
            .count();
        assert!(
            out_of_range >= 2,
            "the out-of-range term and edge must both be reported: {found:?}"
        );
        let _: Diagnostics = diagnostics;
    }

    #[test]
    fn mutual_transformer_merges_two_islands_into_one_block() {
        use crate::linalg::Mat;

        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let p = netlist.add_node();
        let s = netlist.add_node();
        netlist.set_preferred_reference(p, true).unwrap();
        netlist.set_preferred_reference(s, true).unwrap();
        let a = netlist.add_node();
        let b = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(
            Some(Waveform::Const(1.0)),
            None,
        ));
        netlist.connect(source, 0, a).unwrap();
        netlist.connect(source, 1, p).unwrap();
        let mutual = netlist.add_element(ElementData::mutual_network(
            vec![0.0, 0.0],
            1.0,
            Mat::from_rows(&[&[1.0, 0.0], &[0.0, 1.0]]).unwrap(),
        ));
        for (terminal, node) in [(0, a), (1, p), (2, b), (3, s)] {
            netlist.connect(mutual, terminal, node).unwrap();
        }
        // Reference nodes of both islands are preferred, the spare `g` is not
        // connected to anything and stays out of the topology.
        let compiled = compile(&netlist, [false, false], 1).expect("transformer compiles");
        assert_eq!(compiled.topology.islands.len(), 2);
        assert_eq!(compiled.topology.cluster_islands.len(), 1);
        assert_eq!(compiled.blocks.len(), 1);
        let block = &compiled.blocks[0];
        assert_eq!(block.channel, Channel::Dc);
        // Node voltages: a and b (p and s are the references).
        assert_eq!(block.node_voltage_count, 2);
        // Currents: source plus two windings.
        assert_eq!(block.group_current_count, 3);
        assert_eq!(block.extra_count, 0);
        assert_eq!(block.x_len, 5);
        assert_eq!(block.rows, 5);
        let _ = g;
    }

    #[test]
    fn valid_circuit_has_no_diagnostics() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(
            Some(Waveform::Const(1.0)),
            None,
        ));
        netlist.connect(source, 0, a).unwrap();
        netlist.connect(source, 1, g).unwrap();
        let resistor = netlist.add_element(ElementData::resistor(10.0));
        netlist.connect(resistor, 0, a).unwrap();
        netlist.connect(resistor, 1, g).unwrap();
        assert!(check(&netlist).is_empty());
    }

    #[test]
    fn symbolic_failure_is_reported_before_numeric_work() {
        // Two ideal voltage sources in parallel are rejected by the loop check,
        // before any symbolic/numeric factorisation work.
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        for value in [1.0, 2.0] {
            let source = netlist.add_element(ElementData::voltage_source(
                Some(Waveform::Const(value)),
                None,
            ));
            netlist.connect(source, 0, a).unwrap();
            netlist.connect(source, 1, g).unwrap();
        }
        let diagnostics = compile(&netlist, [false, false], 1).unwrap_err();
        let found = codes(&diagnostics);
        assert!(
            found.contains(&Code::IdealVoltageSourceLoop),
            "the structural loop error must be reported: {found:?}"
        );
        assert!(
            !found.contains(&Code::SymbolicSingular) && !found.contains(&Code::NumericSingular),
            "no factorisation error should be reached: {found:?}"
        );

        // A single source is fine and does reach the symbolic product.
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let a = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(
            Some(Waveform::Const(1.0)),
            None,
        ));
        netlist.connect(source, 0, a).unwrap();
        netlist.connect(source, 1, g).unwrap();
        let compiled = compile(&netlist, [false, false], 1).expect("single source is fine");
        assert!(compiled.clusters[0].symbolic.is_some());
        assert!(compiled.clusters[0].k_pattern.is_some());
    }

    /// A converter whose AC and DC sides are grounded separately: two islands
    /// with their own reference nodes, one cluster, so the DC side is numbered
    /// and has KCL rows.
    fn isolated_dc_converter() -> (Netlist, ElementId, NodeId, ElementId, ElementId) {
        let mut netlist = Netlist::new();
        let g_ac = reference_node(&mut netlist);
        let ac_bus = netlist.add_node();
        let g_dc = reference_node(&mut netlist);
        let dc_bus = netlist.add_node();
        let grid = netlist.add_element(ElementData::voltage_source(
            None,
            Some(Waveform::Const(1000.0)),
        ));
        netlist.connect(grid, 0, ac_bus).unwrap();
        netlist.connect(grid, 1, g_ac).unwrap();
        let vsc = netlist.add_element(ElementData::vsc(Vsc {
            n: 1,
            beta: 1.0,
            k_i: 20.0,
            tau_i: 0.01,
            p_max: 1.0e6,
            i_max: 1.0e3,
            p_loss: 0.0,
            u_dc_ref: 1000.0,
            q_ref: 0.0,
            k_aw: 1.0,
        }));
        netlist.connect(vsc, 0, ac_bus).unwrap();
        netlist.connect(vsc, 1, g_ac).unwrap();
        netlist.connect(vsc, 2, dc_bus).unwrap();
        netlist.connect(vsc, 3, g_dc).unwrap();
        let capacitor = netlist.add_element(ElementData::capacitor(0.01));
        netlist.connect(capacitor, 0, dc_bus).unwrap();
        netlist.connect(capacitor, 1, g_dc).unwrap();
        let resistor = netlist.add_element(ElementData::resistor(1000.0));
        netlist.connect(resistor, 0, dc_bus).unwrap();
        netlist.connect(resistor, 1, g_dc).unwrap();
        (netlist, vsc, dc_bus, capacitor, resistor)
    }

    #[test]
    fn isolated_converter_sides_share_one_cluster() {
        let (netlist, vsc, dc_bus, _, _) = isolated_dc_converter();
        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        assert_eq!(compiled.topology.islands.len(), 2, "AC and DC islands");
        assert_eq!(compiled.clusters.len(), 1, "one block per channel");
        assert_eq!(compiled.topology.cluster_islands[0].len(), 2);
        assert_eq!(compiled.element(vsc).unwrap().cluster, Some(0));
        // Both blocks exist and neither is skipped.
        assert_eq!(compiled.blocks.len(), 2);
        assert_eq!(compiled.skipped_blocks, 0);
        // The DC current unknown has a KCL row on the isolated DC island.
        let element = compiled.element(vsc).unwrap();
        let column = element.group_current_local_start
            + element.terminal_current_local[2].expect("dc+ carries a current");
        let block = compiled.block(0, Channel::Dc).expect("the DC block exists");
        assert!(column < block.x_len);
        assert!(
            block.kcl_stamps.iter().any(|stamp| stamp.col == column),
            "the DC terminal current must be stamped into the KCL row"
        );
        let dc_node = compiled.topology.node_index[dc_bus.index as usize].expect("dc bus node");
        assert!(
            !compiled.topology.is_reference(dc_node),
            "the preferred DC ground is the reference, not the bus"
        );
    }

    #[test]
    fn every_element_terminal_shares_one_cluster() {
        let (netlist, _, _, _, _) = isolated_dc_converter();
        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        for (index, _) in netlist.elements.iter() {
            let element = compiled
                .element(ElementId::new(index))
                .expect("compiled element");
            let mapping = &compiled.topology.terminal_node[index as usize];
            assert!(
                mapping
                    .iter()
                    .all(|node| Some(compiled.topology.nodes[*node as usize].cluster)
                        == element.cluster),
                "element {index} spans clusters"
            );
        }
    }

    #[test]
    fn generator_with_an_unconnected_phase_compiles() {
        let mut netlist = Netlist::new();
        let g = reference_node(&mut netlist);
        let bus_a = netlist.add_node();
        let bus_b = netlist.add_node();
        let generator = netlist.add_element(ElementData::generator(Generator::new(
            3,
            1.0,
            1,
            1.0e4,
            0.0,
            0.0,
            0.0,
            0.0,
            314.1592653589793,
        )));
        // Phase 0 (terminals 0 and 1) stays unconnected: its private nodes form
        // their own island inside the generator's cluster.
        for (terminal, node) in [(2, bus_a), (3, g), (4, bus_b), (5, g)] {
            netlist.connect(generator, terminal, node).unwrap();
        }
        for bus in [bus_a, bus_b] {
            let load = netlist.add_element(ElementData::resistor(10.0));
            netlist.connect(load, 0, bus).unwrap();
            netlist.connect(load, 1, g).unwrap();
        }
        let compiled = compile(&netlist, [false, false], 1).expect("compiles");
        assert_eq!(compiled.topology.islands.len(), 2, "the unwired phase");
        assert_eq!(compiled.clusters.len(), 1);
        assert_eq!(compiled.element(generator).unwrap().cluster, Some(0));
        // The unwired phase still owns a group current and a KCL stamp on the
        // private island's non-reference node.
        let element = compiled.element(generator).unwrap();
        let column = element.group_current_local_start
            + element.terminal_current_local[0].expect("phase 0 current");
        let block = compiled.block(0, Channel::Ac).expect("the AC block exists");
        assert!(
            block.kcl_stamps.iter().any(|stamp| stamp.col == column),
            "the unwired phase current must reach its private island's KCL row"
        );
    }
}
