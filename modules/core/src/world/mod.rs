//! `Circuit`: the composition root.
//!
//! It owns the netlist, the configuration and the three products (`Compiled`,
//! `Numeric`, `State`), and exposes the lifecycle, editing and advancing entry
//! points. Rebuild and invalidation decisions are made automatically from the
//! accumulated per-block [`DirtyLevel`] record; the caller never declares them.
//!
//! # Composition
//!
//! The circuit is one editable circuit diagram plus its simulation progress:
//!
//! | member | role | lifetime |
//! |:--|:--|:--|
//! | `netlist` | nodes, elements and parameters | written by every edit, committed by `finish_edits` |
//! | `config` | tolerances, iteration limit, frequency interval, `H` mode, initial-value plan | construction and `set_config` |
//! | `compiled` | islands, clusters, blocks, numbering, plans, layout | rebuilt on a structural commit |
//! | `numeric` | `K`/`C`/`E`/`B`, factors and `H_y` | rebuilt by the next step when stale |
//! | `state` | `x`, `u`, `phi`, `omega`, frequency countdown | every accepted step |
//! | `workspace` | step scratch, previous-step buffers, output-column cache | rebuilt with the products |
//!
//! `netlist`, `config` and `state` are the content; `compiled` and `numeric` are
//! caches that can always be rebuilt from them. Measurements, interface source
//! values and output columns are derived and live in the workspace.
//!
//! # Lifecycle and API
//!
//! ```text
//! Circuit::new(config)             empty netlist, no numeric product
//! Circuit::check(&netlist)         structural check without a circuit
//! Circuit::check_with(&netlist, channels)
//! circuit.load(netlist)            atomic replace, compile, initial state
//! circuit.netlist()                read-only netlist
//! [edit methods]                   add/remove/connect/disconnect/modify
//! circuit.finish_edits()           check, rebuild, carry the state over
//! circuit.compact()                compact the netlist and remap handles
//! circuit.reset()                  reset state from the initial-value plan
//! circuit.advance(dt, scheme)      one step, one attempt
//! circuit.layout()                 handle -> slot map
//! circuit.state_ref()              read-only run state
//! circuit.output_columns()         declared columns of the current step
//! circuit.state()                  read-only summary
//! circuit.config() / set_config()  read and change runtime configuration
//! Circuit::from_netlist_and_state(config, netlist, state)  decode-side restore
//! ```
//!
//! There is no event table and no snapshot type in the core. The caller owns
//! time, decides when to apply an excitation by editing the netlist, and copies
//! the parts of `layout` / `state_ref` / `output_columns` it needs. The core
//! keeps no history: `advance` and the read methods only describe the current
//! step, so curves and recordings are the caller's buffers.
//!
//! The save content is `netlist + config + State`: the netlist and the
//! configuration are the circuit, `State` is the only progress that cannot be
//! derived, and `Compiled`/`Numeric` are rebuilt on load. Save envelopes,
//! versioning, digests and the cross-object check belong to the upper layer;
//! the core only provides the `Config`, `Netlist` and `State` codecs and the
//! restore entry point [`Circuit::from_netlist_and_state`].
//!
//! # Contracts
//!
//! * **Single-threaded, synchronous.** A circuit is not `Sync`; every call is
//!   synchronous and returns when it is complete. There are no callbacks and no
//!   asynchronous handles.
//! * **Transactional boundaries.** `load` either replaces everything or nothing
//!   changes. `finish_edits` and `compact` commit only after the check and the
//!   state carry-over succeeded; a failed call leaves the previous product,
//!   state and `topo_epoch` untouched. `reset` validates first and then swaps a
//!   fully reset state in. `advance` commits only on success.
//! * **Edit gate.** While `edits_pending` is true, only further edits,
//!   `netlist()` and `state()` are allowed; `advance`, `layout`,
//!   `output_columns`, `reset`, `compact` and `set_config` panic. `finish_edits`
//!   is the only commit point. The caller checks `state().edits_pending` first;
//!   the methods assert it.
//! * **Determinism.** The same `(config, netlist, edit and advance sequence)`
//!   gives a bit-identical trajectory. Compilation and assembly iterate by
//!   handle, never by hash order.
//! * **Handles.** Handles are slot indices without generation. `load` and
//!   `compact` invalidate every old handle; `load` returns [`ModelInfo`] and
//!   `compact` returns [`crate::model::Remap`] for rebuilding the caller's
//!   handle list. A stale handle that lands on a reused slot silently addresses
//!   the new object.
//! * **Configuration.** `config()` is read-only. `set_config` accepts only the
//!   runtime-tunable fields (`atol`, `rtol`, `max_iter`,
//!   `omega_update_interval`, `h_mode`); `initial_omega` and `init` are fixed at
//!   construction. A new `h_mode` marks every block numeric-stale; a new
//!   interval re-arms the countdown.
//!
//! `Compiled`, `Numeric` and `State` themselves are documented on their own
//! modules; this layer only decides when to rebuild or install them.

pub mod advance;
mod dirty;
pub mod edit;
mod error;
#[cfg(test)]
mod invariants;

pub use edit::EditReport;
pub use error::{CompileError, InvalidInitialPlan, RestoreError};

use self::dirty::Dirty;
use crate::compile::{self, Compiled, Layout};
use crate::config::Config;
use crate::diag::Diagnostics;
use crate::model::{Element, Netlist, Node};
use crate::run::{validate_initial_plan_lenient, RunError, RunWorkspace, State};
use crate::solve::{BuildCtx, Numeric};
use ccineud_util::id::Id;

/// Failure level accumulated by edits and the frequency update,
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
}

/// Information returned by `load`.
#[derive(Clone, Debug)]
pub struct ModelInfo {
    /// Structural version after loading.
    pub topo_epoch: u32,
    /// Occupied node slots in ascending order.
    pub nodes: Vec<Option<Id<Node>>>,
    /// Occupied element slots in ascending order.
    pub elements: Vec<Option<Id<Element>>>,
    /// Number of blocks after compilation.
    pub blocks: u32,
    /// Number of skipped blocks.
    pub skipped_blocks: u32,
}

/// One editable circuit and its simulation progress.
///
/// The netlist and the configuration are the content; the compiled and numeric
/// products are caches rebuilt from them, and the state is the only part that
/// cannot be reconstructed without a save. See the module documentation for the
/// lifecycle, the edit gate and the transactional boundaries.
#[derive(Debug)]
pub struct Circuit {
    netlist: Netlist,
    config: Config,
    topo_epoch: u32,
    numbering_version: u32,
    /// Invalidation accumulated by edits and the frequency update.
    dirty: Dirty,
    edits_pending: bool,
    compiled: Compiled,
    numeric: Option<Numeric>,
    state: State,
    workspace: RunWorkspace,
}

impl Circuit {
    /// Creates an empty world.
    ///
    /// The empty netlist has no unknowns, so no numeric product exists until a
    /// netlist is loaded or built by editing.
    ///
    /// # Panics
    ///
    /// Panics when the configuration is invalid; call [`Config::validate`]
    /// first to report the offending field.
    pub fn new(config: Config) -> Circuit {
        if let Err(error) = config.validate() {
            panic!("invalid configuration: {error}");
        }
        let netlist = Netlist::new();
        let compiled =
            compile::compile(&netlist, [false, false], 0).expect("the empty netlist must compile");
        let state = State::blank(&compiled, &config);
        Circuit::from_products(config, netlist, compiled, state)
    }

