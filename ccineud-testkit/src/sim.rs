//! The direct path: a thin wrapper over one `GameSession`.
//!
//! `Sim` is used for properties the protocol cannot show (assembly equivalence,
//! ownership tables, plan caches). Every mutating call goes through the same
//! function the main loop uses; `Sim` never re-implements semantics.

use ccineud_common::proto::{CmdOp, HistoryRange, HistorySample, SceneTable};
use ccineud_main::edit::EditOutcome;
use ccineud_main::game::GameWorld;
use ccineud_main::session::GameSession;
use ccineud_main::sim::alarm::AlarmTable;
use ccineud_main::sim::stats::StatsSample;
use ccineud_main::sim::SceneSample;
use ccineud_main::sim::SimSummary;
use ccineud_main::testkit::{
    AssemblyEquivalence, AssemblySummary, BindingReport, SolverConfigPatch,
};

/// A direct-path view of one loaded document.
#[derive(Debug)]
pub struct Sim<'a> {
    session: &'a mut GameSession,
    applied: u64,
}

impl<'a> Sim<'a> {
    /// Wraps a session (the world must already be loaded).
    pub fn new(session: &'a mut GameSession) -> Sim<'a> {
        Sim {
            session,
            applied: 0,
        }
    }

    /// Applies one command batch through the shared edit path.
    pub fn apply(&mut self, cmds: &[CmdOp]) -> EditOutcome {
        self.applied += 1;
        self.session.apply_cmd_batch(cmds)
    }

    /// Advances a fixed amount of simulation time through the shared step
    /// function; wall-clock speed and pause are not consulted.
    pub fn advance(&mut self, sim_secs: f64) -> SimSummary {
        self.session.advance_sim(sim_secs)
    }

    /// The current display table.
    pub fn table(&self) -> &SceneTable {
        self.session.scene_table()
    }

    /// Samples the display values from the current core state.
    pub fn sample(&mut self) -> Option<SceneSample> {
        self.session.sample_scene()
    }

    /// Samples the statistics and sandbox counters.
    pub fn stats(&mut self) -> Option<StatsSample> {
        self.session.sample_stats()
    }

    /// The assembly summary of the current session.
    pub fn assembly(&self) -> AssemblySummary {
        self.session.assembly_summary()
    }

    /// The ownership-table report of the current session.
    pub fn binding(&self) -> BindingReport {
        self.session.binding_report()
    }

    /// Compares the incremental assembly with a full reassembly.
    pub fn rebuild_and_compare(&mut self) -> AssemblyEquivalence {
        self.session.rebuild_and_compare()
    }

    /// The raw core world (test-only inspection).
    pub fn core(&self) -> &ccineud_core::world::World {
        self.session.core()
    }

    /// The product read-only world view.
    pub fn world(&self) -> &GameWorld {
        &self.session.world
    }

    /// The terrain cache of the session.
    pub fn terrain(&self) -> &ccineud_main::model::map::TerrainCache {
        &self.session.world.terrain
    }

    /// The live alarm table of the session.
    pub fn alarms(&self) -> &AlarmTable {
        self.session.alarms()
    }

    /// History samples inside a range.
    pub fn history(&self, range: HistoryRange) -> Vec<HistorySample> {
        self.session.history(range)
    }

    /// Forces the next advance to fail (solver-limit injection).
    pub fn force_solver_failure(&mut self) {
        self.session.force_solver_failure();
    }

    /// Overrides `sim_time` without touching the core clock.
    pub fn set_sim_time(&mut self, sim_time: f64) {
        self.session.set_sim_time(sim_time);
    }

    /// The report of the most recent injection refresh.
    pub fn inject_report(&self) -> &ccineud_main::sim::InjectReport {
        self.session.world.sim.injector.last_report()
    }

    /// Patches the runtime-tunable solver configuration.
    pub fn set_solver_config(
        &mut self,
        patch: SolverConfigPatch,
    ) -> Result<(), ccineud_common::proto::ErrorCode> {
        self.session.set_solver_config(patch)
    }

    /// The number of batches applied through this view.
    pub fn applied(&self) -> u64 {
        self.applied
    }
}
