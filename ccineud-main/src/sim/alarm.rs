//! Alarm rules and the live alarm table.
//!
//! Every alarm is a registry rule: a boolean program over metrics of a subject
//! (`Arg(k)`), statistic values (`Stat(k)`) and the threshold table (`Limit`).
//! The evaluator resolves each rule's targets and metric accessors once at
//! structure commit; sampling only walks the resolved accessors and reads the
//! core snapshot, so no object lookups or string comparisons happen per frame.
//!
//! The live table keeps the `since` time of a condition while it persists, and
//! an alarm's id is a hash of `(code, subjects)`; the renderer diffs by id.
// Row/value tables are nested maps by nature; splitting them would not
// make the accessors clearer.
#![allow(clippy::type_complexity)]

use std::collections::BTreeMap;

use ccineud_common::proto::{Alarm, ObjId, Subject};
use ccineud_common::registry::{AlarmRule, AlarmSubject, Dims, GroupBy, Instr, ParamSet, Registry};
use ccineud_core::compile::Layout;
use ccineud_core::snapshot::Snapshot;
use ccineud_core::world::StateInfo;
use ccineud_util::Id;

use crate::game::RunState;
use crate::model::{Element, WorldModel};
use crate::sim::scene::{AccessContext, RowAccess};

/// One rule's targets and resolved argument accessors.
#[derive(Clone, Debug)]
struct CompiledRule {
    code: u16,
    level: u8,
    group: Option<GroupBy>,
    program: Vec<Instr>,
    targets: Vec<Target>,
}

#[derive(Clone, Debug)]
struct Target {
    subject: Subject,
    element: Option<Id<Element>>,
    def: Option<Id<ccineud_common::registry::ElementDef>>,
    args: Vec<RowAccess>,
}

/// The compiled alarm rules of one document.
#[derive(Clone, Debug, Default)]
pub struct AlarmCache {
    rules: Vec<CompiledRule>,
    loads: Vec<(Id<Element>, usize)>,
    generators: Vec<Vec<(Option<u32>, Vec<(u32, f64)>)>>,
}

impl AlarmCache {
    /// Resolves every rule's targets against the current model.
    pub(crate) fn build(
        model: &WorldModel,
        registry: &Registry,
        assembly: &crate::assemble::Assembly,
        layout: &Layout,
    ) -> AlarmCache {
        let context = AccessContext::new(model, registry, assembly, layout);
        let rules = registry
            .rules
            .alarms
            .iter()
            .map(|rule| compile_rule(model, registry, &context, rule))
            .collect();
        AlarmCache {
            rules,
            loads: context.loads.clone(),
            generators: context.generators.clone(),
        }
    }

    /// Evaluates every rule and returns the current alarm rows (without
    /// `since`, which the live table preserves).
    pub(crate) fn evaluate(
        &self,
        model: &WorldModel,
        registry: &Registry,
        run: &RunState,
        snapshot: &Snapshot,
        state: &StateInfo,
        stats: &[f64],
    ) -> Vec<Alarm> {
        let empty_params = ParamSet::default();
        let empty_states = ccineud_common::registry::StateSet::default();
        let empty_dims = Dims::default();
        let mut rows: Vec<Alarm> = Vec::new();
        for rule in &self.rules {
            let mut grouped: BTreeMap<Id<ccineud_common::registry::ElementDef>, Vec<Subject>> =
                BTreeMap::new();
            for target in &rule.targets {
                let args: Vec<f64> = target
                    .args
                    .iter()
                    .map(|access| {
                        f64::from(access.value(
                            snapshot,
                            state,
                            model,
                            run,
                            &self.loads,
                            &self.generators,
                        ))
                    })
                    .collect();
                let (params, states, dims) = match target.element.and_then(|handle| model.element(handle)) {
                    Some(element) => (&element.params, &element.states, &element.dims),
                    None => (&empty_params, &empty_states, &empty_dims),
                };
                let env = crate::prim::program::EvalEnv {
                    params,
                    states,
                    dims,
                    load_level: f64::from(run.load_level),
                    tables: &registry.tables,
                    args: &args,
                    stats,
                    thresholds: &registry.rules.thresholds,
                };
                let mut stack = Vec::new();
                let triggered = crate::prim::program::eval(&rule.program, &env, &mut stack).to_bool();
                if !triggered {
                    continue;
                }
                match (rule.group, target.def) {
                    (Some(GroupBy::ElementDef), Some(def)) => {
                        grouped.entry(def).or_default().push(target.subject.clone());
                    }
                    _ => rows.push(Alarm {
                        id: alarm_id(rule.code, std::slice::from_ref(&target.subject)),
                        level: rule.level,
                        code: rule.code,
                        subjects: vec![target.subject.clone()],
                        since: 0.0,
                        params: args,
                    }),
                }
            }
            for (_, mut subjects) in grouped {
                subjects.sort_by_key(subject_key);
                subjects.dedup();
                let count = subjects.len() as f64;
                rows.push(Alarm {
                    id: alarm_id(rule.code, &subjects),
                    level: rule.level,
                    code: rule.code,
                    subjects,
                    since: 0.0,
                    params: vec![count],
                });
            }
        }
        rows.sort_by_key(|alarm| alarm.id);
        rows
    }
}