    /// Builds a circuit from its three saved parts.
    ///
    /// This is the decode-side counterpart of the `Config`, `Netlist` and
    /// `State` codecs: unlike [`Circuit::new`] followed by [`Circuit::load`],
    /// the supplied state is installed as-is instead of being re-initialized
    /// from the initial-value plan.
    ///
    /// The state is checked against the product compiled from `config` and
    /// `netlist`: every solution/interface buffer must have the length the
    /// compiled layout determines, and the run scalars must be finite. That
    /// is the strongest check this representation allows: a `State` carries no
    /// netlist, layout or numbering fingerprint, so a state saved with a
    /// different netlist of identical dimensions is accepted and its slots are
    /// reinterpreted. Integrity of the pair belongs to the save envelope above
    /// this module.
    ///
    /// The initial-value plan is validated leniently and never replayed:
    /// edits may legitimately have deleted the objects it refers to, and the
    /// plan does not describe the supplied run state. On success the workspace
    /// is fresh — its derived buffers, including the output-column cache, start
    /// empty — exactly like an in-place state installation. A failure leaves no
    /// circuit behind.
    ///
    /// # Panics
    ///
    /// Panics when the configuration is invalid; call [`Config::validate`]
    /// first. The netlist, initial-value plan and supplied state are returned
    /// as [`RestoreError`] because they can only be checked by compiling.
    pub fn from_netlist_and_state(
        config: Config,
        netlist: Netlist,
        state: State,
    ) -> Result<Circuit, RestoreError> {
        if let Err(error) = config.validate() {
            panic!("invalid configuration: {error}");
        }
        // The versions are session-local cache stamps (they never enter a
        // save); a restored circuit starts where a freshly loaded one does.
        let topo_epoch = 1;
        let numbering_version = 1;
        let compiled = compile::compile(&netlist, config.init.channels, topo_epoch)
            .map_err(RestoreError::InvalidNetlist)?
            .with_numbering_version(numbering_version);
        // Lenient, because a live document may keep entries whose target a
        // later edit deleted; the entry is skipped when the plan is replayed.
        let plan_issues = validate_initial_plan_lenient(&compiled, &config.init);
        if !plan_issues.is_empty() {
            return Err(InvalidInitialPlan(plan_issues).into());
        }
        validate_state(&compiled, &state).map_err(|()| RestoreError::StateMismatch)?;
        Ok(Circuit::from_products(config, netlist, compiled, state))
    }

    /// Structural check of an external netlist, without creating a world.
    ///
    /// Uses the empty initial-value plan. Pass the configuration's channel
    /// flags to [`Circuit::check_with`] to check exactly the blocks `load` will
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
    /// `initial_omega` is the initial reference frequency and `init`
    /// participates in the compiled block-skip decision.
    ///
    /// Runtime fields are `atol`, `rtol`, `max_iter`, `omega_update_interval`
    /// and `h_mode`. Changing `h_mode` marks every block numeric-stale so the
    /// next `ensure_numeric` rebuilds the sensitivity storage; changing
    /// `omega_update_interval` re-arms the next frequency update at the new
    /// interval.
    ///
    /// # Panics
    ///
    /// Panics when edits are pending, the configuration is invalid, or a
    /// construction-time field differs. All three are visible to the caller
    /// beforehand (`state().edits_pending`, [`Config::validate`], [`Circuit::config`]).
    pub fn set_config(&mut self, config: Config) {
        self.ensure_not_editing();
        if let Err(error) = config.validate() {
            panic!("invalid configuration: {error}");
        }
        assert!(
            config.initial_omega == self.config.initial_omega,
            "configuration field is fixed at construction: omega_ref"
        );
        assert!(
            config.init == self.config.init,
            "configuration field is fixed at construction: init"
        );
        if config.h_mode != self.config.h_mode {
            self.mark_all_numeric_dirty();
        }
        if config.omega_update_interval != self.config.omega_update_interval {
            self.state.omega_update_in = config.omega_update_interval;
        }
        self.config = config;
    }

    /// Read-only netlist.
    ///
    /// The borrow is invalidated by the next edit (the borrow checker prevents
    /// using it while editing). The caller that needs an independently mutable
    /// copy clones it explicitly; a dynamic element is cloned through
    /// `clone_box`. The save content is this netlist plus the configuration and
    /// the run state; see [`crate::codec`].
    pub fn netlist(&self) -> &Netlist {
        &self.netlist
    }

    /// Replaces the whole netlist atomically.
    ///
    /// On success the new netlist is compiled, the initial-value plan is
    /// validated against the product, the state is initialized from the plan,
    /// the numeric product is dropped, the workspace is rebuilt and
    /// `topo_epoch` advances. Every old handle is invalid: the returned
    /// [`ModelInfo`] carries the new handle tables (holes are `None`), the new
    /// epoch and the block/skip counts, and the caller must replace its handle
    /// list from it. There is no event table to clear.
    ///
    /// The structural check and the initial-value plan are the only failures:
    /// they need a compilation pass, so the caller cannot predict them without
    /// running the same pipeline. A failure leaves the netlist, state,
    /// products and epoch untouched.
    pub fn load(&mut self, netlist: Netlist) -> Result<ModelInfo, CompileError> {
        let version = self.numbering_version.wrapping_add(1);
        let compiled = compile::compile(
            &netlist,
            self.config.init.channels,
            self.topo_epoch.wrapping_add(1),
        )
        .map_err(CompileError::InvalidNetlist)?
        .with_numbering_version(version);
        let plan_issues = crate::run::validate_initial_plan(&compiled, &self.config.init);
        if !plan_issues.is_empty() {
            return Err(InvalidInitialPlan(plan_issues).into());
        }
        let state = State::new(&compiled, &self.config).map_err(InvalidInitialPlan)?;
        let info = ModelInfo {
            topo_epoch: self.topo_epoch.wrapping_add(1),
            nodes: occupied_nodes(&netlist),
            elements: occupied_elements(&netlist),
            blocks: compiled.blocks.len() as u32,
            skipped_blocks: compiled.skipped_blocks,
        };
        self.netlist = netlist;
        self.topo_epoch = self.topo_epoch.wrapping_add(1);
        self.numbering_version = version;
        self.dirty.clear();
        self.edits_pending = false;
        self.workspace = RunWorkspace::new(&compiled);
        self.numeric = None;
        self.state = state;
        self.compiled = compiled;
        Ok(info)
    }

    /// Commits the edits accumulated so far.
    ///
    /// This is the only commit point. A structural level runs the structural
    /// check, recompiles (reusing unchanged symbolic factorisations), validates
    /// the initial-value plan and carries the surviving state over by semantic
    /// key; a numeric/right-hand-side level keeps the compiled product and only
    /// queues the affected blocks. The output-column cache is invalidated in
    /// every committed case.
    ///
    /// With no pending edit it is a no-op. On failure the netlist keeps the
    /// edited form, `topo_epoch` and the products stay in place and the circuit
    /// remains in the editing state; the caller can fix the netlist and commit
    /// again. See [`crate::world::edit`] for the grading and commit order.
    pub fn finish_edits(&mut self) -> Result<EditReport, CompileError> {
        edit::finish_edits(self)
    }

