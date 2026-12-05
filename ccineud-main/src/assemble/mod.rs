//! Translating the world model into the core netlist.
//!
//! The assembler is the only bridge to `ccineud-core`. It creates the two global
//! nodes (earth first, then the grounding node), one unit per element (its own
//! internal nodes and primitive parts) and one unit per multi-phase line group,
//! and it records the ownership table the incremental rebuild and the save file
//! rely on. Order is fixed: earth → grounding → elements by `Id<Element>` →
//! line groups by group key.

use std::collections::{BTreeMap, BTreeSet};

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
use crate::plan::{BuildPlan, NetKind, PlanCache, PrimPlan};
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
    /// Owned node per network key (the binding table holds the same data; this
    /// index makes terminal lookups constant time while editing).
    pub nodes: BTreeMap<NodeKey, NodeId>,
    /// Recognised groups.
    pub groups: Vec<LineGroup>,
    /// Ownership table.
    pub binding: BindingDraft,
}

/// A binding table without core handles, used when the core world is rebuilt
/// from scratch (the handles are assigned during assembly).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BindingDraft {
    /// Model version the table was built for.
    pub world_version: u64,
    /// Earth handle placeholder.
    pub earth: u32,
    /// Ground handle placeholder.
    pub ground: u32,
    /// Units in assembly order.
    pub units: Vec<UnitBinding>,
}

impl BindingDraft {
    /// The unit binding for a key.
    pub fn unit(&self, unit: UnitKey) -> Option<&UnitBinding> {
        self.units.iter().find(|entry| entry.unit == unit)
    }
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

/// Rewrites every core handle of the assembly after `World::compact`.
pub fn remap(assembly: &mut Assembly, remap: &ccineud_core::model::Remap) {
    let mut nodes = BTreeMap::new();
    for (key, node) in assembly.nodes.iter() {
        if let Some(new) = remap.node(node.index()) {
            nodes.insert(*key, new);
        }
    }
    assembly.nodes = nodes;
    if let Some(earth) = remap.node(assembly.binding.earth) {
        assembly.binding.earth = earth.index();
    }
    if let Some(ground) = remap.node(assembly.binding.ground) {
        assembly.binding.ground = ground.index();
    }
    for unit in &mut assembly.binding.units {
        unit.nodes = unit
            .nodes
            .iter()
            .filter_map(|(key, node)| remap.node(node.index()).map(|node| (*key, node)))
            .collect();
        unit.parts = unit
            .parts
            .iter()
            .filter_map(|(key, part)| remap.element(part.index()).map(|part| (*key, part)))
            .collect();
    }
}

/// The numeric matrices of a mutual line group, for content property tests.
#[cfg(feature = "testkit")]
pub fn group_matrices(group: &LineGroup) -> (Vec<f64>, Mat, Mat) {
    mutual_matrices(group)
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
        nodes: BTreeMap::new(),
        groups: Vec::new(),
        binding: BindingDraft {
            world_version: model.version,
            earth: earth.index(),
            ground: ground.index(),
            units: Vec::new(),
        },
    };
    let handles: Vec<Id<Element>> = model.elements().map(|(handle, _)| handle).collect();
    for handle in handles {
        add_element_unit(model, registry, core, &mut assembly, handle)?;
    }
    let groups = line_groups::identify(model, registry);
    for group in &groups {
        let parts = add_group(model, core, &assembly, group)?;
        assembly.binding.units.push(UnitBinding {
            unit: UnitKey::LineGroup(group.lead),
            nodes: Vec::new(),
            parts,
        });
    }
    assembly.groups = groups;
    assembly.binding.units.sort_by_key(|unit| unit.unit);
    core.finish_edits().map_err(AssembleError::Core)?;
    Ok(assembly)
}

