//! The display table and its aligned value accessors.
//!
//! `SceneCache` owns the wire-format [`SceneTable`] plus one resolved accessor
//! per row. Building resolves model objects to core layout indices once; the
//! 10 Hz sampling path only walks the accessors and reads the core snapshot, so
//! it does no lookups by id and no string comparisons.
//!
//! Metric sources that need the rule evaluator (derived programs and
//! aggregates) still produce rows so the table shape stays stable; their value
//! is zero until the rule evaluator lands.

use std::collections::BTreeMap;

use ccineud_common::proto::{SceneRow, SceneTable, Subject};
use ccineud_common::registry::{
    End, MetricSource, NetDef, ParamValue, Registry, Role, SystemQty, VoltageQty,
};
use ccineud_core::compile::Layout;
use ccineud_core::ids::{ElementId, NodeId};
use ccineud_core::snapshot::Snapshot;
use ccineud_core::world::{StateInfo, World};
use ccineud_util::Id;

use crate::assemble::{Assembly, LinePart, NetKey, NodeKey, PartKey, UnitKey};
use crate::game::RunState;
use crate::model::line_groups::LineMode;
use crate::model::{Element, Line, Pin, WorldModel};

/// The internal scene table: the wire table plus one accessor per row.
#[derive(Clone, Debug, Default)]
pub struct SceneCache {
    /// Wire-format table.
    pub table: SceneTable,
    rows: Vec<RowAccess>,
    /// Load elements and the parameter index of their active power (kW).
    loads: Vec<(Id<Element>, usize)>,
    /// Generator elements: for every fixed port the node and the currents
    /// flowing into the element.
    generators: Vec<Vec<(Option<u32>, Vec<(u32, f64)>)>>,
}

/// A sampled snapshot: the table version and the aligned values.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneSample {
    /// Table version the values belong to.
    pub table_version: u64,
    /// One finite value per row.
    pub values: Vec<f32>,
}

#[derive(Clone, Debug)]
enum RowAccess {
    Voltage {
        node: Option<u32>,
        nominal_kv: Option<f64>,
        qty: VoltageQty,
    },
    Current {
        parts: Vec<(u32, f64)>,
    },
    Connected {
        connected: bool,
    },
    BranchCurrent {
        branch: Option<u32>,
    },
    CoreColumn {
        column: Option<u32>,
    },
    Param {
        element: Id<Element>,
        index: usize,
    },
    LineParam {
        line: Id<Line>,
        index: usize,
    },
    State {
        element: Id<Element>,
        index: usize,
    },
    System(SystemQty),
    Constant(f64),
    /// A source that needs the rule evaluator (not implemented yet).
    Unsupported,
}

impl RowAccess {
    fn value(
        &self,
        snapshot: &Snapshot,
        state: &StateInfo,
        model: &WorldModel,
        run: &RunState,
        loads: &[(Id<Element>, usize)],
        generators: &[Vec<(Option<u32>, Vec<(u32, f64)>)>],
    ) -> f32 {
        let value = match self {
            RowAccess::Voltage {
                node,
                nominal_kv,
                qty,
            } => voltage_value(*node, *nominal_kv, *qty, snapshot),
            RowAccess::Current { parts } => current_value(parts, snapshot),
            RowAccess::Connected { connected } => f64::from(u8::from(*connected)),
            RowAccess::BranchCurrent { branch } => branch
                .map(|index| branch_current(index as usize, snapshot))
                .unwrap_or(0.0),
            RowAccess::CoreColumn { column } => column
                .and_then(|index| snapshot.columns.get(index as usize).copied())
                .unwrap_or(0.0),
            RowAccess::Param { element, index } => model
                .element(*element)
                .and_then(|value| value.params.values.get(*index))
                .and_then(param_as_real)
                .unwrap_or(0.0),
            RowAccess::LineParam { line, index } => model
                .line(*line)
                .and_then(|value| value.params.values.get(*index))
                .and_then(param_as_real)
                .unwrap_or(0.0),
            RowAccess::State { element, index } => model
                .element(*element)
                .and_then(|value| value.states.values.get(*index))
                .map(|value| value.as_f64())
                .unwrap_or(0.0),
            RowAccess::System(qty) => system_value(*qty, snapshot, state, model, run, loads, generators),
            RowAccess::Constant(value) => *value,
            RowAccess::Unsupported => 0.0,
        };
        if value.is_finite() {
            value as f32
        } else {
            0.0
        }
    }
}

