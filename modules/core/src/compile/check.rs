//! Structural checks.
//!
//! The checks run on the compiled intermediate state, so they can reuse the
//! declarations, the plans and the numbering instead of rebuilding temporary
//! structures. `Circuit::check` runs exactly the same pipeline and throws the
//! product away.
//!
//! The check bodies are free functions taking `&mut Diagnostics` and the
//! intermediate slices, which keeps the borrows simple: diagnostics are a
//! separate field from the data being inspected.
//!
//! # What is checked
//!
//! * **Declarations and parameters** — an expandable declaration, a terminal
//!   table that matches the netlist element, declared parameter bounds against
//!   [`crate::model::ElementOp::parameter_values`], matrix dimensions and
//!   cross-parameter relations that metadata cannot express, and measurement
//!   declarations.
//! * **Two-way index** — every terminal points at an occupied node, every
//!   `Node::terminals` entry points back at the element terminal, and vice
//!   versa.
//! * **Plans** — per channel, $rows = |\text{terminals}| - |\text{groups}| + \text{extra unknowns}$;
//!   every term is in range; every extra unknown appears in at least one
//!   equation (otherwise its column would be all zero); each row has at most
//!   one source column; the DC and AC plans have the same rows, `K`/`C`
//!   positions and voltage edges.
//! * **Topology** — every measured channel and node pair / group current
//!   exists; every node of an island reaches the reference node through
//!   voltage-definition edges (potential connectivity); ideal-voltage-source
//!   and zero-impedance loops are searched per block, using only the marked
//!   edges.
//! * **Ownership** — measurements may only be declared by elements with an
//!   interface side (otherwise `y` would have no consumer); frequency reports
//!   name an existing interface-unknown slot and a finite scale; output columns
//!   may be declared by any element; measurement channels, node pairs and group
//!   currents must exist.
//!
//! Two channels generate the same voltage-difference graph, so the potential
//! connectivity and the loop checks run once. A skipped block is not checked at
//! all. The current accounting rule is structural: group currents only hang on
//! non-return terminals, $|G| = 1$ groups have none, and an element cannot
//! declare a current unknown that is not attached to a terminal — internal
//! freedom must use extra unknowns, which are outside KCL.
//!
//! # Reporting
//!
//! Checks never stop at the first problem. Every diagnostic carries the
//! offending node/element handles and a concrete English message; the UI
//! localizes by [`IssueCode`] and highlights the
//! handles. A failed check returns the list to the caller and nothing is
//! committed: `load` / `finish_edits` keep the previous product and state.

use std::collections::BTreeMap;

use crate::diag::{Diagnostic, Diagnostics, IssueCode};
use crate::model::spec::{param_in_bounds, ElementSpec, MeasureTarget, ParamType, VarRef};
use crate::model::{Channel, Element, ElementOp, ElementPlan, ElementTerminal, Node};
use ccineud_util::id::Id;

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
    element: Id<Element>,
    code: IssueCode,
    message: &str,
) {
    diagnostics.push(Diagnostic::new(code, message).with_element(element));
}