/// Rebuilds the in-memory assembly from a save-file binding after the core
/// world has been restored.
///
/// The binding is the only stored part of the assembly: line groups are
/// re-identified from the model, `pin_nets` is re-derived from the plans, and
/// every stored handle is checked against the restored core arena. A mismatch
/// is `BindingInvalid`, never a silent fix-up, so a corrupted table cannot
/// point the display at the wrong core object.
pub fn restore_assembly(
    model: &WorldModel,
    registry: &Registry,
    core: &World,
    binding: BindingDraft,
) -> Result<Assembly, ErrorCode> {
    if binding.world_version != model.version {
        return Err(ErrorCode::BINDING_INVALID);
    }
    let netlist = core.netlist();
    let node_exists = |id: u32| netlist.nodes.get(id).is_some();
    let element_exists = |id: u32| netlist.elements.get(id).is_some();
    if binding.earth == binding.ground
        || !node_exists(binding.earth)
        || !node_exists(binding.ground)
    {
        return Err(ErrorCode::BINDING_INVALID);
    }

    let groups = line_groups::identify(model, registry);
    let mut plans = PlanCache::new();
    let mut nodes: BTreeMap<NodeKey, NodeId> = BTreeMap::new();
    let mut seen_units: BTreeSet<UnitKey> = BTreeSet::new();
    let mut seen_nodes: BTreeSet<u32> = BTreeSet::new();
    let mut seen_parts: BTreeSet<u32> = BTreeSet::new();
    let mut previous: Option<UnitKey> = None;

    for unit in &binding.units {
        if !seen_units.insert(unit.unit) {
            return Err(ErrorCode::BINDING_INVALID);
        }
        if let Some(previous) = previous {
            if previous >= unit.unit {
                return Err(ErrorCode::BINDING_INVALID);
            }
        }
        previous = Some(unit.unit);
        match unit.unit {
            UnitKey::Element(handle) => {
                let element = model
                    .element(handle)
                    .ok_or(ErrorCode::BINDING_INVALID)?;
                let def = registry
                    .element_def(element.def)
                    .ok_or(ErrorCode::BINDING_INVALID)?;
                let plan = plans
                    .get(element.def, def, element.dims.as_slice())
                    .map_err(|_| ErrorCode::BINDING_INVALID)?
                    .clone();
                let internal: BTreeSet<u16> = plan
                    .nets
                    .iter()
                    .enumerate()
                    .filter(|(_, kind)| **kind == NetKind::Internal)
                    .map(|(index, _)| index as u16)
                    .collect();
                let mut owned: BTreeSet<u16> = BTreeSet::new();
                for (key, node) in &unit.nodes {
                    let NodeKey::ElementDefNet {
                        element: owner,
                        net,
                    } = key;
                    if *owner != handle
                        || !internal.contains(net)
                        || !owned.insert(*net)
                        || !node_exists(node.index())
                        || !seen_nodes.insert(node.index())
                    {
                        return Err(ErrorCode::BINDING_INVALID);
                    }
                    nodes.insert(*key, *node);
                }
                if owned != internal {
                    return Err(ErrorCode::BINDING_INVALID);
                }
                for (key, part) in &unit.parts {
                    let PartKey::Prim {
                        element: owner,
                        prim,
                        sub,
                    } = key
                    else {
                        return Err(ErrorCode::BINDING_INVALID);
                    };
                    if *owner != handle
                        || !plan.parts.iter().any(|meta| meta.prim == *prim && meta.sub == *sub)
                        || !element_exists(part.index())
                        || !seen_parts.insert(part.index())
                    {
                        return Err(ErrorCode::BINDING_INVALID);
                    }
                }
            }
            UnitKey::LineGroup(lead) => {
                let group = groups
                    .iter()
                    .find(|group| group.lead == lead)
                    .ok_or(ErrorCode::BINDING_INVALID)?;
                if !unit.nodes.is_empty() {
                    return Err(ErrorCode::BINDING_INVALID);
                }
                let mut parts: BTreeSet<LinePart> = BTreeSet::new();
                for (key, part) in &unit.parts {
                    let PartKey::LineGroupPart {
                        group: owner,
                        part: local,
                    } = key
                    else {
                        return Err(ErrorCode::BINDING_INVALID);
                    };
                    if *owner != lead
                        || !parts.insert(*local)
                        || !element_exists(part.index())
                        || !seen_parts.insert(part.index())
                    {
                        return Err(ErrorCode::BINDING_INVALID);
                    }
                }
                let expected = match group.mode {
                    LineMode::Mutual => BTreeSet::from([
                        LinePart::Series,
                        LinePart::CapFrom,
                        LinePart::CapTo,
                    ]),
                    LineMode::Resistive => (0..group.members.len() as u16)
                        .map(LinePart::Resistor)
                        .collect(),
                };
                if parts != expected {
                    return Err(ErrorCode::BINDING_INVALID);
                }
            }
        }
    }

    for (handle, _) in model.elements() {
        if !seen_units.contains(&UnitKey::Element(handle)) {
            return Err(ErrorCode::BINDING_INVALID);
        }
    }
    for group in &groups {
        if !seen_units.contains(&UnitKey::LineGroup(group.lead)) {
            return Err(ErrorCode::BINDING_INVALID);
        }
    }

    // Re-derive the pin-to-network map from the plans; no core handle is
    // needed for it, only the element's network slots.
    let mut pin_nets = BTreeMap::new();
    for (handle, element) in model.elements() {
        let def = registry
            .element_def(element.def)
            .ok_or(ErrorCode::BINDING_INVALID)?;
        let plan = plans
            .get(element.def, def, element.dims.as_slice())
            .map_err(|_| ErrorCode::BINDING_INVALID)?
            .clone();
        let net_key = |net: u16| -> Result<NetKey, ErrorCode> {
            match plan.nets.get(net as usize) {
                Some(NetKind::Internal) => Ok(NetKey::ElementDefNet { element: handle, net }),
                Some(NetKind::WorldGround) => Ok(NetKey::WorldGround),
                Some(NetKind::Earth) => Ok(NetKey::Earth),
                None => Err(ErrorCode::BINDING_INVALID),
            }
        };
        for (index, pin) in element.ports.iter().enumerate() {
            let net = *plan
                .ports
                .get(index)
                .ok_or(ErrorCode::BINDING_INVALID)?;
            pin_nets.insert(*pin, net_key(net)?);
        }
        for tap in &element.taps {
            let Some(pin) = model.pin(*tap) else {
                return Err(ErrorCode::BINDING_INVALID);
            };
            let crate::model::PortRef::TapNet(net) = pin.at else {
                return Err(ErrorCode::BINDING_INVALID);
            };
            pin_nets.insert(*tap, net_key(net)?);
        }
    }

    Ok(Assembly {
        plans,
        pin_nets,
        nodes,
        groups,
        binding,
    })
}

