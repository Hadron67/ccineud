//! Densified topology: participating nodes, private nodes, islands, reference
//! nodes and coupled clusters.
//!
//! The netlist is sparse (slots come and go); the compiled node table is dense.
//! Real nodes that carry at least one terminal get a compiled index in
//! `Id<Node>` order, then one private node is created for every unconnected
//! terminal in `(element, terminal)` order. Only participating nodes take part
//! in the union-find; nodes without terminals never form an island.
//!
//! # Islands
//!
//! The elements of an island are the connected components of the terminal graph
//! along `connection_id`: terminals of one element in the same connection group
//! are unioned, terminals in different groups are not. A two-terminal element
//! therefore joins its two nodes, an `n`-port network joins all its ports to
//! the reference terminal, and each winding pair of a mutual network is its own
//! island because the pairs are only magnetically coupled. An unconnected
//! terminal has its own private node, so it becomes an island of one node.
//!
//! Private nodes have no `Id<Node>`, are never written back to the netlist, and
//! are generated in `(element, terminal)` order so numbering stays
//! deterministic. They are electrically equivalent to a node the upper layer
//! created explicitly (as an ideal switch opening does); the only difference is
//! that the latter is a netlist node with a handle.
//!
//! # Reference nodes
//!
//! Every island has exactly one reference node, in both channels: the voltage
//! difference graph is the same for DC and AC, so no per-channel reference is
//! needed. The choice is a gauge, not a physical ground:
//!
//! * prefer the nodes with `is_prefered_reference`; among several, take the
//!   first in compiled node order;
//! * otherwise take the first node in the same order.
//!
//! The reference node has no voltage unknown and no KCL row. It is still a
//! compiled node, and the potential-connectivity check verifies that every
//! other node of the island can reach it through voltage-definition edges.
//!
//! # Clusters
//!
//! After islands, the islands touched by the same element are unioned into one
//! cluster. This is the only merge that crosses island boundaries; it does not
//! change islands, reference nodes or group currents, it only decides which
//! block holds the element's rows. Every cluster contains at least one island
//! and every island has at least one terminal, so every cluster contains at
//! least one element.
//!
//! Both island and cluster lists are ordered by their smallest compiled node /
//! island index, and the member lists are sorted, so the topology is a
//! deterministic function of the netlist and the declarations.

use std::collections::BTreeMap;

use crate::model::{Element, ElementSpec, Netlist, Node};
use ccineud_util::id::Id;

/// One node of the densified table.
#[derive(Clone, Debug)]
pub struct CompiledNode {
    /// Netlist handle; `None` for a node instantiated for an unconnected
    /// terminal.
    pub id: Option<Id<Node>>,
    /// Island index.
    pub island: u32,
    /// Cluster index.
    pub cluster: u32,
    /// Whether this node is its island's reference (voltage fixed to zero).
    pub is_reference: bool,
}

/// One island: the connected component of a connection graph.
#[derive(Clone, Debug)]
pub struct Island {
    /// Compiled node indices, ascending.
    pub nodes: Vec<u32>,
    /// Compiled index of the reference node.
    pub reference: u32,
}

/// Densified topology.
#[derive(Clone, Debug, Default)]
pub struct Topology {
    /// Compiled nodes.
    pub nodes: Vec<CompiledNode>,
    /// `Id<Node>` slot -> compiled node index.
    pub node_index: Vec<Option<u32>>,
    /// Islands in ascending order.
    pub islands: Vec<Island>,
    /// Islands of each cluster, ascending.
    pub cluster_islands: Vec<Vec<u32>>,
    /// Element slot -> compiled node of each terminal.
    pub terminal_node: Vec<Vec<u32>>,
    /// Compiled indices of real nodes that carry terminals, in `Id<Node>` order.
    pub participating_nodes: Vec<u32>,
}

