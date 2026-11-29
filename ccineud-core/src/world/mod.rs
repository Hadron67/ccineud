//! `World`: the composition root.
//!
//! It owns the netlist, the configuration, the event table and the three
//! products (`Compiled`, `Numeric`, `State`), and exposes the lifecycle,
//! editing, advancing and snapshot entry points. Rebuild and invalidation
//! decisions are made automatically from the accumulated [`DirtyLevel`]; the
//! caller never declares them.

pub mod advance;
pub mod archive;
pub mod edit;
#[cfg(test)]
mod invariants;

use std::collections::BTreeSet;

pub use advance::{Event, StepReport};
pub use archive::StateBlob;
pub use edit::EditReport;

use crate::compile::{self, Compiled, Layout};
use crate::config::Config;
use crate::diag::{has_error, Code, Diagnostic, Diagnostics};
use crate::ids::{ElementId, NodeId};
use crate::model::{ElementData, Netlist};
use crate::run::{RunWorkspace, State};
use crate::snapshot::Snapshot;
use crate::solve::{BuildCtx, Numeric};

/// Failure level accumulated by editing, ordered so that `max` is the join.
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
    /// Accumulated dirty level.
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
    dirty: DirtyLevel,
    edits_pending: bool,
    compiled: Compiled,
    numeric: Option<Numeric>,
    state: State,
    workspace: RunWorkspace,
    snapshot: Snapshot,
    snapshot_dirty: bool,
    /// Blocks whose numeric coefficients are stale (numeric-level edits).
    numeric_dirty: BTreeSet<(u32, crate::model::Channel)>,
    /// Elements waiting for a numeric-level commit.
    numeric_edits: Vec<ElementId>,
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
        let compiled = compile::compile(&netlist, [false, false], 0)
            .expect("the empty netlist always compiles");
        let state = State::blank(&compiled, &config, 0);
        World {
            netlist,
            events: Vec::new(),
            topo_epoch: 0,
            numbering_version: 0,
            dirty: DirtyLevel::None,
            edits_pending: false,
            workspace: RunWorkspace::new(&compiled),
            snapshot: Snapshot::new(&compiled),
            snapshot_dirty: true,
            numeric_dirty: BTreeSet::new(),
            numeric_edits: Vec::new(),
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
    pub fn check(netlist: &Netlist) -> Diagnostics {
        compile::check(netlist)
    }

    /// Configuration.
    pub fn config(&self) -> &Config {
        &self.config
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
        let compiled = compile::compile(
            &netlist,
            self.config.init.channels,
            self.topo_epoch.wrapping_add(1),
        )?;
        let plan_diagnostics = crate::run::validate_initial_plan(&compiled, &self.config.init);
        if has_error(&plan_diagnostics) {
            return Err(plan_diagnostics);
        }
        let state = State::new(
            &compiled,
            &self.config,
            self.numbering_version.wrapping_add(1),
        )?;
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
        self.numbering_version = self.numbering_version.wrapping_add(1);
        self.dirty = DirtyLevel::None;
        self.edits_pending = false;
        self.workspace = RunWorkspace::new(&compiled);
        self.snapshot = Snapshot::new(&compiled);
        self.snapshot_dirty = true;
        self.numeric = None;
        self.numeric_dirty.clear();
        self.numeric_edits.clear();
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
    pub fn reset(&mut self) {
        self.state
            .reset(
                &self.compiled,
                &self.config,
                self.numbering_version.wrapping_add(1),
            )
            .ok();
        self.numbering_version = self.numbering_version.wrapping_add(1);
        self.events.clear();
        self.state.event_cursor = 0;
        self.numeric = None;
        self.numeric_dirty.clear();
        self.numeric_edits.clear();
        self.snapshot_dirty = true;
        self.implicit_until = self.state.t;
        self.next_omega_update = self.state.t + self.config.omega_update_interval;
        self.pending_warnings.clear();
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
            dirty: self.dirty,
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

    pub(crate) fn mark_dirty(&mut self, level: DirtyLevel) {
        self.dirty = self.dirty.max(level);
        self.edits_pending = true;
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
            self.numeric_dirty.clear();
            self.numeric_edits.clear();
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
            self.numeric_dirty.clear();
            self.numeric_edits.clear();
            return Ok(());
        }
        // An omega change only redoes the AC blocks.
        let omega_changed = self
            .numeric
            .as_ref()
            .is_some_and(|numeric| numeric.omega != build.omega);
        if omega_changed {
            for (cluster_index, cluster) in self.compiled.clusters.iter().enumerate() {
                if cluster.blocks[crate::model::Channel::Ac.index()].is_some() {
                    self.numeric_dirty
                        .insert((cluster_index as u32, crate::model::Channel::Ac));
                }
            }
        }
        if !self.numeric_dirty.is_empty() {
            let blocks = core::mem::take(&mut self.numeric_dirty);
            let numeric = self.numeric.as_mut().expect("checked");
            numeric.rebuild_blocks(&self.compiled, &self.netlist, build, &blocks)?;
            self.state.refactorizations += 1;
        }
        if let Some(numeric) = self.numeric.as_mut() {
            numeric.omega = build.omega;
        }
        Ok(())
    }

    /// Marks the blocks of one element as numeric-stale.
    pub(crate) fn mark_element_numeric(&mut self, element: ElementId) {
        let Some(compiled_element) = self.compiled.element(element) else {
            return;
        };
        let Some(cluster) = compiled_element.cluster else {
            return;
        };
        for channel in crate::model::Channel::iter() {
            if self.compiled.block(cluster, channel).is_some() {
                self.numeric_dirty.insert((cluster, channel));
            }
        }
    }

    /// Clears the pending numeric-edit bookkeeping after a commit.
    pub(crate) fn clear_numeric_dirty_edits(&mut self) {
        self.numeric_edits.clear();
    }

    pub(crate) fn push_numeric_edit(&mut self, element: ElementId) {
        self.numeric_edits.push(element);
    }

    pub(crate) fn take_numeric_edits(&mut self) -> Vec<ElementId> {
        core::mem::take(&mut self.numeric_edits)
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

    pub(crate) fn resize_products(&mut self) {
        self.workspace = RunWorkspace::new(&self.compiled);
        self.snapshot = Snapshot::new(&self.compiled);
        self.snapshot_dirty = true;
        self.numeric = None;
        self.numeric_dirty.clear();
        self.numeric_edits.clear();
    }

    pub(crate) fn set_compiled(&mut self, compiled: Compiled) {
        self.compiled = compiled;
    }

    pub(crate) fn set_numbering_version(&mut self, version: u32) {
        self.numbering_version = version;
    }

    pub(crate) fn numbering_version(&self) -> u32 {
        self.numbering_version
    }

    pub(crate) fn set_dirty(&mut self, level: DirtyLevel) {
        self.dirty = level;
    }

    pub(crate) fn dirty_level(&self) -> DirtyLevel {
        self.dirty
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
    use crate::config::{InitTarget, InitialPlan, InitialValue, Segment};
    use crate::ids::NodeId;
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
        world.reset();
        assert_eq!(world.state().t, 0.0);
        assert_eq!(world.state().step_count, 0);
        assert!((node_value(&mut world, NodeId::new(2)) - 1.0).abs() < 1e-12);
        world.advance_for(0.1).unwrap();
        assert!((node_value(&mut world, NodeId::new(2)) - 20.0 / 21.0).abs() < 1e-10);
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
        let report = world.finish_edits().expect("commits");
        assert_eq!(report.level, DirtyLevel::Numeric);
        world.advance_for(0.1).expect("second step");

        let numeric = world.numeric.as_ref().expect("numeric");
        let untouched_after = numeric.clusters[1].k_dc.as_ref().unwrap().values();
        assert_eq!(untouched_before, untouched_after);
        assert_eq!(numeric.clusters[1].rebuilds, untouched_rebuilds);
        assert!(numeric.clusters[0].rebuilds[0] > 1);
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
}
