//! One document's session: the world plus the registry clone it was built with.
//!
//! A session lives as long as its tab. CPU-side scratch state that depends on
//! editing (the clipboard, the undo stack) joins it in the edit milestone; the
//! session is the natural owner because closing a tab must release it.

use ccineud_common::proto::{DocId, HistoryRange, HistorySample, LogEntry, LogKind, SceneTable};
use ccineud_common::registry::Registry;

use crate::edit::Clipboard;
use crate::game::{GameWorld, SolverState};
use crate::sim::alarm::{AlarmDelta, AlarmTable};
use crate::sim::history::STEPS_PER_SAMPLE;
use crate::sim::scene::SceneSample;
use crate::sim::stats::StatsSample;
use crate::sim::SIM_STEP;

/// The session of one open document.
#[derive(Debug)]
pub struct GameSession {
    /// The document's world.
    pub world: GameWorld,
    /// Immutable content clone shared with every other open document.
    pub registry: Registry,
    /// Open-instance document id (protocol identity).
    pub doc: DocId,
    /// Clipboard: runtime state, never saved.
    pub clipboard: Clipboard,
    /// Objective states already reported to the renderer; runtime state.
    pub sent_objectives: std::collections::BTreeMap<u16, ccineud_common::proto::ObjectiveState>,
    /// One-shot commit injections (testkit only).
    #[cfg(feature = "testkit")]
    pub overrides: crate::testkit::TestOverrides,
}

impl GameSession {
    /// Wraps a world with the registry it was assembled against.
    pub fn new(world: GameWorld, registry: Registry) -> GameSession {
        GameSession {
            world,
            registry,
            doc: DocId(0),
            clipboard: Clipboard::default(),
            sent_objectives: std::collections::BTreeMap::new(),
            #[cfg(feature = "testkit")]
            overrides: crate::testkit::TestOverrides::default(),
        }
    }

    /// Wraps a world with its document id and the registry it was assembled
    /// against.
    pub fn with_doc(world: GameWorld, registry: Registry, doc: DocId) -> GameSession {
        GameSession {
            world,
            registry,
            doc,
            clipboard: Clipboard::default(),
            sent_objectives: std::collections::BTreeMap::new(),
            #[cfg(feature = "testkit")]
            overrides: crate::testkit::TestOverrides::default(),
        }
    }

    /// Forces the next commit to be rejected (`CoreInvalid`) without touching
    /// the content. Test-only one-shot injection.
    #[cfg(feature = "testkit")]
    pub fn force_core_invalid(&mut self, reject: bool) {
        self.overrides.reject_commit = reject;
    }

    /// Makes the next commit write the model and skip `finish_edits`, leaving
    /// the core world with pending edits. Test-only one-shot injection.
    #[cfg(feature = "testkit")]
    pub fn set_pending_edit(&mut self, pending: bool) {
        self.overrides.skip_commit = pending;
    }

    /// Overrides `sim_time` without touching the core clock.
    ///
    /// Tests use it to build the two shapes the failure path has to handle: the
    /// residue of a partially accepted failed `advance` (the core clock is
    /// ahead, see `IT-OPS-027`) and a file whose two clocks disagree, whether
    /// hand-edited or written by an older build (`IT-SAVE-017`).
    #[cfg(feature = "testkit")]
    pub fn set_sim_time(&mut self, sim_time: f64) {
        self.world.run.sim_time = sim_time;
    }

    /// The content hash of the session's registry.
    pub fn content(&self) -> u64 {
        self.registry.content
    }

    /// The current display table.
    pub fn scene_table(&self) -> &SceneTable {
        &self.world.sim.scene.table
    }

    /// Samples the display values.
    pub fn sample_scene(&mut self) -> Option<SceneSample> {
        let state = self.world.sim.core.state();
        let snapshot = match self.world.sim.core.snapshot() {
            Ok(snapshot) => snapshot,
            Err(_) => return None,
        };
        Some(self.world.sim.scene.sample(
            snapshot,
            &state,
            &self.world.model,
            &self.world.run,
        ))
    }

    /// Samples the statistics and sandbox counters.
    pub fn sample_stats(&mut self) -> Option<StatsSample> {
        let state = self.world.sim.core.state();
        let snapshot = match self.world.sim.core.snapshot() {
            Ok(snapshot) => snapshot,
            Err(_) => return None,
        };
        Some(crate::sim::stats::sample(
            &self.world.model,
            &self.registry,
            &self.world.run,
            snapshot,
            &state,
        ))
    }

