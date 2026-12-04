//! Translating the world model into the core netlist.
//!
//! The assembler is the only bridge to `ccineud-core`. It creates the two global
//! nodes (earth first, then the grounding node), one unit per element (its own
//! internal nodes and primitive parts) and one unit per multi-phase line group,
//! and it records the ownership table the incremental rebuild and the save file
//! rely on. Order is fixed: earth → grounding → elements by `Id<Element>` →
//! line groups by group key.

use std::collections::BTreeMap;

use ccineud_common::registry::{ElementDef, MatSpec, PartKind, PrimDef, Registry, SourceForm, Waveform};
use ccineud_core::diag::Diagnostics;
use ccineud_core::ids::{ElementId, NodeId};
use ccineud_core::linalg::Mat;
use ccineud_core::model::{ElementData, Generator, Waveform as CoreWaveform};
use ccineud_core::world::World;
use ccineud_util::Id;

use crate::error::ErrorCode;
use crate::model::{Element, Line, Pin, WorldModel};
use crate::model::line_groups::{self, LineGroup, LineMode};
use crate::plan::{BuildPlan, PlanCache, PrimPlan};
use crate::prim::program::{eval, EvalEnv, Val};

/// Stable network key.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum NetKey {
    /// The global earth node.
    Earth,
    /// The global grounding node.
    WorldGround,
    /// An internal network of an element.
    ElementDefNet {
        /// Element.
        element: Id<Element>,
        /// Network slot.
        net: u16,
    },
}

/// Assembly unit key.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum UnitKey {
    /// An element.
    Element(Id<Element>),
    /// A line group, keyed by its smallest member id.
    LineGroup(Id<Line>),
}

/// A node key: only element internal networks get their own node.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum NodeKey {
    /// An internal network.
    ElementDefNet {
        /// Element.
        element: Id<Element>,
        /// Network slot.
        net: u16,
    },
}

/// A local part of a line group.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LinePart {
    /// The series mutual network.
    Series,
    /// The `a`-end capacitor network.
    CapFrom,
    /// The `b`-end capacitor network.
    CapTo,
    /// Member `k`'s resistor.
    Resistor(u16),
}

/// A part key.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PartKey {
    /// A primitive of an element.
    Prim {
        /// Element.
        element: Id<Element>,
        /// Primitive index.
        prim: u16,
        /// Sub-index.
        sub: u16,
    },
    /// A part of a line group.
    LineGroupPart {
        /// Group key.
        group: Id<Line>,
        /// Part.
        part: LinePart,
    },
}

/// Everything one unit owns in the core.
#[derive(Clone, Debug, PartialEq)]
pub struct UnitBinding {
    /// Unit.
    pub unit: UnitKey,
    /// Owned nodes.
    pub nodes: Vec<(NodeKey, NodeId)>,
    /// Owned core elements.
    pub parts: Vec<(PartKey, ElementId)>,
}

/// The binding table.
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    /// Model version the table was built for.
    pub world_version: u64,
    /// Global earth node.
    pub earth: NodeId,
    /// Global grounding node.
    pub ground: NodeId,
    /// Units in assembly order.
    pub units: Vec<UnitBinding>,
}

impl Binding {
    /// The unit binding for a key.
    pub fn unit(&self, unit: UnitKey) -> Option<&UnitBinding> {
        self.units.iter().find(|u| u.unit == unit)
    }
}

/// The in-memory assembly: cache, pin mapping, group recognition and binding.
#[derive(Clone, Debug, Default)]
pub struct Assembly {
    /// Compiled plans.
    pub plans: PlanCache,
    /// Pin to network key.
    pub pin_nets: BTreeMap<Id<Pin>, NetKey>,
    /// Recognised groups.
    pub groups: Vec<LineGroup>,
    /// Ownership table.
    pub binding: BindingDraft,
}

/// A binding table without core handles, used when the core world is rebuilt
/// from scratch (the handles are assigned during assembly).
#[derive(Clone, Debug, Default)]
pub struct BindingDraft {
    /// Earth handle placeholder.
    pub earth: u32,
    /// Ground handle placeholder.
    pub ground: u32,
    /// Units in assembly order.
    pub units: Vec<UnitBinding>,
}