/// Whether two recognitions of the same group key describe the same unit: the
/// same members (phase order), the same assembly mode and the same terminal
/// pins. The length and the conductor rows may change without a structural
/// rebuild (that is a numeric update).
fn same_structure(old: &LineGroup, new: &LineGroup) -> bool {
    old.members == new.members && old.mode == new.mode && old.ends == new.ends
}

/// Whether any member end of a group attaches to a dirty element, in which case
/// the group's terminals point at nodes that are about to be replaced.
fn group_touches_element(
    model: &WorldModel,
    group: &LineGroup,
    dirty: &std::collections::BTreeSet<Id<Element>>,
) -> bool {
    if dirty.is_empty() {
        return false;
    }
    group.anchors.iter().any(|element| dirty.contains(element))
        || group.ends.iter().any(|(a, b)| {
            [*a, *b].iter().any(|pin| {
                model
                    .pin(*pin)
                    .map(|pin| dirty.contains(&pin.owner))
                    .unwrap_or(true)
            })
        })
}

/// Rebuilds the elements and line groups touched by one command batch.
///
/// Only the dirty elements are removed and re-added; line groups are kept
/// unless their identity changed or one of their ends hangs on a rebuilt
/// element. Groups that only changed length or conductor data are updated with
/// `modify_element`, so their core state is preserved. The caller runs
/// `finish_edits` once at the end of the batch.
pub fn rebuild_dirty(
    model: &WorldModel,
    registry: &Registry,
    core: &mut World,
    assembly: &mut Assembly,
    dirty_elements: &[Id<Element>],
) -> Result<(), AssembleError> {
    let dirty: std::collections::BTreeSet<Id<Element>> = dirty_elements.iter().copied().collect();
    let new_groups = line_groups::identify(model, registry);
    let old_groups = std::mem::take(&mut assembly.groups);

    let mut stale: std::collections::BTreeSet<Id<Line>> = std::collections::BTreeSet::new();
    for old in &old_groups {
        let keep = match new_groups.iter().find(|new| new.lead == old.lead) {
            Some(new) => same_structure(old, new) && !group_touches_element(model, new, &dirty),
            None => false,
        };
        if !keep {
            stale.insert(old.lead);
        }
    }
    for lead in stale.iter().rev() {
        remove_group_unit(core, assembly, *lead);
    }

    for element in &dirty {
        remove_element_unit(model, core, assembly, *element);
    }
    for element in &dirty {
        if model.element(*element).is_some() {
            add_element_unit(model, registry, core, assembly, *element)?;
        }
    }

    for group in &new_groups {
        if assembly
            .binding
            .unit(UnitKey::LineGroup(group.lead))
            .is_some()
        {
            if let Some(old) = old_groups.iter().find(|old| old.lead == group.lead) {
                if old.length_km.to_bits() != group.length_km.to_bits()
                    || old.conductors != group.conductors
                {
                    update_group_values(model, group, core, assembly)?;
                }
            }
        } else {
            let parts = add_group(model, core, assembly, group)?;
            assembly.binding.units.push(UnitBinding {
                unit: UnitKey::LineGroup(group.lead),
                nodes: Vec::new(),
                parts,
            });
        }
    }
    assembly.groups = new_groups;
    assembly.binding.units.sort_by_key(|unit| unit.unit);
    Ok(())
}