impl Builder<'_> {
    /// Handle, two-way index, declaration and parameter checks.
    pub(super) fn check_basic(&mut self) {
        let element_count = self.netlist.elements.capacity();
        for index in 0..element_count {
            let Some(element) = self.netlist.elements.get(index as u32) else {
                continue;
            };
            let id = Id::<Element>::new(index as u32);
            let Some(spec) = self.specs[index].as_ref() else {
                continue;
            };
            check_declaration_shape(&mut self.diags, id, spec);
            check_parameter_metadata(&mut self.diags, id, spec, element);

            if spec.terminals.len() != element.terminals.len() {
                push_element_error(
                    &mut self.diags,
                    id,
                    IssueCode::InvalidConnection,
                    "element terminal table does not match its declaration",
                );
            }
            for issue in element.data.param_issues() {
                let (code, message) = match issue {
                    crate::model::element::ParamIssue::NonFinite => (
                        IssueCode::InvalidParameter,
                        "an element value is not finite",
                    ),
                    crate::model::element::ParamIssue::OutOfRange => (
                        IssueCode::InvalidParameter,
                        "an element value is out of range",
                    ),
                    crate::model::element::ParamIssue::Dimension => (
                        IssueCode::InvalidElement,
                        "an element matrix has the wrong dimensions",
                    ),
                    crate::model::element::ParamIssue::Overflow => (
                        IssueCode::InvalidElement,
                        "the element declaration cannot be expanded",
                    ),
                };
                self.diags
                    .push(Diagnostic::new(code, message).with_element(id));
            }
            for terminal in 0..element.terminals.len() {
                let Some(node) = element.terminals[terminal] else {
                    continue;
                };
                let Some(value) = self.netlist.nodes.get(node.index()) else {
                    self.diags.push(
                        Diagnostic::new(
                            IssueCode::InvalidConnection,
                            "a terminal references a vacant node",
                        )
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
                        Diagnostic::new(
                            IssueCode::InvalidConnection,
                            "node does not list the terminal in its reverse index",
                        )
                        .with_node(node)
                        .with_element(id),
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
            let node_id = Id::<Node>::new(index as u32);
            for terminal in node.terminals.iter() {
                let Some(element) = self.netlist.elements.get(terminal.element_id.index()) else {
                    self.diags.push(
                        Diagnostic::new(
                            IssueCode::InvalidConnection,
                            "a reverse-index entry references a vacant element",
                        )
                        .with_node(node_id)
                        .with_element(terminal.element_id),
                    );
                    continue;
                };
                match element.terminals.get(terminal.terminal_id as usize) {
                    Some(Some(linked)) if *linked == node_id => {}
                    _ => self.diags.push(
                        Diagnostic::new(
                            IssueCode::InvalidConnection,
                            "reverse index disagrees with the element terminal",
                        )
                        .with_node(node_id)
                        .with_element(terminal.element_id),
                    ),
                }
            }
        }
    }

    /// Plan-level checks: row counts, term ranges, source columns, channel
    /// shape equality and extra-unknown coverage.
    pub(super) fn check_plans(&mut self) {
        let element_count = self.netlist.elements.capacity();
        for index in 0..element_count {
            let id = Id::<Element>::new(index as u32);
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
                        IssueCode::InvalidElement,
                        "plan rows do not match group currents + extra unknowns",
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
                    IssueCode::InvalidElement,
                    "the DC and AC plans are not structurally identical",
                );
            }
        }
    }

    /// Checks that need the densified topology and the numbering.
    pub(super) fn check_topology(&mut self) {
        let topology = self.topology.clone().expect("topology built");
        let cluster_elements = elements_by_cluster(&self.elements, self.clusters.len());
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

fn check_declaration_shape(diagnostics: &mut Diagnostics, id: Id<Element>, spec: &ElementSpec) {
    if spec.overflow {
        push_element_error(
            diagnostics,
            id,
            IssueCode::InvalidElement,
            "element declaration is structurally invalid",
        );
    }
    if spec.terminals.is_empty() && spec.extra_unknowns > 0 {
        push_element_error(
            diagnostics,
            id,
            IssueCode::InvalidElement,
            "an element without terminals cannot declare extra unknowns",
        );
    }
}

/// Enforces the declared parameter metadata against the element's values.
///
/// The declaration (`ElementSpec::params`) is the single source of truth for
/// names and bounds; the element only supplies the current scalar values. A
/// declared parameter without a value entry is skipped: its value may live in a
/// composite (for example a source waveform).
fn check_parameter_metadata(
    diagnostics: &mut Diagnostics,
    id: Id<Element>,
    spec: &ElementSpec,
    element: &crate::model::Element,
) {
    let values = element.data.parameter_values();
    for meta in &spec.params {
        if meta.ty != ParamType::Real && meta.ty != ParamType::Integer {
            continue;
        }
        let Some(value) = values
            .iter()
            .find(|value| value.name == meta.name)
            .map(|value| value.value)
        else {
            continue;
        };
        if !value.is_finite() {
            diagnostics.push(
                Diagnostic::new(
                    IssueCode::InvalidParameter,
                    "declared parameter is not finite",
                )
                .with_element(id),
            );
        } else if !param_in_bounds(meta, value) {
            diagnostics.push(
                Diagnostic::new(
                    IssueCode::InvalidParameter,
                    "declared parameter is outside its bounds",
                )
                .with_element(id),
            );
        }
    }
}

fn check_measure_declarations(diagnostics: &mut Diagnostics, id: Id<Element>, spec: &ElementSpec) {
    let terminal_count = spec.terminals.len() as u32;
    if !spec.measures.is_empty() && spec.unknowns.is_empty() {
        push_element_error(
            diagnostics,
            id,
            IssueCode::InvalidElement,
            "measurements require a non-empty interface side",
        );
    }
    if spec.unknowns.is_empty() && spec.freq.is_some() {
        push_element_error(
            diagnostics,
            id,
            IssueCode::InvalidElement,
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
                IssueCode::InvalidElement,
                "a DC-channel measurement must be real",
            );
        }
        if !valid {
            push_element_error(
                diagnostics,
                id,
                IssueCode::InvalidElement,
                "measurement references an invalid terminal",
            );
        }
    }
    if let Some(freq) = spec.freq {
        if freq.slot >= spec.interface_slots() {
            push_element_error(
                diagnostics,
                id,
                IssueCode::InvalidElement,
                "frequency report references a non-existent interface unknown",
            );
        }
        if !freq.scale.is_finite() {
            push_element_error(
                diagnostics,
                id,
                IssueCode::InvalidElement,
                "frequency report scale must be finite",
            );
        }
        if !freq.weight.is_finite() || freq.weight < 0.0 {
            push_element_error(
                diagnostics,
                id,
                IssueCode::InvalidElement,
                "frequency report weight must be finite and non-negative",
            );
        }
    }
}

fn check_plan_terms(
    diagnostics: &mut Diagnostics,
    id: Id<Element>,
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
                IssueCode::InvalidElement,
                "a right-hand-side constant cannot appear in the C matrix",
            );
            continue;
        }
        check_term(diagnostics, id, plan, term, terminals, roles, spec);
    }
    for edge in &plan.edges {
        for var in [edge.a, edge.b] {
            match var {
                // An out-of-range endpoint would silently vanish from the
                // potential-connectivity graph, so it is an error, not a drop.
                VarRef::TerminalVoltage(terminal) if terminal >= terminals => push_element_error(
                    diagnostics,
                    id,
                    IssueCode::InvalidElement,
                    "voltage edge terminal is out of range",
                ),
                VarRef::TerminalVoltage(_) => {}
                _ => push_element_error(
                    diagnostics,
                    id,
                    IssueCode::InvalidElement,
                    "voltage edge must connect terminal voltages",
                ),
            }
        }
    }
}

