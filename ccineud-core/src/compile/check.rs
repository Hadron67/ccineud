//! Structural checks.
//!
//! The checks run on the compiled intermediate state, so they can reuse the
//! declarations, the plans and the numbering instead of rebuilding temporary
//! structures. `World::check` runs exactly the same pipeline and throws the
//! product away.
//!
//! The check bodies are free functions taking `&mut Diagnostics` and the
//! intermediate slices, which keeps the borrows simple: diagnostics are a
//! separate field from the data being inspected.

use std::collections::BTreeMap;

use crate::diag::{Code, Diagnostic, Diagnostics};
use crate::ids::{ElementId, ElementTerminal, NodeId};
use crate::model::spec::{
    ElementSpec, MeasureTarget, Origin, VarRef, MAX_INTERFACE_UNKNOWNS, MAX_MEASURES, MAX_PARAMS,
    MAX_PLAN_ROWS, MAX_PLAN_TERMS, MAX_SNAPSHOT_COLUMNS, MAX_TERMINALS,
};
use crate::model::{Channel, ElementPlan};

use super::topology::{elements_by_cluster, Topology};
use super::{Builder, Cluster, ElementCompiled};

/// Declared role of a terminal inside its connection group.
#[derive(Copy, Clone, Debug)]
struct GroupRole {
    is_return: bool,
}

fn group_roles(spec: &ElementSpec) -> Vec<GroupRole> {
    let mut last: BTreeMap<u32, u32> = BTreeMap::new();
    for (terminal, declaration) in spec.terminals.iter().enumerate() {
        last.insert(declaration.connection_id, terminal as u32);
    }
    spec.terminals
        .iter()
        .enumerate()
        .map(|(terminal, declaration)| GroupRole {
            is_return: last.get(&declaration.connection_id).copied() == Some(terminal as u32),
        })
        .collect()
}

fn push_element_error(
    diagnostics: &mut Diagnostics,
    element: ElementId,
    code: Code,
    message: &str,
) {
    diagnostics.push(
        Diagnostic::error(code)
            .with_element(element)
            .with_message(message),
    );
}

