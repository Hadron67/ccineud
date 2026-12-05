//! Constant-power load injection.
//!
//! Every load declaration carries `Behavior::Injection` entries: one current
//! source primitive per phase and the total active/reactive power order. The
//! refresh evaluates the orders with the current load level and computes the
//! ideal injection current from the last accepted node voltage,
//!
//! `I_k = -2 * conj(S_k) / conj(U_k)`, `S_k = (P + jQ) / n`,
//!
//! writes it as a complex AC waveform (never a single `Const`, which would drop
//! the reactive part), and commits the numeric edits. The decision to refresh
//! reads only core state, model parameters and `sim_time`, so a restored file
//! continues bit-for-bit.

use ccineud_common::registry::{Behavior, ElementDef, Key, ParamSet, ParamValue, Registry};
use ccineud_core::compile::Layout;
use ccineud_core::diag::Diagnostics;
use ccineud_core::ids::ElementId;
use ccineud_core::model::{ElementData, Waveform};
use ccineud_core::world::World;
use ccineud_util::Id;

use crate::assemble::{Assembly, NodeKey, PartKey, UnitKey};
use crate::game::RunState;
use crate::model::{Element, WorldModel};
use crate::prim::program::{eval_expr, EvalEnv};

use super::SIM_STEP;

/// Modification budget per step.
pub const REFRESH_BUDGET: u32 = 256;

/// One source in refresh order.
///
/// The order is `(Id<Element>, prim, sub)` ascending inside one rotation
/// window; the window start advances with the simulation step, so the order
/// over time is `(sim_time, Id<Element>, prim, sub)` ascending without storing
/// a cursor.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct SourceKey {
    /// Owning element.
    pub element: Id<Element>,
    /// Primitive index inside the element definition.
    pub prim: u16,
    /// Sub-index inside the primitive (always zero in the first content).
    pub sub: u16,
}

/// What one refresh call did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InjectReport {
    /// Whether every source was visited (the budget did not stop the scan).
    pub scanned_all: bool,
    /// Index in the sorted source list where the call started.
    pub offset: u32,
    /// Number of sources visited.
    pub visited: u32,
    /// Number of source values actually rewritten.
    pub updated: u32,
    /// Number of sources skipped because the voltage was too low.
    pub frozen: u32,
    /// Whether every source was treated as due (topology commit or state
    /// write).
    pub forced: bool,
    /// Whether this call was the unconditional five-second refresh.
    pub periodic: bool,
    /// Rewritten sources in write order (testkit observation only).
    #[cfg(feature = "testkit")]
    pub refreshed: Vec<SourceKey>,
}

/// A source primitive of one load.
struct SourceItem {
    key: SourceKey,
    part: ElementId,
    node: Option<u32>,
    power: (f64, f64),
    nominal_kv: Option<f64>,
}