    /// Rebuilds the display table and the compiled alarm rules after a
    /// committed structural edit.
    pub fn rebuild_scene(&mut self) {
        if self.world.sim.core.state().edits_pending {
            return;
        }
        let world = &mut self.world;
        let registry = &self.registry;
        world
            .sim
            .scene
            .rebuild(&world.model, registry, &world.sim.core, &mut world.sim.assembly);
        world.sim.alarms = match world.sim.core.layout() {
            Ok(layout) => crate::sim::alarm::AlarmCache::build(
                &world.model,
                registry,
                &world.sim.assembly,
                layout,
            ),
            Err(_) => crate::sim::alarm::AlarmCache::default(),
        };
        world.sim.objectives = match world.sim.core.layout() {
            Ok(layout) => crate::sim::ObjectiveCache::build(
                &world.model,
                registry,
                &world.sim.assembly,
                layout,
            ),
            Err(_) => crate::sim::ObjectiveCache::default(),
        };
    }

    /// Re-evaluates every alarm rule against the current core state.
    ///
    /// Returns whether the live table changed. Statistics are sampled on the
    /// spot so `Stat(k)` is never stale by more than one refresh.
    pub fn refresh_alarms(&mut self) -> bool {
        let error_subjects = self.error_diagnostic_subjects();
        let state = self.world.sim.core.state();
        let stats_values = {
            let snapshot = match self.world.sim.core.snapshot() {
                Ok(snapshot) => snapshot,
                Err(_) => return false,
            };
            crate::sim::stats::sample(
                &self.world.model,
                &self.registry,
                &self.world.run,
                snapshot,
                &state,
            )
            .values
            .iter()
            .map(|value| f64::from(*value))
            .collect::<Vec<f64>>()
        };
        let mut rows = {
            let snapshot = match self.world.sim.core.snapshot() {
                Ok(snapshot) => snapshot,
                Err(_) => return false,
            };
            self.world.sim.alarms.evaluate(
                &self.world.model,
                &self.registry,
                &self.world.run,
                snapshot,
                &state,
                &stats_values,
            )
        };
        // Solver and structure failures surface as error alarms so the scene
        // and the alarm panel both show them; the alarm disappears when the
        // diagnostics clear.
        if let Some(diag) = self.world.sim.diagnostics.iter().find(|diag| diag.is_error()) {
            rows.push(crate::sim::alarm::diagnostic_alarm(
                diag.code as u16,
                error_subjects,
            ));
            rows.sort_by_key(|alarm| alarm.id);
        }
        let before = self.world.run.alarms.clone();
        let sim_time = self.world.run.sim_time;
        self.world.run.alarms.update(rows, sim_time);
        self.world.run.alarms != before
    }

    /// The current state of every objective rule, in registry order.
    pub fn objective_states(&self) -> Vec<ccineud_common::proto::ObjectiveState> {
        self.registry
            .rules
            .objectives
            .iter()
            .map(|rule| {
                let done = self
                    .world
                    .run
                    .objectives
                    .binary_search(&rule.code)
                    .is_ok();
                let since = self.world.run.objective_since.get(&rule.code).copied();
                ccineud_common::proto::ObjectiveState {
                    code: rule.code,
                    done,
                    since,
                }
            })
            .collect()
    }

    /// Re-evaluates every objective rule and returns the states that changed
    /// since the last report. Completion is recorded in `RunState.objectives`
    /// and never revoked; statistics are sampled on the spot so `Stat(k)` is
    /// current.
    pub fn refresh_objectives(&mut self) -> Option<Vec<ccineud_common::proto::ObjectiveState>> {
        let state = self.world.sim.core.state();
        let evaluations = {
            let snapshot = match self.world.sim.core.snapshot() {
                Ok(snapshot) => snapshot,
                Err(_) => return None,
            };
            let stats_values = crate::sim::stats::sample(
                &self.world.model,
                &self.registry,
                &self.world.run,
                snapshot,
                &state,
            )
            .values
            .iter()
            .map(|value| f64::from(*value))
            .collect::<Vec<f64>>();
            self.world.sim.objectives.evaluate(
                &self.world.model,
                &self.registry,
                &self.world.run,
                snapshot,
                &state,
                &stats_values,
            )
        };
        let now = self.world.run.sim_time;
        let mut changed = Vec::new();
        for evaluation in evaluations {
            let code = evaluation.code;
            let current = if self.world.run.objectives.binary_search(&code).is_ok() {
                Some(ccineud_common::proto::ObjectiveState {
                    code,
                    done: true,
                    since: self.world.run.objective_since.get(&code).copied(),
                })
            } else if evaluation.triggered {
                let start = *self.world.run.objective_since.entry(code).or_insert(now);
                let complete = match evaluation.duration {
                    None => true,
                    Some(duration) => now - start + 1e-9 >= duration,
                };
                if complete {
                    let position = self
                        .world
                        .run
                        .objectives
                        .binary_search(&code)
                        .unwrap_or_else(|position| position);
                    self.world.run.objectives.insert(position, code);
                    Some(ccineud_common::proto::ObjectiveState {
                        code,
                        done: true,
                        since: Some(start),
                    })
                } else {
                    Some(ccineud_common::proto::ObjectiveState {
                        code,
                        done: false,
                        since: Some(start),
                    })
                }
            } else {
                self.world.run.objective_since.remove(&code);
                Some(ccineud_common::proto::ObjectiveState {
                    code,
                    done: false,
                    since: None,
                })
            };
            if let Some(current) = current {
                if self.sent_objectives.get(&code) != Some(&current) {
                    changed.push(current);
                }
            }
        }
        if changed.is_empty() {
            return None;
        }
        for entry in &changed {
            self.sent_objectives.insert(entry.code, *entry);
        }
        changed.sort_by_key(|entry| entry.code);
        Some(changed)
    }