impl Builder<'_> {
    /// Handle, two-way index, declaration and parameter checks.
    pub(crate) fn check_basic(&mut self) {
        let element_count = self.netlist.elements.capacity();
        for index in 0..element_count {
            let Some(element) = self.netlist.elements.get(index as u32) else {
                continue;
            };
            let id = ElementId::new(index as u32);
            let Some(spec) = self.specs[index].as_ref() else {
                continue;
            };
            check_declaration_shape(&mut self.diags, id, spec);

            if spec.terminals.len() != element.terminals.len() {
                push_element_error(
                    &mut self.diags,
                    id,
                    Code::IndexMismatch,
                    "element terminal table does not match its declaration",
                );
            }
            for code in element.data.param_codes() {
                self.diags.push(Diagnostic::error(code).with_element(id));
            }
            for terminal in 0..element.terminals.len() {
                let Some(node) = element.terminals[terminal] else {
                    continue;
                };
                let Some(value) = self.netlist.nodes.get(node.index) else {
                    self.diags.push(
                        Diagnostic::error(Code::NodeVacant)
                            .with_node(node)
                            .with_element(id),
                    );
                    continue;
                };
                if !value
                    .terminals
                    .contains(&ElementTerminal::new(id, terminal as u32))
                {
                    self.diags.push(
                        Diagnostic::error(Code::IndexMismatch)
                            .with_node(node)
                            .with_element(id)
                            .with_message("node does not list the terminal in its reverse index"),
                    );
                }
            }
            check_measure_declarations(&mut self.diags, id, spec);
        }

        // Reverse index: every `Node.terminals` entry must be consistent.
        let node_count = self.netlist.nodes.capacity();
        for index in 0..node_count {
            let Some(node) = self.netlist.nodes.get(index as u32) else {
                continue;
            };
            let node_id = NodeId::new(index as u32);
            for terminal in node.terminals.iter() {
                let Some(element) = self.netlist.elements.get(terminal.element_id.index) else {
                    self.diags.push(
                        Diagnostic::error(Code::ElementVacant)
                            .with_node(node_id)
                            .with_element(terminal.element_id),
                    );
                    continue;
                };
                match element.terminals.get(terminal.terminal_id as usize) {
                    Some(Some(linked)) if *linked == node_id => {}
                    _ => self.diags.push(
                        Diagnostic::error(Code::IndexMismatch)
                            .with_node(node_id)
                            .with_element(terminal.element_id)
                            .with_message("reverse index disagrees with the element terminal"),
                    ),
                }
            }
        }
    }

    /// Plan-level checks: row counts, term ranges, source columns, channel
    /// shape equality and extra-unknown coverage.
    pub(crate) fn check_plans(&mut self) {
        let element_count = self.netlist.elements.capacity();
        for index in 0..element_count {
            let id = ElementId::new(index as u32);
            let Some(spec) = self.specs[index].as_ref() else {
                continue;
            };
            let Some(plans) = self.raw_plans[index].as_ref() else {
                continue;
            };
            let terminal_count = self
                .netlist
                .elements
                .get(index as u32)
                .map(|element| element.terminals.len() as u32)
                .unwrap_or(0);
            let expected_rows =
                terminal_count.saturating_sub(spec.connection_groups()) + spec.extra_unknowns;
            let roles = group_roles(spec);
            for channel in Channel::iter() {
                let plan = &plans[channel.index()];
                if plan.rows != expected_rows {
                    push_element_error(
                        &mut self.diags,
                        id,
                        Code::PlanRowMismatch,
                        "plan rows do not match group currents + extra unknowns",
                    );
                }
                if plan.rows as usize > MAX_PLAN_ROWS
                    || plan.k_terms.len() + plan.c_terms.len() > MAX_PLAN_TERMS
                {
                    push_element_error(
                        &mut self.diags,
                        id,
                        Code::ElementOverflow,
                        "plan exceeds a capacity constant",
                    );
                }
                check_plan_terms(&mut self.diags, id, spec, plan, &roles);
                check_source_columns(&mut self.diags, id, plan, channel);
                check_extra_coverage(&mut self.diags, id, spec, plan);
            }
            if !plans_same_shape(&plans[Channel::Dc.index()], &plans[Channel::Ac.index()]) {
                push_element_error(
                    &mut self.diags,
                    id,
                    Code::ChannelPlanMismatch,
                    "the DC and AC plans are not structurally identical",
                );
            }
        }
    }

    /// Checks that need the densified topology and the numbering.
    pub(crate) fn check_topology(&mut self) {
        let topology = self.topology.clone().expect("topology built");
        let cluster_elements = elements_by_cluster(&self.elements, self.clusters.len());
        check_rows_span_islands(
            &mut self.diags,
            &topology,
            &self.specs,
            &self.raw_plans,
            &self.clusters,
            &cluster_elements,
        );
        check_measure_targets(
            &mut self.diags,
            &topology,
            &self.elements,
            &self.clusters,
            &self.measures_pending,
        );
        check_potential_connectivity(
            &mut self.diags,
            &topology,
            &self.raw_plans,
            &self.clusters,
            &cluster_elements,
        );
        check_voltage_loops(
            &mut self.diags,
            &topology,
            &self.raw_plans,
            &self.clusters,
            &cluster_elements,
        );
    }
}

fn check_declaration_shape(diagnostics: &mut Diagnostics, id: ElementId, spec: &ElementSpec) {
    let mut overflow = spec.overflow;
    overflow |= spec.terminals.len() > MAX_TERMINALS;
    overflow |= spec.extra_unknowns > crate::model::spec::MAX_EXTRA_UNKNOWNS;
    overflow |= spec.interface_slots() as usize > MAX_INTERFACE_UNKNOWNS;
    overflow |= spec.measures.len() > MAX_MEASURES;
    overflow |= spec.snapshot.len() > MAX_SNAPSHOT_COLUMNS;
    overflow |= spec.params.len() > MAX_PARAMS;
    if overflow {
        push_element_error(
            diagnostics,
            id,
            Code::ElementOverflow,
            "element declaration exceeds a capacity constant",
        );
    }
    if spec.terminals.is_empty() && spec.extra_unknowns > 0 {
        push_element_error(
            diagnostics,
            id,
            Code::ElementDataInvalid,
            "an element without terminals cannot declare extra unknowns",
        );
    }
}

