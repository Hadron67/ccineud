//! `World`: the composition root.
//!
//! It owns the netlist, the configuration, the event table and the three
//! products (`Compiled`, `Numeric`, `State`), and exposes the lifecycle,
//! editing, advancing and snapshot entry points. Rebuild and invalidation
//! decisions are made automatically from the accumulated per-block
//! [`DirtyLevel`] record; the caller never declares them.

pub mod advance;
pub mod archive;
mod dirty;
pub mod edit;
#[cfg(test)]
mod invariants;

pub use advance::{Event, StepReport};
pub use archive::StateBlob;
pub use edit::EditReport;

use self::dirty::Dirty;
use crate::compile::{self, Compiled, Layout};
use crate::config::Config;
use crate::diag::{has_error, Code, Diagnostic, Diagnostics};
use crate::ids::{ElementId, NodeId};
use crate::model::{ElementData, Netlist};
use crate::run::{RunWorkspace, State};
use crate::snapshot::Snapshot;
use crate::solve::{BuildCtx, Numeric};

/// Failure level accumulated by edits, events and the frequency update,
/// ordered so that `max` is the join.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum DirtyLevel {
    /// Nothing needs to be redone.
    #[default]
    None = 0,
    /// Only `Data` source values changed.
    Rhs = 1,
    /// `K`/`C` coefficients changed; numeric factorisation and `H_y` are stale.
    Numeric = 2,
    /// Structure changed; compilation, numbering and factors are stale.
    Structure = 3,
}

impl DirtyLevel {
    /// Whether a numeric rebuild is needed.
    pub fn needs_numeric(self) -> bool {
        self >= DirtyLevel::Numeric
    }
}

impl std::fmt::Display for DirtyLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DirtyLevel::None => f.write_str("none"),
            DirtyLevel::Rhs => f.write_str("rhs"),
            DirtyLevel::Numeric => f.write_str("numeric"),
            DirtyLevel::Structure => f.write_str("structure"),
        }
    }
}

/// Read-only summary of the simulation state.
#[derive(Clone, Debug, PartialEq)]
pub struct StateInfo {
    /// Current time.
    pub t: f64,
    /// Current step size.
    pub dt: f64,
    /// Current scheme.
    pub scheme: crate::scheme::Scheme,
    /// Reference angular frequency.
    pub omega: f64,
    /// Reference phase angle.
    pub phi: f64,
    /// Structural version.
    pub topo_epoch: u32,
    /// Accumulated dirty level (the maximum over the blocks).
    pub dirty: DirtyLevel,
    /// Whether edits are waiting for `finish_edits`.
    pub edits_pending: bool,
    /// Accepted step counter.
    pub step_count: u64,
    /// Rejected step counter.
    pub rejected_steps: u64,
    /// Numeric refactorisation counter.
    pub refactorizations: u64,
    /// Per-element frequency reports of the current step (the inputs of the
    /// weighted reference-frequency average); empty when nothing reports.
    pub frequencies: Vec<crate::run::FreqSample>,
}

/// Information returned by `load`.
#[derive(Clone, Debug)]
pub struct ModelInfo {
    /// Structural version after loading.
    pub topo_epoch: u32,
    /// Occupied node slots in ascending order.
    pub nodes: Vec<Option<NodeId>>,
    /// Occupied element slots in ascending order.
    pub elements: Vec<Option<crate::ids::ElementId>>,
    /// Number of blocks after compilation.
    pub blocks: u32,
    /// Number of skipped blocks.
    pub skipped_blocks: u32,
}

/// The simulation world.
#[derive(Debug)]
pub struct World {
    netlist: Netlist,
    config: Config,
    events: Vec<Event>,
    topo_epoch: u32,
    numbering_version: u32,
    /// Invalidation accumulated by edits, events and the frequency update.
    dirty: Dirty,
    edits_pending: bool,
    compiled: Compiled,
    numeric: Option<Numeric>,
    state: State,
    workspace: RunWorkspace,
    snapshot: Snapshot,
    snapshot_dirty: bool,
    next_omega_update: f64,
    implicit_until: f64,
    pending_warnings: Diagnostics,
}

impl World {
    /// Creates an empty world.
    ///
    /// The empty netlist has no unknowns, so no numeric product exists until a
    /// netlist is loaded or built by editing.
    pub fn new(config: Config) -> World {
        let netlist = Netlist::new();
        // The empty netlist always compiles; fall back to the explicit empty
        // product instead of panicking if that invariant ever regresses.
        let compiled = match compile::compile(&netlist, [false, false], 0) {
            Ok(compiled) => compiled,
            Err(diagnostics) => {
                debug_assert!(
                    false,
                    "the empty netlist failed to compile: {diagnostics:?}"
                );
                Compiled::empty(0, 0)
            }
        };
        let state = State::blank(&compiled, &config, 0);
        World {
            netlist,
            events: Vec::new(),
            topo_epoch: 0,
            numbering_version: 0,
            dirty: Dirty::default(),
            edits_pending: false,
            workspace: RunWorkspace::new(&compiled),
            snapshot: Snapshot::new(&compiled),
            snapshot_dirty: true,
            next_omega_update: config.omega_update_interval,
            implicit_until: 0.0,
            numeric: None,
            state,
            compiled,
            config,
            pending_warnings: Vec::new(),
        }
    }

    /// Structural check of an external netlist, without creating a world.
    ///
    /// Uses the empty initial-value plan. Pass the configuration's channel
    /// flags to [`World::check_with`] to check exactly the blocks `load` will
    /// build.
    pub fn check(netlist: &Netlist) -> Diagnostics {
        compile::check(netlist)
    }

    /// Structural check with the initial-value plan's channel flags, matching
    /// the block-skip decision `load` would take for the same netlist.
    pub fn check_with(netlist: &Netlist, init_channels: compile::InitChannels) -> Diagnostics {
        compile::check_with(netlist, init_channels)
    }

    /// Configuration.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Replaces the runtime-tunable part of the configuration.
    ///
    /// Construction-time fields cannot change after the world is built:
    /// `step_levels` fixes the current `State.dt`, `omega_ref` is the initial
    /// reference frequency and `init` participates in the compiled block-skip
    /// decision. When one of them differs this returns `ConfigImmutable` and
    /// leaves the world untouched; so does an invalid configuration or a
    /// shrinking `event_capacity` below the current event count.
    ///
    /// Runtime fields are `atol`, `rtol`, `max_iter`, `max_attempts`,
    /// `implicit_euler_window`, `omega_update_interval`, `h_mode` and a
    /// non-shrinking `event_capacity`. Changing `h_mode` marks every block
    /// numeric-stale so the next `ensure_numeric` rebuilds the sensitivity
    /// storage; changing `omega_update_interval` re-arms the next frequency
    /// update at `t + interval`.
    pub fn set_config(&mut self, config: Config) -> Result<(), Diagnostics> {
        self.ensure_not_editing()?;
        let config_diagnostics = config.validate();
        if has_error(&config_diagnostics) {
            return Err(config_diagnostics);
        }
        let immutable = |field: &str| {
            vec![
                Diagnostic::error(Code::ConfigImmutable).with_message(format!(
                    "configuration field is fixed at construction: {field}"
                )),
            ]
        };
        if config.sorted_levels() != self.config.sorted_levels() {
            return Err(immutable("step_levels"));
        }
        if config.omega_ref != self.config.omega_ref {
            return Err(immutable("omega_ref"));
        }
        if config.init != self.config.init {
            return Err(immutable("init"));
        }
        if config.event_capacity < self.events.len() {
            return Err(vec![Diagnostic::error(Code::EventTableInvalid)
                .with_message(
                    "event capacity is smaller than the current event table",
                )]);
        }
        if config.h_mode != self.config.h_mode {
            self.mark_all_numeric_dirty();
        }
        if config.omega_update_interval != self.config.omega_update_interval {
            self.next_omega_update = self.state.t + config.omega_update_interval;
        }
        self.config = config;
        Ok(())
    }