/// Refreshes the load injections and commits the numeric edits.
pub fn refresh_injections(
    model: &WorldModel,
    registry: &Registry,
    core: &mut World,
    assembly: &mut Assembly,
    run: &RunState,
    injector: &mut Injector,
    budget: u32,
) -> Result<InjectReport, Diagnostics> {
    let forced = injector.forced();
    let periodic = forced || step_index(run.sim_time).rem_euclid(50) == 0;
    let mut items: Vec<SourceItem> = Vec::new();
    {
        let layout = match core.layout() {
            Ok(layout) => layout,
            Err(diagnostics) => return Err(diagnostics),
        };
        let mut stack = Vec::new();
        for (handle, element) in model.elements() {
            let def = match registry.element_def(element.def) {
                Some(def) => def,
                None => continue,
            };
            let injection_count = def
                .behaviors
                .iter()
                .filter(|behavior| matches!(behavior, Behavior::Injection { .. }))
                .count();
            if injection_count == 0 {
                continue;
            }
            let unit = match assembly.binding.unit(UnitKey::Element(handle)) {
                Some(unit) => unit,
                None => continue,
            };
            let env = EvalEnv::plan(
                &element.params,
                &element.states,
                &element.dims,
                f64::from(run.load_level),
                &registry.tables,
                &registry.rules.thresholds,
            );
            let nominal = nominal_kv(def, &element.params);
            for behavior in &def.behaviors {
                let Behavior::Injection { prim, p, q } = behavior;
                let part = unit.parts.iter().find_map(|(key, handle)| match key {
                    PartKey::Prim {
                        prim: index,
                        sub,
                        ..
                    } if index == prim => Some((*handle, *sub)),
                    _ => None,
                });
                let (part, sub) = match part {
                    Some(part) => part,
                    None => continue,
                };
                let plan = match assembly.plans.get(element.def, def, element.dims.as_slice()) {
                    Ok(plan) => plan,
                    Err(_) => continue,
                };
                let prim_plan = match plan.prims.iter().find(|entry| entry.prim == *prim) {
                    Some(entry) => entry,
                    None => continue,
                };
                let net = match prim_plan.ports.first() {
                    Some(net) => *net,
                    None => continue,
                };
                let node = node_of(assembly, layout, handle, net);
                let p = eval_expr(Some(def), p, &env, &mut stack).to_real();
                let q = eval_expr(Some(def), q, &env, &mut stack).to_real();
                items.push(SourceItem {
                    key: SourceKey {
                        element: handle,
                        prim: *prim,
                        sub,
                    },
                    part,
                    node,
                    power: (p / injection_count as f64, q / injection_count as f64),
                    nominal_kv: nominal,
                });
            }
        }
    }
    if items.is_empty() {
        if forced {
            injector.clear_forced();
        }
        let report = InjectReport {
            scanned_all: true,
            ..InjectReport::default()
        };
        #[cfg(feature = "testkit")]
        injector.set_last(report.clone());
        return Ok(report);
    }
    // Deterministic order inside a rotation window. The window start advances
    // with the simulation step, so no cursor has to be stored: over time the
    // writes are ordered by `(sim_time, Id<Element>, prim, sub)` ascending.
    items.sort_by_key(|item| item.key);
    let len = items.len() as u32;
    let offset = rotation_offset(run.sim_time, len);
    if forced && injector.forced_steps_left() == 0 {
        injector.start_forced_pass(len, REFRESH_BUDGET);
    }

    // Read the node voltages once; the mutable snapshot call ends before any
    // edit is applied.
    let voltages: Vec<(f64, f64)> = {
        let snapshot = match core.snapshot() {
            Ok(snapshot) => snapshot,
            Err(diagnostics) => return Err(diagnostics),
        };
        items
            .iter()
            .map(|item| match item.node {
                Some(index) => (
                    snapshot
                        .nodes_ac_re
                        .get(index as usize)
                        .copied()
                        .unwrap_or(0.0),
                    snapshot
                        .nodes_ac_im
                        .get(index as usize)
                        .copied()
                        .unwrap_or(0.0),
                ),
                None => (0.0, 0.0),
            })
            .collect()
    };

    let mut updates: Vec<(ElementId, ElementData)> = Vec::new();
    let mut report = InjectReport {
        scanned_all: true,
        offset,
        forced,
        periodic,
        ..InjectReport::default()
    };
    // One rotation window per step: the budget's worth of sources from the
    // window offset. The window advances by exactly its width, so a source is
    // re-examined once per cycle and the scan stays O(budget) instead of
    // O(sources).
    let window = (REFRESH_BUDGET as usize).min(items.len());
    for step in 0..window {
        let index = (offset as usize + step) % items.len();
        let item = &items[index];
        let (ur, ui) = voltages[index];
        report.visited += 1;
        let magnitude = (ur * ur + ui * ui).sqrt();
        if let Some(nominal) = item.nominal_kv {
            if magnitude < 0.05 * nominal * 1000.0 {
                report.frozen += 1;
                continue;
            }
        }
        if magnitude <= f64::MIN_POSITIVE {
            report.frozen += 1;
            continue;
        }
        let (pr, pi) = item.power;
        // I = -2 * conj(S) / conj(U).
        let (ar, ai) = (pr, -pi);
        let (br, bi) = (ur, -ui);
        let denom = br * br + bi * bi;
        let re = -2.0 * (ar * br + ai * bi) / denom;
        let im = -2.0 * (ai * br - ar * bi) / denom;
        let old = existing_current(core, item.part);
        if !periodic {
            let (or, oi) = old.unwrap_or((-1.0, -1.0));
            let delta = ((re - or) * (re - or) + (im - oi) * (im - oi)).sqrt();
            let scale = (re * re + im * im).sqrt();
            if old.is_some() && delta <= 0.005 * scale.max(1e-12) {
                continue;
            }
        } else if let Some((or, oi)) = old {
            if or.to_bits() == re.to_bits() && oi.to_bits() == im.to_bits() {
                continue;
            }
        }
        if report.updated >= budget {
            report.scanned_all = false;
            break;
        }
        updates.push((
            item.part,
            ElementData::current_source(
                None,
                Some(Waveform::Complex(
                    Box::new(Waveform::Const(re)),
                    Box::new(Waveform::Const(im)),
                )),
            ),
        ));
        #[cfg(feature = "testkit")]
        report.refreshed.push(item.key);
        report.updated += 1;
    }
    report.scanned_all = window == items.len();

    for (part, data) in updates {
        core.modify_element(part, data)?;
    }
    if report.updated > 0 {
        core.finish_edits()?;
    }
    if forced {
        injector.finish_forced_step();
    }
    #[cfg(feature = "testkit")]
    injector.set_last(report.clone());
    Ok(report)
}