fn check_term(
    diagnostics: &mut Diagnostics,
    id: Id<Element>,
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
            IssueCode::InvalidElement,
            "plan term references an unknown that does not exist",
        );
    }
    if term.row >= plan.rows {
        push_element_error(
            diagnostics,
            id,
            IssueCode::InvalidElement,
            "plan term references a row outside the plan",
        );
    }
}

fn check_source_columns(
    diagnostics: &mut Diagnostics,
    id: Id<Element>,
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
                IssueCode::InvalidElement,
                "source column references a row outside the plan",
            );
        }
        if channel == Channel::Dc && column.complex {
            push_element_error(
                diagnostics,
                id,
                IssueCode::InvalidElement,
                "a DC channel source column cannot be complex",
            );
        }
    }
    if per_row.values().any(|count| *count > 1) {
        push_element_error(
            diagnostics,
            id,
            IssueCode::InvalidElement,
            "an equation row carries more than one source column",
        );
    }
}

fn check_extra_coverage(
    diagnostics: &mut Diagnostics,
    id: Id<Element>,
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
            IssueCode::InvalidElement,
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

fn check_measure_targets(
    diagnostics: &mut Diagnostics,
    topology: &Topology,
    elements: &[Option<ElementCompiled>],
    clusters: &[Cluster],
    measures: &[super::MeasureMeta],
) {
    for meta in measures {
        let Some(compiled) = elements[meta.element.index() as usize].as_ref() else {
            continue;
        };
        let Some(cluster) = compiled.cluster else {
            push_element_error(
                diagnostics,
                meta.element,
                IssueCode::InvalidElement,
                "measured element has no terminals",
            );
            continue;
        };
        if clusters[cluster as usize].blocks[meta.channel.index()].is_none() {
            push_element_error(
                diagnostics,
                meta.element,
                IssueCode::InvalidElement,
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
                        IssueCode::InvalidElement,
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
                        IssueCode::InvalidElement,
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
    cluster_elements: &[Vec<Id<Element>>],
) {
    let mut union = Dsu::new(topology.nodes.len());
    for (cluster, elements) in cluster_elements.iter().enumerate() {
        if clusters[cluster].blocks.iter().all(|block| block.is_none()) {
            continue;
        }
        for element in elements {
            let Some(plan) = chosen_plan(plans, clusters, element.index() as usize, cluster as u32)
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
            let disconnected: Vec<Id<Node>> = info
                .nodes
                .iter()
                .filter(|node| union.find(**node) != root)
                .filter_map(|node| topology.nodes[*node as usize].id)
                .collect();
            if !disconnected.is_empty() {
                let mut diagnostic = Diagnostic::new(
                    IssueCode::InvalidTopology,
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
    cluster_elements: &[Vec<Id<Element>>],
) {
    for (cluster, elements) in cluster_elements.iter().enumerate() {
        if clusters[cluster].blocks.iter().all(|block| block.is_none()) {
            continue;
        }
        let mut union = Dsu::new(topology.nodes.len());
        for element in elements {
            let Some(plan) = chosen_plan(plans, clusters, element.index() as usize, cluster as u32)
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
                        Diagnostic::new(
                            IssueCode::InvalidTopology,
                            "a cycle of ideal voltage sources",
                        )
                        .with_element(*element),
                    );
                } else {
                    union.union(a, b);
                }
            }
        }
        for element in elements {
            let Some(plan) = chosen_plan(plans, clusters, element.index() as usize, cluster as u32)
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
                    diagnostics.push(
                        Diagnostic::new(
                            IssueCode::InvalidTopology,
                            "a cycle of zero-impedance edges",
                        )
                        .with_element(*element),
                    );
                } else {
                    union.union(a, b);
                }
            }
        }
    }
}

fn edge_node(topology: &Topology, element: Id<Element>, var: VarRef) -> Option<u32> {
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

#[cfg(test)]
mod tests {
    use super::check_measure_declarations;
    use crate::diag::{Diagnostics, IssueCode};
    use crate::model::spec::{ElementSpec, FreqReport, InterfaceUnknown};
    use crate::model::Element;
    use ccineud_util::id::Id;

    fn frequency_diagnostics(slot: u32, scale: f64, weight: f64) -> Diagnostics {
        let mut spec = ElementSpec::new();
        spec.unknowns.push(InterfaceUnknown::real("omega"));
        spec.freq = Some(FreqReport {
            slot,
            scale,
            weight,
        });
        let mut diagnostics = Diagnostics::new();
        check_measure_declarations(&mut diagnostics, Id::<Element>::new(0), &spec);
        diagnostics
    }

    #[test]
    fn frequency_report_must_reference_an_interface_unknown_with_finite_scale() {
        assert!(frequency_diagnostics(0, 2.0, 1.0).is_empty());
        assert!(frequency_diagnostics(1, 2.0, 1.0)
            .iter()
            .any(|diagnostic| diagnostic.code == IssueCode::InvalidElement));
        assert!(frequency_diagnostics(0, f64::NAN, 1.0)
            .iter()
            .any(|diagnostic| diagnostic.code == IssueCode::InvalidElement));
        assert!(frequency_diagnostics(0, 2.0, -1.0)
            .iter()
            .any(|diagnostic| diagnostic.code == IssueCode::InvalidElement));
    }
}