    /// Read-only netlist.
    pub fn netlist(&self) -> &Netlist {
        &self.netlist
    }

    /// Replaces the whole netlist atomically.
    pub fn load(&mut self, netlist: Netlist) -> Result<ModelInfo, Diagnostics> {
        let config_diagnostics = self.config.validate();
        if has_error(&config_diagnostics) {
            return Err(config_diagnostics);
        }
        let version = self.numbering_version.wrapping_add(1);
        let compiled = compile::compile(
            &netlist,
            self.config.init.channels,
            self.topo_epoch.wrapping_add(1),
        )?
        .with_numbering_version(version);
        let plan_diagnostics = crate::run::validate_initial_plan(&compiled, &self.config.init);
        if has_error(&plan_diagnostics) {
            return Err(plan_diagnostics);
        }
        let state = State::new(&compiled, &self.config, version)?;
        let info = ModelInfo {
            topo_epoch: self.topo_epoch.wrapping_add(1),
            nodes: occupied_nodes(&netlist),
            elements: occupied_elements(&netlist),
            blocks: compiled.blocks.len() as u32,
            skipped_blocks: compiled.skipped_blocks,
        };
        self.netlist = netlist;
        self.events.clear();
        self.topo_epoch = self.topo_epoch.wrapping_add(1);
        self.numbering_version = version;
        self.dirty.clear();
        self.edits_pending = false;
        self.workspace = RunWorkspace::new(&compiled);
        self.snapshot = Snapshot::new(&compiled);
        self.snapshot_dirty = true;
        self.numeric = None;
        self.state = state;
        self.compiled = compiled;
        self.implicit_until = self.state.t;
        self.next_omega_update = self.state.t + self.config.omega_update_interval;
        self.pending_warnings.clear();
        Ok(info)
    }

    /// Commits the edits accumulated so far.
    pub fn finish_edits(&mut self) -> Result<EditReport, Diagnostics> {
        edit::finish_edits(self)
    }

    /// Compacts the netlist and remaps every handle.
    pub fn compact(&mut self) -> Result<crate::model::Remap, Diagnostics> {
        edit::compact(self)
    }

    /// Resets the simulation state and the event table.
    ///
    /// The initial-value plan is validated *before* anything is applied, so an
    /// invalid plan leaves the world untouched. Returns `EditsPending` while
    /// edits are pending, like every other state-changing entry point.
    pub fn reset(&mut self) -> Result<(), Diagnostics> {
        self.ensure_not_editing()?;
        let config_diagnostics = self.config.validate();
        if has_error(&config_diagnostics) {
            return Err(config_diagnostics);
        }
        let version = self.numbering_version.wrapping_add(1);
        // Reset a clone and only swap it in on success, so a failure cannot
        // leave a half-reset state. The plan is validated leniently, exactly
        // like `finish_edits`: an entry whose target was deleted by a later
        // edit is skipped, while non-finite values and undeclared channels
        // still fail.
        let mut state = self.state.clone();
        state.reset(&self.compiled, &self.config, version)?;
        self.state = state;
        self.numbering_version = version;
        self.compiled.numbering_version = version;
        self.events.clear();
        self.state.event_cursor = 0;
        self.numeric = None;
        self.dirty.clear();
        self.snapshot_dirty = true;
        self.implicit_until = self.state.t;
        self.next_omega_update = self.state.t + self.config.omega_update_interval;
        self.pending_warnings.clear();
        Ok(())
    }

    /// Read-only layout.
    pub fn layout(&self) -> Result<&Layout, Diagnostics> {
        self.ensure_not_editing()?;
        Ok(&self.compiled.layout)
    }

    /// Current snapshot.
    pub fn snapshot(&mut self) -> Result<&Snapshot, Diagnostics> {
        self.ensure_not_editing()?;
        if self.snapshot_dirty || self.state.columns_dirty {
            if self.state.columns_dirty {
                self.refresh_columns();
            }
            self.snapshot
                .refresh(&self.compiled, &self.state, &self.pending_warnings);
            self.snapshot_dirty = false;
        }
        Ok(&self.snapshot)
    }

    /// State summary.
    pub fn state(&self) -> StateInfo {
        StateInfo {
            t: self.state.t,
            dt: self.state.dt,
            scheme: self.state.scheme,
            omega: self.state.omega,
            phi: self.state.phi,
            topo_epoch: self.topo_epoch,
            dirty: self.dirty.level(),
            edits_pending: self.edits_pending,
            step_count: self.state.step_count,
            rejected_steps: self.state.rejected_steps,
            refactorizations: self.state.refactorizations,
            frequencies: crate::run::frequency_samples(&self.compiled, &self.state),
        }
    }

    /// Rebuilds the snapshot columns from the current state.
    fn refresh_columns(&mut self) {
        crate::interface::gather_measurements(
            &self.compiled,
            &self.state.x_dc,
            &self.state.x_ac,
            &mut self.workspace.y0,
        );
        let y = self.workspace.y0.clone();
        let step = crate::interface::OutputStep {
            t: self.state.t,
            dt: self.state.dt,
            scheme: self.state.scheme,
            omega: self.state.omega,
            phi: self.state.phi,
        };
        let mut warnings = Diagnostics::new();
        crate::interface::evaluate_outputs(
            &mut self.workspace.interface,
            &self.compiled,
            &self.netlist,
            step,
            &self.state.u,
            &self.state.u_prev,
            &y,
            &self.state.y_prev,
            &self.state.x_dc,
            &self.state.x_ac,
            &mut self.state.columns,
            &mut warnings,
        );
        self.state.warnings = warnings;
        self.state.columns_dirty = false;
    }

    pub(crate) fn ensure_not_editing(&self) -> Result<(), Diagnostics> {
        if self.edits_pending {
            Err(vec![Diagnostic::error(Code::EditsPending)
                .with_message("edits are pending; call finish_edits first")])
        } else {
            Ok(())
        }
    }

    /// Rejects a state whose numbering does not match the compiled product.
    ///
    /// The state may only be advanced against the numbering it was created
    /// for; carrying `x`/`u` into another numbering would silently reinterpret
    /// slots.
    pub(crate) fn ensure_numbering(&self) -> Result<(), Diagnostics> {
        if self.state.numbering_version != self.compiled.numbering_version {
            Err(vec![Diagnostic::error(Code::StateVersionMismatch)
                .with_message(
                    "state and compiled numbering versions differ",
                )])
        } else {
            Ok(())
        }
    }

    /// Accumulates one graded edit and arms the edit gate.
    ///
    /// A structural change invalidates the whole compilation; a numeric or
    /// right-hand-side change is recorded on the blocks of the edited
    /// element's cluster.
    pub(crate) fn mark_edit(&mut self, element: Option<ElementId>, level: DirtyLevel) {
        self.edits_pending = true;
        match level {
            DirtyLevel::Structure => self.dirty.mark_structure(),
            DirtyLevel::Numeric | DirtyLevel::Rhs => {
                if let Some(element) = element {
                    self.mark_element_dirty(element, level);
                }
            }
            DirtyLevel::None => {}
        }
    }

    /// Joins `level` into the blocks of one element's cluster.
    ///
    /// The level is recorded even when a block is skipped: the report still
    /// describes the edit, while `ensure_numeric` rebuilds only live blocks.
    /// Also used for events, which invalidate without arming the edit gate.
    fn mark_element_dirty(&mut self, element: ElementId, level: DirtyLevel) {
        let Some(cluster) = self
            .compiled
            .element(element)
            .and_then(|compiled| compiled.cluster)
        else {
            return;
        };
        for channel in crate::model::Channel::ALL {
            self.dirty.join(cluster, channel, level);
        }
    }