/// Assembly failure.
#[derive(Clone, Debug)]
pub enum AssembleError {
    /// A model or content problem.
    Code(ErrorCode),
    /// A core diagnostic.
    Core(Diagnostics),
}

impl AssembleError {
    /// The command error code, when the failure is not a core diagnostic.
    pub fn code(&self) -> ErrorCode {
        match self {
            AssembleError::Code(code) => *code,
            AssembleError::Core(_) => ErrorCode::CORE_INVALID,
        }
    }
}

/// Creates the initial assembly in an empty core world.
pub fn assemble_all(
    model: &WorldModel,
    registry: &Registry,
    core: &mut World,
) -> Result<Assembly, AssembleError> {
    let earth = core.add_node();
    let _ = core.set_preferred_reference(earth, true);
    let ground = core.add_node();
    let mut assembly = Assembly {
        plans: PlanCache::new(),
        pin_nets: BTreeMap::new(),
        groups: Vec::new(),
        binding: BindingDraft {
            earth: earth.index(),
            ground: ground.index(),
            units: Vec::new(),
        },
    };
    let handles: Vec<Id<Element>> = model.elements().map(|(handle, _)| handle).collect();
    for handle in handles {
        add_element_unit(model, registry, core, &mut assembly, handle)?;
    }
    assembly.groups = line_groups::identify(model, registry);
    rebuild_groups(model, registry, core, &mut assembly)?;
    core.finish_edits().map_err(AssembleError::Core)?;
    Ok(assembly)
}

/// Rebuilds the given element units and every line group.
pub fn rebuild_dirty(
    model: &WorldModel,
    registry: &Registry,
    core: &mut World,
    assembly: &mut Assembly,
    dirty_elements: &[Id<Element>],
) -> Result<(), AssembleError> {
    for handle in dirty_elements {
        remove_element_unit(core, assembly, *handle);
    }
    for handle in dirty_elements {
        if model.element(*handle).is_some() {
            add_element_unit(model, registry, core, assembly, *handle)?;
        }
    }
    assembly.groups = line_groups::identify(model, registry);
    rebuild_groups(model, registry, core, assembly)?;
    core.finish_edits().map_err(AssembleError::Core)?;
    Ok(())
}

fn remove_element_unit(core: &mut World, assembly: &mut Assembly, element: Id<Element>) {
    if let Some(unit) = assembly
        .binding
        .units
        .iter()
        .position(|unit| unit.unit == UnitKey::Element(element))
    {
        let binding = assembly.binding.units.remove(unit);
        for (_, part) in binding.parts.iter().rev() {
            let _ = core.remove_element(*part);
        }
        for (_, node) in binding.nodes.iter().rev() {
            let _ = core.remove_node(*node);
        }
    }
    assembly.pin_nets.retain(|pin, _| {
        // The pin set is not known here; stale entries are overwritten when the
        // element is added again and never queried for deleted pins.
        let _ = pin;
        true
    });
}