fn check_measure_declarations(diagnostics: &mut Diagnostics, id: ElementId, spec: &ElementSpec) {
    let terminal_count = spec.terminals.len() as u32;
    if !spec.measures.is_empty() && spec.unknowns.is_empty() {
        push_element_error(
            diagnostics,
            id,
            Code::MeasureWithoutInterface,
            "measurements require a non-empty interface side",
        );
    }
    if spec.unknowns.is_empty() && spec.freq.is_some() {
        push_element_error(
            diagnostics,
            id,
            Code::MeasureWithoutInterface,
            "frequency reporting requires a non-empty interface side",
        );
    }
    for measure in &spec.measures {
        let valid = match measure.target {
            MeasureTarget::Voltage { a, b } => a < terminal_count && b < terminal_count && a != b,
            MeasureTarget::GroupCurrent { terminal } => terminal < terminal_count,
        };
        if measure.complex && measure.channel == Channel::Dc {
            push_element_error(
                diagnostics,
                id,
                Code::MeasureInvalid,
                "a DC-channel measurement must be real",
            );
        }
        if !valid {
            push_element_error(
                diagnostics,
                id,
                Code::MeasureInvalid,
                "measurement references an invalid terminal",
            );
        }
    }
    if let Some(freq) = spec.freq {
        if freq.measure as usize >= spec.measures.len() {
            push_element_error(
                diagnostics,
                id,
                Code::MeasureInvalid,
                "frequency report references a non-existent measurement",
            );
        }
        if !freq.weight.is_finite() || freq.weight < 0.0 {
            push_element_error(
                diagnostics,
                id,
                Code::MeasureInvalid,
                "frequency report weight must be finite and non-negative",
            );
        }
    }
}

fn check_plan_terms(
    diagnostics: &mut Diagnostics,
    id: ElementId,
    spec: &ElementSpec,
    plan: &ElementPlan,
    roles: &[GroupRole],
) {
    let terminals = spec.terminals.len() as u32;
    for term in plan.k_terms.iter() {
        if matches!(term.var, VarRef::Constant) {
            continue;
        }
        check_term(diagnostics, id, plan, term, terminals, roles, spec);
    }
    for term in plan.c_terms.iter() {
        if matches!(term.var, VarRef::Constant) {
            push_element_error(
                diagnostics,
                id,
                Code::PlanSlotOutOfRange,
                "a right-hand-side constant cannot appear in the C matrix",
            );
            continue;
        }
        check_term(diagnostics, id, plan, term, terminals, roles, spec);
    }
    for edge in &plan.edges {
        for var in [edge.a, edge.b] {
            if !matches!(var, VarRef::TerminalVoltage(_) | VarRef::Constant) {
                push_element_error(
                    diagnostics,
                    id,
                    Code::PlanSlotOutOfRange,
                    "voltage edge must connect terminal voltages",
                );
            }
        }
    }
}

fn check_term(
    diagnostics: &mut Diagnostics,
    id: ElementId,
    plan: &ElementPlan,
    term: &crate::model::spec::PlanTerm,
    terminals: u32,
    roles: &[GroupRole],
    spec: &ElementSpec,
) {
    let valid = match term.var {
        VarRef::TerminalVoltage(terminal) => terminal < terminals,
        VarRef::GroupCurrent(terminal) => {
            terminal < terminals
                && roles
                    .get(terminal as usize)
                    .map(|role| !role.is_return)
                    .unwrap_or(false)
        }
        VarRef::Extra(index) => index < spec.extra_unknowns,
        VarRef::Constant => true,
    };
    if !valid {
        push_element_error(
            diagnostics,
            id,
            Code::PlanSlotOutOfRange,
            "plan term references an unknown that does not exist",
        );
    }
    if term.row >= plan.rows {
        push_element_error(
            diagnostics,
            id,
            Code::PlanSlotOutOfRange,
            "plan term references a row outside the plan",
        );
    }
}