fn remove_group_unit(core: &mut World, assembly: &mut Assembly, lead: Id<Line>) {
    if let Some(index) = assembly
        .binding
        .units
        .iter()
        .position(|unit| unit.unit == UnitKey::LineGroup(lead))
    {
        let unit = assembly.binding.units.remove(index);
        for (_, part) in unit.parts.iter().rev() {
            let _ = core.remove_element(*part);
        }
    }
}

fn remove_element_unit(
    model: &WorldModel,
    core: &mut World,
    assembly: &mut Assembly,
    element: Id<Element>,
) {
    if let Some(element_ref) = model.element(element) {
        for pin in element_ref.ports.iter().chain(element_ref.taps.iter()) {
            assembly.pin_nets.remove(pin);
        }
    }
    if let Some(index) = assembly
        .binding
        .units
        .iter()
        .position(|unit| unit.unit == UnitKey::Element(element))
    {
        let binding = assembly.binding.units.remove(index);
        for (_, part) in binding.parts.iter().rev() {
            let _ = core.remove_element(*part);
        }
        for (key, node) in binding.nodes.iter().rev() {
            assembly.nodes.remove(key);
            let _ = core.remove_node(*node);
        }
    }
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
                let key = NodeKey::ElementDefNet {
                    element: handle,
                    net: slot as u16,
                };
                assembly.nodes.insert(key, node);
                owned.push((key, node));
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
            let ports = prim.ports.len() / 2;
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
    match key {
        // A pin on a grounding/earth net is a line end on the global node.
        NetKey::Earth => Ok(NodeId::new(assembly.binding.earth)),
        NetKey::WorldGround => Ok(NodeId::new(assembly.binding.ground)),
        NetKey::ElementDefNet { element, net } => {
            let owner = model
                .pin(pin)
                .map(|pin| pin.owner)
                .ok_or(AssembleError::Code(ErrorCode::UNKNOWN_OBJECT))?;
            if owner != *element {
                return Err(AssembleError::Code(ErrorCode::UNKNOWN_OBJECT));
            }
            assembly
                .nodes
                .get(&NodeKey::ElementDefNet {
                    element: *element,
                    net: *net,
                })
                .copied()
                .ok_or(AssembleError::Code(ErrorCode::UNKNOWN_OBJECT))
        }
    }
}