    /// The core diagnostics of this document mapped to protocol items with
    /// model subjects.
    pub fn diagnostic_items(&self) -> Vec<ccineud_common::proto::DiagItem> {
        self.world
            .sim
            .diagnostics
            .iter()
            .map(|diag| ccineud_common::proto::DiagItem {
                severity: match diag.severity {
                    ccineud_core::diag::Severity::Error => ccineud_common::proto::Severity::Error,
                    ccineud_core::diag::Severity::Warning => {
                        ccineud_common::proto::Severity::Warning
                    }
                    ccineud_core::diag::Severity::Info => ccineud_common::proto::Severity::Info,
                },
                code: diag.code.as_u16(),
                subjects: crate::sim::subject::diagnostic_subjects(
                    &self.world.model,
                    &self.world.sim.assembly,
                    diag,
                ),
                params: Vec::new(),
            })
            .collect()
    }

    /// The subjects of the first error diagnostic, used for the synthesized
    /// error alarm.
    fn error_diagnostic_subjects(&self) -> Vec<ccineud_common::proto::Subject> {
        match self
            .world
            .sim
            .diagnostics
            .iter()
            .find(|diag| diag.is_error())
        {
            Some(diag) => crate::sim::subject::diagnostic_subjects(
                &self.world.model,
                &self.world.sim.assembly,
                diag,
            ),
            None => Vec::new(),
        }
    }

    /// The alarm table of this document.
    pub fn alarms(&self) -> &AlarmTable {
        &self.world.run.alarms
    }

    /// The alarm delta since the last call, if any.
    ///
    /// New and updated alarms append a log entry; removals log the alarm code
    /// that disappeared.
    pub fn take_alarm_delta(&mut self) -> Option<AlarmDelta> {
        let delta = self.world.run.alarms.take_delta()?;
        for alarm in delta.add.iter().chain(delta.update.iter()) {
            let subjects = alarm
                .subjects
                .iter()
                .filter_map(|subject| match subject {
                    ccineud_common::proto::Subject::System => None,
                    ccineud_common::proto::Subject::Element(obj)
                    | ccineud_common::proto::Subject::Pin(obj)
                    | ccineud_common::proto::Subject::Line(obj) => Some(*obj),
                })
                .collect();
            self.log(LogKind::Alarm, subjects, Some(alarm.code));
        }
        for _ in &delta.remove {
            self.log(LogKind::Alarm, Vec::new(), None);
        }
        Some(delta)
    }

    /// Records one terrain request and returns the already loaded chunks that
    /// should be resent with the request id.
    pub fn terrain_request(
        &mut self,
        req: u32,
        focus: ccineud_common::registry::ChunkKey,
        visible: &[ccineud_common::registry::ChunkKey],
    ) -> Vec<(ccineud_common::registry::ChunkKey, ccineud_common::registry::ChunkTerrain)> {
        let seed = self.world.model.seed;
        let hash = crate::model::map::map_hash(&self.world.model.map.map);
        let epoch = self.world.model.map.edit_epoch;
        self.world.terrain.set_world(seed, hash);
        self.world.terrain.request(req, focus, visible, epoch)
    }

