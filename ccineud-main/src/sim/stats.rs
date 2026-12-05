//! Statistics: the per-second stat-rule aggregate and the sandbox counters.
//!
//! Stat rules are evaluated over the world model (they are label + metric
//! aggregates, not network traversals). The sandbox counters are recomputed
//! from the model on every sample; they are small and correctness matters more
//! than caching them here.

use ccineud_common::proto::SandboxCounts;
use ccineud_common::registry::{AggOp, MetricSource, ParamValue, Registry};
use ccineud_core::snapshot::Snapshot;
use ccineud_core::world::StateInfo;

use crate::game::RunState;
use crate::model::WorldModel;

/// One statistics sample.
#[derive(Clone, Debug, PartialEq)]
pub struct StatsSample {
    /// One value per `RuleSet.stats` entry.
    pub values: Vec<f32>,
    /// Sandbox counters.
    pub sandbox: SandboxCounts,
}

/// Evaluates every stat rule and recomputes the sandbox counters.
pub fn sample(
    model: &WorldModel,
    registry: &Registry,
    run: &RunState,
    snapshot: &Snapshot,
    state: &StateInfo,
) -> StatsSample {
    let mut values = Vec::with_capacity(registry.rules.stats.len());
    for rule in &registry.rules.stats {
        let source = registry.metric(rule.metric).map(|metric| metric.source.clone());
        let mut collected: Vec<f64> = Vec::new();
        if let Some(source) = source.as_ref() {
            for (_, element) in model.elements() {
                let def = match registry.element_def(element.def) {
                    Some(def) => def,
                    None => continue,
                };
                if !rule.filter.matches(&def.tags) {
                    continue;
                }
                if let Some(value) =
                    element_metric(source, element, registry, run, snapshot, state)
                {
                    collected.push(value);
                }
            }
        }
        let value = aggregate(rule.op, &collected);
        values.push(if value.is_finite() { value as f32 } else { 0.0 });
    }
    StatsSample {
        values,
        sandbox: sandbox_counts(model, registry),
    }
}

fn aggregate(op: AggOp, values: &[f64]) -> f64 {
    match op {
        AggOp::Sum => values.iter().sum(),
        AggOp::Max => values.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        AggOp::Min => values.iter().copied().fold(f64::INFINITY, f64::min),
        AggOp::Avg => {
            if values.is_empty() {
                0.0
            } else {
                values.iter().sum::<f64>() / values.len() as f64
            }
        }
        AggOp::Count => values.len() as f64,
    }
}

fn element_metric(
    source: &MetricSource,
    element: &crate::model::Element,
    registry: &Registry,
    run: &RunState,
    snapshot: &Snapshot,
    state: &StateInfo,
) -> Option<f64> {
    let _ = (registry, run, snapshot, state);
    match source {
        MetricSource::Param { param } => element
            .params
            .values
            .get(param.index() as usize)
            .and_then(param_as_real),
        MetricSource::State { slot } => element
            .states
            .values
            .get(slot.index() as usize)
            .map(|value| value.as_f64()),
        _ => None,
    }
}

fn param_as_real(value: &ParamValue) -> Option<f64> {
    match value {
        ParamValue::Real(value) => Some(*value),
        ParamValue::Int(value) => Some(f64::from(*value)),
        ParamValue::Bool(value) => Some(f64::from(u8::from(*value))),
        ParamValue::Enum(value) => Some(f64::from(*value)),
        ParamValue::Table(value) => Some(f64::from(*value)),
        ParamValue::Text(_) => None,
    }
}

fn sandbox_counts(model: &WorldModel, registry: &Registry) -> SandboxCounts {
    let mut elements = 0u32;
    let mut loads = 0u32;
    let mut dwellings = 0u32;
    for (_, element) in model.elements() {
        elements = elements.saturating_add(1);
        let tags = match registry.element_def(element.def) {
            Some(def) => &def.tags,
            None => continue,
        };
        if tag_present(tags, registry, "load") {
            loads = loads.saturating_add(1);
        }
        if tag_present(tags, registry, "dwelling") {
            dwellings = dwellings.saturating_add(1);
        }
    }
    let mut line_km = 0.0f64;
    let mut lines = 0u32;
    for (_, line) in model.lines() {
        lines = lines.saturating_add(1);
        line_km += line.length_km;
    }
    SandboxCounts {
        elements,
        lines,
        line_km: line_km as f32,
        loads,
        dwellings,
    }
}

fn tag_present(
    tags: &ccineud_common::registry::TagSet,
    registry: &Registry,
    key: &str,
) -> bool {
    registry
        .tag_id(key)
        .map(|id| tags.contains(id))
        .unwrap_or(false)
}