    /// Compacts the netlist and remaps every handle.
    ///
    /// The occupied slots are renumbered densely, the initial-value plan and the
    /// state are remapped (entries on a vacancy are dropped), `topo_epoch`
    /// advances and every old handle becomes invalid. The returned
    /// [`crate::model::Remap`] is indexed by the old index and is the only way to
    /// translate handles afterwards. The product is recompiled, not reused.
    ///
    /// # Panics
    ///
    /// Panics when edits are pending; call [`Circuit::finish_edits`] first.
    pub fn compact(&mut self) -> Result<crate::model::Remap, CompileError> {
        edit::compact(self)
    }

    /// Resets the simulation state.
    ///
    /// The initial-value plan is validated *before* anything is applied, so an
    /// invalid plan leaves the world untouched. On success `Numeric` is
    /// cleared and the next `advance` rebuilds it for the then-current `dt`,
    /// scheme and `omega`; `Compiled` is kept and the circuit is not
    /// recompiled.
    ///
    /// # Panics
    ///
    /// Panics when edits are pending; call [`Circuit::finish_edits`] first.
    pub fn reset(&mut self) -> Result<(), InvalidInitialPlan> {
        self.ensure_not_editing();
        let version = self.numbering_version.wrapping_add(1);
        // Reset a clone and only swap it in on success, so a failure cannot
        // leave a half-reset state. The plan is validated leniently, exactly
        // like `finish_edits`: an entry whose target was deleted by a later
        // edit is skipped, while non-finite values and undeclared channels
        // still fail.
        let mut state = self.state.clone();
        state
            .reset(&self.compiled, &self.config)
            .map_err(InvalidInitialPlan)?;
        self.state = state;
        // The workspace holds the previous-step buffers and the output-column
        // cache; a reset invalidates all of them.
        self.workspace = RunWorkspace::new(&self.compiled);
        self.numbering_version = version;
        self.compiled.numbering_version = version;
        self.numeric = None;
        self.dirty.clear();
        Ok(())
    }

    /// Read-only layout.
    ///
    /// The layout maps a handle to its compiled slots: node voltages per
    /// channel, an element's group-current and extra-unknown ranges per channel,
    /// and its `u`/`z`/`y`/output-column ranges. A reference node or a skipped
    /// block has no voltage slot; a private node has no handle and does not
    /// appear. The layout is valid until the next `topo_epoch` change, so the UI
    /// can fetch it once per structural commit.
    ///
    /// # Panics
    ///
    /// Panics when edits are pending.
    pub fn layout(&self) -> &Layout {
        self.ensure_not_editing();
        &self.compiled.layout
    }

    /// Read-only run state.
    ///
    /// This is a read-only view for inspection and tests; it is not a mutation
    /// path. Declared output columns are not part of it: call
    /// [`Circuit::output_columns`] for those.
    pub fn state_ref(&self) -> &State {
        &self.state
    }

    /// Refreshes and returns the declared element output columns.
    ///
    /// Columns are stored in `Layout` order, grouped per element in declaration
    /// order, real slots only. The cache is rebuilt on the first read after a
    /// state change outside a step (load, reset, commit, compact) and after a
    /// state installation; a step refreshes it at the commit point. The `&mut
    /// self` is only the lazy-refresh cache: the returned slice is read-only.
    ///
    /// # Panics
    ///
    /// Panics when edits are pending.
    pub fn output_columns(&mut self) -> &[f64] {
        self.ensure_not_editing();
        if self.workspace.columns_dirty {
            self.refresh_columns();
        }
        &self.workspace.columns
    }

    /// State summary.
    ///
    /// A read-only snapshot of `omega`, `phi`, the structural version, the
    /// highest accumulated dirty level and whether edits are pending. Step
    /// counts, the last step size/scheme, rejected steps and rebuild counts are
    /// not state; the caller records them.
    pub fn state(&self) -> StateInfo {
        StateInfo {
            omega: self.state.omega,
            phi: self.state.phi,
            topo_epoch: self.topo_epoch,
            dirty: self.dirty.level(),
            edits_pending: self.edits_pending,
        }
    }

    /// Rebuilds the output columns from the current state.
    fn refresh_columns(&mut self) {
        crate::interface::gather_measurements(
            &self.compiled,
            &self.state.x_dc,
            &self.state.x_ac,
            &mut self.workspace.y0,
        );
        // Split the workspace borrow so the element output buffers, the
        // gathered measurement and the column buffer stay disjoint.
        let workspace = &mut self.workspace;
        crate::interface::evaluate_outputs(
            &mut workspace.interface,
            &self.compiled,
            &self.netlist,
            &self.state.u,
            &workspace.u_prev,
            &workspace.y0,
            &workspace.y_prev,
            &self.state.x_dc,
            &self.state.x_ac,
            &mut workspace.columns,
        );
        self.workspace.columns_dirty = false;
    }

    fn ensure_not_editing(&self) {
        assert!(
            !self.edits_pending,
            "edits are pending; call finish_edits first"
        );
    }

    /// Rejects a world whose numbering stamp does not match the compiled
    /// product.
    ///
    /// `x`/`u` may only be advanced against the numbering they were created
    /// for; carrying them into another numbering would silently reinterpret
    /// slots. The two stamps are updated together by every commit path, so a
    /// mismatch means an internal invariant was broken (or a test forced it).
    fn ensure_numbering(&self) {
        assert_eq!(
            self.numbering_version, self.compiled.numbering_version,
            "state and compiled numbering versions differ"
        );
    }

