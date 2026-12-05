//! Objective rules: declarative goals evaluated over system metrics and
//! statistics.
//!
//! An objective is a boolean program over the same value sources as an alarm
//! (`Arg` = a system metric, `Stat` = a statistic rule, `Limit` = a threshold),
//! optionally with a duration: the condition must hold continuously for that
//! many simulation seconds. Completion is recorded once and never revoked.
//!
//! The rule accessors are resolved once per structure commit, like the alarm
//! cache; sampling only walks the resolved accessors.
// Row/value tables are nested maps by nature; splitting them would not
// make the accessors clearer.
#![allow(clippy::type_complexity)]

use ccineud_common::proto::Subject;
use ccineud_common::registry::{Dims, Instr, ParamSet, Registry, StateSet};
use ccineud_core::compile::Layout;
use ccineud_core::snapshot::Snapshot;
use ccineud_core::world::StateInfo;
use ccineud_util::Id;

use crate::game::RunState;
use crate::model::{Element, WorldModel};
use crate::sim::scene::{AccessContext, RowAccess};

/// One compiled objective rule.
#[derive(Clone, Debug)]
struct CompiledObjective {
    code: u16,
    duration: Option<f64>,
    program: Vec<Instr>,
    args: Vec<RowAccess>,
}

/// The compiled objective rules of one document.
#[derive(Clone, Debug, Default)]
pub struct ObjectiveCache {
    rules: Vec<CompiledObjective>,
    loads: Vec<(Id<Element>, usize)>,
    generators: Vec<Vec<(Option<u32>, Vec<(u32, f64)>)>>,
}

/// The evaluation of one objective rule at one instant.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ObjectiveEval {
    /// Content code.
    pub code: u16,
    /// Required continuous duration, if any.
    pub duration: Option<f64>,
    /// Whether the condition currently holds.
    pub triggered: bool,
}

impl ObjectiveCache {
    /// Resolves every objective rule's argument accessors.
    pub(crate) fn build(
        model: &WorldModel,
        registry: &Registry,
        assembly: &crate::assemble::Assembly,
        layout: &Layout,
    ) -> ObjectiveCache {
        let context = AccessContext::new(model, registry, assembly, layout);
        let subject = Subject::System;
        let rules = registry
            .rules
            .objectives
            .iter()
            .map(|rule| CompiledObjective {
                code: rule.code,
                duration: rule.duration,
                program: registry
                    .program(rule.program)
                    .map(|program| program.instrs.clone())
                    .unwrap_or_default(),
                args: rule
                    .args
                    .iter()
                    .map(|metric| context.access(&subject, *metric))
                    .collect(),
            })
            .collect();
        ObjectiveCache {
            rules,
            loads: context.loads,
            generators: context.generators,
        }
    }

    /// Evaluates every objective rule against the current state.
    pub(crate) fn evaluate(
        &self,
        model: &WorldModel,
        registry: &Registry,
        run: &RunState,
        snapshot: &Snapshot,
        state: &StateInfo,
        stats: &[f64],
    ) -> Vec<ObjectiveEval> {
        let empty_params = ParamSet::default();
        let empty_states = StateSet::default();
        let empty_dims = Dims::default();
        self.rules
            .iter()
            .map(|rule| {
                let args: Vec<f64> = rule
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
                let env = crate::prim::program::EvalEnv {
                    params: &empty_params,
                    states: &empty_states,
                    dims: &empty_dims,
                    load_level: f64::from(run.load_level),
                    tables: &registry.tables,
                    args: &args,
                    stats,
                    thresholds: &registry.rules.thresholds,
                };
                let mut stack = Vec::new();
                let triggered =
                    crate::prim::program::eval(&rule.program, &env, &mut stack).to_bool();
                ObjectiveEval {
                    code: rule.code,
                    duration: rule.duration,
                    triggered,
                }
            })
            .collect()
    }
}
