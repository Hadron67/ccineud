//! `GameWorld`: the state root of one open document.
//!
//! A `GameWorld` bundles the world model, the simulator (a core world plus the
//! assembly that maps model objects to core handles) and the run state. The
//! terrain cache, alarms, history, statistics and the undo stack join it in
//! their own milestones; their fields are not invented here before they exist.

use ccineud_common::proto::DocState;
use ccineud_common::registry::Registry;
use ccineud_core::config::Config;

use crate::assemble::{assemble_all, AssembleError, Assembly};
use crate::edit::undo::UndoStack;
use crate::model::map::TerrainCache;
use crate::model::WorldModel;
use crate::sim::alarm::{AlarmCache, AlarmTable};
use crate::sim::history::HistoryRing;
use crate::sim::inject::Injector;
use crate::sim::log::LogRing;
use crate::sim::SceneCache;

/// Solver state of one document.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SolverState {
    /// The last commit and advance succeeded.
    Ok,
    /// The last advance failed.
    Failed,
    /// The last `finish_edits` was rejected.
    CoreInvalid,
}

/// The persistent and clock part of a document's run state.
#[derive(Clone, Debug, PartialEq)]
pub struct RunState {
    /// Start of day in seconds (`0..86400`), display only.
    pub start_of_day: f64,
    /// Simulation seconds since the world was created.
    pub sim_time: f64,
    /// Speed: `0/1/10/60/600` simulation steps per wall-clock second.
    pub speed: u16,
    /// Paused flag.
    pub paused: bool,
    /// Load level multiplier, `0.5..=2.0`.
    pub load_level: f32,
    /// Completed objective codes, ascending; the only persisted objective
    /// state.
    pub objectives: Vec<u16>,
    /// Simulation time each pending objective's condition became true; runtime
    /// state used by the duration window, never saved.
    pub objective_since: std::collections::BTreeMap<u16, f64>,
    /// Wall-clock remainder of less than one simulation step, in seconds.
    pub wall_acc: f64,
    /// Simulation seconds completed over the last wall-clock second.
    pub achieved_speed: f32,
    /// Solver state.
    pub solver: SolverState,
    /// Undo and redo lists of this document; never saved.
    pub undo: UndoStack,
    /// Active alarms and their aggregation; never saved.
    pub alarms: AlarmTable,
    /// Statistic history ring (one sample per simulation second); never saved.
    pub history: HistoryRing,
    /// Runtime log ring; never saved.
    pub log: LogRing,
}

impl Default for RunState {
    fn default() -> RunState {
        RunState {
            start_of_day: 6.0 * 3600.0,
            sim_time: 0.0,
            speed: 1,
            paused: false,
            load_level: 1.0,
            objectives: Vec::new(),
            objective_since: std::collections::BTreeMap::new(),
            wall_acc: 0.0,
            achieved_speed: 0.0,
            solver: SolverState::Ok,
            undo: UndoStack::new(),
            alarms: AlarmTable::default(),
            history: HistoryRing::with_capacity(crate::sim::history::HISTORY_CAPACITY),
            log: LogRing::default(),
        }
    }
}

/// The simulator of one document: the core world plus the assembly map.
#[derive(Debug)]
pub struct Simulator {
    /// Electrical truth.
    pub core: ccineud_core::world::World,
    /// Assembly: plan cache, pin-to-network map, line groups and ownership.
    pub assembly: Assembly,
    /// Display table plus the row-aligned value accessors.
    pub scene: SceneCache,
    /// Compiled alarm rules targeting the current model.
    pub alarms: AlarmCache,
    /// Compiled objective rules targeting the current registry.
    pub objectives: crate::sim::ObjectiveCache,
    /// Load-injection refresh bookkeeping.
    pub injector: Injector,
    /// Diagnostics of the last failed step.
    pub diagnostics: Vec<ccineud_core::diag::Diagnostic>,
    /// Wall-clock window used to derive `achieved_speed`.
    pub achieved_wall: f64,
    /// Simulation seconds completed in the current window.
    pub achieved_sim: f64,
}

impl Simulator {
    /// Number of core primitives, for the debug summary.
    pub fn part_count(&self) -> usize {
        self.assembly
            .binding
            .units
            .iter()
            .map(|unit| unit.parts.len())
            .sum()
    }
}

/// One document's world.
#[derive(Debug)]
pub struct GameWorld {
    /// World model.
    pub model: WorldModel,
    /// Simulator.
    pub sim: Simulator,
    /// Run state.
    pub run: RunState,
    /// Terrain cache (loaded chunks); runtime state, never saved.
    pub terrain: TerrainCache,
    /// Renderer UI blob (camera, panels, view flags).
    pub ui_blob: Vec<u8>,
}