fn add_element_unit(
    model: &WorldModel,
    registry: &Registry,
    core: &mut World,
    assembly: &mut Assembly,
    handle: Id<Element>,
) -> Result<(), AssembleError> {
    let element = model.element(handle).ok_or(AssembleError::Code(ErrorCode::UNKNOWN_OBJECT))?;
    let def = registry
        .element_def(element.def)
        .ok_or(AssembleError::Code(ErrorCode::UNKNOWN_ELEMENT_DEF))?;
    if def.build.prims.is_empty() && def.ports.is_empty() && def.taps.is_empty() {
        // Structure element: no core objects at all.
        assembly.binding.units.push(UnitBinding {
            unit: UnitKey::Element(handle),
            nodes: Vec::new(),
            parts: Vec::new(),
        });
        return Ok(());
    }
    let plan = assembly
        .plans
        .get(handle_def(element), def, element.dims.as_slice())
        .map_err(AssembleError::Code)?
        .clone();

    let mut nodes: Vec<Option<NodeId>> = Vec::with_capacity(plan.nets.len());
    let mut owned: Vec<(NodeKey, NodeId)> = Vec::new();
    for (slot, kind) in plan.nets.iter().enumerate() {
        let node = match kind {
            crate::plan::NetKind::Internal => {
                let node = core.add_node();
                owned.push((
                    NodeKey::ElementDefNet {
                        element: handle,
                        net: slot as u16,
                    },
                    node,
                ));
                Some(node)
            }
            crate::plan::NetKind::WorldGround => Some(NodeId::new(
                assembly.binding.ground,
            )),
            crate::plan::NetKind::Earth => Some(NodeId::new(assembly.binding.earth)),
        };
        nodes.push(node);
    }

    // Port and tap pins map to network keys.
    for (port_index, net) in plan.ports.iter().enumerate() {
        if let Some(pin) = element.ports.get(port_index) {
            let key = net_key(&plan, &nodes, *net, handle)?;
            assembly.pin_nets.insert(*pin, key);
        }
    }
    for tap in &element.taps {
        if let Some(pin) = model.pin(*tap) {
            if let crate::model::PortRef::TapNet(net) = pin.at {
                let key = net_key(&plan, &nodes, net, handle)?;
                assembly.pin_nets.insert(*tap, key);
            }
        }
    }

    let env_params = element.params.clone();
    let env_states = element.states.clone();
    let env_dims = element.dims.clone();
    let mut env = EvalEnv::plan(
        &env_params,
        &env_states,
        &env_dims,
        1.0,
        &registry.tables,
        &registry.rules.thresholds,
    );
    let mut stack = Vec::new();
    let mut parts = Vec::new();
    for prim in &plan.prims {
        let data = build_prim_data(def, prim, &mut env, &mut stack)?;
        let core_handle = core
            .add_element(data)
            .map_err(AssembleError::Core)?;
        for (terminal, slot) in prim.ports.iter().enumerate() {
            if let Some(Some(node)) = nodes.get(*slot as usize) {
                core.connect(core_handle, terminal as u32, *node)
                    .map_err(AssembleError::Core)?;
            } else {
                return Err(AssembleError::Code(ErrorCode::FIELD_NOT_SUPPORTED));
            }
        }
        parts.push((
            PartKey::Prim {
                element: handle,
                prim: prim.prim,
                sub: 0,
            },
            core_handle,
        ));
    }
    assembly.binding.units.push(UnitBinding {
        unit: UnitKey::Element(handle),
        nodes: owned,
        parts,
    });
    Ok(())
}

fn handle_def(element: &Element) -> Id<ElementDef> {
    element.def
}

fn net_key(
    plan: &BuildPlan,
    nodes: &[Option<NodeId>],
    slot: u16,
    element: Id<Element>,
) -> Result<NetKey, AssembleError> {
    match plan.nets.get(slot as usize) {
        Some(crate::plan::NetKind::Internal) => Ok(NetKey::ElementDefNet { element, net: slot }),
        Some(crate::plan::NetKind::WorldGround) => Ok(NetKey::WorldGround),
        Some(crate::plan::NetKind::Earth) => Ok(NetKey::Earth),
        None => {
            let _ = nodes;
            Err(AssembleError::Code(ErrorCode::FIELD_NOT_SUPPORTED))
        }
    }
}

fn eval_real(program: &[ccineud_common::registry::Instr], env: &EvalEnv<'_>, stack: &mut Vec<Val>) -> f64 {
    eval(program, env, stack).to_real()
}