impl SceneCache {
    /// Builds a table for a freshly assembled world. The version starts at 1.
    pub fn build(
        model: &WorldModel,
        registry: &Registry,
        core: &World,
        assembly: &mut Assembly,
    ) -> SceneCache {
        let mut cache = SceneCache::default();
        cache.rebuild(model, registry, core, assembly);
        cache.table.version = 1;
        cache
    }

    /// Rebuilds the table from the current model and assembly, bumping the
    /// structure version.
    pub fn rebuild(
        &mut self,
        model: &WorldModel,
        registry: &Registry,
        core: &World,
        assembly: &mut Assembly,
    ) {
        let version = self.table.version.wrapping_add(1);
        let layout = match core.layout() {
            Ok(layout) => layout,
            Err(_) => return,
        };
        let flows = line_flows(model, assembly, layout);
        let pins = pin_currents(assembly, &flows);
        let mut rows: Vec<(Subject, Id<ccineud_common::registry::Metric>, u16, RowAccess)> = Vec::new();
        let mut loads = Vec::new();
        let mut generators = Vec::new();

        for (handle, element) in model.elements() {
            let def = match registry.element_def(element.def) {
                Some(def) => def,
                None => continue,
            };
            if has_tag(def, registry, "load") {
                if let Some(index) = def
                    .params
                    .iter()
                    .position(|param| param.key.as_str() == "param.p_kw")
                {
                    loads.push((handle, index));
                }
            }
            if has_tag(def, registry, "generator") {
                let mut ports = Vec::new();
                for pin in &element.ports {
                    ports.push((
                        node_of_pin(*pin, assembly, layout),
                        pins.get(pin).cloned().unwrap_or_default(),
                    ));
                }
                generators.push(ports);
            }
            let obj = match model.element_id(handle) {
                Some(obj) => obj,
                None => continue,
            };
            let mut idx = 0u16;
            for metric in &def.metrics {
                if !registry.metric(*metric).map(|m| m.display).unwrap_or(false) {
                    continue;
                }
                let access =
                    element_metric_access(registry, assembly, layout, &pins, handle, element, *metric);
                rows.push((Subject::Element(obj), *metric, idx, access));
                idx = idx.saturating_add(1);
            }
            for pin in element.ports.iter().chain(element.taps.iter()) {
                let pin_obj = match model.pin_id(*pin) {
                    Some(obj) => obj,
                    None => continue,
                };
                let mut idx = 0u16;
                for metric in &registry.port_metrics {
                    let source = registry.metric(*metric).map(|metric| metric.source.clone());
                    let access = match source {
                        Some(MetricSource::PinVoltage { qty }) => RowAccess::Voltage {
                            node: node_of_pin(*pin, assembly, layout),
                            nominal_kv: nominal_of(def, element),
                            qty,
                        },
                        Some(MetricSource::PinCurrent) => RowAccess::Current {
                            parts: pins.get(pin).cloned().unwrap_or_default(),
                        },
                        Some(MetricSource::PinConnected) => RowAccess::Connected {
                            connected: pins.get(pin).map(|parts| !parts.is_empty()).unwrap_or(false),
                        },
                        _ => RowAccess::Unsupported,
                    };
                    rows.push((Subject::Pin(pin_obj), *metric, idx, access));
                    idx = idx.saturating_add(1);
                }
            }
        }

        for (handle, line) in model.lines() {
            let def = match registry.element_def(line.def) {
                Some(def) => def,
                None => continue,
            };
            let obj = match model.line_id(handle) {
                Some(obj) => obj,
                None => continue,
            };
            let mut idx = 0u16;
            for metric in &def.metrics {
                if !registry.metric(*metric).map(|m| m.display).unwrap_or(false) {
                    continue;
                }
                let access = line_metric_access(
                    registry, model, assembly, layout, &flows, handle, line, *metric,
                );
                rows.push((Subject::Line(obj), *metric, idx, access));
                idx = idx.saturating_add(1);
            }
        }

        for (index, metric) in registry.system_metrics.iter().enumerate() {
            let access = match registry.metric(*metric).map(|metric| metric.source.clone()) {
                Some(MetricSource::System { qty }) => RowAccess::System(qty),
                Some(MetricSource::ObjectCount { role, filter }) => {
                    let count = count_objects(model, registry, role, &filter);
                    RowAccess::Constant(count as f64)
                }
                _ => RowAccess::Unsupported,
            };
            rows.push((Subject::System, *metric, index as u16, access));
        }

        rows.sort_by_key(|(subject, metric, idx, _)| {
            let (rank, obj) = match subject {
                Subject::System => (0u8, 0u64),
                Subject::Element(id) => (1, id.0),
                Subject::Pin(id) => (2, id.0),
                Subject::Line(id) => (3, id.0),
            };
            (rank, obj, metric.index(), *idx)
        });
        self.table = SceneTable {
            version,
            world_version: model.version,
            rows: rows
                .iter()
                .map(|(subject, metric, idx, _)| SceneRow {
                    subject: subject.clone(),
                    metric: *metric,
                    idx: *idx,
                })
                .collect(),
        };
        self.rows = rows.into_iter().map(|(_, _, _, access)| access).collect();
        self.loads = loads;
        self.generators = generators;
    }