    /// Accumulates one graded edit and arms the edit gate.
    ///
    /// A structural change invalidates the whole compilation; a numeric or
    /// right-hand-side change is recorded on the blocks of the edited
    /// element's cluster.
    fn mark_edit(&mut self, element: Option<Id<Element>>, level: DirtyLevel) {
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
    fn mark_element_dirty(&mut self, element: Id<Element>, level: DirtyLevel) {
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
    fn mark_omega_dirty(&mut self) {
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
    fn mark_all_numeric_dirty(&mut self) {
        for (cluster_index, cluster) in self.compiled.clusters.iter().enumerate() {
            for channel in crate::model::Channel::ALL {
                if cluster.blocks[channel.index()].is_some() {
                    self.dirty
                        .join(cluster_index as u32, channel, DirtyLevel::Numeric);
                }
            }
        }
    }

    /// Ensures the numeric product exists for `build`.
    fn ensure_numeric(&mut self, build: BuildCtx) -> Result<(), RunError> {
        self.ensure_numbering();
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
        // Edits are gated and structural edits recompile before returning, so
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
        }
        if let Some(numeric) = self.numeric.as_mut() {
            numeric.omega = build.omega;
        }
        Ok(())
    }

    /// Replaces the compiled product and the state it pairs with.
    ///
    /// This is the only place that swaps `Compiled` and `State`, so every
    /// derived product (`RunWorkspace`, `Numeric`) is rebuilt or dropped
    /// together with them.
    fn commit_recompiled(&mut self, compiled: Compiled, state: State) {
        debug_assert_eq!(
            state.x_dc.len(),
            compiled.x_len(crate::model::Channel::Dc) as usize
        );
        debug_assert_eq!(
            state.x_ac.len(),
            compiled.x_len(crate::model::Channel::Ac) as usize
        );
        debug_assert_eq!(state.u.len(), compiled.layout.n_u as usize);
        self.topo_epoch = compiled.topo_epoch;
        self.numbering_version = compiled.numbering_version;
        self.compiled = compiled;
        self.state = state;
        self.workspace = RunWorkspace::new(&self.compiled);
        self.numeric = None;
        self.dirty.clear();
        self.edits_pending = false;
    }

    /// Assembles a circuit whose products have already been built.
    ///
    /// The epoch fields are read from `compiled`, so every caller passes a
    /// product whose stamps match the numbers the circuit should report.
    fn from_products(
        config: Config,
        netlist: Netlist,
        compiled: Compiled,
        state: State,
    ) -> Circuit {
        let topo_epoch = compiled.topo_epoch;
        let numbering_version = compiled.numbering_version;
        let workspace = RunWorkspace::new(&compiled);
        Circuit {
            netlist,
            config,
            topo_epoch,
            numbering_version,
            dirty: Dirty::default(),
            edits_pending: false,
            compiled,
            numeric: None,
            state,
            workspace,
        }
    }
}

/// Checks a state against the layout of a compiled product.
///
/// Only buffer lengths and the finiteness of the run scalars can be checked:
/// a [`State`] carries no netlist or layout identity, so a state produced for a
/// different netlist of the same shape passes as well.
fn validate_state(compiled: &Compiled, state: &State) -> Result<(), ()> {
    if state.x_dc.len() != compiled.x_len(crate::model::Channel::Dc) as usize
        || state.x_ac.len() != compiled.x_len(crate::model::Channel::Ac) as usize
        || state.u.len() != compiled.layout.n_u as usize
    {
        return Err(());
    }
    if !state.phi.is_finite()
        || !state.omega.is_finite()
        || !state.omega_update_in.is_finite()
        || state.omega_update_in < 0.0
    {
        return Err(());
    }
    Ok(())
}

fn occupied_nodes(netlist: &Netlist) -> Vec<Option<Id<Node>>> {
    let mut result = vec![None; netlist.nodes.capacity()];
    for (index, _) in netlist.nodes.iter() {
        result[index as usize] = Some(Id::<Node>::new(index));
    }
    result
}

fn occupied_elements(netlist: &Netlist) -> Vec<Option<Id<Element>>> {
    let mut result = vec![None; netlist.elements.capacity()];
    for (index, _) in netlist.elements.iter() {
        result[index as usize] = Some(Id::<Element>::new(index));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::error::{CompileError, RestoreError};
    use super::{compile, Circuit, Config, DirtyLevel, Netlist, State};
    use crate::config::{HMode, InitTarget, InitialPlan, InitialValue, Segment};
    use crate::field::Complex64;
    use crate::linalg::Mat;
    use crate::model::test_support::AcVoltageSource;
    use crate::model::{Element, ElementData, Generator, Node};
    use crate::run::RunError;
    use crate::scheme::Scheme;
    use ccineud_codec::binary::{BinaryDecode, BinaryEncode};
    use ccineud_util::id::Id;

    fn step(world: &mut Circuit, dt: f64) {
        world.advance(dt, Scheme::Trapezoidal).expect("advance");
    }

    fn advance_for(world: &mut Circuit, step: f64, duration: f64) {
        let mut remaining = duration;
        while remaining > step * 1e-9 {
            let dt = remaining.min(step);
            world.advance(dt, Scheme::Trapezoidal).expect("advance");
            remaining -= dt;
        }
    }

    fn test_config() -> Config {
        Config {
            atol: 1e-10,
            rtol: 1e-10,
            max_iter: 40,
            initial_omega: 0.0,
            ..Config::default()
        }
    }

    fn rc_netlist() -> Netlist {
        let mut netlist = Netlist::new();
        let g = netlist.add_node();
        netlist.set_preferred_reference(g, true);
        let a = netlist.add_node();
        let b = netlist.add_node();
        let source = netlist.add_element(ElementData::voltage_source(Some(0.0)));
        netlist.connect(source, 0, a);
        netlist.connect(source, 1, g);
        let resistor = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(resistor, 0, a);
        netlist.connect(resistor, 1, b);
        let capacitor = netlist.add_element(ElementData::capacitor(1.0));
        netlist.connect(capacitor, 0, b);
        netlist.connect(capacitor, 1, g);
        netlist
    }

    fn rc_config() -> Config {
        Config {
            init: InitialPlan {
                channels: [true, false],
                values: vec![InitialValue {
                    channel: Some(crate::model::Channel::Dc),
                    target: InitTarget::Node(Id::<Node>::new(2)),
                    segment: Segment::NodeVoltage,
                    index: 0,
                    value: 1.0,
                }],
            },
            ..test_config()
        }
    }

    fn node_value(world: &mut Circuit, node: Id<Node>) -> f64 {
        let slot = world.layout().nodes[node.index() as usize]
            .expect("node")
            .voltage[crate::model::Channel::Dc.index()];
        match slot {
            Some(slot) => world.state_ref().x_dc[slot as usize],
            None => 0.0,
        }
    }

    #[test]
    fn load_advance_and_read_state() {
        let mut world = Circuit::new(rc_config());
        let info = world.load(rc_netlist()).expect("loads");
        assert_eq!(info.topo_epoch, 1);
        assert_eq!(info.blocks, 1);
        assert_eq!(info.skipped_blocks, 1);
        assert!(!world.state().edits_pending);
        assert!((node_value(&mut world, Id::<Node>::new(2)) - 1.0).abs() < 1e-12);

        advance_for(&mut world, 0.1, 0.1);
        assert!((node_value(&mut world, Id::<Node>::new(2)) - 20.0 / 21.0).abs() < 1e-10);
    }

    #[test]
    #[should_panic(expected = "invalid configuration")]
    fn new_rejects_an_invalid_config() {
        let config = Config {
            atol: -1.0,
            ..test_config()
        };
        let _ = Circuit::new(config);
    }

    #[test]
    fn advance_panics_on_invalid_arguments() {
        let mut world = Circuit::new(rc_config());
        world.load(rc_netlist()).expect("loads");
        for dt in [0.0, -1.0, f64::NAN] {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = world.advance(dt, Scheme::Trapezoidal);
            }));
            assert!(result.is_err(), "dt = {dt}");
        }
    }

    #[test]
    fn set_config_updates_runtime_fields() {
        let mut world = Circuit::new(test_config());
        world.load(rc_netlist()).expect("loads");
        advance_for(&mut world, 0.1, 0.1);

        let mut config = world.config().clone();
        config.atol = 1e-8;
        config.max_iter = 10;
        config.omega_update_interval = 0.05;
        world.set_config(config.clone());
        assert_eq!(world.config(), &config);
        assert_eq!(world.state_ref().omega_update_in, 0.05);

        // A sensitivity-mode change invalidates every numeric block.
        let mut config = world.config().clone();
        config.h_mode = HMode::Full;
        world.set_config(config.clone());
        assert_eq!(world.config(), &config);
        assert_eq!(world.state().dirty, DirtyLevel::Numeric);
    }

