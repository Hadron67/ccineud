//! The editable netlist: nodes, elements and their two-way index.
//!
//! `Netlist` is pure data: nodes and elements live in slabs, terminals are
//! `Option<Id<Node>>` (an unconnected terminal is instantiated as a private node
//! at compile time). Every edit method only checks its own local preconditions;
//! structural checks and recompilation are deferred to `finish_edits` on the
//! `Circuit`.
//!
//! # Handles and slots
//!
//! Handles are plain `u32` slot indices without generation counters. Nodes and
//! elements can be deleted, so they live in [`Slab`]s with a free list: an
//! insertion pops the free head (or appends), a deletion pushes the slot back.
//! Because no generation is stored, an old handle whose slot is still vacant is
//! rejected, but an old handle whose slot has been reused silently addresses
//! the new object. The caller owns handle lifetime: drop handles after
//! deletion, remap after [`Netlist::compact`], and rebuild the handle list after
//! loading. Iteration is always in ascending index order, so determinism never
//! depends on hashing or allocation order.
//!
//! Compilation output is rebuilt from scratch and re-densified, so it uses
//! dense arrays rather than slabs.
//!
//! # Terminals and connection groups
//!
//! A terminal is not an object: [`ElementTerminal`] is the pair
//! `(element, terminal index)`, and `terminal_id` is the index into
//! [`Element::terminals`]. `Element::terminals[i]` gives the node of terminal
//! `i`; `Node::terminals` gives the reverse relation. An unconnected terminal is
//! `None` only during editing: before compilation each `None` becomes an
//! independent private node with no `Id<Node>`, so island finding, numbering and
//! assembly always see a node.
//!
//! [`TerminalSpec::connection_id`](crate::model::TerminalSpec::connection_id)
//! groups the terminals of one element that belong to the same internal
//! electrical network. Terminals of one group are unioned into one island;
//! terminals of different groups are not, even though they belong to the same
//! element. Group ids need not be consecutive, but for one declaration the same
//! terminals must keep the same grouping. Mutual coupling is not an electrical
//! connection: each winding pair of a mutual network is its own group and its
//! own island.
//!
//! The order inside a group is meaningful: the first $|G| - 1$ terminals each
//! carry a current unknown (the **group current**), and the last terminal is
//! the **return terminal**, which carries the negative sum of the others and
//! therefore has no unknown of its own. This encodes charge conservation:
//! inside the element there is no other exit, so the sum of the group's terminal
//! currents is zero. In every built-in variant the return terminal is the
//! reference side of the port equations.
//!
//! Terminal currents are defined **inward**: the current of a terminal flows
//! from its node into the element. The group current of a two-terminal element
//! is therefore the current from terminal 0 through the element to terminal 1.
//! A source column value is not a terminal current: a current source column
//! writes the equation $i = -z$, because a positive $z$ injects into the
//! network.
//!
//! # Elements
//!
//! [`Element::data`] is one tagged union (see
//! [`ElementData`]); the tag and the parameters
//! cannot disagree, and the type is the only place parameters live. The
//! terminal count is part of the declaration the element fills, not a separate
//! field: [`ElementData`] has no `kind`/`params`
//! split and no per-variant table in the netlist.
//!
//! The core has no switch variant and no switch state. An ideal switch is a
//! topology edit of the upper layer: a closed contact is a zero-impedance
//! branch (a [`Resistor`](crate::model::ElementData::Resistor) with $R = 0$) or
//! a node merge; opening it removes that branch or moves the terminal to a
//! private node. A non-ideal switch is an ordinary resistor whose value changes;
//! a breaker is a combination of those two, committed in one `finish_edits`.
//! Switch position is therefore part of the netlist, not of the run state, and
//! `reset` does not restore an initial position.
//!
//! # Reference preference
//!
//! [`Node::is_prefered_reference`] only influences which node becomes the
//! reference of its island; it does not change connectivity. It is serialised
//! with the netlist and edited through
//! [`Circuit::set_preferred_reference`](crate::world::Circuit::set_preferred_reference).
//!
//! Grounding is an upper-layer construction, not a core concept: the upper layer
//! gives each grounding point a grounding resistor to one common earth node and
//! marks that node as the preferred reference. It should mark at most one node
//! per island, otherwise the actual reference may be another one; with no marked
//! node the island still gets a deterministic reference. All grounding points
//! normally share the earth node, which merges their islands into one.
//!
//! # Compaction
//!
//! Deleting leaves holes, so handles become sparse. [`Netlist::compact`]
//! reorders the occupied slots of nodes and elements to `0..n-1`, rewrites both
//! directions of the terminal index, clears the free lists and keeps
//! `is_prefered_reference`. The returned [`Remap`] is indexed by the **old**
//! index: `Some(new_handle)` for an occupied slot, `None` for a vacancy. Because
//! handles carry no generation, an old handle not covered by the remap may
//! silently address another object; the caller must replace every handle it
//! holds. Compaction changes numbering only, never topology, parameters or
//! reference preference. A `Circuit` only exposes a read-only netlist, so its
//! own netlist is compacted through
//! [`Circuit::compact`](crate::world::Circuit::compact).