    /// The number of rows.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether the table has no rows.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Samples the current values against the table.
    pub fn sample(
        &self,
        snapshot: &Snapshot,
        state: &StateInfo,
        model: &WorldModel,
        run: &RunState,
    ) -> SceneSample {
        let values = self
            .rows
            .iter()
            .map(|row| row.value(snapshot, state, model, run, &self.loads, &self.generators))
            .collect();
        SceneSample {
            table_version: self.table.version,
            values,
        }
    }
}

/// A line's resolved group branch and its orientation.
#[derive(Copy, Clone, Debug)]
struct LineFlow {
    branch: u32,
    /// `+1` when `line.a` is the canonical `from` end, `-1` otherwise.
    sign_a: f64,
}

fn line_flows(
    model: &WorldModel,
    assembly: &Assembly,
    layout: &Layout,
) -> BTreeMap<Id<Line>, LineFlow> {
    let mut flows = BTreeMap::new();
    for group in &assembly.groups {
        let unit = match assembly.binding.unit(UnitKey::LineGroup(group.lead)) {
            Some(unit) => unit,
            None => continue,
        };
        for (phase, member) in group.members.iter().enumerate() {
            let line = match model.line(*member) {
                Some(line) => line,
                None => continue,
            };
            let branch = match group.mode {
                LineMode::Mutual => unit.parts.iter().find_map(|(key, handle)| match key {
                    PartKey::LineGroupPart {
                        part: LinePart::Series,
                        ..
                    } => branch_index(layout, *handle, phase as u32),
                    _ => None,
                }),
                LineMode::Resistive => unit.parts.iter().find_map(|(key, handle)| match key {
                    PartKey::LineGroupPart {
                        part: LinePart::Resistor(k),
                        ..
                    } if *k as usize == phase => branch_index(layout, *handle, 0),
                    _ => None,
                }),
            };
            let branch = match branch {
                Some(branch) => branch,
                None => continue,
            };
            let ends = match group.ends.get(phase) {
                Some(ends) => *ends,
                None => continue,
            };
            let sign_a = if line.a == ends.0 { 1.0 } else { -1.0 };
            flows.insert(*member, LineFlow { branch, sign_a });
        }
    }
    flows
}