/// Simulation step number of a model time.
///
/// `sim_time` is a sum of 0.1 s steps, so the quotient can land a hair below an
/// integer; the epsilon keeps a boundary step on its own side instead of
/// shifting the five-second window by one step.
fn step_index(sim_time: f64) -> i64 {
    if !sim_time.is_finite() || sim_time <= 0.0 {
        return 0;
    }
    (sim_time / SIM_STEP + 1e-9).floor() as i64
}

/// Start of the rotation window for one simulation step.
///
/// The step number times the per-step budget modulo the source count: the
/// window walks the sorted list without saving a cursor, and the same `dt`
/// sequence always produces the same window sequence.
fn rotation_offset(sim_time: f64, len: u32) -> u32 {
    if len == 0 {
        return 0;
    }
    let steps = step_index(sim_time) as u64;
    ((steps.wrapping_mul(u64::from(REFRESH_BUDGET))) % u64::from(len)) as u32
}

fn existing_current(core: &World, part: ElementId) -> Option<(f64, f64)> {
    let data = &core.netlist().elements.get(part.index())?.data;
    let ElementData::Source { ac: Some(ac), .. } = data else {
        return None;
    };
    let Waveform::Complex(re, im) = ac else {
        return None;
    };
    match (&**re, &**im) {
        (Waveform::Const(re), Waveform::Const(im)) => Some((*re, *im)),
        _ => None,
    }
}

fn node_of(
    assembly: &Assembly,
    layout: &Layout,
    element: Id<Element>,
    net: u16,
) -> Option<u32> {
    let key = assembly.nodes.get(&NodeKey::ElementDefNet { element, net })?;
    layout
        .nodes
        .get(key.index() as usize)
        .and_then(|entry| entry.as_ref())
        .map(|entry| entry.snapshot)
}

fn nominal_kv(def: &ElementDef, params: &ParamSet) -> Option<f64> {
    let key = Key::new("param.nominal_kv");
    def.params
        .iter()
        .position(|param| param.key.as_str() == key.as_str())
        .and_then(|index| params.values.get(index))
        .and_then(param_as_real)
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

/// Refresh bookkeeping owned by the simulator.
#[derive(Clone, Debug, Default)]
pub struct Injector {
    forced: bool,
    /// Steps left in the active forced pass (0 = no pass running).
    forced_steps_left: u32,
    /// Report of the most recent call (testkit observation only).
    #[cfg(feature = "testkit")]
    last: InjectReport,
}

impl Injector {
    /// A fresh injector: the first advance refreshes every load.
    pub fn new() -> Injector {
        Injector {
            forced: true,
            forced_steps_left: 0,
            #[cfg(feature = "testkit")]
            last: InjectReport::default(),
        }
    }

    /// Whether the next refresh must rewrite every source regardless of the
    /// 0.5 % threshold (after a topology commit or a state write).
    pub fn forced(&self) -> bool {
        self.forced
    }

    /// Requests an unconditional refresh.
    ///
    /// A request while a forced pass is already running keeps the pass going
    /// instead of restarting it, so repeated commits cannot starve its tail.
    pub fn force(&mut self) {
        if !self.forced {
            self.forced = true;
            self.forced_steps_left = 0;
        }
    }

    /// Clears the unconditional refresh request.
    pub fn clear_forced(&mut self) {
        self.forced = false;
        self.forced_steps_left = 0;
    }

    /// Steps still queued for the active forced pass.
    pub fn forced_steps_left(&self) -> u32 {
        self.forced_steps_left
    }

    /// Opens a forced pass that covers `len` sources at `budget` writes a step.
    pub fn start_forced_pass(&mut self, len: u32, budget: u32) {
        self.forced_steps_left = len.div_ceil(budget.max(1));
    }

    /// Consumes one step of the forced pass, clearing the request when the
    /// pass has covered the whole list once.
    pub fn finish_forced_step(&mut self) {
        if !self.forced {
            return;
        }
        if self.forced_steps_left > 0 {
            self.forced_steps_left -= 1;
        }
        if self.forced_steps_left == 0 {
            self.forced = false;
        }
    }

    /// Stores the report of the last call (testkit only).
    #[cfg(feature = "testkit")]
    pub fn set_last(&mut self, report: InjectReport) {
        self.last = report;
    }

    /// The report of the most recent refresh (testkit only).
    #[cfg(feature = "testkit")]
    pub fn last_report(&self) -> &InjectReport {
        &self.last
    }
}