fn build_prim_data(
    def: &ElementDef,
    prim: &PrimPlan,
    env: &mut EvalEnv<'_>,
    stack: &mut Vec<Val>,
) -> Result<ElementData, AssembleError> {
    match prim.kind {
        PartKind::Resistor => Ok(ElementData::resistor(eval_real(&prim.values[0], env, stack))),
        PartKind::Capacitor => Ok(ElementData::capacitor(eval_real(&prim.values[0], env, stack))),
        PartKind::ResistorNetwork => {
            let (rows, cols) = prim.matrices.first().copied().unwrap_or((0, 0));
            let matrix = matrix_of(&prim.values, rows, cols, env, stack);
            Ok(ElementData::resistor_network(matrix))
        }
        PartKind::CapacitorNetwork => {
            let (rows, cols) = prim.matrices.first().copied().unwrap_or((0, 0));
            let matrix = matrix_of(&prim.values, rows, cols, env, stack);
            Ok(ElementData::capacitor_network(matrix))
        }
        PartKind::MutualNetwork => {
            let ports = (prim.ports.len() / 2) as usize;
            let mut values = Vec::with_capacity(prim.values.len());
            for program in &prim.values {
                values.push(eval_real(program, env, stack));
            }
            let r = values[..ports].to_vec();
            let l0 = values[ports];
            let matrix = matrix_of_values(&values[ports + 1..], ports, ports);
            Ok(ElementData::mutual_network(r, l0, matrix))
        }
        PartKind::Source => {
            let (form, dc, ac) = prim
                .source
                .clone()
                .ok_or(AssembleError::Code(ErrorCode::FIELD_NOT_SUPPORTED))?;
            let dc = dc.as_ref().map(convert_waveform);
            let ac = ac.as_ref().map(convert_waveform);
            Ok(match form {
                SourceForm::Voltage => ElementData::voltage_source(dc, ac),
                SourceForm::Current => ElementData::current_source(dc, ac),
            })
        }
        PartKind::Generator => {
            let dim_index = prim
                .generator_dim
                .ok_or(AssembleError::Code(ErrorCode::FIELD_NOT_SUPPORTED))?;
            let n = env
                .dims
                .0
                .get(dim_index as usize)
                .copied()
                .ok_or(AssembleError::Code(ErrorCode::DIMS_INVALID))?;
            let mut values = Vec::with_capacity(prim.values.len());
            for program in &prim.values {
                values.push(eval_real(program, env, stack));
            }
            let generator = Generator::new(
                n,
                values[0],
                values[2].max(0.0) as u32,
                values[3],
                values[4],
                values[5],
                values[1],
                values[6],
                values[7],
            )
            .with_freq_weight(1.0);
            Ok(ElementData::generator(generator))
        }
        PartKind::Vsc | PartKind::Lcc => {
            let _ = def;
            Err(AssembleError::Code(ErrorCode::FIELD_NOT_SUPPORTED))
        }
    }
}

fn matrix_of(
    programs: &[Vec<ccineud_common::registry::Instr>],
    rows: u32,
    cols: u32,
    env: &EvalEnv<'_>,
    stack: &mut Vec<Val>,
) -> Mat {
    let values: Vec<f64> = programs.iter().map(|p| eval_real(p, env, stack)).collect();
    matrix_of_values(&values, rows as usize, cols as usize)
}

fn matrix_of_values(values: &[f64], rows: usize, cols: usize) -> Mat {
    if rows == 0 || cols == 0 {
        return Mat::zeros(rows as u32, cols as u32);
    }
    let mut data = vec![0.0f64; rows * cols];
    for (index, slot) in data.iter_mut().enumerate() {
        *slot = values.get(index).copied().unwrap_or(0.0);
    }
    let row_slices: Vec<&[f64]> = data.chunks(cols).collect();
    Mat::from_rows(&row_slices).unwrap_or_else(|| Mat::zeros(rows as u32, cols as u32))
}

fn convert_waveform(wave: &Waveform) -> CoreWaveform {
    match wave {
        Waveform::Const(v) => CoreWaveform::Const(*v),
        Waveform::Sine { amp, freq, phase } => CoreWaveform::Sine {
            amp: *amp,
            freq: *freq,
            phase: *phase,
        },
        Waveform::Step { t0, before, after } => CoreWaveform::Step {
            t0: *t0,
            before: *before,
            after: *after,
        },
        Waveform::Pwl(points) => CoreWaveform::Pwl(points.clone()),
        Waveform::Complex(real, imag) => CoreWaveform::Complex(
            Box::new(convert_waveform(real)),
            Box::new(convert_waveform(imag)),
        ),
    }
}