use ccineud_codec_macros::{Decode as DeriveDecode, Encode as DeriveEncode};
use ccineud_util::id::Id;
use ccineud_util::set::Set;
use ccineud_util::slab::Slab;

use super::element::{ElementData, ElementOp};
use super::spec::ElementSpec;

/// One node of the netlist.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub struct Node {
    /// Terminals attached to this node, in ascending `(element, terminal)` order.
    pub terminals: Set<ElementTerminal>,
    /// Reference-point preference; only affects reference selection.
    /// Serialised with the netlist.
    pub is_prefered_reference: bool,
}

impl Default for Node {
    fn default() -> Self {
        Node {
            terminals: Set::new(),
            is_prefered_reference: false,
        }
    }
}

/// One element of the netlist.
#[derive(Clone, Debug, DeriveEncode, DeriveDecode)]
pub struct Element {
    /// Node of each terminal; `None` means "not connected yet" and is only
    /// legal between edits (the compiler instantiates a private node).
    pub terminals: Vec<Option<Id<Node>>>,
    /// Element parameters.
    pub data: ElementData,
}

impl Element {
    /// Number of terminals.
    pub fn terminal_count(&self) -> u32 {
        self.terminals.len() as u32
    }
}

/// A terminal of an element: the pair `(element, terminal index)`.
///
/// `terminal_id` is the index into `Element::terminals`; it is the identity of
/// the terminal inside its element.
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, DeriveEncode, DeriveDecode)]
pub struct ElementTerminal {
    /// Element the terminal belongs to.
    pub element_id: Id<Element>,
    /// Terminal index inside the element.
    pub terminal_id: u32,
}

impl ElementTerminal {
    /// Builds a terminal reference.
    #[inline]
    pub const fn new(element_id: Id<Element>, terminal_id: u32) -> Self {
        ElementTerminal {
            element_id,
            terminal_id,
        }
    }
}

/// Handle remapping returned by [`Netlist::compact`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Remap {
    /// Old node index -> new handle; `None` for a vacant slot.
    pub nodes: Vec<Option<Id<Node>>>,
    /// Old element index -> new handle; `None` for a vacant slot.
    pub elements: Vec<Option<Id<Element>>>,
}

impl Remap {
    /// Remapped node handle of an old index.
    pub fn node(&self, old_index: u32) -> Option<Id<Node>> {
        self.nodes.get(old_index as usize).copied().flatten()
    }

    /// Remapped element handle of an old index.
    pub fn element(&self, old_index: u32) -> Option<Id<Element>> {
        self.elements.get(old_index as usize).copied().flatten()
    }
}

/// The editable netlist.
#[derive(Clone, Debug, Default, DeriveEncode, DeriveDecode)]
pub struct Netlist {
    /// Node arena.
    pub(crate) nodes: Slab<Node>,
    /// Element arena.
    pub(crate) elements: Slab<Element>,
}

impl Netlist {
    /// Empty netlist.
    pub fn new() -> Netlist {
        Netlist::default()
    }

    /// Number of occupied node slots.
    pub fn node_count(&self) -> u32 {
        self.nodes.len()
    }

    /// Node of a live handle.
    pub fn node(&self, node: Id<Node>) -> Option<&Node> {
        self.nodes.get(node.index())
    }