impl GameWorld {
    /// Builds a world from an already generated model and assembles it.
    pub fn new(
        model: WorldModel,
        registry: &Registry,
        config: Config,
        run: RunState,
    ) -> Result<GameWorld, AssembleError> {
        let mut core = ccineud_core::world::World::new(config);
        let mut assembly = assemble_all(&model, registry, &mut core)?;
        let scene = SceneCache::build(&model, registry, &core, &mut assembly);
        let alarms = match core.layout() {
            Ok(layout) => AlarmCache::build(&model, registry, &assembly, layout),
            Err(_) => AlarmCache::default(),
        };
        let objectives = match core.layout() {
            Ok(layout) => crate::sim::ObjectiveCache::build(&model, registry, &assembly, layout),
            Err(_) => crate::sim::ObjectiveCache::default(),
        };
        let mut terrain = TerrainCache::default();
        terrain.set_world(model.seed, crate::model::map::map_hash(&model.map.map));
        Ok(GameWorld {
            model,
            sim: Simulator {
                core,
                assembly,
                scene,
                alarms,
                objectives,
                injector: Injector::new(),
                diagnostics: Vec::new(),
                achieved_wall: 0.0,
                achieved_sim: 0.0,
            },
            run,
            terrain,
            ui_blob: Vec::new(),
        })
    }

    /// Builds a world from a restored core world and binding table.
    ///
    /// The display table, the compiled alarm rules and the terrain cache are
    /// derived data: they are rebuilt from the model instead of being stored.
    pub fn restore(
        model: WorldModel,
        registry: &Registry,
        mut run: RunState,
        core: ccineud_core::world::World,
        binding: crate::assemble::BindingDraft,
        ui_blob: Vec<u8>,
    ) -> Result<GameWorld, crate::error::ErrorCode> {
        let assembly = crate::assemble::restore_assembly(&model, registry, &core, binding)?;
        let mut sim = Simulator {
            core,
            assembly,
            scene: SceneCache::default(),
            alarms: AlarmCache::default(),
            objectives: crate::sim::ObjectiveCache::default(),
            injector: Injector::new(),
            diagnostics: Vec::new(),
            achieved_wall: 0.0,
            achieved_sim: 0.0,
        };
        // The save file does not carry the injector's "unconditional refresh"
        // bit; a restored world behaves like one that has already been running,
        // so the refresh decision stays a function of the core state, the model
        // and `sim_time`.
        sim.injector.clear_forced();
        let core_time = sim.core.state().t;
        if (core_time - run.sim_time).abs() > 1e-9 {
            // The core's `t` is authoritative: the model time is derived from
            // the same clock and a mismatch means the file was written by a
            // different build or edited by hand.
            run.sim_time = core_time;
            sim.diagnostics.push(ccineud_core::diag::Diagnostic::warning(
                ccineud_core::diag::Code::StateVersionMismatch,
            ));
        }
        let scene = SceneCache::build(&model, registry, &sim.core, &mut sim.assembly);
        sim.scene = scene;
        sim.alarms = match sim.core.layout() {
            Ok(layout) => AlarmCache::build(&model, registry, &sim.assembly, layout),
            Err(_) => AlarmCache::default(),
        };
        sim.objectives = match sim.core.layout() {
            Ok(layout) => crate::sim::ObjectiveCache::build(&model, registry, &sim.assembly, layout),
            Err(_) => crate::sim::ObjectiveCache::default(),
        };
        run.objectives.sort_unstable();
        run.objectives.dedup();
        let mut terrain = TerrainCache::default();
        terrain.set_world(model.seed, crate::model::map::map_hash(&model.map.map));
        Ok(GameWorld {
            model,
            sim,
            run,
            terrain,
            ui_blob,
        })
    }

    /// The document state derived from the run state.
    pub fn doc_state(&self) -> DocState {
        match self.run.solver {
            SolverState::CoreInvalid => DocState::CoreInvalid,
            SolverState::Failed => DocState::Failed,
            SolverState::Ok => {
                if self.run.paused {
                    DocState::Paused
                } else {
                    DocState::Running
                }
            }
        }
    }

    /// The configured speed in simulation steps per second.
    pub fn steps_per_second(&self) -> u32 {
        match self.run.speed {
            0 => 0,
            1 => 10,
            10 => 100,
            60 => 600,
            600 => 6000,
            other => u32::from(other) * 10,
        }
    }
}

/// The session configuration template: the core defaults plus the game
/// defaults for step levels and the reference angular frequency.
pub fn default_core_config() -> Config {
    Config {
        step_levels: vec![0.1, 0.05, 0.025, 0.0125],
        omega_ref: std::f64::consts::TAU * 50.0,
        init: Default::default(),
        ..Config::default()
    }
}