fn check_source_columns(
    diagnostics: &mut Diagnostics,
    id: ElementId,
    plan: &ElementPlan,
    channel: Channel,
) {
    let mut per_row: BTreeMap<u32, usize> = BTreeMap::new();
    for column in &plan.rhs {
        *per_row.entry(column.row).or_default() += 1;
        if column.row >= plan.rows {
            push_element_error(
                diagnostics,
                id,
                Code::PlanSlotOutOfRange,
                "source column references a row outside the plan",
            );
        }
        if channel == Channel::Dc && column.complex {
            push_element_error(
                diagnostics,
                id,
                Code::PlanSlotOutOfRange,
                "a DC channel source column cannot be complex",
            );
        }
    }
    if per_row.values().any(|count| *count > 1) {
        push_element_error(
            diagnostics,
            id,
            Code::PlanDuplicateSourceColumn,
            "an equation row carries more than one source column",
        );
    }
    let interface_slots: u32 = plan
        .rhs
        .iter()
        .filter(|column| column.origin == Origin::Interface)
        .map(|column| if column.complex { 2 } else { 1 })
        .sum();
    if interface_slots as usize > MAX_INTERFACE_UNKNOWNS {
        push_element_error(
            diagnostics,
            id,
            Code::ElementOverflow,
            "interface source slots exceed the capacity constant",
        );
    }
}

fn check_extra_coverage(
    diagnostics: &mut Diagnostics,
    id: ElementId,
    spec: &ElementSpec,
    plan: &ElementPlan,
) {
    let mut covered = vec![false; spec.extra_unknowns as usize];
    for term in &plan.k_terms {
        if let VarRef::Extra(index) = term.var {
            if let Some(slot) = covered.get_mut(index as usize) {
                *slot = true;
            }
        }
    }
    if covered.iter().any(|value| !value) {
        push_element_error(
            diagnostics,
            id,
            Code::UnusedExtraUnknown,
            "an extra unknown never appears in the element's equations",
        );
    }
}

fn chosen_plan<'b>(
    plans: &'b [Option<[ElementPlan; 2]>],
    clusters: &[Cluster],
    index: usize,
    cluster: u32,
) -> Option<&'b ElementPlan> {
    let plans = plans.get(index)?.as_ref()?;
    let channel = if clusters[cluster as usize].blocks[Channel::Dc.index()].is_some() {
        Channel::Dc
    } else {
        Channel::Ac
    };
    Some(&plans[channel.index()])
}

fn check_rows_span_islands(
    diagnostics: &mut Diagnostics,
    topology: &Topology,
    specs: &[Option<ElementSpec>],
    plans: &[Option<[ElementPlan; 2]>],
    clusters: &[Cluster],
    cluster_elements: &[Vec<ElementId>],
) {
    for (cluster, elements) in cluster_elements.iter().enumerate() {
        if clusters[cluster].blocks.iter().all(|block| block.is_none()) {
            continue;
        }
        for element in elements {
            let Some(spec) = specs[element.index as usize].as_ref() else {
                continue;
            };
            let Some(plan) = chosen_plan(plans, clusters, element.index as usize, cluster as u32)
            else {
                continue;
            };
            for row in 0..plan.rows {
                let mut islands: Vec<u32> = Vec::new();
                let mut coupling: Vec<u32> = Vec::new();
                for term in plan
                    .k_terms
                    .iter()
                    .chain(plan.c_terms.iter())
                    .filter(|term| term.row == row)
                {
                    let terminal = match term.var {
                        VarRef::TerminalVoltage(terminal) | VarRef::GroupCurrent(terminal) => {
                            terminal
                        }
                        VarRef::Extra(_) | VarRef::Constant => continue,
                    };
                    let Some(node) = topology.node_of_terminal(*element, terminal) else {
                        continue;
                    };
                    let island = topology.nodes[node as usize].island;
                    if !islands.contains(&island) {
                        islands.push(island);
                        coupling.push(spec.terminals[terminal as usize].coupling_id);
                    }
                }
                if islands.len() > 1 && coupling.windows(2).any(|pair| pair[0] != pair[1]) {
                    push_element_error(
                        diagnostics,
                        *element,
                        Code::RowSpansIslands,
                        "an equation row spans islands that do not share a coupling group",
                    );
                }
            }
        }
    }
}