    /// Marks every live AC block numeric-stale; a frequency change only
    /// affects the AC coefficients.
    pub(crate) fn mark_omega_dirty(&mut self) {
        for (cluster_index, cluster) in self.compiled.clusters.iter().enumerate() {
            if cluster.blocks[crate::model::Channel::Ac.index()].is_some() {
                self.dirty.join(
                    cluster_index as u32,
                    crate::model::Channel::Ac,
                    DirtyLevel::Numeric,
                );
            }
        }
    }

    /// Marks every live block numeric-stale. Used when a configuration change
    /// invalidates the sensitivity storage for both channels.
    pub(crate) fn mark_all_numeric_dirty(&mut self) {
        for (cluster_index, cluster) in self.compiled.clusters.iter().enumerate() {
            for channel in crate::model::Channel::ALL {
                if cluster.blocks[channel.index()].is_some() {
                    self.dirty
                        .join(cluster_index as u32, channel, DirtyLevel::Numeric);
                }
            }
        }
    }

    pub(crate) fn config_ref(&self) -> &Config {
        &self.config
    }

    pub(crate) fn state_ref(&self) -> &State {
        &self.state
    }

    pub(crate) fn state_mut(&mut self) -> &mut State {
        &mut self.state
    }

    pub(crate) fn compiled_ref(&self) -> &Compiled {
        &self.compiled
    }

    pub(crate) fn netlist_mut(&mut self) -> &mut Netlist {
        &mut self.netlist
    }

    /// Ensures the numeric product exists for the current state.
    pub(crate) fn ensure_numeric(&mut self) -> Result<(), Diagnostics> {
        self.ensure_numbering()?;
        let build = BuildCtx {
            dt: self.state.dt,
            scheme: self.state.scheme,
            omega: self.state.omega,
        };
        if self.numeric.is_none() {
            self.numeric = Some(Numeric::build_with(
                &self.compiled,
                &self.netlist,
                build,
                self.config.h_mode,
            )?);
            self.dirty.clear();
            return Ok(());
        }
        let needs_full = {
            let numeric = self.numeric.as_ref().expect("checked");
            numeric.dt != build.dt || numeric.scheme != build.scheme
        };
        if needs_full {
            self.numeric = Some(Numeric::build_with(
                &self.compiled,
                &self.netlist,
                build,
                self.config.h_mode,
            )?);
            self.dirty.clear();
            return Ok(());
        }
        // Edits are gated and structural events recompile before returning, so
        // a structural invalidation must never reach this point.
        debug_assert!(
            !self.dirty.is_structure(),
            "a structural rebuild must run before the numeric one"
        );
        // An omega change only redoes the AC blocks; note it before taking the
        // queued blocks so both sources land in one rebuild.
        let omega_changed = self
            .numeric
            .as_ref()
            .is_some_and(|numeric| numeric.omega != build.omega);
        if omega_changed {
            self.mark_omega_dirty();
        }
        // A skipped block has nothing to rebuild; its entry is just consumed.
        let live: std::collections::BTreeSet<(u32, crate::model::Channel)> = self
            .dirty
            .take_numeric()
            .into_iter()
            .filter(|&(cluster, channel)| self.compiled.block(cluster, channel).is_some())
            .collect();
        if !live.is_empty() {
            let numeric = self.numeric.as_mut().expect("checked");
            numeric.rebuild_blocks(&self.compiled, &self.netlist, build, &live)?;
            self.state.refactorizations += 1;
        }
        if let Some(numeric) = self.numeric.as_mut() {
            numeric.omega = build.omega;
        }
        Ok(())
    }

    /// Drops the entries after a full rebuild.
    pub(crate) fn clear_dirty(&mut self) {
        self.dirty.clear();
    }

    /// Drops the right-hand-side entries, which need no rebuild.
    pub(crate) fn clear_rhs_dirty(&mut self) {
        self.dirty.clear_rhs();
    }

    pub(crate) fn events_ref(&self) -> &[Event] {
        &self.events
    }

    pub(crate) fn events_mut(&mut self) -> &mut Vec<Event> {
        &mut self.events
    }

    pub(crate) fn event_cursor(&self) -> usize {
        self.state.event_cursor
    }

    pub(crate) fn set_event_cursor(&mut self, cursor: usize) {
        self.state.event_cursor = cursor;
    }

    pub(crate) fn implicit_until(&self) -> f64 {
        self.implicit_until
    }

    pub(crate) fn set_implicit_until(&mut self, until: f64) {
        self.implicit_until = until;
    }

    pub(crate) fn next_omega_update(&self) -> f64 {
        self.next_omega_update
    }

    pub(crate) fn set_next_omega_update(&mut self, next: f64) {
        self.next_omega_update = next;
    }

    pub(crate) fn take_pending_warnings(&mut self) -> Diagnostics {
        core::mem::take(&mut self.pending_warnings)
    }

    pub(crate) fn push_warning(&mut self, warning: Diagnostic) {
        self.pending_warnings.push(warning);
    }

    pub(crate) fn set_snapshot_dirty(&mut self) {
        self.snapshot_dirty = true;
    }

    /// Marks both the snapshot view and its element-column buffer stale.
    ///
    /// Edits can change parameters that `outputs` reads (for example a
    /// converter's reactive set point), so a commit outside a step must
    /// recompute the columns, not only re-copy them.
    pub(crate) fn mark_snapshot_stale(&mut self) {
        self.snapshot_dirty = true;
        self.state.columns_dirty = true;
    }

    pub(crate) fn resize_products(&mut self) {
        self.workspace = RunWorkspace::new(&self.compiled);
        self.snapshot = Snapshot::new(&self.compiled);
        self.snapshot_dirty = true;
        self.numeric = None;
        self.dirty.clear();
    }

    pub(crate) fn set_compiled(&mut self, compiled: Compiled) {
        self.compiled = compiled;
    }

    /// Mutable access to the product, used when a rebuild moves the unchanged
    /// clusters' symbolic LU out of it (see [`crate::compile::compile_reusing`]).
    pub(crate) fn compiled_mut(&mut self) -> &mut Compiled {
        &mut self.compiled
    }

    pub(crate) fn set_numbering_version(&mut self, version: u32) {
        self.numbering_version = version;
    }

    pub(crate) fn numbering_version(&self) -> u32 {
        self.numbering_version
    }

    pub(crate) fn dirty_level(&self) -> DirtyLevel {
        self.dirty.level()
    }

    pub(crate) fn set_edits_pending(&mut self, pending: bool) {
        self.edits_pending = pending;
    }

    pub(crate) fn edits_pending_value(&self) -> bool {
        self.edits_pending
    }

    pub(crate) fn replace_config(&mut self, config: Config) {
        self.config = config;
    }

    pub(crate) fn topo_epoch_value(&self) -> u32 {
        self.topo_epoch
    }

    pub(crate) fn set_topo_epoch(&mut self, epoch: u32) {
        self.topo_epoch = epoch;
    }

    pub(crate) fn replace_netlist(&mut self, netlist: Netlist) {
        self.netlist = netlist;
    }

    /// Element data of a live element.
    pub(crate) fn element_data(&self, element: crate::ids::ElementId) -> Option<&ElementData> {
        self.netlist
            .elements
            .get(element.index)
            .map(|value| &value.data)
    }
}

fn occupied_nodes(netlist: &Netlist) -> Vec<Option<NodeId>> {
    let mut result = vec![None; netlist.nodes.capacity()];
    for (index, _) in netlist.nodes.iter() {
        result[index as usize] = Some(NodeId::new(index));
    }
    result
}