/// Pin to `(branch, sign)` pairs: the current flowing into the pin.
fn pin_currents(
    assembly: &Assembly,
    flows: &BTreeMap<Id<Line>, LineFlow>,
) -> BTreeMap<Id<Pin>, Vec<(u32, f64)>> {
    let mut pins: BTreeMap<Id<Pin>, Vec<(u32, f64)>> = BTreeMap::new();
    for group in &assembly.groups {
        for (phase, member) in group.members.iter().enumerate() {
            let flow = match flows.get(member) {
                Some(flow) => *flow,
                None => continue,
            };
            let ends = match group.ends.get(phase) {
                Some(ends) => *ends,
                None => continue,
            };
            // The group current flows from the canonical `from` end to the
            // `to` end, so it leaves `from` and enters `to`.
            pins.entry(ends.0).or_default().push((flow.branch, -1.0));
            pins.entry(ends.1).or_default().push((flow.branch, 1.0));
        }
    }
    pins
}

fn element_metric_access(
    registry: &Registry,
    assembly: &Assembly,
    layout: &Layout,
    pins: &BTreeMap<Id<Pin>, Vec<(u32, f64)>>,
    element: Id<Element>,
    value: &Element,
    metric: Id<ccineud_common::registry::Metric>,
) -> RowAccess {
    let source = match registry.metric(metric) {
        Some(metric) => metric.source.clone(),
        None => return RowAccess::Unsupported,
    };
    let def = match registry.element_def(value.def) {
        Some(def) => def,
        None => return RowAccess::Unsupported,
    };
    match source {
        MetricSource::NodeVoltage { net, qty } => RowAccess::Voltage {
            node: node_of_def_net(element, def, net.net, assembly, layout),
            nominal_kv: nominal_of(def, value),
            qty,
        },
        MetricSource::PinVoltage { qty } => RowAccess::Voltage {
            node: value
                .ports
                .first()
                .and_then(|pin| node_of_pin(*pin, assembly, layout)),
            nominal_kv: nominal_of(def, value),
            qty,
        },
        MetricSource::PinCurrent => RowAccess::Current {
            parts: value
                .ports
                .first()
                .and_then(|pin| pins.get(pin).cloned())
                .unwrap_or_default(),
        },
        MetricSource::PinConnected => RowAccess::Connected {
            connected: value
                .ports
                .first()
                .and_then(|pin| pins.get(pin))
                .map(|parts| !parts.is_empty())
                .unwrap_or(false),
        },
        MetricSource::BranchCurrent { part, terminal } => RowAccess::BranchCurrent {
            branch: part_handle(assembly, element, part.prim)
                .and_then(|handle| branch_index(layout, handle, u32::from(terminal))),
        },
        MetricSource::CoreColumn { part, column } => RowAccess::CoreColumn {
            column: part_handle(assembly, element, part.prim).and_then(|handle| {
                column_index(layout, handle, u32::from(column))
            }),
        },
        MetricSource::Param { param } => RowAccess::Param {
            element,
            index: param.index() as usize,
        },
        MetricSource::State { slot } => RowAccess::State {
            element,
            index: slot.index() as usize,
        },
        MetricSource::ObjectCount { role, filter } => {
            let count = count_objects_of(value, registry, role, &filter);
            RowAccess::Constant(count as f64)
        }
        MetricSource::System { qty } => RowAccess::System(qty),
        _ => RowAccess::Unsupported,
    }
}

fn line_metric_access(
    registry: &Registry,
    _model: &WorldModel,
    assembly: &Assembly,
    layout: &Layout,
    flows: &BTreeMap<Id<Line>, LineFlow>,
    line: Id<Line>,
    value: &Line,
    metric: Id<ccineud_common::registry::Metric>,
) -> RowAccess {
    let source = match registry.metric(metric) {
        Some(metric) => metric.source.clone(),
        None => return RowAccess::Unsupported,
    };
    match source {
        MetricSource::LineVoltage { end, qty } => {
            let pin = match end {
                End::From => value.a,
                End::To => value.b,
            };
            RowAccess::Voltage {
                node: node_of_pin(pin, assembly, layout),
                nominal_kv: None,
                qty,
            }
        }
        MetricSource::LineCurrent { end } => match flows.get(&line) {
            Some(flow) => {
                let sign = match end {
                    End::From => flow.sign_a,
                    End::To => -flow.sign_a,
                };
                RowAccess::Current {
                    parts: vec![(flow.branch, sign)],
                }
            }
            None => RowAccess::Current { parts: Vec::new() },
        },
        MetricSource::Param { param } => RowAccess::LineParam {
            line,
            index: param.index() as usize,
        },
        _ => RowAccess::Unsupported,
    }
}