fn pin_node(
    model: &WorldModel,
    assembly: &Assembly,
    pins: &[(Id<Pin>, Id<Pin>)],
    phase: usize,
    end: usize,
) -> Result<NodeId, AssembleError> {
    let pin = pins
        .get(phase)
        .map(|pair| if end == 0 { pair.0 } else { pair.1 })
        .ok_or(AssembleError::Code(ErrorCode::UNKNOWN_OBJECT))?;
    let key = assembly
        .pin_nets
        .get(&pin)
        .ok_or(AssembleError::Code(ErrorCode::UNKNOWN_OBJECT))?;
    // The core node is looked up through the binding of the owning element.
    let owner = model.pin(pin).map(|p| p.owner).ok_or(AssembleError::Code(ErrorCode::UNKNOWN_OBJECT))?;
    let net = match key {
        NetKey::ElementDefNet { net, .. } => *net,
        // A pin on a grounding/earth net is a line end on the global node.
        NetKey::Earth => return Ok(NodeId::new(assembly.binding.earth)),
        NetKey::WorldGround => return Ok(NodeId::new(assembly.binding.ground)),
    };
    for unit in &assembly.binding.units {
        if unit.unit == UnitKey::Element(owner) {
            for (node_key, node) in &unit.nodes {
                let NodeKey::ElementDefNet { net: n, .. } = node_key;
                if *n == net {
                    return Ok(*node);
                }
            }
        }
    }
    Err(AssembleError::Code(ErrorCode::UNKNOWN_OBJECT))
}

fn rebuild_groups(
    model: &WorldModel,
    _registry: &Registry,
    core: &mut World,
    assembly: &mut Assembly,
) -> Result<(), AssembleError> {
    // Drop existing group units (they own no nodes).
    let mut index = 0;
    while index < assembly.binding.units.len() {
        if matches!(assembly.binding.units[index].unit, UnitKey::LineGroup(_)) {
            let unit = assembly.binding.units.remove(index);
            for (_, part) in unit.parts.iter().rev() {
                let _ = core.remove_element(*part);
            }
        } else {
            index += 1;
        }
    }
    let groups = assembly.groups.clone();
    for group in &groups {
        let parts = add_group(model, core, assembly, group)?;
        assembly.binding.units.push(UnitBinding {
            unit: UnitKey::LineGroup(group.lead),
            nodes: Vec::new(),
            parts,
        });
    }
    Ok(())
}

fn add_group(
    model: &WorldModel,
    core: &mut World,
    assembly: &Assembly,
    group: &LineGroup,
) -> Result<Vec<(PartKey, ElementId)>, AssembleError> {
    let n = group.members.len();
    let mut parts = Vec::new();
    match group.mode {
        LineMode::Resistive => {
            for (phase, member) in group.members.iter().enumerate() {
                let line = model
                    .line(*member)
                    .ok_or(AssembleError::Code(ErrorCode::UNKNOWN_OBJECT))?;
                let a = pin_node(model, assembly, &group.ends, phase, 0)?;
                let b = pin_node(model, assembly, &group.ends, phase, 1)?;
                let row = group.conductors[phase];
                let resistance = (row.r0 * line.length_km).max(1.0e-6);
                let handle = core
                    .add_element(ElementData::resistor(resistance))
                    .map_err(AssembleError::Core)?;
                core.connect(handle, 0, a).map_err(AssembleError::Core)?;
                core.connect(handle, 1, b).map_err(AssembleError::Core)?;
                parts.push((
                    PartKey::LineGroupPart {
                        group: group.lead,
                        part: LinePart::Resistor(phase as u16),
                    },
                    handle,
                ));
            }
        }
        LineMode::Mutual => {
            let mut a_nodes = Vec::with_capacity(n);
            let mut b_nodes = Vec::with_capacity(n);
            for phase in 0..n {
                a_nodes.push(pin_node(model, assembly, &group.ends, phase, 0)?);
                b_nodes.push(pin_node(model, assembly, &group.ends, phase, 1)?);
            }
            let (r, l_matrix, c_matrix) = mutual_matrices(group);
            let series = core
                .add_element(ElementData::mutual_network(r, 1.0, l_matrix))
                .map_err(AssembleError::Core)?;
            for phase in 0..n {
                core.connect(series, (2 * phase) as u32, a_nodes[phase])
                    .map_err(AssembleError::Core)?;
                core.connect(series, (2 * phase + 1) as u32, b_nodes[phase])
                    .map_err(AssembleError::Core)?;
            }
            parts.push((
                PartKey::LineGroupPart {
                    group: group.lead,
                    part: LinePart::Series,
                },
                series,
            ));
            let from = core
                .add_element(ElementData::capacitor_network(c_matrix.clone()))
                .map_err(AssembleError::Core)?;
            for phase in 0..n {
                core.connect(from, phase as u32, a_nodes[phase])
                    .map_err(AssembleError::Core)?;
            }
            core.connect(from, n as u32, NodeId::new(assembly.binding.earth))
                .map_err(AssembleError::Core)?;
            parts.push((
                PartKey::LineGroupPart {
                    group: group.lead,
                    part: LinePart::CapFrom,
                },
                from,
            ));
            let to = core
                .add_element(ElementData::capacitor_network(c_matrix))
                .map_err(AssembleError::Core)?;
            for phase in 0..n {
                core.connect(to, phase as u32, b_nodes[phase])
                    .map_err(AssembleError::Core)?;
            }
            core.connect(to, n as u32, NodeId::new(assembly.binding.earth))
                .map_err(AssembleError::Core)?;
            parts.push((
                PartKey::LineGroupPart {
                    group: group.lead,
                    part: LinePart::CapTo,
                },
                to,
            ));
        }
    }
    Ok(parts)
}

