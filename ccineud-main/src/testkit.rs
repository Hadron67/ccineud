//! Test-only hooks: derived assembly/binding reports and the debug summary.
//!
//! Everything in this module is gated behind the `testkit` feature. The product
//! path never calls it; integration tests use it to compare the incremental
//! assembly against a full reassembly and to inspect the ownership table
//! without exposing mutable worlds.
//!
//! Reports are owned snapshots keyed by `ObjId` and local part numbers, never
//! by core handles, so a report can be compared across two different core
//! worlds (the current incremental one and a freshly assembled one).

use std::collections::{BTreeMap, BTreeSet};

use ccineud_common::proto::{DocId, DocState, ObjId};
use ccineud_core::ids::NodeId;
use ccineud_util::Id;

use crate::assemble::{assemble_all, Assembly, BindingDraft, LinePart, NodeKey, PartKey, UnitKey};
use crate::error::ErrorCode;
use crate::game::SolverState;
use crate::model::line_groups::{self, LineMode};
use crate::model::{Element, Line, WorldModel};
use crate::registry::validate as validate_registry;
use crate::runtime::{AppMode, Game};
use crate::session::GameSession;
use crate::workspace::DocBody;

/// One-shot commit injections used by fault-injection tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TestOverrides {
    /// Skip `finish_edits` (the core world keeps pending edits).
    pub skip_commit: bool,
    /// Skip `finish_edits` and report `CoreInvalid`.
    pub reject_commit: bool,
}

/// A unit reference.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum UnitRef {
    /// An element unit.
    Element(ObjId),
    /// A line-group unit (keyed by its lead line).
    LineGroup(ObjId),
}

/// A network key reference.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum NodeRef {
    /// The global earth node.
    Earth,
    /// The global grounding node.
    WorldGround,
    /// An element internal network.
    Element {
        /// Element.
        element: ObjId,
        /// Network slot.
        net: u16,
    },
}

/// A line group's local part.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LinePartRef {
    /// Series mutual network.
    Series,
    /// `a`-end capacitor network.
    CapFrom,
    /// `b`-end capacitor network.
    CapTo,
    /// Member `k`'s resistor.
    Resistor(u16),
}

/// A part key reference.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PartRef {
    /// An element primitive.
    Prim {
        /// Element.
        element: ObjId,
        /// Primitive index.
        prim: u16,
        /// Sub-index.
        sub: u16,
    },
    /// A line-group part.
    Line {
        /// Group key (lead line).
        group: ObjId,
        /// Local part.
        part: LinePartRef,
    },
}

/// One unit with its owned nodes and parts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnitEntry {
    /// Unit.
    pub unit: UnitRef,
    /// Owned nodes in binding order.
    pub nodes: Vec<(NodeRef, u32)>,
    /// Owned parts in binding order.
    pub parts: Vec<(PartRef, u32)>,
}

/// One recognised line group.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupEntry {
    /// Group key (lead line).
    pub lead: ObjId,
    /// Members in ascending `Id<Line>` order.
    pub members: Vec<ObjId>,
    /// Group length in kilometers.
    pub length_km: f64,
    /// Assembly mode.
    pub mode: LineMode,
}

/// The assembly as seen by tests: keys, ownership and derived groups.
#[derive(Clone, Debug, PartialEq)]
pub struct AssemblySummary {
    /// Earth node slot.
    pub earth: u32,
    /// Grounding node slot.
    pub ground: u32,
    /// Units in assembly order.
    pub units: Vec<UnitEntry>,
    /// Pin to network key.
    pub pin_nets: Vec<(ObjId, NodeRef)>,
    /// Recognised groups.
    pub groups: Vec<GroupEntry>,
}

/// One problem found while validating the binding table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingProblem {
    /// Stable problem label.
    pub check: &'static str,
    /// Human-readable detail.
    pub detail: String,
}

/// The ownership-table report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingReport {
    /// Whether every check passed.
    pub valid: bool,
    /// Failed checks.
    pub problems: Vec<BindingProblem>,
    /// `Binding.world_version == WorldModel.version`.
    pub world_version_ok: bool,
    /// Number of units.
    pub units: usize,
    /// Number of owned nodes.
    pub nodes: usize,
    /// Number of owned parts.
    pub parts: usize,
    /// Whether the earth node is the preferred reference.
    pub earth_preferred: bool,
}