    #[test]
    #[should_panic(expected = "fixed at construction: omega_ref")]
    fn set_config_rejects_a_construction_field() {
        let mut world = Circuit::new(test_config());
        world.load(rc_netlist()).expect("loads");
        let mut config = world.config().clone();
        config.initial_omega = 1.0;
        world.set_config(config);
    }

    #[test]
    #[should_panic(expected = "fixed at construction: init")]
    fn set_config_rejects_a_changed_initial_plan() {
        let mut world = Circuit::new(test_config());
        world.load(rc_netlist()).expect("loads");
        let mut config = world.config().clone();
        config.init.channels[0] = !config.init.channels[0];
        world.set_config(config);
    }

    #[test]
    #[should_panic(expected = "invalid configuration")]
    fn set_config_rejects_an_invalid_configuration() {
        let mut world = Circuit::new(test_config());
        world.load(rc_netlist()).expect("loads");
        let mut config = world.config().clone();
        config.atol = -1.0;
        world.set_config(config);
    }

    #[test]
    #[should_panic(expected = "edits are pending")]
    fn set_config_is_gated_while_edits_are_pending() {
        let mut world = Circuit::new(test_config());
        world.load(rc_netlist()).expect("loads");
        world.modify_element(Id::<Element>::new(1), ElementData::resistor(2.0));
        world.set_config(world.config().clone());
    }