fn mutual_matrices(group: &LineGroup) -> (Vec<f64>, Mat, Mat) {
    let n = group.conductors.len();
    let omega = std::f64::consts::TAU * 50.0;
    let mut r = Vec::with_capacity(n);
    let mut l_diag = Vec::with_capacity(n);
    let mut c_diag = Vec::with_capacity(n);
    for row in &group.conductors {
        r.push((row.r0 * group.length_km).max(1.0e-6));
        l_diag.push(row.x0 * group.length_km / omega);
        c_diag.push(row.c0 * group.length_km / 2.0);
    }
    let kx = group
        .conductors
        .iter()
        .map(|c| c.kx)
        .fold(f64::INFINITY, f64::min);
    let kc = group
        .conductors
        .iter()
        .map(|c| c.kc)
        .fold(f64::INFINITY, f64::min);
    let kx = if kx.is_finite() { kx } else { 0.0 };
    let kc = if kc.is_finite() { kc } else { 0.0 };
    let mut l = vec![0.0f64; n * n];
    let mut c = vec![0.0f64; n * n];
    for row in 0..n {
        for col in 0..n {
            if row == col {
                l[row * n + col] = l_diag[row];
                c[row * n + col] = c_diag[row];
            } else {
                l[row * n + col] = kx * (l_diag[row] * l_diag[col]).max(0.0).sqrt();
                c[row * n + col] =
                    -kc * (c_diag[row].abs() * c_diag[col].abs()).max(0.0).sqrt();
            }
        }
    }
    let to_mat = |values: Vec<f64>| {
        let mut rows = Vec::with_capacity(n);
        for row in 0..n {
            rows.push(values[row * n..(row + 1) * n].to_vec());
        }
        let slices: Vec<&[f64]> = rows.iter().map(|r| r.as_slice()).collect();
        Mat::from_rows(&slices).unwrap_or_else(|| Mat::zeros(0, 0))
    };
    (r, to_mat(l), to_mat(c))
}

/// Keeps `MatSpec` and `PrimDef` imports meaningful for content-level callers.
#[allow(dead_code)]
fn _prims(_: &PrimDef, _: &MatSpec) {}

#[cfg(test)]
mod tests {
    use super::*;
    use ccineud_common::registry::{Dims, Registry, TileRect};
    use ccineud_core::config::Config;

    fn registry() -> Registry {
        ccineud_common::content::build()
    }