impl BindingReport {
    fn new() -> BindingReport {
        BindingReport {
            valid: true,
            problems: Vec::new(),
            world_version_ok: false,
            units: 0,
            nodes: 0,
            parts: 0,
            earth_preferred: false,
        }
    }

    fn problem(&mut self, check: &'static str, detail: impl Into<String>) {
        self.valid = false;
        if self.problems.len() < 64 {
            self.problems.push(BindingProblem {
                check,
                detail: detail.into(),
            });
        }
    }
}

/// The result of comparing the incremental assembly with a full reassembly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssemblyEquivalence {
    /// Whether the two assemblies are structurally identical.
    pub equal: bool,
    /// Human-readable differences (bounded).
    pub differences: Vec<String>,
}

impl AssemblyEquivalence {
    fn new() -> AssemblyEquivalence {
        AssemblyEquivalence {
            equal: true,
            differences: Vec::new(),
        }
    }

    fn difference(&mut self, detail: impl Into<String>) {
        self.equal = false;
        if self.differences.len() < 32 {
            self.differences.push(detail.into());
        }
    }
}

/// One document's counts in the debug summary.
#[derive(Clone, Debug, PartialEq)]
pub struct DocDebugSummary {
    /// Document.
    pub doc: DocId,
    /// Current document state.
    pub state: DocState,
    /// Model version.
    pub model_version: u64,
    /// Next object id of the document.
    pub next_obj: u64,
    /// Occupied `(elements, lines, props, pins, bundles)`.
    pub counts: (u32, u32, u32, u32, u32),
    /// Core structural version.
    pub topo_epoch: u32,
    /// Whether core edits are pending.
    pub edits_pending: bool,
    /// Solver state.
    pub solver: SolverState,
    /// Simulation time.
    pub sim_time: f64,
    /// Speed.
    pub speed: u16,
    /// Achieved speed.
    pub achieved_speed: f32,
    /// Binding version.
    pub binding_version: u64,
    /// Compiled plan cache entries.
    pub plans: usize,
    /// Undo depth.
    pub undo_depth: usize,
    /// Approximate undo memory in bytes.
    pub undo_bytes: usize,
}

/// The global debug summary.
#[derive(Clone, Debug, PartialEq)]
pub struct DebugSummary {
    /// Global mode label (`Boot`, `Workspace` or `Fatal`).
    pub mode: &'static str,
    /// Content hash, if a registry is loaded.
    pub content: Option<u64>,
    /// Registry schema.
    pub schema: u16,
    /// Process-wide object id high-water mark.
    pub next_obj: u64,
    /// Active document.
    pub active: Option<DocId>,
    /// Documents in `DocId` order.
    pub docs: Vec<DocDebugSummary>,
}

fn unit_ref(model: &WorldModel, unit: UnitKey) -> Option<UnitRef> {
    match unit {
        UnitKey::Element(handle) => model.element_id(handle).map(UnitRef::Element),
        UnitKey::LineGroup(lead) => model.line_id(lead).map(UnitRef::LineGroup),
    }
}

fn node_ref(model: &WorldModel, key: NodeKey) -> Option<NodeRef> {
    let NodeKey::ElementDefNet { element, net } = key;
    model.element_id(element).map(|element| NodeRef::Element { element, net })
}

fn line_part_ref(part: LinePart) -> LinePartRef {
    match part {
        LinePart::Series => LinePartRef::Series,
        LinePart::CapFrom => LinePartRef::CapFrom,
        LinePart::CapTo => LinePartRef::CapTo,
        LinePart::Resistor(k) => LinePartRef::Resistor(k),
    }
}

fn part_ref(model: &WorldModel, key: PartKey) -> Option<PartRef> {
    match key {
        PartKey::Prim { element, prim, sub } => {
            model.element_id(element).map(|element| PartRef::Prim {
                element,
                prim,
                sub,
            })
        }
        PartKey::LineGroupPart { group, part } => {
            model.line_id(group).map(|group| PartRef::Line {
                group,
                part: line_part_ref(part),
            })
        }
    }
}

impl GameSession {
    /// Raw model borrow (test only).
    pub fn model(&self) -> &WorldModel {
        &self.world.model
    }

    /// Raw core borrow (test only).
    pub fn core(&self) -> &ccineud_core::world::World {
        &self.world.sim.core
    }