    /// Element of a live handle.
    pub fn element(&self, element: Id<Element>) -> Option<&Element> {
        self.elements.get(element.index())
    }

    /// Occupied nodes in ascending slot order.
    pub fn iter_nodes(&self) -> impl Iterator<Item = (Id<Node>, &Node)> + '_ {
        self.nodes
            .iter()
            .map(|(index, node)| (Id::<Node>::new(index), node))
    }

    /// Occupied elements in ascending slot order.
    pub fn iter_elements(&self) -> impl Iterator<Item = (Id<Element>, &Element)> + '_ {
        self.elements
            .iter()
            .map(|(index, element)| (Id::<Element>::new(index), element))
    }

    /// Number of occupied element slots.
    pub fn element_count(&self) -> u32 {
        self.elements.len()
    }

    /// Adds a node with no terminals and no reference preference.
    pub fn add_node(&mut self) -> Id<Node> {
        Id::<Node>::new(self.nodes.insert(Node::default()))
    }

    /// Adds an element; the terminal table comes from the element's own
    /// declaration and all terminals start unconnected.
    ///
    /// Parameter ranges and terminal connections are *not* checked here; they
    /// are reported by the structural check at commit time.
    pub fn add_element(&mut self, data: ElementData) -> Id<Element> {
        let mut spec = ElementSpec::new();
        data.fill_element_spec(&mut spec);
        let terminals = vec![None; spec.terminals.len()];
        let index = self.elements.insert(Element { terminals, data });
        Id::<Element>::new(index)
    }

    /// Removes a node. It must carry no terminal.
    ///
    /// # Panics
    ///
    /// Panics when the handle is vacant or the node still carries terminals.
    /// Callers check both before editing (the node table and its terminal set
    /// are public), so this is a programming error rather than a data error.
    pub fn remove_node(&mut self, node: Id<Node>) {
        let value = self
            .nodes
            .get(node.index())
            .unwrap_or_else(|| panic!("node {node:?} is vacant"));
        assert!(
            value.terminals.is_empty(),
            "node {node:?} still carries terminals"
        );
        self.nodes.remove(node.index());
    }

    /// Removes an element and its reverse indices.
    ///
    /// # Panics
    ///
    /// Panics when the handle is vacant.
    pub fn remove_element(&mut self, element: Id<Element>) {
        let terminals = self
            .elements
            .get(element.index())
            .unwrap_or_else(|| panic!("element {element:?} is vacant"))
            .terminals
            .clone();
        for (terminal, slot) in terminals.iter().enumerate() {
            if let Some(node) = slot {
                if let Some(value) = self.nodes.get_mut(node.index()) {
                    value
                        .terminals
                        .remove(&ElementTerminal::new(element, terminal as u32));
                }
            }
        }
        self.elements.remove(element.index());
    }

    /// Replaces an element's parameters in place.
    ///
    /// The terminal count must not change; changing it requires removing and
    /// re-adding the element, so the compiled numbering and the state carry-over
    /// never have to reinterpret an existing terminal range.
    ///
    /// # Panics
    ///
    /// Panics when the handle is vacant or the new data declares a different
    /// terminal count. The caller checks both through [`ElementData::terminal_count`].
    pub fn replace_element_data(&mut self, element: Id<Element>, data: ElementData) {
        let old_count = self
            .elements
            .get(element.index())
            .unwrap_or_else(|| panic!("element {element:?} is vacant"))
            .terminals
            .len();
        let new_count = data.terminal_count() as usize;
        assert_eq!(
            old_count, new_count,
            "replacing element {element:?} changes its terminal count; remove and re-add it"
        );
        self.elements
            .get_mut(element.index())
            .expect("checked above")
            .data = data;
    }

    /// Sets the reference-point preference; returns whether it changed.
    ///
    /// # Panics
    ///
    /// Panics when the handle is vacant.
    pub fn set_preferred_reference(&mut self, node: Id<Node>, preferred: bool) -> bool {
        let value = self
            .nodes
            .get_mut(node.index())
            .unwrap_or_else(|| panic!("node {node:?} is vacant"));
        if value.is_prefered_reference == preferred {
            return false;
        }
        value.is_prefered_reference = preferred;
        true
    }

    /// Whether a node carries the reference preference.
    pub fn is_preferred_reference(&self, node: Id<Node>) -> bool {
        self.nodes
            .get(node.index())
            .map(|value| value.is_prefered_reference)
            .unwrap_or(false)
    }

    /// Connects a terminal to a node; the terminal must currently be free.
    ///
    /// # Panics
    ///
    /// Panics when the element or node handle is vacant, the terminal is out of
    /// range, or the terminal is already connected. Every one of those is
    /// visible in the public netlist before the call.
    pub fn connect(&mut self, element: Id<Element>, terminal: u32, node: Id<Node>) {
        assert!(
            self.nodes.get(node.index()).is_some(),
            "node {node:?} is vacant"
        );
        let value = self
            .elements
            .get_mut(element.index())
            .unwrap_or_else(|| panic!("element {element:?} is vacant"));
        let slot = value
            .terminals
            .get_mut(terminal as usize)
            .unwrap_or_else(|| panic!("element {element:?} has no terminal {terminal}"));
        assert!(
            slot.is_none(),
            "terminal {terminal} of element {element:?} is already connected"
        );
        *slot = Some(node);
        self.nodes
            .get_mut(node.index())
            .expect("node existence checked above")
            .terminals
            .insert(ElementTerminal::new(element, terminal));
    }

    /// Disconnects a terminal that is connected to `node`.
    ///
    /// # Panics
    ///
    /// Panics when the element handle is vacant, the terminal is out of range,
    /// or the terminal is not connected to `node`.
    pub fn disconnect(&mut self, element: Id<Element>, terminal: u32, node: Id<Node>) {
        let value = self
            .elements
            .get_mut(element.index())
            .unwrap_or_else(|| panic!("element {element:?} is vacant"));
        let slot = value
            .terminals
            .get_mut(terminal as usize)
            .unwrap_or_else(|| panic!("element {element:?} has no terminal {terminal}"));
        assert_eq!(
            *slot,
            Some(node),
            "terminal {terminal} of element {element:?} is not connected to {node:?}"
        );
        *slot = None;
        if let Some(value) = self.nodes.get_mut(node.index()) {
            value
                .terminals
                .remove(&ElementTerminal::new(element, terminal));
        }
    }

    /// Node attached to one terminal, if any.
    pub fn terminal_node(&self, element: Id<Element>, terminal: u32) -> Option<Id<Node>> {
        self.elements
            .get(element.index())
            .and_then(|value| value.terminals.get(terminal as usize).copied().flatten())
    }

    /// Compacts both arenas and rewrites every handle.
    ///
    /// Returns the old-index -> new-handle map. The caller must replace all
    /// handles it holds: handles carry no generation counter, so a handle not
    /// covered by the map may silently address another object.
    pub fn compact(&mut self) -> Remap {
        let node_map_raw = self.nodes.compact();
        let element_map_raw = self.elements.compact();

        let node_map: Vec<Option<Id<Node>>> = node_map_raw
            .iter()
            .map(|entry| entry.map(Id::<Node>::new))
            .collect();
        let element_map: Vec<Option<Id<Element>>> = element_map_raw
            .iter()
            .map(|entry| entry.map(Id::<Element>::new))
            .collect();

        for (_, element) in self.elements.iter_mut() {
            for node in element.terminals.iter_mut().flatten() {
                *node =
                    node_map[node.index() as usize].expect("terminal points at an occupied node");
            }
        }

        for (_, node) in self.nodes.iter_mut() {
            let mut rebuilt = Set::new();
            for terminal in node.terminals.iter() {
                let element = element_map[terminal.element_id.index() as usize]
                    .expect("reverse index points at an occupied element");
                rebuilt.insert(ElementTerminal::new(element, terminal.terminal_id));
            }
            node.terminals = rebuilt;
        }

        Remap {
            nodes: node_map,
            elements: element_map,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Element, ElementTerminal, Netlist, Node};
    use crate::model::ElementData;
    use ccineud_util::id::Id;

    fn resistor_netlist() -> (Netlist, Id<Node>, Id<Node>, Id<Element>) {
        let mut netlist = Netlist::new();
        let a = netlist.add_node();
        let b = netlist.add_node();
        let element = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(element, 0, a);
        netlist.connect(element, 1, b);
        (netlist, a, b, element)
    }

    #[test]
    fn add_connect_disconnect_keeps_indices_consistent() {
        let (mut netlist, a, b, element) = resistor_netlist();
        assert_eq!(
            netlist.nodes.get(a.index()).unwrap().terminals.as_slice(),
            &[ElementTerminal::new(element, 0)]
        );
        assert_eq!(netlist.terminal_node(element, 1), Some(b));
        netlist.disconnect(element, 1, b);
        assert_eq!(netlist.terminal_node(element, 1), None);
        assert!(netlist.nodes.get(b.index()).unwrap().terminals.is_empty());
        netlist.disconnect(element, 0, a);
        netlist.remove_node(b);
        netlist.remove_node(a);
        assert_eq!(netlist.node_count(), 0);
    }

    #[test]
    #[should_panic(expected = "is already connected")]
    fn connecting_a_connected_terminal_panics() {
        let (mut netlist, _, b, element) = resistor_netlist();
        netlist.connect(element, 0, b);
    }

    #[test]
    #[should_panic(expected = "is not connected to")]
    fn disconnecting_a_terminal_from_the_wrong_node_panics() {
        let (mut netlist, _, b, element) = resistor_netlist();
        netlist.disconnect(element, 0, b);
    }

    #[test]
    #[should_panic(expected = "has no terminal 5")]
    fn connecting_an_out_of_range_terminal_panics() {
        let (mut netlist, a, _, element) = resistor_netlist();
        netlist.connect(element, 5, a);
    }

    #[test]
    #[should_panic(expected = "still carries terminals")]
    fn remove_node_requires_empty_terminals() {
        let (mut netlist, a, _, _) = resistor_netlist();
        netlist.remove_node(a);
    }

    #[test]
    #[should_panic(expected = "is vacant")]
    fn removing_a_vacant_element_panics() {
        let (mut netlist, _, _, element) = resistor_netlist();
        netlist.remove_element(element);
        netlist.remove_element(element);
    }

    #[test]
    fn preferred_reference_round_trip() {
        let mut netlist = Netlist::new();
        let node = netlist.add_node();
        assert!(!netlist.is_preferred_reference(node));
        assert!(netlist.set_preferred_reference(node, true));
        assert!(netlist.is_preferred_reference(node));
        assert!(!netlist.set_preferred_reference(node, true));
        let removed = netlist.add_node();
        netlist.remove_node(removed);
    }

    #[test]
    #[should_panic(expected = "is vacant")]
    fn preferring_a_vacant_node_panics() {
        let mut netlist = Netlist::new();
        let removed = netlist.add_node();
        netlist.remove_node(removed);
        netlist.set_preferred_reference(removed, true);
    }

    #[test]
    fn compact_remaps_handles() {
        let (mut netlist, a, b, element) = resistor_netlist();
        // Leave a hole at node 0 and element 0 by rebuilding around them.
        netlist.remove_element(element);
        netlist.remove_node(a);
        let remap = netlist.compact();
        assert_eq!(remap.nodes.len(), 2);
        assert_eq!(remap.nodes[0], None);
        assert_eq!(remap.nodes[1], Some(Id::<Node>::new(0)));
        assert_eq!(remap.elements, vec![None]);
        assert_eq!(netlist.nodes.len(), 1);
        assert!(netlist.nodes.get(0).is_some());
        let _ = b;
    }

    #[test]
    fn replace_element_data_requires_same_terminals() {
        let (mut netlist, _, _, element) = resistor_netlist();
        netlist.replace_element_data(element, ElementData::resistor(2.0));
        let _ = netlist.element(element).expect("alive");
    }

    #[test]
    #[should_panic(expected = "changes its terminal count")]
    fn replacing_element_data_with_another_terminal_count_panics() {
        let (mut netlist, _, _, element) = resistor_netlist();
        let mutual = crate::linalg::Mat::from_rows(&[&[1.0, 0.0], &[0.0, 1.0]]).unwrap();
        netlist.replace_element_data(element, ElementData::mutual_network(vec![0.0], 1.0, mutual));
    }
}