fn compile_rule(
    model: &WorldModel,
    registry: &Registry,
    context: &AccessContext<'_>,
    rule: &AlarmRule,
) -> CompiledRule {
    let program = registry
        .program(rule.program)
        .map(|program| program.instrs.clone())
        .unwrap_or_default();
    let mut targets = Vec::new();
    match rule.subject {
        AlarmSubject::System => {
            let subject = Subject::System;
            targets.push(Target {
                subject: subject.clone(),
                element: None,
                def: None,
                args: rule
                    .args
                    .iter()
                    .map(|metric| context.access(&subject, *metric))
                    .collect(),
            });
        }
        AlarmSubject::Element => {
            for (handle, element) in model.elements() {
                let def = match registry.element_def(element.def) {
                    Some(def) => def,
                    None => continue,
                };
                if def.role != ccineud_common::registry::Role::Element {
                    continue;
                }
                if !rule.filter.matches(&def.tags) {
                    continue;
                }
                let subject = match model.element_id(handle) {
                    Some(obj) => Subject::Element(obj),
                    None => continue,
                };
                targets.push(Target {
                    subject: subject.clone(),
                    element: Some(handle),
                    def: Some(element.def),
                    args: rule
                        .args
                        .iter()
                        .map(|metric| context.access(&subject, *metric))
                        .collect(),
                });
            }
        }
        AlarmSubject::Line => {
            for (handle, line) in model.lines() {
                let def = match registry.element_def(line.def) {
                    Some(def) => def,
                    None => continue,
                };
                if def.role != ccineud_common::registry::Role::Line || !rule.filter.matches(&def.tags)
                {
                    continue;
                }
                let subject = match model.line_id(handle) {
                    Some(obj) => Subject::Line(obj),
                    None => continue,
                };
                targets.push(Target {
                    subject: subject.clone(),
                    element: None,
                    def: Some(line.def),
                    args: rule
                        .args
                        .iter()
                        .map(|metric| context.access(&subject, *metric))
                        .collect(),
                });
            }
        }
        AlarmSubject::Pin => {
            for (handle, element) in model.elements() {
                let def = match registry.element_def(element.def) {
                    Some(def) => def,
                    None => continue,
                };
                if !rule.filter.matches(&def.tags) {
                    continue;
                }
                for pin in element.ports.iter().chain(element.taps.iter()) {
                    let subject = match model.pin_id(*pin) {
                        Some(obj) => Subject::Pin(obj),
                        None => continue,
                    };
                    targets.push(Target {
                        subject: subject.clone(),
                        element: Some(handle),
                        def: Some(element.def),
                        args: rule
                            .args
                            .iter()
                            .map(|metric| context.access(&subject, *metric))
                            .collect(),
                    });
                }
            }
        }
    }
    CompiledRule {
        code: rule.code,
        level: rule.level.index(),
        group: rule.group,
        program,
        targets,
    }
}

fn subject_key(subject: &Subject) -> (u8, u64) {
    match subject {
        Subject::System => (0, 0),
        Subject::Element(obj) => (1, obj.0),
        Subject::Pin(obj) => (2, obj.0),
        Subject::Line(obj) => (3, obj.0),
    }
}

/// Stable alarm id from `(code, subjects)`.
fn alarm_id(code: u16, subjects: &[Subject]) -> u32 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |byte: u8| {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    };
    feed(code as u8);
    feed((code >> 8) as u8);
    for subject in subjects {
        let (rank, id) = subject_key(subject);
        feed(rank);
        for byte in id.to_le_bytes() {
            feed(byte);
        }
    }
    let folded = (hash ^ (hash >> 32)) as u32;
    folded ^ 0xa5a5_5a5a
}