    /// The assembly summary of this session.
    pub fn assembly_summary(&self) -> AssemblySummary {
        let model = &self.world.model;
        let assembly = &self.world.sim.assembly;
        let units = assembly
            .binding
            .units
            .iter()
            .filter_map(|unit| {
                let unit_ref = unit_ref(model, unit.unit)?;
                let nodes = unit
                    .nodes
                    .iter()
                    .filter_map(|(key, node)| {
                        node_ref(model, *key).map(|key| (key, node.index()))
                    })
                    .collect();
                let parts = unit
                    .parts
                    .iter()
                    .filter_map(|(key, part)| {
                        part_ref(model, *key).map(|key| (key, part.index()))
                    })
                    .collect();
                Some(UnitEntry {
                    unit: unit_ref,
                    nodes,
                    parts,
                })
            })
            .collect();
        let pin_nets = assembly
            .pin_nets
            .iter()
            .filter_map(|(pin, key)| {
                let pin = model.pin_id(*pin)?;
                let node = match key {
                    crate::assemble::NetKey::Earth => NodeRef::Earth,
                    crate::assemble::NetKey::WorldGround => NodeRef::WorldGround,
                    crate::assemble::NetKey::ElementDefNet { element, net } => {
                        NodeRef::Element {
                            element: model.element_id(*element)?,
                            net: *net,
                        }
                    }
                };
                Some((pin, node))
            })
            .collect();
        let groups = assembly
            .groups
            .iter()
            .map(|group| GroupEntry {
                lead: model.line_id(group.lead).unwrap_or(ObjId(u64::MAX)),
                members: group
                    .members
                    .iter()
                    .filter_map(|line| model.line_id(*line))
                    .collect(),
                length_km: group.length_km,
                mode: group.mode,
            })
            .collect();
        AssemblySummary {
            earth: assembly.binding.earth,
            ground: assembly.binding.ground,
            units,
            pin_nets,
            groups,
        }
    }