    /// Places a single transformer definition instance without pins: assembly
    /// only needs the plan, the parameters and the placement.
    fn transformer_model(registry: &Registry) -> (WorldModel, Id<ElementDef>) {
        let def_id = *registry
            .by_key
            .get(&ccineud_common::registry::Key::new("element.transformer2w"))
            .expect("transformer definition");
        let def = registry.element_def(def_id).expect("definition");
        let mut model = WorldModel::new(
            7,
            registry.map_spec(registry.map_presets[0].map).cloned().expect("map spec"),
        );
        let obj = model.alloc_obj().expect("object id");
        let element = Element {
            def: def_id,
            preset: 0,
            name: String::new(),
            dims: Dims::new(vec![3]),
            placement: crate::model::Placement {
                diagram: Some((ccineud_common::registry::DiagramPos::new(0, 0), 0)),
                map: (TileRect::new(0, 0, 3, 2), 0),
            },
            params: def.default_params(),
            states: def.default_states(),
            ports: Vec::new(),
            taps: Vec::new(),
            route_ports: Vec::new(),
            group: None,
            bundle: None,
        };
        model.insert_element(obj, element);
        (model, def_id)
    }

    #[test]
    fn a_transformer_expands_into_three_windings_and_a_grounding_resistor() {
        let registry = registry();
        let (model, _) = transformer_model(&registry);
        let mut core = World::new(Config::default());
        let assembly = assemble_all(&model, &registry, &mut core).expect("assembly succeeds");

        // Three two-port windings plus one neutral resistor, and one node per
        // internal net (three HV phases, three LV phases and the neutral; the
        // grounding net is global).
        assert_eq!(core.netlist().element_count(), 4);
        assert_eq!(core.netlist().node_count(), 2 + 7);
        assert_eq!(assembly.binding.units.len(), 1);
        let unit = &assembly.binding.units[0];
        assert_eq!(unit.nodes.len(), 7);
        assert_eq!(unit.parts.len(), 4);
        assert!(matches!(unit.unit, UnitKey::Element(_)));

        let mut windings = 0;
        let mut resistors = 0;
        for (key, part) in &unit.parts {
            assert!(matches!(key, PartKey::Prim { .. }));
            match core.netlist().elements.get(part.index()) {
                Some(element) if matches!(element.data, ElementData::MutualNetwork(_)) => {
                    windings += 1;
                    assert_eq!(core.netlist().terminal_count(*part), Some(4));
                }
                Some(element) if matches!(element.data, ElementData::Resistor { .. }) => {
                    resistors += 1;
                }
                other => panic!("unexpected core element: {other:?}"),
            }
        }
        assert_eq!(windings, 3);
        assert_eq!(resistors, 1);
    }
}

#[cfg(test)]
mod scene_tests {
    use super::*;
    use ccineud_common::registry::{mapgen, Key};
    use ccineud_core::config::Config;

    /// The authored example scene (generator → bus → breaker → Dyn11
    /// transformer → load, with the grounding grid) assembles into a valid core
    /// world.
    #[test]
    fn the_example_scene_assembles() {
        let registry = ccineud_common::content::build();
        let index = registry
            .map_presets
            .iter()
            .position(|preset| preset.key == Key::new("preset.example"))
            .expect("preset.example") as u32;
        let preset = Id::new(index);
        let spec = registry
            .map_spec(registry.map_presets[index as usize].map)
            .expect("map spec")
            .clone();
        let mut model = WorldModel::new(4, spec);
        let plan = mapgen::build_startup_scene(preset, 4, &registry);
        crate::loading::apply_startup_scene(&mut model, &registry, &plan).expect("scene applies");
        assert_eq!(model.counts().0, 6);
        assert_eq!(model.counts().1, 15);

        let mut core = ccineud_core::world::World::new(Config::default());
        let assembly = assemble_all(&model, &registry, &mut core)
            .unwrap_or_else(|error| panic!("assembly failed: {}", describe(&error)));
        // 4 line groups of three phases (mutual or resistive) plus the single
        // lines, the element primitives and the two global nodes.
        assert!(core.netlist().element_count() >= 20);
        // Two global nodes plus the internal nets of the bus (3), the
        // generator (4), the breaker (6), the transformer (7) and the load (4).
        assert_eq!(core.netlist().node_count(), 2 + 3 + 4 + 6 + 7 + 4);
        assert!(!assembly.binding.units.is_empty());
    }

    fn describe(error: &AssembleError) -> String {
        match error {
            AssembleError::Code(code) => format!("code {code:?}"),
            AssembleError::Core(diags) => format!("{diags:?}"),
        }
    }
}