fn check_measure_targets(
    diagnostics: &mut Diagnostics,
    topology: &Topology,
    elements: &[Option<ElementCompiled>],
    clusters: &[Cluster],
    measures: &[super::MeasureMeta],
) {
    for meta in measures {
        let Some(compiled) = elements[meta.element.index as usize].as_ref() else {
            continue;
        };
        let Some(cluster) = compiled.cluster else {
            push_element_error(
                diagnostics,
                meta.element,
                Code::MeasureInvalid,
                "measured element has no terminals",
            );
            continue;
        };
        if clusters[cluster as usize].blocks[meta.channel.index()].is_none() {
            push_element_error(
                diagnostics,
                meta.element,
                Code::MeasureInvalid,
                "measured channel's block does not exist",
            );
            continue;
        }
        match meta.target {
            MeasureTarget::Voltage { a, b } => {
                if topology.node_of_terminal(meta.element, a).is_none()
                    || topology.node_of_terminal(meta.element, b).is_none()
                {
                    push_element_error(
                        diagnostics,
                        meta.element,
                        Code::MeasureInvalid,
                        "measurement terminal does not exist",
                    );
                }
            }
            MeasureTarget::GroupCurrent { terminal } => {
                let has_current = compiled
                    .terminal_current_local
                    .get(terminal as usize)
                    .map(|value| value.is_some())
                    .unwrap_or(false);
                if !has_current {
                    push_element_error(
                        diagnostics,
                        meta.element,
                        Code::MeasureInvalid,
                        "measured terminal carries no group current",
                    );
                }
            }
        }
    }
}

fn check_potential_connectivity(
    diagnostics: &mut Diagnostics,
    topology: &Topology,
    plans: &[Option<[ElementPlan; 2]>],
    clusters: &[Cluster],
    cluster_elements: &[Vec<ElementId>],
) {
    let mut union = Dsu::new(topology.nodes.len());
    for (cluster, elements) in cluster_elements.iter().enumerate() {
        if clusters[cluster].blocks.iter().all(|block| block.is_none()) {
            continue;
        }
        for element in elements {
            let Some(plan) = chosen_plan(plans, clusters, element.index as usize, cluster as u32)
            else {
                continue;
            };
            for edge in &plan.edges {
                if let (Some(a), Some(b)) = (
                    edge_node(topology, *element, edge.a),
                    edge_node(topology, *element, edge.b),
                ) {
                    union.union(a, b);
                }
            }
        }
    }
    for (cluster, elements) in cluster_elements.iter().enumerate() {
        if clusters[cluster].blocks.iter().all(|block| block.is_none()) {
            continue;
        }
        for &island in &clusters[cluster].islands {
            let info = &topology.islands[island as usize];
            let root = union.find(info.reference);
            let disconnected: Vec<NodeId> = info
                .nodes
                .iter()
                .filter(|node| union.find(**node) != root)
                .filter_map(|node| topology.nodes[*node as usize].id)
                .collect();
            if !disconnected.is_empty() {
                let mut diagnostic = Diagnostic::error(Code::PotentialNotConnected).with_message(
                    "island nodes are not connected to the reference by voltage edges",
                );
                for node in disconnected {
                    diagnostic = diagnostic.with_node(node);
                }
                for element in elements {
                    diagnostic = diagnostic.with_element(*element);
                }
                diagnostics.push(diagnostic);
            }
        }
    }
}