    /// Validates the ownership table against the model, the plans and the core
    /// netlist.
    pub fn binding_report(&self) -> BindingReport {
        let model = &self.world.model;
        let core = &self.world.sim.core;
        let netlist = core.netlist();
        let assembly = &self.world.sim.assembly;
        let binding = &assembly.binding;
        let mut report = BindingReport::new();
        report.units = binding.units.len();
        report.nodes = binding.units.iter().map(|unit| unit.nodes.len()).sum();
        report.parts = binding.units.iter().map(|unit| unit.parts.len()).sum();

        // Global nodes.
        let earth_valid = netlist.nodes.contains(binding.earth);
        let ground_valid = netlist.nodes.contains(binding.ground);
        if !earth_valid {
            report.problem("asm.earth", "the earth node is not an occupied node");
        }
        if !ground_valid {
            report.problem("asm.ground", "the grounding node is not an occupied node");
        }
        if binding.earth == binding.ground {
            report.problem("asm.global", "earth and grounding share a node");
        }
        report.earth_preferred =
            netlist.is_preferred_reference(NodeId::new(binding.earth));
        if !report.earth_preferred {
            report.problem("asm.reference", "the earth node is not the preferred reference");
        }

        // Version.
        report.world_version_ok = binding.world_version == model.version;
        if !report.world_version_ok {
            report.problem(
                "bind.version",
                format!(
                    "binding {} vs model {}",
                    binding.world_version, model.version
                ),
            );
        }

        // Unit keys: unique, live, complete.
        let mut seen_units: BTreeSet<UnitKey> = BTreeSet::new();
        let mut element_units: BTreeSet<Id<Element>> = BTreeSet::new();
        let mut group_units: BTreeSet<Id<Line>> = BTreeSet::new();
        for unit in &binding.units {
            if !seen_units.insert(unit.unit) {
                report.problem("bind.unit", format!("duplicate unit {:?}", unit.unit));
            }
            match unit.unit {
                UnitKey::Element(handle) => {
                    if model.element(handle).is_none() {
                        report.problem("bind.unit", "a unit names a deleted element");
                    }
                    if !element_units.insert(handle) {
                        report.problem("bind.unit", "duplicate element unit");
                    }
                }
                UnitKey::LineGroup(lead) => {
                    if model.line(lead).is_none() {
                        report.problem("bind.unit", "a group unit names a deleted line");
                    }
                    if !group_units.insert(lead) {
                        report.problem("bind.unit", "duplicate line-group unit");
                    }
                }
            }
        }
        for (handle, _) in model.elements() {
            if !element_units.contains(&handle) {
                report.problem("bind.unit", "an element has no unit");
            }
        }
        let identified = line_groups::identify(model, &self.registry);
        for group in &identified {
            if !group_units.contains(&group.lead) {
                report.problem(
                    "bind.group",
                    format!("group {} has no unit", group.lead.index()),
                );
            }
        }
        for lead in &group_units {
            if !identified.iter().any(|group| group.lead == *lead) {
                report.problem(
                    "bind.group",
                    format!("stale group unit {}", lead.index()),
                );
            }
        }

        // Plans per element.
        let mut plans = assembly.plans.clone();
        let mut expected_element_nodes: BTreeMap<Id<Element>, BTreeSet<u16>> = BTreeMap::new();
        let mut expected_element_parts: BTreeMap<Id<Element>, BTreeSet<u16>> = BTreeMap::new();
        let mut element_plans: BTreeMap<Id<Element>, crate::plan::BuildPlan> = BTreeMap::new();
        for (handle, element) in model.elements() {
            let def = match self.registry.element_def(element.def) {
                Some(def) => def,
                None => {
                    report.problem("bind.plan", "an element names an unknown definition");
                    continue;
                }
            };
            match plans.get(element.def, def, element.dims.as_slice()) {
                Ok(plan) => {
                    let mut nets = BTreeSet::new();
                    for (slot, kind) in plan.nets.iter().enumerate() {
                        if *kind == crate::plan::NetKind::Internal {
                            nets.insert(slot as u16);
                        }
                    }
                    if !nets.is_empty() {
                        expected_element_nodes.insert(handle, nets);
                    }
                    let prims: BTreeSet<u16> = plan.prims.iter().map(|prim| prim.prim).collect();
                    if !prims.is_empty() {
                        expected_element_parts.insert(handle, prims);
                    }
                    element_plans.insert(handle, plan.clone());
                }
                Err(code) => report.problem(
                    "bind.plan",
                    format!("element {} does not compile: {:?}", handle.index(), code),
                ),
            }
        }

        // Nodes: unique, valid, owned by the right unit, matching the plans.
        let mut seen_nodes: BTreeSet<NodeKey> = BTreeSet::new();
        let mut nodes_by_element: BTreeMap<Id<Element>, BTreeSet<u16>> = BTreeMap::new();
        for unit in &binding.units {
            match unit.unit {
                UnitKey::LineGroup(_) if !unit.nodes.is_empty() => {
                    report.problem("bind.ownership", "a line group owns a node");
                }
                UnitKey::Element(handle) => {
                    for (key, node) in &unit.nodes {
                        if !seen_nodes.insert(*key) {
                            report.problem("bind.node", "duplicate node key");
                        }
                        let NodeKey::ElementDefNet {
                            element: owner,
                            net,
                        } = *key;
                        if owner != handle {
                            report.problem("bind.ownership", "a node is owned by another unit");
                        }
                        nodes_by_element.entry(handle).or_default().insert(net);
                        if !netlist.nodes.contains(node.index) {
                            report.problem(
                                "asm.node",
                                format!("node {} is not occupied", node.index()),
                            );
                        }
                        if node.index() == binding.earth || node.index() == binding.ground {
                            report.problem("asm.node", "an internal network maps to a global node");
                        }
                    }
                }
                UnitKey::LineGroup(_) => {}
            }
        }
        for (handle, expected) in &expected_element_nodes {
            let actual = nodes_by_element.get(handle).cloned().unwrap_or_default();
            if actual != *expected {
                report.problem(
                    "asm.node",
                    format!(
                        "element {} networks {:?} vs expected {:?}",
                        handle.index(),
                        actual,
                        expected
                    ),
                );
            }
        }
        for handle in nodes_by_element.keys() {
            if !expected_element_nodes.contains_key(handle) {
                report.problem(
                    "asm.node",
                    format!("element {} owns unexpected networks", handle.index()),
                );
            }
        }
        if let Some((handle, _)) = nodes_by_element
            .iter()
            .find(|(handle, _)| model.element(**handle).is_none())
        {
            report.problem(
                "asm.node",
                format!("element {} is deleted but owns nodes", handle.index()),
            );
        }

        // Parts: unique, valid, owned by the right unit, matching the plans and
        // the identified groups.
        let mut seen_parts: BTreeSet<PartKey> = BTreeSet::new();
        let mut parts_by_element: BTreeMap<Id<Element>, BTreeSet<u16>> = BTreeMap::new();
        let mut group_part_sets: BTreeMap<Id<Line>, BTreeSet<LinePartRef>> = BTreeMap::new();
        for unit in &binding.units {
            for (key, part) in &unit.parts {
                if !seen_parts.insert(*key) {
                    report.problem("bind.part", "duplicate part key");
                }
                match (*key, unit.unit) {
                    (PartKey::Prim { element, prim, .. }, UnitKey::Element(owner)) => {
                        if element != owner {
                            report.problem("bind.ownership", "a primitive is owned by another unit");
                        }
                        parts_by_element.entry(element).or_default().insert(prim);
                    }
                    (PartKey::LineGroupPart { group, .. }, UnitKey::LineGroup(owner)) => {
                        if group != owner {
                            report.problem("bind.ownership", "a group part is owned by another unit");
                        }
                    }
                    _ => report.problem("bind.ownership", "part and unit kinds disagree"),
                }
                if !netlist.elements.contains(part.index) {
                    report.problem(
                        "asm.part",
                        format!("part {} is not occupied", part.index()),
                    );
                }
            }
            if let UnitKey::LineGroup(lead) = unit.unit {
                let mut parts = BTreeSet::new();
                for (key, _) in &unit.parts {
                    if let PartKey::LineGroupPart { part, .. } = key {
                        parts.insert(line_part_ref(*part));
                    }
                }
                group_part_sets.insert(lead, parts);
            }
        }
        for (handle, expected) in &expected_element_parts {
            let actual = parts_by_element.get(handle).cloned().unwrap_or_default();
            if actual != *expected {
                report.problem(
                    "asm.part",
                    format!(
                        "element {} primitives {:?} vs expected {:?}",
                        handle.index(),
                        actual,
                        expected
                    ),
                );
            }
        }
        for group in &identified {
            let actual = group_part_sets.get(&group.lead).cloned().unwrap_or_default();
            let mut expected = BTreeSet::new();
            match group.mode {
                LineMode::Mutual => {
                    expected.insert(LinePartRef::Series);
                    expected.insert(LinePartRef::CapFrom);
                    expected.insert(LinePartRef::CapTo);
                }
                LineMode::Resistive => {
                    for k in 0..group.members.len() {
                        expected.insert(LinePartRef::Resistor(k as u16));
                    }
                }
            }
            if actual != expected {
                report.problem(
                    "asm.part",
                    format!("group {} parts differ from its mode", group.lead.index()),
                );
            }
        }

        // Terminals: every part terminal points at an existing node, and every
        // group terminal matches the model's end pins.
        for unit in &binding.units {
            for (key, part) in &unit.parts {
                let terminals = match netlist.terminal_count(*part) {
                    Some(count) => count,
                    None => {
                        report.problem("asm.part", "a part has no terminal table");
                        continue;
                    }
                };
                for terminal in 0..terminals {
                    if netlist.terminal_node(*part, terminal).is_none() {
                        report.problem(
                            "asm.terminal",
                            format!("part {:?} terminal {} is not connected", key, terminal),
                        );
                    }
                }
                // Element primitives: each terminal follows the plan's net slot.
                if let (PartKey::Prim { element, prim, .. }, UnitKey::Element(_)) = (*key, unit.unit)
                {
                    if let Some(plan) = element_plans.get(&element) {
                        if let Some(prim_plan) = plan.prims.iter().find(|plan| plan.prim == prim) {
                            for (terminal, slot) in prim_plan.ports.iter().enumerate() {
                                let expected = match plan.nets.get(*slot as usize) {
                                    Some(crate::plan::NetKind::Internal) => unit
                                        .nodes
                                        .iter()
                                        .find(|(node_key, _)| {
                                            matches!(node_key, NodeKey::ElementDefNet { element: owner, net } if *owner == element && *net == *slot)
                                        })
                                        .map(|(_, node)| *node),
                                    Some(crate::plan::NetKind::WorldGround) => {
                                        Some(NodeId::new(binding.ground))
                                    }
                                    Some(crate::plan::NetKind::Earth) => {
                                        Some(NodeId::new(binding.earth))
                                    }
                                    None => None,
                                };
                                let actual = netlist.terminal_node(*part, terminal as u32);
                                if actual != expected {
                                    report.problem(
                                        "asm.terminal",
                                        format!(
                                            "part {:?} terminal {} does not follow its net slot",
                                            key, terminal
                                        ),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }

        // Group terminal table: recompute the end nodes from the model.
        for group in &identified {
            let unit = binding.units.iter().find(|unit| {
                matches!(unit.unit, UnitKey::LineGroup(lead) if lead == group.lead)
            });
            let unit = match unit {
                Some(unit) => unit,
                None => continue,
            };
            let ends: Vec<(NodeId, NodeId)> = group
                .ends
                .iter()
                .map(|(a, b)| (end_node(assembly, model, *a), end_node(assembly, model, *b)))
                .collect();
            for (key, part) in &unit.parts {
                let PartKey::LineGroupPart { part: local_part, .. } = *key else {
                    continue;
                };
                let expected: Vec<Option<NodeId>> = match (group.mode, local_part) {
                    (LineMode::Mutual, LinePart::Series) => group
                        .members
                        .iter()
                        .enumerate()
                        .flat_map(|(k, _)| match ends.get(k) {
                            Some((a, b)) => [Some(*a), Some(*b)],
                            None => [None, None],
                        })
                        .collect(),
                    (LineMode::Mutual, LinePart::CapFrom) => {
                        let mut values: Vec<Option<NodeId>> =
                            ends.iter().map(|(a, _)| Some(*a)).collect();
                        values.push(Some(NodeId::new(binding.earth)));
                        values
                    }
                    (LineMode::Mutual, LinePart::CapTo) => {
                        let mut values: Vec<Option<NodeId>> =
                            ends.iter().map(|(_, b)| Some(*b)).collect();
                        values.push(Some(NodeId::new(binding.earth)));
                        values
                    }
                    (LineMode::Resistive, LinePart::Resistor(k)) => match ends.get(k as usize) {
                        Some((a, b)) => vec![Some(*a), Some(*b)],
                        None => Vec::new(),
                    },
                    _ => Vec::new(),
                };
                for (terminal, expected) in expected.iter().enumerate() {
                    let actual = netlist.terminal_node(*part, terminal as u32);
                    if actual != *expected {
                        report.problem(
                            "asm.terminal",
                            format!(
                                "part {:?} terminal {} does not match the model",
                                key, terminal
                            ),
                        );
                    }
                }
            }
        }
        report.valid = report.problems.is_empty();
        report
    }

    /// Reassembles the whole model in a fresh core world and compares it with
    /// the incremental assembly. Neither world is modified.
    pub fn rebuild_and_compare(&self) -> AssemblyEquivalence {
        let model = &self.world.model;
        let mut fresh_core = ccineud_core::world::World::new(self.world.sim.core.config().clone());
        let fresh = match assemble_all(model, &self.registry, &mut fresh_core) {
            Ok(assembly) => assembly,
            Err(error) => {
                let mut result = AssemblyEquivalence::new();
                result.difference(format!("full reassembly failed: {error:?}"));
                return result;
            }
        };
        let current = canonical(
            model,
            &self.world.sim.core,
            &self.world.sim.assembly.binding,
            &self.world.sim.assembly,
        );
        let expected = canonical(model, &fresh_core, &fresh.binding, &fresh);
        let mut result = AssemblyEquivalence::new();
        match (current, expected) {
            (Some(current), Some(expected)) => {
                if current.earth_preferred != expected.earth_preferred {
                    result.difference("the preferred reference differs");
                }
                if current.nodes != expected.nodes {
                    result.difference("the node keys differ");
                }
                for (key, part) in &expected.parts {
                    match current.parts.get(key) {
                        None => result.difference(format!("missing part {key:?}")),
                        Some(actual) => {
                            if actual != part {
                                result.difference(format!(
                                    "part {key:?} differs: {actual:?} vs {part:?}"
                                ));
                            }
                        }
                    }
                }
                for key in current.parts.keys() {
                    if !expected.parts.contains_key(key) {
                        result.difference(format!("unexpected part {key:?}"));
                    }
                }
                if current.groups != expected.groups {
                    result.difference("the recognised groups differ");
                }
            }
            (None, _) | (_, None) => result.difference("an assembly could not be read back"),
        }
        result
    }
}

/// The node of a line end pin through the assembly's pin map.
fn end_node(assembly: &Assembly, _model: &WorldModel, pin: Id<crate::model::Pin>) -> NodeId {
    let key = match assembly.pin_nets.get(&pin) {
        Some(key) => *key,
        None => return NodeId::new(u32::MAX),
    };
    match key {
        crate::assemble::NetKey::Earth => NodeId::new(assembly.binding.earth),
        crate::assemble::NetKey::WorldGround => NodeId::new(assembly.binding.ground),
        crate::assemble::NetKey::ElementDefNet { element, net } => assembly
            .nodes
            .get(&NodeKey::ElementDefNet { element, net })
            .copied()
            .unwrap_or_else(|| NodeId::new(u32::MAX)),
    }
}

/// A comparable canonical form of one assembly.
struct Canonical {
    nodes: BTreeMap<u32, NodeRef>,
    parts: BTreeMap<PartRef, CanonicalPart>,
    groups: Vec<(ObjId, Vec<ObjId>, u8, u64)>,
    earth_preferred: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CanonicalPart {
    owner: UnitRef,
    data: String,
    terminals: Vec<Option<NodeRef>>,
}

fn canonical(
    model: &WorldModel,
    core: &ccineud_core::world::World,
    binding: &BindingDraft,
    assembly: &Assembly,
) -> Option<Canonical> {
    let netlist = core.netlist();
    let mut nodes: BTreeMap<u32, NodeRef> = BTreeMap::new();
    nodes.insert(binding.earth, NodeRef::Earth);
    nodes.insert(binding.ground, NodeRef::WorldGround);
    let mut parts = BTreeMap::new();
    for unit in &binding.units {
        let unit_key = unit_ref(model, unit.unit)?;
        for (key, node) in &unit.nodes {
            let node_key = node_ref(model, *key)?;
            nodes.insert(node.index(), node_key);
        }
        for (key, part) in &unit.parts {
            let part_key = part_ref(model, *key)?;
            let data = format!("{:?}", netlist.elements.get(part.index)?.data);
            let terminals = netlist
                .elements
                .get(part.index)?
                .terminals
                .iter()
                .map(|slot| slot.and_then(|node| nodes.get(&node.index()).copied()))
                .collect();
            parts.insert(
                part_key,
                CanonicalPart {
                    owner: unit_key,
                    data,
                    terminals,
                },
            );
        }
    }
    let groups = assembly
        .groups
        .iter()
        .map(|group| {
            (
                model.line_id(group.lead).unwrap_or(ObjId(u64::MAX)),
                group
                    .members
                    .iter()
                    .filter_map(|line| model.line_id(*line))
                    .collect::<Vec<_>>(),
                match group.mode {
                    LineMode::Resistive => 0u8,
                    LineMode::Mutual => 1u8,
                },
                group.length_km.to_bits(),
            )
        })
        .collect();
    Some(Canonical {
        nodes,
        parts,
        groups,
        earth_preferred: netlist.is_preferred_reference(NodeId::new(binding.earth)),
    })
}

impl Game {
    /// The debug summary used by the oracle and the `POST` templates.
    pub fn debug_summary(&self) -> DebugSummary {
        let mode = match self.mode() {
            AppMode::Boot => "Boot",
            AppMode::Workspace => "Workspace",
            AppMode::Fatal { .. } => "Fatal",
        };
        let mut docs = Vec::new();
        for (doc, document) in self.workspace().iter() {
            let summary = match &document.body {
                DocBody::Loaded { session } => {
                    let world = &session.world;
                    let counts = world.model.counts();
                    let state = world.sim.core.state();
                    DocDebugSummary {
                        doc,
                        state: document.state,
                        model_version: world.model.version,
                        next_obj: world.model.next_obj,
                        counts,
                        topo_epoch: state.topo_epoch,
                        edits_pending: state.edits_pending,
                        solver: world.run.solver,
                        sim_time: world.run.sim_time,
                        speed: world.run.speed,
                        achieved_speed: world.run.achieved_speed,
                        binding_version: world.sim.assembly.binding.world_version,
                        plans: world.sim.assembly.plans.len(),
                        undo_depth: world.run.undo.depth(),
                        undo_bytes: world.run.undo.memory(),
                    }
                }
                DocBody::Loading { .. } => DocDebugSummary {
                    doc,
                    state: document.state,
                    model_version: 0,
                    next_obj: 0,
                    counts: (0, 0, 0, 0, 0),
                    topo_epoch: 0,
                    edits_pending: false,
                    solver: SolverState::Ok,
                    sim_time: 0.0,
                    speed: 0,
                    achieved_speed: 0.0,
                    binding_version: 0,
                    plans: 0,
                    undo_depth: 0,
                    undo_bytes: 0,
                },
            };
            docs.push(summary);
        }
        DebugSummary {
            mode,
            content: self.registry().map(|registry| registry.content),
            schema: self
                .registry()
                .map(|registry| registry.schema)
                .unwrap_or(crate::registry::SCHEMA),
            next_obj: self.next_obj(),
            active: self.workspace().active(),
            docs,
        }
    }

    /// Sets the process-wide object-id high-water mark. Only legal in `Boot` or
    /// with an empty workspace.
    pub fn set_next_obj(&mut self, base: u64) -> Result<(), ErrorCode> {
        if !self.workspace().is_empty() || !matches!(self.mode(), AppMode::Boot) {
            return Err(ErrorCode::INVALID_TRANSITION);
        }
        self.set_id_high_water(base);
        Ok(())
    }

    /// Sets the last accepted renderer request number (wrap-around tests).
    ///
    /// The real counter needs billions of requests to reach the wrap, so tests
    /// start from a chosen high-water mark instead.
    pub fn set_last_request(&mut self, req: u32) {
        self.set_request_high_water(req);
    }

    /// Re-validates the loaded registry (used by content-extension tests).
    pub fn registry_validation(&self) -> Vec<crate::error::ContentErrorItem> {
        match self.registry() {
            Some(registry) => validate_registry(registry),
            None => Vec::new(),
        }
    }
}

/// A patch of the runtime-tunable solver configuration.
///
/// Construction-time fields (`step_levels`, `omega_ref`, `init`) are not part
/// of the patch: the core world fixes them when it is built.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SolverConfigPatch {
    /// Newton absolute tolerance.
    pub atol: Option<f64>,
    /// Newton relative tolerance.
    pub rtol: Option<f64>,
    /// Newton iteration limit.
    pub max_iter: Option<u32>,
    /// Step attempts before a step is rejected.
    pub max_attempts: Option<u32>,
    /// Duration of the implicit-Euler window.
    pub implicit_euler_window: Option<f64>,
    /// Reference-frequency update interval.
    pub omega_update_interval: Option<f64>,
    /// Sensitivity storage mode.
    pub h_mode: Option<ccineud_core::config::HMode>,
    /// Event-table capacity (must not shrink below the current event count).
    pub event_capacity: Option<usize>,
}

impl GameSession {
    /// Applies a runtime-tunable solver configuration patch to this session.
    ///
    /// Only the fields present in the patch change; `None` keeps the value.
    /// Rejected configurations leave the session untouched.
    pub fn set_solver_config(&mut self, patch: SolverConfigPatch) -> Result<(), ErrorCode> {
        let mut config = self.world.sim.core.config().clone();
        if let Some(value) = patch.atol {
            config.atol = value;
        }
        if let Some(value) = patch.rtol {
            config.rtol = value;
        }
        if let Some(value) = patch.max_iter {
            config.max_iter = value;
        }
        if let Some(value) = patch.max_attempts {
            config.max_attempts = value;
        }
        if let Some(value) = patch.implicit_euler_window {
            config.implicit_euler_window = value;
        }
        if let Some(value) = patch.omega_update_interval {
            config.omega_update_interval = value;
        }
        if let Some(value) = patch.h_mode {
            config.h_mode = value;
        }
        if let Some(value) = patch.event_capacity {
            config.event_capacity = value;
        }
        self.world
            .sim
            .core
            .set_config(config)
            .map_err(|_| ErrorCode::CORE_INVALID)
    }

    /// Forces the next advance to fail by tightening the Newton limits until no
    /// step can converge.
    pub fn force_solver_failure(&mut self) {
        let mut config = self.world.sim.core.config().clone();
        config.atol = 0.0;
        config.rtol = 0.0;
        config.max_iter = 1;
        config.max_attempts = 1;
        let _ = self.world.sim.core.set_config(config);
    }
}