/// The synthesized error alarm for a solver or structure failure. The subjects
/// are the model objects the core diagnostic points at, mapped by the binding
/// table.
pub(crate) fn diagnostic_alarm(code: u16, subjects: Vec<Subject>) -> Alarm {
    Alarm {
        id: alarm_id(code, &subjects),
        level: 2,
        code,
        subjects,
        since: 0.0,
        params: Vec::new(),
    }
}

/// The live alarm table of one document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AlarmTable {
    rows: BTreeMap<u32, Alarm>,
    sent: BTreeMap<u32, Alarm>,
    levels: BTreeMap<ObjId, u8>,
}

/// The delta since the last `take_delta`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AlarmDelta {
    /// New alarms.
    pub add: Vec<Alarm>,
    /// Alarms whose level, subjects or params changed.
    pub update: Vec<Alarm>,
    /// Removed alarm ids.
    pub remove: Vec<u32>,
}

impl AlarmTable {
    /// Number of active alarms.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether no alarm is active.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Current alarms in id order.
    pub fn rows(&self) -> impl Iterator<Item = &Alarm> {
        self.rows.values()
    }

    /// The full list in display order: highest level first, then the oldest
    /// condition first, then id.
    ///
    /// The renderer keeps its own mirror of `Alarms` and sorts that list; this
    /// accessor gives main-side consumers (debug panels, tooling and tests) the
    /// same canonical order without changing the delta order on the wire.
    pub fn ordered(&self) -> Vec<&Alarm> {
        let mut rows: Vec<&Alarm> = self.rows.values().collect();
        rows.sort_by(|a, b| {
            b.level
                .cmp(&a.level)
                .then(a.since.total_cmp(&b.since))
                .then(a.id.cmp(&b.id))
        });
        rows
    }

    /// Highest level shown on one object, if any.
    ///
    /// The value is the wire level of the rule (`0` info, `1` warning,
    /// `2` error), so `0` is ambiguous between "no alarm" and an info row; use
    /// [`AlarmTable::display_level_of`] for the display numbering.
    pub fn level_of(&self, obj: ObjId) -> u8 {
        self.levels.get(&obj).copied().unwrap_or(0)
    }

    /// Highest level shown on one object in display numbering: `0` none,
    /// `1` info, `2` warning, `3` error.
    ///
    /// This is the numbering of the `metric.alarm.level` scene row and of
    /// `doc/ccineud-main.md`; it distinguishes an info row (1) from no alarm
    /// (0), which the wire level of [`AlarmTable::level_of`] cannot.
    pub fn display_level_of(&self, obj: ObjId) -> u8 {
        self.levels
            .get(&obj)
            .map(|level| level.saturating_add(1))
            .unwrap_or(0)
    }

    /// Replaces the current rows, preserving `since` for persisting alarms.
    pub fn update(&mut self, rows: Vec<Alarm>, sim_time: f64) {
        let previous = std::mem::take(&mut self.rows);
        let mut next = BTreeMap::new();
        for mut alarm in rows {
            if let Some(old) = previous.get(&alarm.id) {
                alarm.since = old.since;
            } else {
                alarm.since = sim_time;
            }
            next.insert(alarm.id, alarm);
        }
        self.rows = next;
        self.rebuild_levels();
    }

    /// The delta against what was last taken, if anything changed.
    pub fn take_delta(&mut self) -> Option<AlarmDelta> {
        let mut delta = AlarmDelta::default();
        for (id, alarm) in &self.rows {
            match self.sent.get(id) {
                None => delta.add.push(alarm.clone()),
                Some(old) if old != alarm => delta.update.push(alarm.clone()),
                Some(_) => {}
            }
        }
        for id in self.sent.keys() {
            if !self.rows.contains_key(id) {
                delta.remove.push(*id);
            }
        }
        if delta.add.is_empty() && delta.update.is_empty() && delta.remove.is_empty() {
            return None;
        }
        self.sent = self.rows.clone();
        Some(delta)
    }

    /// Forgets what was sent, so the next delta replays every alarm.
    pub fn resend(&mut self) {
        self.sent.clear();
    }

    fn rebuild_levels(&mut self) {
        self.levels.clear();
        for alarm in self.rows.values() {
            for subject in &alarm.subjects {
                if let Some(obj) = subject_obj(subject) {
                    let level = self.levels.entry(obj).or_insert(0);
                    *level = (*level).max(alarm.level);
                }
            }
        }
    }
}

fn subject_obj(subject: &Subject) -> Option<ObjId> {
    match subject {
        Subject::System => None,
        Subject::Element(obj) | Subject::Pin(obj) | Subject::Line(obj) => Some(*obj),
    }
}