    #[test]
    fn edits_are_gated_and_graded() {
        let mut world = Circuit::new(test_config());
        let g = world.add_node();
        world.set_preferred_reference(g, true);
        let a = world.add_node();
        let b = world.add_node();
        let source = world.add_element(ElementData::voltage_source(Some(0.0)));
        world.connect(source, 0, a);
        world.connect(source, 1, g);
        let r1 = world.add_element(ElementData::resistor(1.0));
        world.connect(r1, 0, a);
        world.connect(r1, 1, b);
        let r2 = world.add_element(ElementData::resistor(2.0));
        world.connect(r2, 0, b);
        world.connect(r2, 1, g);

        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = world.layout();
        }))
        .is_err());
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = world.advance(0.1, Scheme::Trapezoidal);
        }))
        .is_err());
        assert!(world.state().edits_pending);
        let report = world.finish_edits().expect("commits");
        assert!(report.structure_changed);
        assert_eq!(report.level, DirtyLevel::Structure);
        let epoch = report.topo_epoch;

        world.modify_element(r1, ElementData::resistor(2.0));
        let report = world.finish_edits().expect("commits");
        assert_eq!(report.level, DirtyLevel::Numeric);
        assert_eq!(report.topo_epoch, epoch);
        assert!(!report.structure_changed);

        world.modify_element(r1, ElementData::resistor(0.0));
        let report = world.finish_edits().expect("commits");
        assert_eq!(report.level, DirtyLevel::Structure);
        assert_eq!(report.topo_epoch, epoch + 1);

        world.modify_element(source, ElementData::voltage_source(Some(1.0)));
        let report = world.finish_edits().expect("commits");
        assert_eq!(report.level, DirtyLevel::Rhs);
        assert_eq!(report.topo_epoch, epoch + 1, "an RHS edit keeps the epoch");
        assert!(!report.structure_changed);
    }

    #[test]
    fn interface_parameter_change_is_not_a_rebuild() {
        let mut world = Circuit::new(test_config());
        let g = world.add_node();
        world.set_preferred_reference(g, true);
        let a = world.add_node();
        let generator = world.add_element(ElementData::generator(Generator::new(
            1, 1.0, 1, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0,
        )));
        world.connect(generator, 0, a);
        world.connect(generator, 1, g);
        let resistor = world.add_element(ElementData::resistor(1.0));
        world.connect(resistor, 0, a);
        world.connect(resistor, 1, g);
        world.finish_edits().unwrap();
        let epoch = world.state().topo_epoch;

        world.modify_element(
            generator,
            ElementData::generator(Generator::new(1, 1.0, 1, 2.0, 0.0, 0.0, 0.0, 1.0, 1.0)),
        );
        let report = world.finish_edits().expect("commits");
        assert_eq!(report.level, DirtyLevel::None);
        assert_eq!(report.topo_epoch, epoch);
    }

    #[test]
    fn structural_edit_carries_the_state() {
        let mut world = Circuit::new(rc_config());
        world.load(rc_netlist()).unwrap();
        advance_for(&mut world, 0.1, 0.2);
        let before = node_value(&mut world, Id::<Node>::new(2));
        assert!((before - 1.0).abs() > 1e-3);

        // Add a branch between `a` and `b`: structural, but the node voltage
        // must survive.
        let extra = world.add_element(ElementData::resistor(1000.0));
        world.connect(extra, 0, Id::<Node>::new(1));
        world.connect(extra, 1, Id::<Node>::new(2));
        let report = world.finish_edits().expect("commits");
        assert!(report.structure_changed);
        let after = node_value(&mut world, Id::<Node>::new(2));
        assert_eq!(before.to_bits(), after.to_bits());
    }

    #[test]
    fn compact_remaps_handles_and_keeps_state() {
        let mut world = Circuit::new(rc_config());
        world.load(rc_netlist()).unwrap();
        advance_for(&mut world, 0.1, 0.2);
        let before = node_value(&mut world, Id::<Node>::new(2));
        let remap = world.compact().expect("compacts");
        let new_b = remap.node(2).expect("node survives");
        let after = node_value(&mut world, new_b);
        assert_eq!(before.to_bits(), after.to_bits());
    }

    #[test]
    fn reset_restores_the_initial_plan() {
        let mut world = Circuit::new(rc_config());
        world.load(rc_netlist()).unwrap();
        advance_for(&mut world, 0.1, 0.2);
        world.reset().expect("reset");
        assert_eq!(world.state_ref().phi, 0.0);
        assert!((node_value(&mut world, Id::<Node>::new(2)) - 1.0).abs() < 1e-12);
        advance_for(&mut world, 0.1, 0.1);
        assert!((node_value(&mut world, Id::<Node>::new(2)) - 20.0 / 21.0).abs() < 1e-10);
    }

    #[test]
    #[should_panic(expected = "numbering versions differ")]
    fn advancing_with_a_mismatched_numbering_panics() {
        let mut world = Circuit::new(rc_config());
        world.load(rc_netlist()).unwrap();
        advance_for(&mut world, 0.1, 0.1);
        // Force the only invariant left after the state stopped carrying the
        // stamp: the circuit and the compiled product must agree.
        let version = &world.compiled.numbering_version;
        world.numbering_version = version.wrapping_add(1);
        let _ = world.advance(0.1, Scheme::Trapezoidal);
    }

    #[test]
    fn reset_rejects_an_invalid_plan_and_keeps_the_state() {
        let mut world = Circuit::new(rc_config());
        world.load(rc_netlist()).unwrap();
        advance_for(&mut world, 0.1, 0.2);
        let phi = world.state_ref().phi;
        let version = world.numbering_version;
        let value = node_value(&mut world, Id::<Node>::new(2));

        let mut config = world.config.clone();
        config.init.values[0].value = f64::NAN;
        world.config = config;
        let error = world.reset().expect_err("invalid plan");
        assert!(error
            .0
            .iter()
            .any(|item| item.code == crate::diag::IssueCode::InvalidInitialValue));
        // Nothing was applied: the state keeps running from where it was.
        assert_eq!(world.state_ref().phi, phi);
        assert_eq!(world.numbering_version, version);
        assert_eq!(node_value(&mut world, Id::<Node>::new(2)), value);
    }

    #[test]
    #[should_panic(expected = "edits are pending")]
    fn reset_is_gated_while_edits_are_pending() {
        let mut world = Circuit::new(rc_config());
        world.load(rc_netlist()).unwrap();
        world.modify_element(Id::<Element>::new(1), ElementData::resistor(2.0));
        let _ = world.reset();
    }

    fn vsc_world(q_ref: f64) -> (Circuit, Id<Element>) {
        let mut netlist = Netlist::new();
        let g = netlist.add_node();
        netlist.set_preferred_reference(g, true);
        let ac_bus = netlist.add_node();
        let dc_bus = netlist.add_node();
        let grid = netlist.add_element(ElementData::dynamic(Box::new(AcVoltageSource::new(
            Complex64::new(1000.0, 0.0),
        ))));
        netlist.connect(grid, 0, ac_bus);
        netlist.connect(grid, 1, g);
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
        netlist.connect(vsc, 0, ac_bus);
        netlist.connect(vsc, 1, g);
        netlist.connect(vsc, 2, dc_bus);
        netlist.connect(vsc, 3, g);
        let capacitor = netlist.add_element(ElementData::capacitor(0.01));
        netlist.connect(capacitor, 0, dc_bus);
        netlist.connect(capacitor, 1, g);
        let load = netlist.add_element(ElementData::resistor(1000.0));
        netlist.connect(load, 0, dc_bus);
        netlist.connect(load, 1, g);
        let config = Config {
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
        let mut world = Circuit::new(config);
        world.load(netlist).unwrap();
        (world, vsc)
    }

    fn column_value(world: &mut Circuit, element: Id<Element>, offset: usize) -> f64 {
        let start = world.layout().elements[element.index() as usize]
            .as_ref()
            .unwrap()
            .columns
            .as_ref()
            .unwrap()
            .start as usize;
        world.output_columns()[start + offset]
    }

    #[test]
    fn a_committed_edit_recomputes_the_output_columns() {
        let (mut world, vsc) = vsc_world(0.0);
        advance_for(&mut world, 2e-4, 0.2);
        assert_eq!(column_value(&mut world, vsc, 1), 0.0, "Q echoes q_ref");

        // Interface-only edit: nothing in `K`/`C` changes, but the `Q` column
        // must reflect the new set point immediately, without a step.
        let mut data = world
            .netlist()
            .elements
            .get(vsc.index())
            .unwrap()
            .data
            .clone();
        if let ElementData::Vsc(ref mut vsc) = data {
            vsc.q_ref = 500.0;
        }
        world.modify_element(vsc, data);
        let report = world.finish_edits().unwrap();
        assert_eq!(report.level, DirtyLevel::None);
        assert_eq!(column_value(&mut world, vsc, 1), 500.0);
    }

    #[test]
    fn mutual_network_parameters_are_graded_numerically_and_structurally() {
        let mut world = Circuit::new(test_config());
        let g = world.add_node();
        world.set_preferred_reference(g, true);
        let p = world.add_node();
        let s = world.add_node();
        let full = Mat::from_rows(&[&[1.0, 0.5], &[0.5, 1.0]]).unwrap();
        let element = world.add_element(ElementData::mutual_network(
            vec![0.1, 0.1],
            1.0,
            full.clone(),
        ));
        world.connect(element, 0, p);
        world.connect(element, 1, g);
        world.connect(element, 2, s);
        world.connect(element, 3, g);
        let report = world.finish_edits().unwrap();
        assert_eq!(report.level, DirtyLevel::Structure);
        let epoch = report.topo_epoch;

        // Scaling `l0` changes only the coefficients.
        world.modify_element(
            element,
            ElementData::mutual_network(vec![0.1, 0.1], 2.0, full.clone()),
        );
        let report = world.finish_edits().unwrap();
        assert_eq!(report.level, DirtyLevel::Numeric);
        assert_eq!(report.topo_epoch, epoch);

        // A rank change adds an extra unknown: the declaration changes.
        let rank_one = Mat::from_rows(&[&[1.0, 1.0], &[1.0, 1.0]]).unwrap();
        world.modify_element(
            element,
            ElementData::mutual_network(vec![0.1, 0.1], 2.0, rank_one),
        );
        let report = world.finish_edits().unwrap();
        assert_eq!(report.level, DirtyLevel::Structure);
        assert!(report.structure_changed);
        assert_eq!(report.topo_epoch, epoch + 1);
    }

    #[test]
    fn failed_load_and_failed_commit_are_transactional() {
        let mut world = Circuit::new(rc_config());
        world.load(rc_netlist()).unwrap();
        let epoch = world.state().topo_epoch;
        let before = format!("{:?}", world.netlist().elements.get(1).unwrap().data);

        // A netlist with two ideal sources in parallel fails the structural loop
        // check; the world keeps its netlist and epoch.
        let mut bad = Netlist::new();
        let g = bad.add_node();
        bad.set_preferred_reference(g, true);
        let a = bad.add_node();
        for value in [1.0, 2.0] {
            let source = bad.add_element(ElementData::voltage_source(Some(value)));
            bad.connect(source, 0, a);
            bad.connect(source, 1, g);
        }
        let error = world.load(bad).unwrap_err();
        match error {
            CompileError::InvalidNetlist(issues) => assert!(issues
                .iter()
                .any(|item| item.code == crate::diag::IssueCode::InvalidTopology)),
            other => panic!("unexpected error: {other:?}"),
        }
        assert_eq!(world.state().topo_epoch, epoch);
        assert_eq!(
            before,
            format!("{:?}", world.netlist().elements.get(1).unwrap().data)
        );

        // A failing structural commit leaves the product and the epoch alone.
        let bad_element = world.add_element(ElementData::resistor(-1.0));
        let error = world.finish_edits().unwrap_err();
        match error {
            CompileError::InvalidNetlist(issues) => assert!(issues
                .iter()
                .any(|item| item.code == crate::diag::IssueCode::InvalidParameter)),
            other => panic!("unexpected error: {other:?}"),
        }
        assert_eq!(world.state().topo_epoch, epoch);
        assert!(world.state().edits_pending);

        // Dropping the bad element commits normally.
        world.remove_element(bad_element);
        let report = world.finish_edits().unwrap();
        assert!(report.structure_changed);
        assert_eq!(report.topo_epoch, epoch + 1);
    }

    #[test]
    fn check_with_matches_load_on_the_skipped_blocks() {
        let mut netlist = rc_netlist();
        // A floating capacitor island has no source and no measurement, so its
        // DC block is skipped unless the initial-value plan declares the
        // channel. `Circuit::check` alone would take the empty plan.
        let a = netlist.add_node();
        let b = netlist.add_node();
        let floating = netlist.add_element(ElementData::capacitor(1.0));
        netlist.connect(floating, 0, a);
        netlist.connect(floating, 1, b);

        let plain = compile::compile(&netlist, [false, false], 0).unwrap();
        let declared = compile::compile(&netlist, [true, false], 0).unwrap();
        assert_eq!(declared.skipped_blocks + 1, plain.skipped_blocks);

        assert!(Circuit::check(&netlist).is_empty());
        assert!(Circuit::check_with(&netlist, [true, false]).is_empty());

        let mut world = Circuit::new(rc_config());
        let info = world.load(netlist).unwrap();
        assert_eq!(info.skipped_blocks, declared.skipped_blocks);
        assert_eq!(info.blocks as usize, declared.blocks.len());
    }

    #[test]
    fn replay_is_bit_identical() {
        let mut first = Circuit::new(rc_config());
        first.load(rc_netlist()).unwrap();
        let mut second = Circuit::new(rc_config());
        second.load(rc_netlist()).unwrap();
        for _ in 0..5 {
            advance_for(&mut first, 0.1, 0.1);
            advance_for(&mut second, 0.1, 0.1);
        }
        let a = first.state_ref();
        let b = second.state_ref();
        assert_eq!(a.x_dc, b.x_dc);
        assert_eq!(a.x_ac, b.x_ac);
        assert_eq!(a.phi.to_bits(), b.phi.to_bits());
        assert_eq!(first.output_columns(), second.output_columns());
    }

    #[test]
    fn a_codec_round_trip_resumes_the_run_trajectory() {
        let mut world = Circuit::new(rc_config());
        world.load(rc_netlist()).unwrap();
        advance_for(&mut world, 0.1, 0.2);
        let bytes = world.state_ref().to_bytes().expect("encodes");
        let decoded = State::from_bytes(&bytes).expect("decodes");

        let mut restored =
            Circuit::from_netlist_and_state(rc_config(), rc_netlist(), decoded).expect("installs");
        assert_eq!(
            restored.state_ref().omega_update_in.to_bits(),
            world.state_ref().omega_update_in.to_bits()
        );

        advance_for(&mut world, 0.1, 0.1);
        advance_for(&mut restored, 0.1, 0.1);
        assert_eq!(
            node_value(&mut world, Id::<Node>::new(2)).to_bits(),
            node_value(&mut restored, Id::<Node>::new(2)).to_bits()
        );
    }

    #[test]
    fn from_netlist_and_state_restores_and_continues() {
        let config = rc_config();
        let netlist = rc_netlist();
        let mut world = Circuit::new(config.clone());
        world.load(netlist.clone()).unwrap();
        advance_for(&mut world, 0.1, 0.2);
        let bytes = world.state_ref().to_bytes().expect("encodes");
        let decoded = State::from_bytes(&bytes).expect("decodes");

        let mut restored =
            Circuit::from_netlist_and_state(config, netlist, decoded).expect("restores");
        assert_eq!(
            restored.numbering_version,
            restored.compiled.numbering_version
        );
        assert!(restored.workspace.columns_dirty);
        assert_eq!(
            restored.state_ref().omega_update_in.to_bits(),
            world.state_ref().omega_update_in.to_bits()
        );

        advance_for(&mut world, 0.1, 0.1);
        advance_for(&mut restored, 0.1, 0.1);
        assert_eq!(
            node_value(&mut world, Id::<Node>::new(2)).to_bits(),
            node_value(&mut restored, Id::<Node>::new(2)).to_bits()
        );
    }

    #[test]
    fn from_netlist_and_state_rejects_a_mismatched_state() {
        let config = rc_config();
        let netlist = rc_netlist();
        let mut world = Circuit::new(config.clone());
        world.load(netlist.clone()).unwrap();
        advance_for(&mut world, 0.1, 0.1);

        let mut bad = world.state_ref().clone();
        bad.x_dc.pop();
        let error = Circuit::from_netlist_and_state(config.clone(), netlist.clone(), bad)
            .expect_err("a state with the wrong length is rejected");
        assert_eq!(error, RestoreError::StateMismatch);

        let mut bad = world.state_ref().clone();
        bad.omega_update_in = f64::NAN;
        let error = Circuit::from_netlist_and_state(config, netlist, bad)
            .expect_err("a non-finite state is rejected");
        assert_eq!(error, RestoreError::StateMismatch);
    }

    #[test]
    #[should_panic(expected = "invalid configuration")]
    fn from_netlist_and_state_rejects_an_invalid_config() {
        let config = rc_config();
        let mut world = Circuit::new(config.clone());
        world.load(rc_netlist()).unwrap();
        let mut bad_config = config;
        bad_config.atol = -1.0;
        let _ =
            Circuit::from_netlist_and_state(bad_config, rc_netlist(), world.state_ref().clone());
    }

    #[test]
    fn from_netlist_and_state_rejects_an_invalid_netlist() {
        let config = rc_config();
        let mut world = Circuit::new(config.clone());
        world.load(rc_netlist()).unwrap();

        // Two ideal voltage sources in parallel fail the structural loop check.
        let mut bad_netlist = Netlist::new();
        let g = bad_netlist.add_node();
        bad_netlist.set_preferred_reference(g, true);
        let a = bad_netlist.add_node();
        for value in [1.0, 2.0] {
            let source = bad_netlist.add_element(ElementData::voltage_source(Some(value)));
            bad_netlist.connect(source, 0, a);
            bad_netlist.connect(source, 1, g);
        }
        let error = Circuit::from_netlist_and_state(config, bad_netlist, world.state_ref().clone())
            .expect_err("an invalid netlist is rejected");
        assert!(
            matches!(error, RestoreError::InvalidNetlist(_)),
            "{error:?}"
        );
    }

    #[test]
    fn from_netlist_and_state_accepts_a_dangling_initial_plan() {
        let config = rc_config();
        let mut world = Circuit::new(config.clone());
        world.load(rc_netlist()).unwrap();
        advance_for(&mut world, 0.1, 0.2);

        // The initial plan targets node `b`; deleting the node and its branches
        // leaves a dangling entry, exactly like a live document after edits.
        world.remove_element(Id::<Element>::new(1));
        world.remove_element(Id::<Element>::new(2));
        world.remove_node(Id::<Node>::new(2));
        world.finish_edits().expect("commits");

        let restored = Circuit::from_netlist_and_state(
            config,
            world.netlist().clone(),
            world.state_ref().clone(),
        )
        .expect("a dangling plan entry is accepted");
        assert_eq!(restored.config().init.values.len(), 1);
        assert_eq!(
            restored.config().init.values[0].target,
            InitTarget::Node(Id::<Node>::new(2))
        );
        assert_eq!(restored.layout().topo_epoch, 1);
    }

    #[test]
    fn from_netlist_and_state_accepts_a_same_shape_netlist() {
        let config = rc_config();
        let netlist = rc_netlist();
        let mut world = Circuit::new(config.clone());
        world.load(netlist.clone()).unwrap();
        advance_for(&mut world, 0.1, 0.1);

        // Same topology and dimensions, different parameter: the state carries
        // no netlist fingerprint, so only the buffer lengths are checkable.
        let mut other = netlist;
        other.replace_element_data(Id::<Element>::new(1), ElementData::resistor(2.0));
        let restored = Circuit::from_netlist_and_state(config, other, world.state_ref().clone())
            .expect("only the dimensions are checkable");
        assert_eq!(restored.layout().topo_epoch, 1);
    }

    #[test]
    fn world_check_reports_structural_errors() {
        let mut netlist = Netlist::new();
        let g = netlist.add_node();
        netlist.set_preferred_reference(g, true);
        let a = netlist.add_node();
        let source = netlist.add_element(ElementData::current_source(Some(1.0)));
        netlist.connect(source, 0, a);
        netlist.connect(source, 1, g);
        let diagnostics = Circuit::check(&netlist);
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == crate::diag::IssueCode::InvalidTopology));
    }

    #[test]
    fn reported_frequency_reads_the_declared_interface_unknown() {
        let mut world = Circuit::new(test_config());
        let g = world.add_node();
        world.set_preferred_reference(g, true);
        let a = world.add_node();
        let generator = world.add_element(ElementData::generator(Generator::new(
            1, 1.0, 2, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0,
        )));
        world.connect(generator, 0, a);
        world.connect(generator, 1, g);
        let resistor = world.add_element(ElementData::resistor(1.0));
        world.connect(resistor, 0, a);
        world.connect(resistor, 1, g);
        world.finish_edits().unwrap();
        let slots = &world.compiled.elements[generator.index() as usize]
            .as_ref()
            .expect("generator compiled")
            .slots;
        world.state.u[slots.u.start as usize + 1] = 2.5;
        let frequency = crate::run::reported_frequency(&world.compiled, &world.state.u)
            .expect("generator reports");
        assert!((frequency - 5.0).abs() < 1e-12);
    }

    #[test]
    fn numeric_edit_only_rebuilds_the_affected_cluster() {
        let mut config = test_config();
        config.init = InitialPlan::default();
        let mut world = Circuit::new(config);
        let mut netlist = Netlist::new();
        // Two independent voltage dividers -> two islands/clusters.
        let mut elements = Vec::new();
        for _ in 0..2 {
            let g = netlist.add_node();
            netlist.set_preferred_reference(g, true);
            let a = netlist.add_node();
            let b = netlist.add_node();
            let source = netlist.add_element(ElementData::voltage_source(Some(0.0)));
            netlist.connect(source, 0, a);
            netlist.connect(source, 1, g);
            let r1 = netlist.add_element(ElementData::resistor(1.0));
            netlist.connect(r1, 0, a);
            netlist.connect(r1, 1, b);
            let r2 = netlist.add_element(ElementData::resistor(2.0));
            netlist.connect(r2, 0, b);
            netlist.connect(r2, 1, g);
            elements.push((source, r1, r2));
        }
        world.load(netlist).expect("loads");
        advance_for(&mut world, 0.1, 0.1);
        let numeric = world.numeric.as_ref().expect("numeric");
        let untouched_before = numeric.clusters[1].k_dc.as_ref().unwrap().values().to_vec();
        let untouched_rebuilds = numeric.clusters[1].rebuilds;

        let (_, r1, _) = elements[0];
        world.modify_element(r1, ElementData::resistor(3.0));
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
        advance_for(&mut world, 0.1, 0.1);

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
    #[allow(clippy::type_complexity)]
    fn two_divider_netlist() -> (Netlist, Vec<(Id<Node>, Id<Node>)>, Vec<Id<Element>>) {
        let mut netlist = Netlist::new();
        let mut nodes = Vec::new();
        let mut elements = Vec::new();
        for extra_branch in [false, true] {
            let g = netlist.add_node();
            netlist.set_preferred_reference(g, true);
            let a = netlist.add_node();
            let b = netlist.add_node();
            let source = netlist.add_element(ElementData::voltage_source(Some(0.0)));
            netlist.connect(source, 0, a);
            netlist.connect(source, 1, g);
            let r1 = netlist.add_element(ElementData::resistor(1.0));
            netlist.connect(r1, 0, a);
            netlist.connect(r1, 1, b);
            let r2 = netlist.add_element(ElementData::resistor(2.0));
            netlist.connect(r2, 0, b);
            netlist.connect(r2, 1, g);
            if extra_branch {
                let r3 = netlist.add_element(ElementData::resistor(3.0));
                netlist.connect(r3, 0, b);
                netlist.connect(r3, 1, g);
            }
            nodes.push((a, b));
            elements.push(r1);
        }
        (netlist, nodes, elements)
    }

    fn cluster_of(world: &Circuit, element: Id<Element>) -> usize {
        world
            .compiled
            .element(element)
            .and_then(|element| element.cluster)
            .expect("cluster") as usize
    }

    #[test]
    fn a_structural_edit_reuses_the_untouched_cluster_symbolic() {
        let mut config = test_config();
        config.init = InitialPlan::default();
        let mut world = Circuit::new(config);
        let (netlist, nodes, elements) = two_divider_netlist();
        world.load(netlist).expect("loads");
        assert_eq!(world.compiled.symbolic_reuses, 0);
        advance_for(&mut world, 0.1, 0.1);

        let changed = cluster_of(&world, elements[0]);
        let unchanged = cluster_of(&world, elements[1]);
        assert_ne!(changed, unchanged);

        // A new branch in the first cluster; the second cluster is untouched.
        let (a, b) = nodes[0];
        let extra = world.add_element(ElementData::resistor(4.0));
        world.connect(extra, 0, a);
        world.connect(extra, 1, b);
        let report = world.finish_edits().expect("commits");
        assert!(report.structure_changed);

        // Exactly the untouched cluster handed its factorisation over.
        assert_eq!(world.compiled.symbolic_reuses, 1);
        assert!(world.compiled.clusters[unchanged].symbolic.is_some());
        assert!(world.compiled.clusters[changed].symbolic.is_some());
        // The reused factor is a usable one: the next step still solves.
        advance_for(&mut world, 0.1, 0.1);
    }

    #[test]
    fn edits_are_recorded_on_the_affected_blocks() {
        let mut world = Circuit::new(rc_config());
        world.load(rc_netlist()).unwrap();
        let resistor = Id::<Element>::new(1);
        world.modify_element(resistor, ElementData::resistor(2.0));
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

        advance_for(&mut world, 0.1, 0.1);
        assert_eq!(world.state().dirty, DirtyLevel::None);
    }

    #[test]
    fn solver_failure_is_triggerable_by_extreme_tolerances() {
        let (mut world, _vsc) = vsc_world(0.0);
        let phi = world.state_ref().phi;
        let value = node_value(&mut world, Id::<Node>::new(0));
        let mut config = world.config.clone();
        // One Newton iteration with a zero convergence threshold cannot pass the
        // implicit solve, so every attempt fails and the step is rejected. This
        // is the stable failure injection the main harness relies on.
        config.max_iter = 1;
        config.atol = 0.0;
        config.rtol = 0.0;
        world.config = config;

        let error = world
            .advance(2e-4, Scheme::Trapezoidal)
            .expect_err("the step must fail");
        assert!(
            matches!(error, RunError::NotConverged { .. }),
            "unexpected error: {error:?}"
        );
        // The failed step is not committed.
        assert_eq!(world.state_ref().phi, phi);
        assert_eq!(node_value(&mut world, Id::<Node>::new(0)), value);
    }
}
