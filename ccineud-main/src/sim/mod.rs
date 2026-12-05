//! Simulation clock, load injection, scene table and snapshot sampling.
//!
//! The simulator advances in fixed 0.1 s steps. The wall clock only decides how
//! many steps one tick runs: the count is `floor(wall_acc * steps_per_second /
//! 0.1)`, the remainder stays in `wall_acc`, and the steps are run in full
//! without a time budget. A paused document and `speed = 0` do not advance and
//! do not accumulate wall time.
//!
//! Loads are constant-power injections refreshed from the last accepted node
//! voltages; the refresh reads only core state, model parameters and
//! `sim_time`, so saving and restoring a document resumes bit-for-bit.

pub mod alarm;
pub mod history;
pub mod inject;
pub mod log;
pub mod objective;
pub mod scene;
pub mod stats;
pub mod subject;

pub use alarm::{AlarmCache, AlarmDelta, AlarmTable};
pub use history::HistoryRing;
pub use inject::{refresh_injections, InjectReport};
pub use log::LogRing;
pub use objective::{ObjectiveCache, ObjectiveEval};
pub use scene::{SceneCache, SceneSample};

use ccineud_core::diag::Diagnostics;

use crate::game::SolverState;
use crate::session::GameSession;

/// One simulation step, in simulation seconds.
pub const SIM_STEP: f64 = 0.1;

/// Upper bound of one tick's wall-clock delta; excess wall time is dropped.
pub const MAX_TICK_DT: f64 = 0.25;

/// Length of the implicit-Euler window requested after a numeric state change
/// (five simulation steps).
pub const IMPLICIT_EULER_WINDOW: f64 = 0.5;

/// Normalizes a wall-clock delta: negative and NaN values become zero and the
/// value is clamped to [`MAX_TICK_DT`].
pub fn normalize_dt(dt: f64) -> f64 {
    if !dt.is_finite() || dt < 0.0 {
        0.0
    } else if dt > MAX_TICK_DT {
        MAX_TICK_DT
    } else {
        dt
    }
}

/// Simulation steps per wall-clock second for a speed setting.
pub fn steps_per_second(speed: u16) -> u32 {
    match speed {
        0 => 0,
        1 => 10,
        10 => 100,
        60 => 600,
        600 => 6000,
        other => u32::from(other) * 10,
    }
}

/// The outcome of one simulated tick.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct TickAdvance {
    /// Steps actually run.
    pub steps: u32,
    /// Whether a step failed (the document is now `Failed`).
    pub failed: bool,
}

/// The outcome of a direct `advance_sim` call (test path).
#[derive(Clone, Debug, PartialEq)]
pub struct SimSummary {
    /// Simulation seconds requested.
    pub requested: f64,
    /// Steps actually run.
    pub steps: u32,
    /// Simulation time after advancing.
    pub sim_time: f64,
    /// Solver state after advancing.
    pub solver: SolverState,
    /// Last core diagnostics when a step failed.
    pub diagnostics: Diagnostics,
}

impl GameSession {
    /// Advances one wall-clock tick: accumulates the delta, computes the step
    /// count from the document speed and runs every step.
    pub fn advance_wall(&mut self, dt: f64) -> TickAdvance {
        if matches!(
            self.world.run.solver,
            SolverState::CoreInvalid | SolverState::Failed
        ) {
            return TickAdvance::default();
        }
        if self.world.run.paused || self.world.run.speed == 0 {
            return TickAdvance::default();
        }
        let dt = normalize_dt(dt);
        if dt <= 0.0 {
            return TickAdvance::default();
        }
        let speed = steps_per_second(self.world.run.speed);
        if speed == 0 {
            return TickAdvance::default();
        }
        self.world.run.wall_acc += dt;
        // `wall_acc` is in seconds and `speed` is steps per wall second, so the
        // number of steps is `wall_acc * speed`; a step is 0.1 simulation
        // seconds.
        let exact = self.world.run.wall_acc * f64::from(speed);
        // A tiny epsilon keeps a 0.1 s boundary from being lost to the
        // floating-point representation of the accumulated remainder.
        let mut steps = (exact + 1e-9).floor() as u64;
        let mut advance = TickAdvance::default();
        if steps > 0 {
            self.world.run.wall_acc -= steps as f64 / f64::from(speed);
            if self.world.run.wall_acc < 0.0 {
                self.world.run.wall_acc = 0.0;
            }
            let mut budget = crate::sim::inject::REFRESH_BUDGET;
            while steps > 0 {
                steps -= 1;
                if self.advance_one_step(&mut advance, &mut budget) {
                    break;
                }
            }
        }
        self.account_achieved(dt, advance.steps);
        advance
    }