fn check_voltage_loops(
    diagnostics: &mut Diagnostics,
    topology: &Topology,
    plans: &[Option<[ElementPlan; 2]>],
    clusters: &[Cluster],
    cluster_elements: &[Vec<ElementId>],
) {
    for (cluster, elements) in cluster_elements.iter().enumerate() {
        if clusters[cluster].blocks.iter().all(|block| block.is_none()) {
            continue;
        }
        let mut union = Dsu::new(topology.nodes.len());
        for element in elements {
            let Some(plan) = chosen_plan(plans, clusters, element.index as usize, cluster as u32)
            else {
                continue;
            };
            for edge in &plan.edges {
                let (Some(a), Some(b)) = (
                    edge_node(topology, *element, edge.a),
                    edge_node(topology, *element, edge.b),
                ) else {
                    continue;
                };
                if a == b || !edge.ideal {
                    continue;
                }
                if union.find(a) == union.find(b) {
                    diagnostics.push(
                        Diagnostic::error(Code::IdealVoltageSourceLoop).with_element(*element),
                    );
                } else {
                    union.union(a, b);
                }
            }
        }
        for element in elements {
            let Some(plan) = chosen_plan(plans, clusters, element.index as usize, cluster as u32)
            else {
                continue;
            };
            for edge in &plan.edges {
                let (Some(a), Some(b)) = (
                    edge_node(topology, *element, edge.a),
                    edge_node(topology, *element, edge.b),
                ) else {
                    continue;
                };
                if a == b || edge.ideal || !edge.zero_impedance {
                    continue;
                }
                if union.find(a) == union.find(b) {
                    diagnostics
                        .push(Diagnostic::error(Code::ZeroImpedanceLoop).with_element(*element));
                } else {
                    union.union(a, b);
                }
            }
        }
    }
}

fn edge_node(topology: &Topology, element: ElementId, var: VarRef) -> Option<u32> {
    match var {
        VarRef::TerminalVoltage(terminal) => topology.node_of_terminal(element, terminal),
        _ => None,
    }
}

/// Structural equality of the parts of two channel plans that must match.
fn plans_same_shape(dc: &ElementPlan, ac: &ElementPlan) -> bool {
    if dc.rows != ac.rows
        || dc.k_terms.len() != ac.k_terms.len()
        || dc.c_terms.len() != ac.c_terms.len()
        || dc.edges.len() != ac.edges.len()
    {
        return false;
    }
    if !dc.k_terms.iter().zip(&ac.k_terms).all(|(a, b)| a == b)
        || !dc.c_terms.iter().zip(&ac.c_terms).all(|(a, b)| a == b)
    {
        return false;
    }
    dc.edges.iter().zip(&ac.edges).all(|(a, b)| {
        a.a == b.a && a.b == b.b && a.zero_impedance == b.zero_impedance && a.ideal == b.ideal
    })
}

/// Union-find used by the topology checks.
struct Dsu {
    parent: Vec<u32>,
    rank: Vec<u8>,
}

impl Dsu {
    fn new(size: usize) -> Dsu {
        Dsu {
            parent: (0..size as u32).collect(),
            rank: vec![0; size],
        }
    }

    fn find(&mut self, mut value: u32) -> u32 {
        loop {
            let parent = self.parent[value as usize];
            if parent == value {
                return value;
            }
            let grandparent = self.parent[parent as usize];
            self.parent[value as usize] = grandparent;
            value = grandparent;
        }
    }

    fn union(&mut self, a: u32, b: u32) {
        let mut root_a = self.find(a);
        let mut root_b = self.find(b);
        if root_a == root_b {
            return;
        }
        if self.rank[root_a as usize] < self.rank[root_b as usize] {
            core::mem::swap(&mut root_a, &mut root_b);
        }
        self.parent[root_b as usize] = root_a;
        if self.rank[root_a as usize] == self.rank[root_b as usize] {
            self.rank[root_a as usize] += 1;
        }
    }
}