/// Rewrites the numeric data of one element (state writes and parameter
/// changes) without touching the topology. The plan's primitive numbering is
/// stable, so the owned parts are updated in place.
pub fn update_element(
    model: &WorldModel,
    registry: &Registry,
    core: &mut World,
    assembly: &mut Assembly,
    element: Id<Element>,
) -> Result<(), AssembleError> {
    let value = model
        .element(element)
        .ok_or(AssembleError::Code(ErrorCode::UNKNOWN_OBJECT))?;
    let def = registry
        .element_def(value.def)
        .ok_or(AssembleError::Code(ErrorCode::UNKNOWN_ELEMENT_DEF))?;
    let plan = assembly
        .plans
        .get(value.def, def, value.dims.as_slice())
        .map_err(AssembleError::Code)?
        .clone();
    let parts: Vec<(u16, ElementId)> = match assembly.binding.unit(UnitKey::Element(element)) {
        Some(unit) => unit
            .parts
            .iter()
            .filter_map(|(key, handle)| match key {
                PartKey::Prim { prim, .. } => Some((*prim, *handle)),
                PartKey::LineGroupPart { .. } => None,
            })
            .collect(),
        None => Vec::new(),
    };
    let mut env = EvalEnv::plan(
        &value.params,
        &value.states,
        &value.dims,
        1.0,
        &registry.tables,
        &registry.rules.thresholds,
    );
    let mut stack = Vec::new();
    for (prim_index, handle) in parts {
        let prim = plan
            .prims
            .iter()
            .find(|prim| prim.prim == prim_index)
            .ok_or(AssembleError::Code(ErrorCode::FIELD_NOT_SUPPORTED))?;
        let data = build_prim_data(def, prim, &mut env, &mut stack)?;
        core.modify_element(handle, data)
            .map_err(AssembleError::Core)?;
    }
    Ok(())
}

fn update_group_values(
    model: &WorldModel,
    group: &LineGroup,
    core: &mut World,
    assembly: &Assembly,
) -> Result<(), AssembleError> {
    let unit = match assembly.binding.unit(UnitKey::LineGroup(group.lead)) {
        Some(unit) => unit,
        None => return Ok(()),
    };
    let n = group.members.len();
    for (key, handle) in &unit.parts {
        let name = match *key {
            PartKey::LineGroupPart { part, .. } => part,
            PartKey::Prim { .. } => continue,
        };
        let data = match (group.mode, name) {
            (LineMode::Resistive, LinePart::Resistor(phase)) => {
                let row = match group.conductors.get(phase as usize) {
                    Some(row) => row,
                    None => return Err(AssembleError::Code(ErrorCode::FIELD_NOT_SUPPORTED)),
                };
                let member = match group.members.get(phase as usize) {
                    Some(member) => *member,
                    None => return Err(AssembleError::Code(ErrorCode::FIELD_NOT_SUPPORTED)),
                };
                let length = model
                    .line(member)
                    .map(|line| line.length_km)
                    .ok_or(AssembleError::Code(ErrorCode::UNKNOWN_OBJECT))?;
                ElementData::resistor((row.r0 * length).max(1.0e-6))
            }
            (LineMode::Mutual, LinePart::Series) => {
                let (r, l, _) = mutual_matrices(group);
                ElementData::mutual_network(r, 1.0, l)
            }
            (LineMode::Mutual, LinePart::CapFrom) => {
                let (_, _, c) = mutual_matrices(group);
                ElementData::capacitor_network(c)
            }
            (LineMode::Mutual, LinePart::CapTo) => {
                let (_, _, c) = mutual_matrices(group);
                ElementData::capacitor_network(c)
            }
            _ => return Err(AssembleError::Code(ErrorCode::FIELD_NOT_SUPPORTED)),
        };
        let _ = n;
        core.modify_element(*handle, data)
            .map_err(AssembleError::Core)?;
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
            for (phase, node) in a_nodes.iter().take(n).enumerate() {
                core.connect(from, phase as u32, *node)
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
            for (phase, node) in b_nodes.iter().take(n).enumerate() {
                core.connect(to, phase as u32, *node)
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