    /// Runs a fixed number of steps (the direct test path); wall-clock speed
    /// and pause are not consulted.
    pub fn advance_sim(&mut self, sim_secs: f64) -> SimSummary {
        let mut summary = SimSummary {
            requested: sim_secs,
            steps: 0,
            sim_time: self.world.run.sim_time,
            solver: self.world.run.solver,
            diagnostics: Vec::new(),
        };
        if !sim_secs.is_finite()
            || sim_secs <= 0.0
            || matches!(self.world.run.solver, SolverState::Failed)
        {
            return summary;
        }
        let total = (sim_secs / SIM_STEP + 1e-9).floor();
        if total <= 0.0 {
            return summary;
        }
        let total = if total > u32::MAX as f64 {
            u32::MAX
        } else {
            total as u32
        };
        let mut advance = TickAdvance::default();
        let mut budget = crate::sim::inject::REFRESH_BUDGET;
        for _ in 0..total {
            if self.advance_one_step(&mut advance, &mut budget) {
                break;
            }
        }
        summary.steps = advance.steps;
        summary.sim_time = self.world.run.sim_time;
        summary.solver = self.world.run.solver;
        summary.diagnostics = std::mem::take(&mut self.world.sim.diagnostics);
        summary
    }

    /// Retries one step after a failed advance; the caller decides when the
    /// retry is legal (a successful edit batch, not paused).
    pub fn retry_advance(&mut self) -> bool {
        if !matches!(self.world.run.solver, SolverState::Failed) {
            return false;
        }
        if self.world.run.paused || self.world.run.speed == 0 {
            return false;
        }
        let mut advance = TickAdvance::default();
        let mut budget = crate::sim::inject::REFRESH_BUDGET;
        self.advance_one_step(&mut advance, &mut budget);
        !advance.failed && advance.steps > 0
    }

    fn advance_one_step(&mut self, advance: &mut TickAdvance, budget: &mut u32) -> bool {
        if self.world.sim.core.state().edits_pending {
            return true;
        }
        let forced = self.world.sim.injector.forced();
        let report = match refresh_injections(
            &self.world.model,
            &self.registry,
            &mut self.world.sim.core,
            &mut self.world.sim.assembly,
            &self.world.run,
            *budget,
            forced,
        ) {
            Ok(report) => report,
            Err(diagnostics) => {
                self.world.run.solver = SolverState::CoreInvalid;
                self.world.sim.diagnostics = diagnostics;
                return true;
            }
        };
        *budget = budget.saturating_sub(report.updated);
        if report.scanned_all && forced {
            self.world.sim.injector.clear_forced();
        }
        match self.world.sim.core.advance_for(SIM_STEP) {
            Ok(_) => {
                self.world.run.sim_time += SIM_STEP;
                self.world.sim.diagnostics.clear();
                if matches!(self.world.run.solver, SolverState::Failed) {
                    self.world.run.solver = SolverState::Ok;
                }
                self.world.run.solver = SolverState::Ok;
                advance.steps += 1;
                self.record_history();
                false
            }
            Err(diagnostics) => {
                // One `advance_for` can accept leading sub-steps (event and
                // frequency-update boundaries inside the step) before a later
                // sub-step fails. Core keeps the last accepted tick, so the
                // model clock follows it: the failed step is never replayed and
                // `sim_time` stays the same source as the core `t` that the
                // save file and the injection refresh read.
                let core_time = self.world.sim.core.state().t;
                if core_time.is_finite() && core_time > self.world.run.sim_time {
                    self.world.run.sim_time = core_time;
                }
                self.world.run.solver = SolverState::Failed;
                self.world.sim.diagnostics = diagnostics;
                advance.failed = true;
                true
            }
        }
    }

    fn account_achieved(&mut self, wall: f64, steps: u32) {
        let sim = f64::from(steps) * SIM_STEP;
        self.world.sim.achieved_wall += wall;
        self.world.sim.achieved_sim += sim;
        if self.world.sim.achieved_wall >= 1.0 {
            self.world.run.achieved_speed =
                (self.world.sim.achieved_sim / self.world.sim.achieved_wall) as f32;
            self.world.sim.achieved_wall = 0.0;
            self.world.sim.achieved_sim = 0.0;
        }
    }
}