fn node_of_pin(pin: Id<Pin>, assembly: &Assembly, layout: &Layout) -> Option<u32> {
    let key = assembly.pin_nets.get(&pin)?;
    let node = match key {
        NetKey::Earth => NodeId::new(assembly.binding.earth),
        NetKey::WorldGround => NodeId::new(assembly.binding.ground),
        NetKey::ElementDefNet { element, net } => {
            *assembly.nodes.get(&NodeKey::ElementDefNet { element: *element, net: *net })?
        }
    };
    snapshot_index(layout, node)
}

fn node_of_def_net(
    element: Id<Element>,
    def: &ccineud_common::registry::ElementDef,
    net: u16,
    assembly: &Assembly,
    layout: &Layout,
) -> Option<u32> {
    let node = match def.build.nets.get(net as usize) {
        Some(NetDef::Internal { .. }) => *assembly
            .nodes
            .get(&NodeKey::ElementDefNet { element, net })?,
        Some(NetDef::WorldGround) => NodeId::new(assembly.binding.ground),
        Some(NetDef::Earth) => NodeId::new(assembly.binding.earth),
        None => return None,
    };
    snapshot_index(layout, node)
}

fn snapshot_index(layout: &Layout, node: NodeId) -> Option<u32> {
    layout
        .nodes
        .get(node.index() as usize)
        .and_then(|entry| entry.as_ref())
        .map(|entry| entry.snapshot)
}

fn branch_index(layout: &Layout, element: ElementId, offset: u32) -> Option<u32> {
    let entry = layout.elements.get(element.index() as usize)?.as_ref()?;
    let range = entry.branch.as_ref()?;
    let index = range.start.checked_add(offset)?;
    if index < range.end {
        Some(index)
    } else {
        None
    }
}

fn column_index(layout: &Layout, element: ElementId, offset: u32) -> Option<u32> {
    let entry = layout.elements.get(element.index() as usize)?.as_ref()?;
    let range = entry.columns.as_ref()?;
    let index = range.start.checked_add(offset)?;
    if index < range.end {
        Some(index)
    } else {
        None
    }
}

fn part_handle(assembly: &Assembly, element: Id<Element>, prim: u16) -> Option<ElementId> {
    let unit = assembly.binding.unit(UnitKey::Element(element))?;
    unit.parts.iter().find_map(|(key, handle)| match key {
        PartKey::Prim { prim: index, .. } if *index == prim => Some(*handle),
        _ => None,
    })
}