impl Topology {
    /// Builds the topology from a netlist whose basic checks already passed.
    ///
    /// # Panics
    ///
    /// Never on a netlist that passed `check_basic`:
    /// every terminal then points at an occupied node and the declaration has
    /// one terminal entry per element terminal.
    pub fn build(netlist: &Netlist, specs: &[Option<ElementSpec>]) -> Topology {
        let node_capacity = netlist.nodes.capacity();
        let element_capacity = netlist.elements.capacity();

        let mut participating = vec![false; node_capacity];
        for (_, element) in netlist.elements.iter() {
            for node in element.terminals.iter().flatten() {
                participating[node.index() as usize] = true;
            }
        }

        let mut nodes: Vec<CompiledNode> = Vec::new();
        let mut node_index = vec![None; node_capacity];
        let mut participating_nodes = Vec::new();
        for (index, _) in netlist.nodes.iter() {
            if !participating[index as usize] {
                continue;
            }
            let compiled = nodes.len() as u32;
            node_index[index as usize] = Some(compiled);
            nodes.push(CompiledNode {
                id: Some(Id::<Node>::new(index)),
                island: u32::MAX,
                cluster: u32::MAX,
                is_reference: false,
            });
            participating_nodes.push(compiled);
        }

        let mut terminal_node: Vec<Vec<u32>> = vec![Vec::new(); element_capacity];
        for (index, element) in netlist.elements.iter() {
            let mut mapping = Vec::with_capacity(element.terminals.len());
            for terminal in 0..element.terminals.len() {
                match element.terminals[terminal] {
                    Some(node) => mapping.push(
                        node_index[node.index() as usize]
                            .expect("basic check: terminal must point at an occupied node"),
                    ),
                    None => {
                        let compiled = nodes.len() as u32;
                        nodes.push(CompiledNode {
                            id: None,
                            island: u32::MAX,
                            cluster: u32::MAX,
                            is_reference: false,
                        });
                        mapping.push(compiled);
                    }
                }
            }
            terminal_node[index as usize] = mapping;
        }

        let node_count = nodes.len();
        let mut union = UnionFind::new(node_count);

        // Islands: union the nodes of one `connection_id` group.
        for (index, _) in netlist.elements.iter() {
            let Some(spec) = specs.get(index as usize).and_then(|value| value.as_ref()) else {
                continue;
            };
            let mapping = &terminal_node[index as usize];
            let mut groups: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
            for (terminal, terminal_spec) in spec.terminals.iter().enumerate() {
                if terminal >= mapping.len() {
                    break;
                }
                groups
                    .entry(terminal_spec.connection_id)
                    .or_default()
                    .push(mapping[terminal]);
            }
            for (_, members) in groups {
                for pair in members.windows(2) {
                    union.union(pair[0], pair[1]);
                }
            }
        }

        let mut components: Vec<Vec<u32>> = {
            let mut by_root: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
            for node in 0..node_count as u32 {
                by_root.entry(union.find(node)).or_default().push(node);
            }
            by_root.into_values().collect()
        };
        components.sort_by_key(|members| *members.iter().min().expect("non-empty component"));

        let mut islands: Vec<Island> = Vec::with_capacity(components.len());
        for members in components {
            let reference = choose_reference(&members, &nodes, netlist);
            let island = islands.len() as u32;
            for &node in &members {
                nodes[node as usize].island = island;
                nodes[node as usize].is_reference = node == reference;
            }
            islands.push(Island {
                nodes: members,
                reference,
            });
        }

        // Clusters: union the islands touched by one element. An element's
        // equations, group currents and extra unknowns are numbered in exactly
        // one block, so all of its terminals must share a cluster; islands are
        // therefore connected by "being terminals of the same element".
        let mut cluster_union = UnionFind::new(islands.len());
        for (index, _) in netlist.elements.iter() {
            let mapping = &terminal_node[index as usize];
            let mut first = None;
            for &node in mapping {
                let island = nodes[node as usize].island;
                match first {
                    Some(root) => cluster_union.union(root, island),
                    None => first = Some(island),
                }
            }
        }

        let mut cluster_components: Vec<Vec<u32>> = {
            let mut by_root: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
            for island in 0..islands.len() as u32 {
                by_root
                    .entry(cluster_union.find(island))
                    .or_default()
                    .push(island);
            }
            by_root.into_values().collect()
        };
        cluster_components.sort_by_key(|members| *members.iter().min().expect("non-empty cluster"));
        for members in &mut cluster_components {
            members.sort_unstable();
        }
        for (cluster, member_islands) in cluster_components.iter().enumerate() {
            for &island in member_islands {
                for &node in &islands[island as usize].nodes {
                    nodes[node as usize].cluster = cluster as u32;
                }
            }
        }

        Topology {
            nodes,
            node_index,
            islands,
            cluster_islands: cluster_components,
            terminal_node,
            participating_nodes,
        }
    }