    /// Generates up to `budget` queued chunks and returns them for sending.
    pub fn terrain_step(
        &mut self,
        budget: usize,
    ) -> Vec<(
        ccineud_common::registry::ChunkKey,
        u32,
        ccineud_common::registry::ChunkTerrain,
    )> {
        let world = &mut self.world;
        world.terrain.maintain();
        let pending = world.terrain.take_pending(budget);
        let mut out = Vec::new();
        for (key, req) in pending {
            let terrain = crate::model::map::TerrainCache::generate(
                &world.model.map.map,
                world.model.seed,
                key,
                world.model.map.edits.get(&key),
                &self.registry,
            );
            world
                .terrain
                .insert(key, terrain.clone(), world.model.map.edit_epoch);
            out.push((key, req, terrain));
        }
        out
    }

    /// Regenerates edited chunks immediately and returns them.
    pub fn terrain_edited(
        &mut self,
        keys: &[ccineud_common::registry::ChunkKey],
    ) -> Vec<(ccineud_common::registry::ChunkKey, ccineud_common::registry::ChunkTerrain)> {
        let world = &mut self.world;
        let mut out = Vec::new();
        for key in keys {
            let terrain = crate::model::map::TerrainCache::generate(
                &world.model.map.map,
                world.model.seed,
                *key,
                world.model.map.edits.get(key),
                &self.registry,
            );
            world
                .terrain
                .insert(*key, terrain.clone(), world.model.map.edit_epoch);
            out.push((*key, terrain));
        }
        out
    }

    /// The history samples inside a range.
    pub fn history(&self, range: HistoryRange) -> Vec<HistorySample> {
        self.world.run.history.range(range)
    }

    /// Takes the log entries appended since the last call.
    pub fn take_log(&mut self) -> Vec<LogEntry> {
        self.world.run.log.take_pending()
    }

    /// Appends one log entry.
    pub fn log(&mut self, kind: LogKind, subjects: Vec<ccineud_common::proto::ObjId>, code: Option<u16>) {
        let sim_time = self.world.run.sim_time;
        self.world.run.log.push(sim_time, kind, subjects, code);
    }

    /// Pushes one history sample when the simulation second boundary is
    /// crossed. Called after every accepted step.
    pub(crate) fn record_history(&mut self) {
        let step = (self.world.run.sim_time / SIM_STEP).round() as u64;
        if step % STEPS_PER_SAMPLE != 0 {
            return;
        }
        let state = self.world.sim.core.state();
        let values = {
            let snapshot = match self.world.sim.core.snapshot() {
                Ok(snapshot) => snapshot,
                Err(_) => return,
            };
            crate::sim::stats::sample(
                &self.world.model,
                &self.registry,
                &self.world.run,
                snapshot,
                &state,
            )
            .values
        };
        let sim_time = self.world.run.sim_time;
        self.world.run.history.push(sim_time, values);
    }

    /// Whether the last commit is still pending (`CoreInvalid`).
    pub fn solver_invalid(&self) -> bool {
        matches!(self.world.run.solver, SolverState::CoreInvalid)
    }

    /// Compacts the core arenas and rewrites the assembly handles.
    ///
    /// Only legal when no edits are pending; the model is untouched.
    pub fn compact(&mut self) -> Result<(), ccineud_common::proto::ErrorCode> {
        if self.world.sim.core.state().edits_pending {
            return Err(ccineud_common::proto::ErrorCode::EDITS_PENDING);
        }
        let remap = self
            .world
            .sim
            .core
            .compact()
            .map_err(|_| ccineud_common::proto::ErrorCode::CORE_INVALID)?;
        crate::assemble::remap(&mut self.world.sim.assembly, &remap);
        self.rebuild_scene();
        Ok(())
    }

    /// Compacts the core arenas when the document is paused, has no pending
    /// edits and more than a quarter of the slots are holes.
    pub fn maybe_compact(&mut self) -> bool {
        if !self.world.run.paused
            || self.world.sim.core.state().edits_pending
        {
            return false;
        }
        let netlist = self.world.sim.core.netlist();
        let holes = |capacity: usize, len: u32| capacity.saturating_sub(len as usize);
        let node_holes = holes(netlist.nodes.capacity(), netlist.nodes.len());
        let element_holes = holes(netlist.elements.capacity(), netlist.elements.len());
        let node_ratio = if netlist.nodes.capacity() == 0 { 0.0 } else { node_holes as f64 / netlist.nodes.capacity() as f64 };
        let element_ratio = if netlist.elements.capacity() == 0 { 0.0 } else { element_holes as f64 / netlist.elements.capacity() as f64 };
        if node_ratio <= 0.25 && element_ratio <= 0.25 {
            return false;
        }
        self.compact().is_ok()
    }
}