fn occupied_elements(netlist: &Netlist) -> Vec<Option<crate::ids::ElementId>> {
    let mut result = vec![None; netlist.elements.capacity()];
    for (index, _) in netlist.elements.iter() {
        result[index as usize] = Some(crate::ids::ElementId::new(index));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{HMode, InitTarget, InitialPlan, InitialValue, Segment};
    use crate::ids::NodeId;
    use crate::linalg::Mat;
    use crate::model::{ElementData, Generator, Waveform};
    use crate::scheme::Scheme;

    fn test_config() -> Config {
        Config {
            step_levels: vec![0.1, 0.05],
            atol: 1e-10,
            rtol: 1e-10,
            max_iter: 40,
            omega_ref: 0.0,
            ..Config::default()
        }
    }

    fn rc_netlist() -> Netlist {
        let mut netlist = Netlist::new();
        let g = netlist.add_node();
        netlist.set_preferred_reference(g, true).unwrap();
        let a = netlist.add_node();
        let b = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(
            Some(Waveform::Const(0.0)),
            None,
        ));
        netlist.connect(source, 0, a).unwrap();
        netlist.connect(source, 1, g).unwrap();
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a).unwrap();
        netlist.connect(resistor, 1, b).unwrap();
        let capacitor = netlist.add_element(ElementData::capacitor(1.0));
        netlist.connect(capacitor, 0, b).unwrap();
        netlist.connect(capacitor, 1, g).unwrap();
        netlist
    }

    fn rc_config() -> Config {
        Config {
            init: InitialPlan {
                channels: [true, false],
                values: vec![InitialValue {
                    channel: Some(crate::model::Channel::Dc),
                    target: InitTarget::Node(NodeId::new(2)),
                    segment: Segment::NodeVoltage,
                    index: 0,
                    value: 1.0,
                }],
            },
            ..test_config()
        }
    }

    fn node_value(world: &mut World, node: NodeId) -> f64 {
        let layout = world.layout().expect("layout");
        let index = layout.nodes[node.index as usize].expect("node").snapshot as usize;
        world.snapshot().expect("snapshot").nodes_dc[index]
    }

    #[test]
    fn load_advance_and_snapshot() {
        let mut world = World::new(rc_config());
        let info = world.load(rc_netlist()).expect("loads");
        assert_eq!(info.topo_epoch, 1);
        assert_eq!(info.blocks, 1);
        assert_eq!(info.skipped_blocks, 1);
        assert!(!world.state().edits_pending);
        assert!((node_value(&mut world, NodeId::new(2)) - 1.0).abs() < 1e-12);

        let report = world.advance_for(0.1).expect("advance");
        assert_eq!(report.steps, 1);
        assert_eq!(report.dt, 0.1);
        assert!((world.state().t - 0.1).abs() < 1e-12);
        assert!((node_value(&mut world, NodeId::new(2)) - 20.0 / 21.0).abs() < 1e-10);
    }

    #[test]
    fn set_config_updates_runtime_fields_and_rejects_construction_fields() {
        let mut world = World::new(test_config());
        world.load(rc_netlist()).expect("loads");
        world.advance_for(0.1).expect("advance");

        let mut config = world.config().clone();
        config.atol = 1e-8;
        config.max_iter = 10;
        config.max_attempts = 4;
        config.omega_update_interval = 0.05;
        world
            .set_config(config.clone())
            .expect("runtime knobs change");
        assert_eq!(world.config(), &config);
        assert_eq!(world.next_omega_update(), world.state().t + 0.05);

        // Construction-time fields are rejected without touching the world.
        let mut bad = config.clone();
        bad.step_levels = vec![0.2];
        let error = world.set_config(bad).unwrap_err();
        assert!(error
            .iter()
            .any(|diagnostic| diagnostic.code == Code::ConfigImmutable));
        let mut bad = config.clone();
        bad.omega_ref = 1.0;
        let error = world.set_config(bad).unwrap_err();
        assert!(error
            .iter()
            .any(|diagnostic| diagnostic.code == Code::ConfigImmutable));
        let mut bad = config.clone();
        bad.init.channels[0] = !bad.init.channels[0];
        let error = world.set_config(bad).unwrap_err();
        assert!(error
            .iter()
            .any(|diagnostic| diagnostic.code == Code::ConfigImmutable));
        assert_eq!(world.config(), &config);

        // A sensitivity-mode change invalidates every numeric block.
        let mut config = world.config().clone();
        config.h_mode = HMode::Full;
        world
            .set_config(config.clone())
            .expect("sensitivity mode changes");
        assert_eq!(world.config(), &config);
        assert_eq!(world.state().dirty, DirtyLevel::Numeric);

        // Invalid values are rejected as such, not as immutable fields.
        let mut bad = world.config().clone();
        bad.atol = -1.0;
        let error = world.set_config(bad).unwrap_err();
        assert!(error
            .iter()
            .any(|diagnostic| diagnostic.code == Code::ParamOutOfRange));
    }

    #[test]
    fn set_config_is_gated_while_edits_are_pending() {
        let mut world = World::new(test_config());
        world.load(rc_netlist()).expect("loads");
        world
            .modify_element(crate::ids::ElementId::new(1), ElementData::resistor(2.0))
            .expect("edits");
        let error = world.set_config(world.config().clone()).unwrap_err();
        assert!(error
            .iter()
            .any(|diagnostic| diagnostic.code == Code::EditsPending));
    }

    #[test]
    fn edits_are_gated_and_graded() {
        let mut world = World::new(test_config());
        let g = world.add_node();
        world.set_preferred_reference(g, true).unwrap();
        let a = world.add_node();
        let b = world.add_node();
        let source = world
            .add_element(ElementData::voltage_source(
                Some(Waveform::Const(0.0)),
                None,
            ))
            .unwrap();
        world.connect(source, 0, a).unwrap();
        world.connect(source, 1, g).unwrap();
        let r1 = world.add_element(ElementData::resistor(1.0)).unwrap();
        world.connect(r1, 0, a).unwrap();
        world.connect(r1, 1, b).unwrap();
        let r2 = world.add_element(ElementData::resistor(2.0)).unwrap();
        world.connect(r2, 0, b).unwrap();
        world.connect(r2, 1, g).unwrap();

        assert!(world.layout().is_err());
        assert!(world.advance(0.1).is_err());
        assert!(world.state().edits_pending);
        let report = world.finish_edits().expect("commits");
        assert!(report.structure_changed);
        assert_eq!(report.level, DirtyLevel::Structure);
        let epoch = report.topo_epoch;

        world
            .modify_element(r1, ElementData::resistor(2.0))
            .unwrap();
        let report = world.finish_edits().expect("commits");
        assert_eq!(report.level, DirtyLevel::Numeric);
        assert_eq!(report.topo_epoch, epoch);
        assert!(!report.structure_changed);

        world
            .modify_element(r1, ElementData::resistor(0.0))
            .unwrap();
        let report = world.finish_edits().expect("commits");
        assert_eq!(report.level, DirtyLevel::Structure);
        assert_eq!(report.topo_epoch, epoch + 1);

        world
            .modify_element(
                source,
                ElementData::voltage_source(Some(Waveform::Const(1.0)), None),
            )
            .unwrap();
        let report = world.finish_edits().expect("commits");
        assert_eq!(report.level, DirtyLevel::Rhs);
        assert_eq!(report.topo_epoch, epoch + 1, "an RHS edit keeps the epoch");
        assert!(!report.structure_changed);
    }

    #[test]
    fn interface_parameter_change_is_not_a_rebuild() {
        let mut world = World::new(test_config());
        let g = world.add_node();
        world.set_preferred_reference(g, true).unwrap();
        let a = world.add_node();
        let generator = world
            .add_element(ElementData::generator(Generator::new(
                1, 1.0, 1, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0,
            )))
            .unwrap();
        world.connect(generator, 0, a).unwrap();
        world.connect(generator, 1, g).unwrap();
        let resistor = world.add_element(ElementData::resistor(1.0)).unwrap();
        world.connect(resistor, 0, a).unwrap();
        world.connect(resistor, 1, g).unwrap();
        world.finish_edits().unwrap();
        let epoch = world.state().topo_epoch;

        world
            .modify_element(
                generator,
                ElementData::generator(Generator::new(1, 1.0, 1, 2.0, 0.0, 0.0, 0.0, 1.0, 1.0)),
            )
            .unwrap();
        let report = world.finish_edits().expect("commits");
        assert_eq!(report.level, DirtyLevel::None);
        assert_eq!(report.topo_epoch, epoch);
    }

    #[test]
    fn structural_edit_carries_the_state() {
        let mut world = World::new(rc_config());
        world.load(rc_netlist()).unwrap();
        world.advance_for(0.2).unwrap();
        let before = node_value(&mut world, NodeId::new(2));
        assert!((before - 1.0).abs() > 1e-3);

        // Add a branch between `a` and `b`: structural, but the node voltage
        // must survive.
        let extra = world.add_element(ElementData::resistor(1000.0)).unwrap();
        world.connect(extra, 0, NodeId::new(1)).unwrap();
        world.connect(extra, 1, NodeId::new(2)).unwrap();
        let report = world.finish_edits().expect("commits");
        assert!(report.structure_changed);
        let after = node_value(&mut world, NodeId::new(2));
        assert_eq!(before.to_bits(), after.to_bits());
        assert_eq!(world.state().step_count, 2);
    }

    #[test]
    fn events_replace_an_element_at_the_boundary() {
        let mut world = World::new(rc_config());
        world.load(rc_netlist()).unwrap();
        let source = crate::ids::ElementId::new(0);
        world
            .set_events(vec![Event {
                time: 0.05,
                element: source,
                data: ElementData::voltage_source(Some(Waveform::Const(1.0)), None),
            }])
            .unwrap();
        assert_eq!(world.next_event_time(), Some(0.05));
        let report = world.advance_for(0.1).expect("advance");
        assert_eq!(report.events_applied, 1);
        assert!((world.state().t - 0.1).abs() < 1e-12);
        // The DC voltage source pins node `a` to 1 V after the event.
        let layout = world.layout().unwrap();
        let a_slot = layout.nodes[1].unwrap().snapshot as usize;
        let value = world.snapshot().unwrap().nodes_dc[a_slot];
        assert!((value - 1.0).abs() < 1e-10);

        // Invalid tables are rejected.
        let mut world = World::new(test_config());
        world.load(rc_netlist()).unwrap();
        let error = world
            .set_events(vec![
                Event {
                    time: 0.2,
                    element: source,
                    data: ElementData::resistor(1.0),
                },
                Event {
                    time: 0.1,
                    element: source,
                    data: ElementData::resistor(1.0),
                },
            ])
            .unwrap_err();
        assert!(error
            .iter()
            .any(|diagnostic| diagnostic.code == Code::EventTableInvalid));
    }

    #[test]
    fn compact_remaps_handles_and_keeps_state() {
        let mut world = World::new(rc_config());
        world.load(rc_netlist()).unwrap();
        world.advance_for(0.2).unwrap();
        let before = node_value(&mut world, NodeId::new(2));
        let remap = world.compact().expect("compacts");
        let new_b = remap.node(2).expect("node survives");
        let after = node_value(&mut world, new_b);
        assert_eq!(before.to_bits(), after.to_bits());
        assert_eq!(world.state().step_count, 2);
    }

    #[test]
    fn reset_restores_the_initial_plan() {
        let mut world = World::new(rc_config());
        world.load(rc_netlist()).unwrap();
        world.advance_for(0.2).unwrap();
        world.reset().expect("reset");
        assert_eq!(world.state().t, 0.0);
        assert_eq!(world.state().step_count, 0);
        assert!((node_value(&mut world, NodeId::new(2)) - 1.0).abs() < 1e-12);
        world.advance_for(0.1).unwrap();
        assert!((node_value(&mut world, NodeId::new(2)) - 20.0 / 21.0).abs() < 1e-10);
    }

    #[test]
    fn advancing_with_a_mismatched_numbering_is_rejected() {
        let mut world = World::new(rc_config());
        world.load(rc_netlist()).unwrap();
        world.advance_for(0.1).unwrap();
        let t = world.state().t;
        let steps = world.state().step_count;
        // Simulate a state carried over from another numbering (the import /
        // carry-over path that has no structural check of its own).
        let version = world.compiled_ref().numbering_version;
        world.state_mut().numbering_version = version.wrapping_add(1);

        let error = world.advance_for(0.1).expect_err("mismatch is rejected");
        assert_eq!(error[0].code, Code::StateVersionMismatch);
        assert_eq!(world.state().t, t);
        assert_eq!(world.state().step_count, steps);

        let error = world.step().expect_err("mismatch is rejected");
        assert_eq!(error[0].code, Code::StateVersionMismatch);
        assert_eq!(world.state().t, t);
    }

    #[test]
    fn reset_rejects_an_invalid_plan_and_keeps_the_state() {
        let mut world = World::new(rc_config());
        world.load(rc_netlist()).unwrap();
        world.advance_for(0.2).unwrap();
        let t = world.state().t;
        let steps = world.state().step_count;
        let version = world.state_ref().numbering_version;
        let value = node_value(&mut world, NodeId::new(2));

        let mut config = world.config_ref().clone();
        config.init.values[0].value = f64::NAN;
        world.replace_config(config);
        let error = world.reset().expect_err("invalid plan");
        assert!(error.iter().any(|item| item.code == Code::ParamNonFinite));
        // Nothing was applied: the state keeps running from where it was.
        assert_eq!(world.state().t, t);
        assert_eq!(world.state().step_count, steps);
        assert_eq!(world.state_ref().numbering_version, version);
        assert_eq!(node_value(&mut world, NodeId::new(2)), value);
    }

    #[test]
    fn reset_is_gated_while_edits_are_pending() {
        let mut world = World::new(rc_config());
        world.load(rc_netlist()).unwrap();
        world
            .modify_element(crate::ids::ElementId::new(1), ElementData::resistor(2.0))
            .unwrap();
        let error = world.reset().expect_err("gated");
        assert_eq!(error[0].code, Code::EditsPending);
        world.finish_edits().unwrap();
        world.reset().expect("reset after the commit");
    }

    fn vsc_world(q_ref: f64) -> (World, crate::ids::ElementId) {
        let mut netlist = Netlist::new();
        let g = netlist.add_node();
        netlist.set_preferred_reference(g, true).unwrap();
        let ac_bus = netlist.add_node();
        let dc_bus = netlist.add_node();
        let grid = netlist.add_element(ElementData::voltage_source(
            None,
            Some(Waveform::Const(1000.0)),
        ));
        netlist.connect(grid, 0, ac_bus).unwrap();
        netlist.connect(grid, 1, g).unwrap();
        let vsc = netlist.add_element(ElementData::vsc(crate::model::Vsc {
            n: 1,
            beta: 1.0e3,
            k_i: 2.0e3,
            tau_i: 2.0e-3,
            p_max: 1.0e6,
            i_max: 1.0e3,
            p_loss: 0.0,
            u_dc_ref: 1000.0,
            q_ref,
            k_aw: 1.0,
        }));
        netlist.connect(vsc, 0, ac_bus).unwrap();
        netlist.connect(vsc, 1, g).unwrap();
        netlist.connect(vsc, 2, dc_bus).unwrap();
        netlist.connect(vsc, 3, g).unwrap();
        let capacitor = netlist.add_element(ElementData::capacitor(0.01));
        netlist.connect(capacitor, 0, dc_bus).unwrap();
        netlist.connect(capacitor, 1, g).unwrap();
        let load = netlist.add_element(ElementData::resistor(1000.0));
        netlist.connect(load, 0, dc_bus).unwrap();
        netlist.connect(load, 1, g).unwrap();
        let config = Config {
            step_levels: vec![2e-4],
            omega_update_interval: 1.0e9,
            init: InitialPlan {
                channels: [true, false],
                values: vec![InitialValue {
                    channel: Some(crate::model::Channel::Dc),
                    target: InitTarget::Node(dc_bus),
                    segment: Segment::NodeVoltage,
                    index: 0,
                    value: 1000.0,
                }],
            },
            ..test_config()
        };
        let mut world = World::new(config);
        world.load(netlist).unwrap();
        (world, vsc)
    }

    fn column_value(world: &mut World, element: crate::ids::ElementId, offset: usize) -> f64 {
        let start = world.layout().unwrap().elements[element.index as usize]
            .as_ref()
            .unwrap()
            .columns
            .as_ref()
            .unwrap()
            .start as usize;
        world.snapshot().unwrap().columns[start + offset]
    }

    #[test]
    fn a_committed_edit_recomputes_the_snapshot_columns() {
        let (mut world, vsc) = vsc_world(0.0);
        world.advance_for(0.2).unwrap();
        assert_eq!(column_value(&mut world, vsc, 1), 0.0, "Q echoes q_ref");

        // Interface-only edit: nothing in `K`/`C` changes, but the `Q` column
        // must reflect the new set point immediately, without a step.
        let mut data = world
            .netlist()
            .elements
            .get(vsc.index)
            .unwrap()
            .data
            .clone();
        if let ElementData::Vsc(ref mut vsc) = data {
            vsc.q_ref = 500.0;
        }
        world.modify_element(vsc, data).unwrap();
        let report = world.finish_edits().unwrap();
        assert_eq!(report.level, DirtyLevel::None);
        assert_eq!(column_value(&mut world, vsc, 1), 500.0);
    }

    #[test]
    fn mutual_network_parameters_are_graded_numerically_and_structurally() {
        let mut world = World::new(test_config());
        let g = world.add_node();
        world.set_preferred_reference(g, true).unwrap();
        let p = world.add_node();
        let s = world.add_node();
        let full = Mat::from_rows(&[&[1.0, 0.5], &[0.5, 1.0]]).unwrap();
        let element = world
            .add_element(ElementData::mutual_network(
                vec![0.1, 0.1],
                1.0,
                full.clone(),
            ))
            .unwrap();
        world.connect(element, 0, p).unwrap();
        world.connect(element, 1, g).unwrap();
        world.connect(element, 2, s).unwrap();
        world.connect(element, 3, g).unwrap();
        let report = world.finish_edits().unwrap();
        assert_eq!(report.level, DirtyLevel::Structure);
        let epoch = report.topo_epoch;

        // Scaling `l0` changes only the coefficients.
        world
            .modify_element(
                element,
                ElementData::mutual_network(vec![0.1, 0.1], 2.0, full.clone()),
            )
            .unwrap();
        let report = world.finish_edits().unwrap();
        assert_eq!(report.level, DirtyLevel::Numeric);
        assert_eq!(report.topo_epoch, epoch);

        // A rank change adds an extra unknown: the declaration changes.
        let rank_one = Mat::from_rows(&[&[1.0, 1.0], &[1.0, 1.0]]).unwrap();
        world
            .modify_element(
                element,
                ElementData::mutual_network(vec![0.1, 0.1], 2.0, rank_one),
            )
            .unwrap();
        let report = world.finish_edits().unwrap();
        assert_eq!(report.level, DirtyLevel::Structure);
        assert!(report.structure_changed);
        assert_eq!(report.topo_epoch, epoch + 1);
    }

    #[test]
    fn failed_load_and_failed_commit_are_transactional() {
        let mut world = World::new(rc_config());
        world.load(rc_netlist()).unwrap();
        let epoch = world.state().topo_epoch;
        let before = format!("{:?}", world.netlist().elements.get(1).unwrap().data);

        // A netlist with two ideal sources in parallel fails the structural loop
        // check; the world keeps its netlist and epoch.
        let mut bad = Netlist::new();
        let g = bad.add_node();
        bad.set_preferred_reference(g, true).unwrap();
        let a = bad.add_node();
        for value in [1.0, 2.0] {
            let source = bad.add_element(ElementData::voltage_source(
                Some(Waveform::Const(value)),
                None,
            ));
            bad.connect(source, 0, a).unwrap();
            bad.connect(source, 1, g).unwrap();
        }
        let error = world.load(bad).unwrap_err();
        assert!(error
            .iter()
            .any(|diagnostic| diagnostic.code == Code::IdealVoltageSourceLoop));
        assert_eq!(world.state().topo_epoch, epoch);
        assert_eq!(
            before,
            format!("{:?}", world.netlist().elements.get(1).unwrap().data)
        );

        // A failing structural commit leaves the product and the epoch alone.
        let bad_element = world.add_element(ElementData::resistor(-1.0)).unwrap();
        let error = world.finish_edits().unwrap_err();
        assert!(error
            .iter()
            .any(|diagnostic| diagnostic.code == Code::ParamOutOfRange));
        assert_eq!(world.state().topo_epoch, epoch);
        assert!(world.state().edits_pending);

        // Dropping the bad element commits normally.
        world.remove_element(bad_element).unwrap();
        let report = world.finish_edits().unwrap();
        assert!(report.structure_changed);
        assert_eq!(report.topo_epoch, epoch + 1);
    }

    #[test]
    fn load_clears_the_event_table() {
        let mut world = World::new(rc_config());
        world.load(rc_netlist()).unwrap();
        world
            .set_events(vec![Event {
                time: 1.0,
                element: crate::ids::ElementId::new(0),
                data: ElementData::voltage_source(Some(Waveform::Const(1.0)), None),
            }])
            .unwrap();
        assert_eq!(world.next_event_time(), Some(1.0));
        world.load(rc_netlist()).unwrap();
        assert_eq!(world.next_event_time(), None);
    }

    #[test]
    fn deleting_an_element_drops_its_event_with_a_warning() {
        let mut world = World::new(rc_config());
        world.load(rc_netlist()).unwrap();
        let resistor = crate::ids::ElementId::new(1);
        world
            .set_events(vec![Event {
                time: 1.0,
                element: resistor,
                data: ElementData::resistor(2.0),
            }])
            .unwrap();
        world.remove_element(resistor).unwrap();
        world.finish_edits().unwrap();
        assert_eq!(world.next_event_time(), None);
        assert!(world
            .snapshot()
            .unwrap()
            .warnings
            .iter()
            .any(|warning| warning.code == Code::EventDropped));
    }

    #[test]
    fn compact_remaps_the_event_table() {
        let mut world = World::new(rc_config());
        world.load(rc_netlist()).unwrap();
        // Leaving a hole in front of the resistor makes `compact` renumber it.
        world.remove_element(crate::ids::ElementId::new(0)).unwrap();
        world.finish_edits().unwrap();
        let resistor = crate::ids::ElementId::new(1);
        world
            .set_events(vec![Event {
                time: 1.0,
                element: resistor,
                data: ElementData::resistor(2.0),
            }])
            .unwrap();
        let remap = world.compact().unwrap();
        let moved = remap.element(1).expect("the resistor survives");
        assert_eq!(moved, crate::ids::ElementId::new(0));
        assert_eq!(
            world.events_ref()[0].element,
            crate::ids::ElementId::new(0),
            "the event follows the remapped handle"
        );
        assert_eq!(world.next_event_time(), Some(1.0));
    }

    #[test]
    fn check_with_matches_load_on_the_skipped_blocks() {
        let mut netlist = rc_netlist();
        // A floating capacitor island has no source and no measurement, so its
        // DC block is skipped unless the initial-value plan declares the
        // channel. `World::check` alone would take the empty plan.
        let a = netlist.add_node();
        let b = netlist.add_node();
        let floating = netlist.add_element(ElementData::capacitor(1.0));
        netlist.connect(floating, 0, a).unwrap();
        netlist.connect(floating, 1, b).unwrap();

        let plain = compile::compile(&netlist, [false, false], 0).unwrap();
        let declared = compile::compile(&netlist, [true, false], 0).unwrap();
        assert_eq!(declared.skipped_blocks + 1, plain.skipped_blocks);

        assert!(World::check(&netlist).is_empty());
        assert!(World::check_with(&netlist, [true, false]).is_empty());

        let mut world = World::new(rc_config());
        let info = world.load(netlist).unwrap();
        assert_eq!(info.skipped_blocks, declared.skipped_blocks);
        assert_eq!(info.blocks as usize, declared.blocks.len());
    }

    #[test]
    fn replay_is_bit_identical() {
        let mut first = World::new(rc_config());
        first.load(rc_netlist()).unwrap();
        let mut second = World::new(rc_config());
        second.load(rc_netlist()).unwrap();
        for _ in 0..5 {
            first.advance_for(0.1).unwrap();
            second.advance_for(0.1).unwrap();
        }
        let a = first.snapshot().unwrap().clone();
        let b = second.snapshot().unwrap().clone();
        assert_eq!(a.nodes_dc, b.nodes_dc);
        assert_eq!(a.branches_dc, b.branches_dc);
        assert_eq!(a.columns, b.columns);
        assert_eq!(a.meta.t.to_bits(), b.meta.t.to_bits());
    }

    #[test]
    fn world_check_reports_structural_errors() {
        let mut netlist = Netlist::new();
        let g = netlist.add_node();
        netlist.set_preferred_reference(g, true).unwrap();
        let a = netlist.add_node();
        let source = netlist.add_element(ElementData::current_source(
            Some(Waveform::Const(1.0)),
            None,
        ));
        netlist.connect(source, 0, a).unwrap();
        netlist.connect(source, 1, g).unwrap();
        let diagnostics = World::check(&netlist);
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == Code::PotentialNotConnected));
    }

    #[test]
    fn reported_frequency_uses_the_measurement_envelope() {
        let mut config = test_config();
        config.step_levels = vec![0.01];
        config.omega_ref = 1.0;
        let mut world = World::new(config);
        let g = world.add_node();
        world.set_preferred_reference(g, true).unwrap();
        let a = world.add_node();
        let generator = world
            .add_element(ElementData::generator(Generator::new(
                1, 1.0, 1, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0,
            )))
            .unwrap();
        world.connect(generator, 0, a).unwrap();
        world.connect(generator, 1, g).unwrap();
        let resistor = world.add_element(ElementData::resistor(1.0)).unwrap();
        world.connect(resistor, 0, a).unwrap();
        world.connect(resistor, 1, g).unwrap();
        world.finish_edits().unwrap();
        world.step().unwrap();
        let frequency = crate::run::reported_frequency(&world.compiled, &world.state)
            .expect("generator reports");
        assert!((frequency - 1.0).abs() < 1e-6);
    }

    #[test]
    fn frequency_update_without_reports_warns() {
        let mut config = rc_config();
        config.omega_update_interval = 0.05;
        let mut world = World::new(config);
        world.load(rc_netlist()).unwrap();
        let report = world.advance_for(0.1).unwrap();
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.code == Code::FrequencyUpdateSkipped));
    }

    #[test]
    fn numeric_edit_only_rebuilds_the_affected_cluster() {
        let mut config = test_config();
        config.init = InitialPlan::default();
        let mut world = World::new(config);
        let mut netlist = Netlist::new();
        // Two independent voltage dividers -> two islands/clusters.
        let mut elements = Vec::new();
        for _ in 0..2 {
            let g = netlist.add_node();
            netlist.set_preferred_reference(g, true).unwrap();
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
            elements.push((source, r1, r2));
        }
        world.load(netlist).expect("loads");
        world.advance_for(0.1).expect("first step");
        let numeric = world.numeric.as_ref().expect("numeric");
        let untouched_before = numeric.clusters[1].k_dc.as_ref().unwrap().values().to_vec();
        let untouched_rebuilds = numeric.clusters[1].rebuilds;

        let (_, r1, _) = elements[0];
        world
            .modify_element(r1, ElementData::resistor(3.0))
            .expect("numeric edit");
        assert_eq!(
            world.dirty.block(0, crate::model::Channel::Dc),
            DirtyLevel::Numeric,
            "only the edited cluster's block is queued"
        );
        assert_eq!(
            world.dirty.block(1, crate::model::Channel::Dc),
            DirtyLevel::None
        );
        let report = world.finish_edits().expect("commits");
        assert_eq!(report.level, DirtyLevel::Numeric);
        world.advance_for(0.1).expect("second step");

        let numeric = world.numeric.as_ref().expect("numeric");
        let untouched_after = numeric.clusters[1].k_dc.as_ref().unwrap().values();
        assert_eq!(untouched_before, untouched_after);
        assert_eq!(numeric.clusters[1].rebuilds, untouched_rebuilds);
        assert!(numeric.clusters[0].rebuilds[0] > 1);
        assert!(world.dirty.is_empty(), "the step consumes the record");
    }

    /// Two independent voltage dividers, hence two clusters; the second one
    /// carries a parallel branch, so the two clusters' patterns differ and a
    /// cluster index can be attributed to one of them through `r1`.
    fn two_divider_netlist() -> (Netlist, Vec<(NodeId, NodeId)>, Vec<crate::ids::ElementId>) {
        let mut netlist = Netlist::new();
        let mut nodes = Vec::new();
        let mut elements = Vec::new();
        for extra_branch in [false, true] {
            let g = netlist.add_node();
            netlist.set_preferred_reference(g, true).unwrap();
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

    fn cluster_of(world: &World, element: crate::ids::ElementId) -> usize {
        world
            .compiled_ref()
            .element(element)
            .and_then(|element| element.cluster)
            .expect("cluster") as usize
    }

    #[test]
    fn a_structural_edit_reuses_the_untouched_cluster_symbolic() {
        let mut config = test_config();
        config.init = InitialPlan::default();
        let mut world = World::new(config);
        let (netlist, nodes, elements) = two_divider_netlist();
        world.load(netlist).expect("loads");
        assert_eq!(world.compiled_ref().symbolic_reuses, 0);
        world.advance_for(0.1).expect("first step");

        let changed = cluster_of(&world, elements[0]);
        let unchanged = cluster_of(&world, elements[1]);
        assert_ne!(changed, unchanged);

        // A new branch in the first cluster; the second cluster is untouched.
        let (a, b) = nodes[0];
        let extra = world.add_element(ElementData::resistor(4.0)).unwrap();
        world.connect(extra, 0, a).unwrap();
        world.connect(extra, 1, b).unwrap();
        let report = world.finish_edits().expect("commits");
        assert!(report.structure_changed);

        // Exactly the untouched cluster handed its factorisation over.
        assert_eq!(world.compiled_ref().symbolic_reuses, 1);
        assert!(world.compiled_ref().clusters[unchanged].symbolic.is_some());
        assert!(world.compiled_ref().clusters[changed].symbolic.is_some());
        // The reused factor is a usable one: the next step still solves.
        world.advance_for(0.1).expect("second step");
    }

    #[test]
    fn a_structural_event_reuses_the_untouched_cluster_symbolic() {
        let mut config = test_config();
        config.init = InitialPlan::default();
        let mut world = World::new(config);
        let (netlist, _nodes, elements) = two_divider_netlist();
        world.load(netlist).expect("loads");

        let changed = cluster_of(&world, elements[0]);
        let unchanged = cluster_of(&world, elements[1]);
        assert_ne!(changed, unchanged);
        let epoch = world.state().topo_epoch;

        // Changing `R` to zero moves the branch onto the zero-impedance edge
        // graph, which `grade` reports as a structural change.
        world
            .set_events(vec![Event {
                time: 0.05,
                element: elements[0],
                data: ElementData::resistor(0.0),
            }])
            .expect("events");
        let report = world.advance_for(0.1).expect("advance");
        assert_eq!(report.events_applied, 1);
        assert!(world.state().topo_epoch > epoch, "the event is structural");

        // The event recompiled the product; only the untouched cluster kept its
        // factorisation.
        assert_eq!(world.compiled_ref().symbolic_reuses, 1);
        assert!(world.compiled_ref().clusters[unchanged].symbolic.is_some());
        assert!(world.compiled_ref().clusters[changed].symbolic.is_some());
    }

    #[test]
    fn edits_are_recorded_on_the_affected_blocks() {
        let mut world = World::new(rc_config());
        world.load(rc_netlist()).unwrap();
        let resistor = crate::ids::ElementId::new(1);
        world
            .modify_element(resistor, ElementData::resistor(2.0))
            .unwrap();
        assert_eq!(
            world.dirty.block(0, crate::model::Channel::Dc),
            DirtyLevel::Numeric,
            "the resistor's cluster must be queued"
        );
        assert_eq!(
            world.dirty.block(0, crate::model::Channel::Ac),
            DirtyLevel::Numeric,
            "the level is recorded per block even when a block is skipped"
        );
        assert_eq!(world.state().dirty, DirtyLevel::Numeric);

        let report = world.finish_edits().unwrap();
        assert_eq!(report.level, DirtyLevel::Numeric);
        assert_eq!(
            world.state().dirty,
            DirtyLevel::Numeric,
            "the numeric invalidation stays queued until the next step"
        );
        assert!(!world.state().edits_pending);

        world.advance_for(0.1).unwrap();
        assert_eq!(world.state().dirty, DirtyLevel::None);
    }

    #[test]
    fn events_are_recorded_on_the_element_blocks() {
        let mut world = World::new(rc_config());
        world.load(rc_netlist()).unwrap();
        let resistor = crate::ids::ElementId::new(1);
        world
            .set_events(vec![Event {
                time: 0.0,
                element: resistor,
                data: ElementData::resistor(2.0),
            }])
            .unwrap();
        let report = world.step().expect("applies the event");
        assert_eq!(report.events_applied, 1);
        assert!(
            !world.state().edits_pending,
            "an event is not a pending edit"
        );
        assert_eq!(
            world.dirty.block(0, crate::model::Channel::Dc),
            DirtyLevel::Numeric,
            "the event's numeric change must be queued on its block"
        );
        assert_eq!(world.state().dirty, DirtyLevel::Numeric);

        world.step().expect("rebuilds the block");
        assert_eq!(world.state().dirty, DirtyLevel::None);
        assert!(world.dirty.is_empty());
    }

    #[test]
    fn step_and_advance_agree_on_the_schedule() {
        let mut world = World::new(rc_config());
        world.load(rc_netlist()).unwrap();
        world.step().unwrap();
        assert_eq!(world.state().step_count, 1);
        assert_eq!(world.state().scheme, Scheme::Trapezoidal);
        world.advance(0.3).unwrap();
        assert!((world.state().t - 0.3).abs() < 1e-12);
    }

    fn windowed_config() -> Config {
        let mut config = test_config();
        config.step_levels = vec![0.1];
        config.omega_update_interval = 1.0e9;
        config
    }

    #[test]
    fn a_requested_implicit_window_covers_its_span() {
        let mut world = World::new(windowed_config());
        world.load(rc_netlist()).unwrap();
        world.set_scheme_window(Scheme::ImplicitEuler, 0.5).unwrap();
        for index in 0..5 {
            let report = world.advance_for(0.1).unwrap();
            assert_eq!(report.scheme, Scheme::ImplicitEuler, "step {index}");
        }
        let report = world.advance_for(0.1).unwrap();
        assert_eq!(
            report.scheme,
            Scheme::Trapezoidal,
            "the window ends after its span"
        );
        assert_eq!(world.state().scheme, Scheme::Trapezoidal);
    }

    #[test]
    fn clearing_the_scheme_window_takes_effect_on_the_next_step() {
        let mut world = World::new(windowed_config());
        world.load(rc_netlist()).unwrap();
        world.set_scheme_window(Scheme::ImplicitEuler, 0.5).unwrap();
        assert_eq!(
            world.advance_for(0.1).unwrap().scheme,
            Scheme::ImplicitEuler
        );

        // Explicit trapezoidal clears an active window.
        world.set_scheme_window(Scheme::Trapezoidal, 0.5).unwrap();
        assert_eq!(world.advance_for(0.1).unwrap().scheme, Scheme::Trapezoidal);

        // A zero window means "no window" as well.
        world.set_scheme_window(Scheme::ImplicitEuler, 0.5).unwrap();
        assert_eq!(
            world.advance_for(0.1).unwrap().scheme,
            Scheme::ImplicitEuler
        );
        world.set_scheme_window(Scheme::ImplicitEuler, 0.0).unwrap();
        assert_eq!(world.advance_for(0.1).unwrap().scheme, Scheme::Trapezoidal);
    }

    #[test]
    fn an_invalid_scheme_window_is_rejected_without_clearing_the_active_one() {
        let mut world = World::new(windowed_config());
        world.load(rc_netlist()).unwrap();
        world.set_scheme_window(Scheme::ImplicitEuler, 0.5).unwrap();
        for window in [f64::NAN, f64::INFINITY, -0.1] {
            let error = world
                .set_scheme_window(Scheme::ImplicitEuler, window)
                .unwrap_err();
            assert_eq!(error[0].code, Code::ParamOutOfRange, "window {window}");
        }
        // The rejected calls left the active window in place.
        assert_eq!(
            world.advance_for(0.1).unwrap().scheme,
            Scheme::ImplicitEuler
        );

        // The call is gated while edits are pending, like the run schedule.
        world
            .modify_element(ElementId::new(1), ElementData::resistor(2.0))
            .unwrap();
        let error = world
            .set_scheme_window(Scheme::Trapezoidal, 0.0)
            .unwrap_err();
        assert_eq!(error[0].code, Code::EditsPending);
        world.finish_edits().unwrap();
        world
            .set_scheme_window(Scheme::Trapezoidal, 0.0)
            .expect("usable after the commit");
    }

    #[test]
    fn solver_failure_is_triggerable_by_extreme_tolerances() {
        let (mut world, _vsc) = vsc_world(0.0);
        let t = world.state().t;
        let steps = world.state().step_count;
        let mut config = world.config_ref().clone();
        // One Newton iteration with a zero convergence threshold cannot pass the
        // implicit solve, so every attempt fails and the step is rejected. This
        // is the stable failure injection the main harness relies on.
        config.max_iter = 1;
        config.atol = 0.0;
        config.rtol = 0.0;
        world.replace_config(config);

        let error = world.advance_for(0.2).expect_err("the step must fail");
        assert!(
            error
                .iter()
                .any(|diagnostic| diagnostic.code == Code::NewtonNotConverged),
            "unexpected diagnostics: {error:?}"
        );
        // The failed step is not committed: time and step count stay put, and
        // the failure is accounted for.
        assert_eq!(world.state().t, t);
        assert_eq!(world.state().step_count, steps);
        assert!(world.state().rejected_steps > 0);
    }
}