    /// Compiled node of one terminal.
    pub fn node_of_terminal(&self, element: Id<Element>, terminal: u32) -> Option<u32> {
        self.terminal_node
            .get(element.index() as usize)
            .and_then(|mapping| mapping.get(terminal as usize))
            .copied()
    }

    /// Reference state of a compiled node.
    pub fn is_reference(&self, node: u32) -> bool {
        self.nodes
            .get(node as usize)
            .map(|value| value.is_reference)
            .unwrap_or(false)
    }
}

/// Preference first, then the lowest compiled index.
fn choose_reference(members: &[u32], nodes: &[CompiledNode], netlist: &Netlist) -> u32 {
    for &node in members {
        if let Some(id) = nodes[node as usize].id {
            if netlist.is_preferred_reference(id) {
                return node;
            }
        }
    }
    *members.iter().min().expect("non-empty island")
}

/// Union-find with path halving; deterministic and non-recursive.
#[derive(Debug)]
struct UnionFind {
    parent: Vec<u32>,
    rank: Vec<u8>,
}

impl UnionFind {
    fn new(size: usize) -> UnionFind {
        UnionFind {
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

/// Collects elements per cluster, in element order.
///
/// The result has one entry per cluster. Every cluster is built from islands,
/// every island carries at least one terminal and every element merges the
/// islands of its terminals, so a cluster always owns at least one element;
/// elements without terminals (`cluster == None`) belong to no cluster.
pub(super) fn elements_by_cluster(
    elements: &[Option<super::ElementCompiled>],
    clusters: usize,
) -> Vec<Vec<Id<Element>>> {
    let mut result: Vec<Vec<Id<Element>>> = vec![Vec::new(); clusters];
    for (index, compiled) in elements.iter().enumerate() {
        let Some(compiled) = compiled else { continue };
        let Some(cluster) = compiled.cluster else {
            continue;
        };
        let cluster = cluster as usize;
        if cluster < result.len() {
            result[cluster].push(Id::<Element>::new(index as u32));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{ElementSpec, Topology};
    use crate::model::{ElementData, ElementOp, Generator, Netlist};

    #[test]
    fn unconnected_terminals_become_private_nodes() {
        let mut netlist = Netlist::new();
        let node = netlist.add_node();
        let element = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(element, 0, node);
        let mut specs = vec![None; netlist.elements.capacity()];
        let mut spec = ElementSpec::new();
        netlist
            .elements
            .get(element.index())
            .unwrap()
            .data
            .fill_element_spec(&mut spec);
        specs[element.index() as usize] = Some(spec);
        let topology = Topology::build(&netlist, &specs);
        assert_eq!(
            topology.nodes.len(),
            2,
            "one real node plus one private node"
        );
        assert_eq!(topology.islands.len(), 1);
        assert_eq!(topology.islands[0].nodes.len(), 2);
        assert_eq!(topology.participating_nodes, vec![0]);
        assert!(topology.nodes[1].id.is_none());
    }

    #[test]
    fn connection_groups_do_not_merge_distinct_islands() {
        let mut netlist = Netlist::new();
        let a = netlist.add_node();
        let b = netlist.add_node();
        let c = netlist.add_node();
        let d = netlist.add_node();
        // A mutual network with two windings: pairs (a, b) and (c, d).
        let l0m = crate::linalg::Mat::from_rows(&[&[1.0, 0.0], &[0.0, 1.0]]).unwrap();
        let element = netlist.add_element(ElementData::mutual_network(vec![0.0, 0.0], 1.0, l0m));
        for (terminal, node) in [(0, a), (1, b), (2, c), (3, d)] {
            netlist.connect(element, terminal, node);
        }
        let mut specs = vec![None; netlist.elements.capacity()];
        let mut spec = ElementSpec::new();
        netlist
            .elements
            .get(element.index())
            .unwrap()
            .data
            .fill_element_spec(&mut spec);
        specs[element.index() as usize] = Some(spec);
        let topology = Topology::build(&netlist, &specs);
        assert_eq!(topology.islands.len(), 2, "two windings, two islands");
        // One element merges both islands into one cluster.
        assert_eq!(topology.cluster_islands.len(), 1);
        assert_eq!(topology.cluster_islands[0].len(), 2);
    }

    #[test]
    fn one_element_merges_its_islands_into_one_cluster() {
        let mut netlist = Netlist::new();
        let a = netlist.add_node();
        let b = netlist.add_node();
        let c = netlist.add_node();
        let d = netlist.add_node();
        // A two-phase generator: each phase is its own electrical network, so
        // the two pairs of nodes are two islands, but the element still owns a
        // single cluster.
        let element = netlist.add_element(ElementData::generator(Generator::new(
            2,
            1.0,
            1,
            1.0e4,
            0.0,
            0.0,
            0.0,
            0.0,
            314.1592653589793,
        )));
        for (terminal, node) in [(0, a), (1, b), (2, c), (3, d)] {
            netlist.connect(element, terminal, node);
        }
        let mut specs = vec![None; netlist.elements.capacity()];
        let mut spec = ElementSpec::new();
        netlist
            .elements
            .get(element.index())
            .unwrap()
            .data
            .fill_element_spec(&mut spec);
        specs[element.index() as usize] = Some(spec);
        let topology = Topology::build(&netlist, &specs);
        assert_eq!(topology.islands.len(), 2, "one island per phase");
        assert_eq!(topology.cluster_islands.len(), 1, "one cluster");
        assert_eq!(topology.cluster_islands[0].len(), 2);
    }

    #[test]
    fn reference_preference_wins() {
        let mut netlist = Netlist::new();
        let a = netlist.add_node();
        let b = netlist.add_node();
        netlist.set_preferred_reference(b, true);
        let element = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(element, 0, a);
        netlist.connect(element, 1, b);
        let mut specs = vec![None; netlist.elements.capacity()];
        let mut spec = ElementSpec::new();
        netlist
            .elements
            .get(element.index())
            .unwrap()
            .data
            .fill_element_spec(&mut spec);
        specs[element.index() as usize] = Some(spec);
        let topology = Topology::build(&netlist, &specs);
        let reference = topology.islands[0].reference;
        assert_eq!(topology.nodes[reference as usize].id, Some(b));
    }

    #[test]
    fn elements_are_grouped_by_cluster() {
        let mut netlist = Netlist::new();
        let node = netlist.add_node();
        let a = netlist.add_element(ElementData::resistor(1.0));
        let b = netlist.add_element(ElementData::resistor(2.0));
        netlist.connect(a, 0, node);
        netlist.connect(b, 0, node);
        let mut specs = vec![None; netlist.elements.capacity()];
        for id in [a, b] {
            let mut spec = ElementSpec::new();
            netlist
                .elements
                .get(id.index())
                .unwrap()
                .data
                .fill_element_spec(&mut spec);
            specs[id.index() as usize] = Some(spec);
        }
        let topology = Topology::build(&netlist, &specs);
        assert_eq!(topology.cluster_islands.len(), 1);
        // Both resistors connect the shared node to their own private node, so
        // all three nodes end up in one island.
        assert_eq!(topology.islands.len(), 1);
    }
}