fn nominal_of(def: &ccineud_common::registry::ElementDef, element: &Element) -> Option<f64> {
    def.params
        .iter()
        .position(|param| param.key.as_str() == "param.nominal_kv")
        .and_then(|index| element.params.values.get(index))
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

fn has_tag(
    def: &ccineud_common::registry::ElementDef,
    registry: &Registry,
    tag: &str,
) -> bool {
    registry
        .tag_id(tag)
        .map(|id| def.tags.contains(id))
        .unwrap_or(false)
}

fn count_objects(
    model: &WorldModel,
    registry: &Registry,
    role: Role,
    filter: &ccineud_common::registry::TagFilter,
) -> u64 {
    model
        .elements()
        .filter(|(_, value)| {
            registry
                .element_def(value.def)
                .map(|def| def.role == role && filter.matches(&def.tags))
                .unwrap_or(false)
        })
        .count() as u64
}

fn count_objects_of(
    element: &Element,
    registry: &Registry,
    role: Role,
    filter: &ccineud_common::registry::TagFilter,
) -> u64 {
    let _ = element;
    registry
        .element_defs
        .iter()
        .filter(|def| def.role == role && filter.matches(&def.tags))
        .count() as u64
}

fn voltage_value(
    node: Option<u32>,
    nominal_kv: Option<f64>,
    qty: VoltageQty,
    snapshot: &Snapshot,
) -> f64 {
    let index = match node {
        Some(index) => index as usize,
        None => return 0.0,
    };
    let ur = snapshot.nodes_ac_re.get(index).copied().unwrap_or(0.0);
    let ui = snapshot.nodes_ac_im.get(index).copied().unwrap_or(0.0);
    let rms_kv = (ur * ur + ui * ui).sqrt() / std::f64::consts::SQRT_2 / 1000.0;
    match qty {
        VoltageQty::Rms => rms_kv,
        VoltageQty::Deviation => match nominal_kv {
            Some(nominal) if nominal > 0.0 => (rms_kv - nominal) / nominal * 100.0,
            _ => 0.0,
        },
        VoltageQty::Angle => ui.atan2(ur).to_degrees(),
    }
}

fn branch_current(index: usize, snapshot: &Snapshot) -> f64 {
    let re = snapshot.branches_ac_re.get(index).copied().unwrap_or(0.0);
    let im = snapshot.branches_ac_im.get(index).copied().unwrap_or(0.0);
    (re * re + im * im).sqrt() / std::f64::consts::SQRT_2
}

fn current_value(parts: &[(u32, f64)], snapshot: &Snapshot) -> f64 {
    let mut re = 0.0;
    let mut im = 0.0;
    for (branch, sign) in parts {
        re += snapshot
            .branches_ac_re
            .get(*branch as usize)
            .copied()
            .unwrap_or(0.0)
            * sign;
        im += snapshot
            .branches_ac_im
            .get(*branch as usize)
            .copied()
            .unwrap_or(0.0)
            * sign;
    }
    (re * re + im * im).sqrt() / std::f64::consts::SQRT_2
}

fn system_value(
    qty: SystemQty,
    snapshot: &Snapshot,
    state: &StateInfo,
    model: &WorldModel,
    run: &RunState,
    loads: &[(Id<Element>, usize)],
    generators: &[Vec<(Option<u32>, Vec<(u32, f64)>)>],
) -> f64 {
    match qty {
        SystemQty::Frequency => state.omega / std::f64::consts::TAU,
        SystemQty::TotalLoad => total_load(model, run, loads) / 1.0e6,
        SystemQty::TotalGeneration => total_generation(snapshot, generators) / 1.0e6,
        SystemQty::TotalLoss => {
            (total_generation(snapshot, generators) - total_load(model, run, loads)) / 1.0e6
        }
    }
}

fn total_load(model: &WorldModel, run: &RunState, loads: &[(Id<Element>, usize)]) -> f64 {
    let mut total = 0.0;
    for (element, index) in loads {
        if let Some(value) = model
            .element(*element)
            .and_then(|value| value.params.values.get(*index))
            .and_then(param_as_real)
        {
            total += value * f64::from(run.load_level) * 1000.0;
        }
    }
    total
}

fn total_generation(
    snapshot: &Snapshot,
    generators: &[Vec<(Option<u32>, Vec<(u32, f64)>)>],
) -> f64 {
    let mut total = 0.0;
    for ports in generators {
        let mut power = 0.0;
        for (node, parts) in ports {
            let index = match node {
                Some(index) => *index as usize,
                None => continue,
            };
            let ur = snapshot.nodes_ac_re.get(index).copied().unwrap_or(0.0);
            let ui = snapshot.nodes_ac_im.get(index).copied().unwrap_or(0.0);
            let mut ir = 0.0;
            let mut ii = 0.0;
            for (branch, sign) in parts {
                ir += snapshot
                    .branches_ac_re
                    .get(*branch as usize)
                    .copied()
                    .unwrap_or(0.0)
                    * sign;
                ii += snapshot
                    .branches_ac_im
                    .get(*branch as usize)
                    .copied()
                    .unwrap_or(0.0)
                    * sign;
            }
            // P = 1/2 Re(U conj(I)), with I flowing into the element.
            power += 0.5 * (ur * ir + ui * ii);
        }
        total -= power;
    }
    total
}
