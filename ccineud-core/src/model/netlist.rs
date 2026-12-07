//! The editable netlist: nodes, elements and their two-way index.
//!
//! `Netlist` is pure data: nodes and elements live in slabs, terminals are
//! `Option<NodeId>` (an unconnected terminal is instantiated as a private node
//! at compile time). Every edit method only checks its own local preconditions;
//! structural checks and recompilation are deferred to `finish_edits` on the
//! `Circuit`.

use crate::diag::Code;
use crate::ids::{ElementId, ElementTerminal, NodeId, Set};
use ccineud_util::slab::Slab;

use super::element::{ElementData, ElementOp};
use super::spec::ElementSpec;

/// One node of the netlist.
#[derive(Clone, Debug, PartialEq)]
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
#[derive(Clone, Debug)]
pub struct Element {
    /// Node of each terminal; `None` means "not connected yet" and is only
    /// legal between edits (the compiler instantiates a private node).
    pub terminals: Vec<Option<NodeId>>,
    /// Element parameters.
    pub data: ElementData,
}

impl Element {
    /// Number of terminals.
    pub fn terminal_count(&self) -> u32 {
        self.terminals.len() as u32
    }
}

/// Handle remapping returned by [`Netlist::compact`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Remap {
    /// Old node index -> new handle; `None` for a vacant slot.
    pub nodes: Vec<Option<NodeId>>,
    /// Old element index -> new handle; `None` for a vacant slot.
    pub elements: Vec<Option<ElementId>>,
}

impl Remap {
    /// Remapped node handle of an old index.
    pub fn node(&self, old_index: u32) -> Option<NodeId> {
        self.nodes.get(old_index as usize).copied().flatten()
    }

    /// Remapped element handle of an old index.
    pub fn element(&self, old_index: u32) -> Option<ElementId> {
        self.elements.get(old_index as usize).copied().flatten()
    }
}

/// Local precondition failure of an edit method.
///
/// These are method-level preconditions, not structural checks; the `Circuit`
/// turns them into diagnostics.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ModelError {
    /// Node handle is out of range or points at a vacant slot.
    NodeVacant,
    /// Element handle is out of range or points at a vacant slot.
    ElementVacant,
    /// Terminal index out of range for the element's current declaration.
    TerminalOutOfRange,
    /// The terminal is already connected.
    TerminalAlreadyConnected,
    /// The terminal is not connected, or to a different node.
    TerminalNotConnected,
    /// The node still carries terminals; disconnect them first.
    NodeNotEmpty,
    /// The new element data declares a different terminal count.
    TerminalCountChanged,
}

impl ModelError {
    /// Stable diagnostic code.
    pub fn code(self) -> Code {
        match self {
            ModelError::NodeVacant => Code::NodeVacant,
            ModelError::ElementVacant => Code::ElementVacant,
            ModelError::TerminalOutOfRange => Code::TerminalOutOfRange,
            ModelError::TerminalAlreadyConnected => Code::TerminalAlreadyConnected,
            ModelError::TerminalNotConnected => Code::TerminalNotConnected,
            ModelError::NodeNotEmpty => Code::NodeNotEmpty,
            ModelError::TerminalCountChanged => Code::TerminalCountChanged,
        }
    }
}

/// The editable netlist.
#[derive(Clone, Debug, Default)]
pub struct Netlist {
    /// Node arena.
    pub nodes: Slab<Node>,
    /// Element arena.
    pub elements: Slab<Element>,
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

    /// Number of occupied element slots.
    pub fn element_count(&self) -> u32 {
        self.elements.len()
    }

    /// Adds a node with no terminals and no reference preference.
    pub fn add_node(&mut self) -> NodeId {
        NodeId::new(self.nodes.insert(Node::default()))
    }

    /// Adds an element; the terminal table comes from the element's own
    /// declaration and all terminals start unconnected.
    ///
    /// Parameter ranges and terminal connections are *not* checked here; they
    /// are reported by the structural check at commit time.
    pub fn add_element(&mut self, data: ElementData) -> ElementId {
        let mut spec = ElementSpec::new();
        data.fill_element_spec(&mut spec);
        let terminals = vec![None; spec.terminals.len()];
        let index = self.elements.insert(Element { terminals, data });
        ElementId::new(index)
    }

    /// Removes a node. It must carry no terminal.
    pub fn remove_node(&mut self, node: NodeId) -> Result<(), ModelError> {
        match self.nodes.get(node.index) {
            None => return Err(ModelError::NodeVacant),
            Some(value) if !value.terminals.is_empty() => return Err(ModelError::NodeNotEmpty),
            Some(_) => {}
        }
        self.nodes.remove(node.index);
        Ok(())
    }

    /// Removes an element and its reverse indices.
    pub fn remove_element(&mut self, element: ElementId) -> Result<(), ModelError> {
        let terminals = match self.elements.get(element.index) {
            None => return Err(ModelError::ElementVacant),
            Some(value) => value.terminals.clone(),
        };
        for (terminal, slot) in terminals.iter().enumerate() {
            if let Some(node) = slot {
                if let Some(value) = self.nodes.get_mut(node.index) {
                    value
                        .terminals
                        .remove(&ElementTerminal::new(element, terminal as u32));
                }
            }
        }
        self.elements.remove(element.index);
        Ok(())
    }

    /// Replaces an element's parameters in place.
    ///
    /// The terminal count must not change; changing it requires removing and
    /// re-adding the element (the architecture document's rule).
    pub fn replace_element_data(
        &mut self,
        element: ElementId,
        data: ElementData,
    ) -> Result<(), ModelError> {
        let old_count = match self.elements.get(element.index) {
            None => return Err(ModelError::ElementVacant),
            Some(value) => value.terminals.len(),
        };
        let new_count = data.terminal_count() as usize;
        if old_count != new_count {
            return Err(ModelError::TerminalCountChanged);
        }
        self.elements
            .get_mut(element.index)
            .expect("checked above")
            .data = data;
        Ok(())
    }

    /// Sets the reference-point preference; returns whether it changed.
    pub fn set_preferred_reference(
        &mut self,
        node: NodeId,
        preferred: bool,
    ) -> Result<bool, ModelError> {
        let value = self
            .nodes
            .get_mut(node.index)
            .ok_or(ModelError::NodeVacant)?;
        if value.is_prefered_reference == preferred {
            return Ok(false);
        }
        value.is_prefered_reference = preferred;
        Ok(true)
    }

    /// Whether a node carries the reference preference.
    pub fn is_preferred_reference(&self, node: NodeId) -> bool {
        self.nodes
            .get(node.index)
            .map(|value| value.is_prefered_reference)
            .unwrap_or(false)
    }

    /// Connects a terminal to a node; the terminal must currently be free.
    pub fn connect(
        &mut self,
        element: ElementId,
        terminal: u32,
        node: NodeId,
    ) -> Result<(), ModelError> {
        if self.nodes.get(node.index).is_none() {
            return Err(ModelError::NodeVacant);
        }
        let value = self
            .elements
            .get_mut(element.index)
            .ok_or(ModelError::ElementVacant)?;
        let slot = value
            .terminals
            .get_mut(terminal as usize)
            .ok_or(ModelError::TerminalOutOfRange)?;
        if slot.is_some() {
            return Err(ModelError::TerminalAlreadyConnected);
        }
        *slot = Some(node);
        self.nodes
            .get_mut(node.index)
            .expect("node existence checked above")
            .terminals
            .insert(ElementTerminal::new(element, terminal));
        Ok(())
    }

    /// Disconnects a terminal that is connected to `node`.
    pub fn disconnect(
        &mut self,
        element: ElementId,
        terminal: u32,
        node: NodeId,
    ) -> Result<(), ModelError> {
        let value = self
            .elements
            .get_mut(element.index)
            .ok_or(ModelError::ElementVacant)?;
        let slot = value
            .terminals
            .get_mut(terminal as usize)
            .ok_or(ModelError::TerminalOutOfRange)?;
        if *slot != Some(node) {
            return Err(ModelError::TerminalNotConnected);
        }
        *slot = None;
        if let Some(value) = self.nodes.get_mut(node.index) {
            value
                .terminals
                .remove(&ElementTerminal::new(element, terminal));
        }
        Ok(())
    }

    /// Node attached to one terminal, if any.
    pub fn terminal_node(&self, element: ElementId, terminal: u32) -> Option<NodeId> {
        self.elements
            .get(element.index)
            .and_then(|value| value.terminals.get(terminal as usize).copied().flatten())
    }

    /// Terminal count of an element, if the handle is alive.
    pub fn terminal_count(&self, element: ElementId) -> Option<u32> {
        self.elements
            .get(element.index)
            .map(|value| value.terminals.len() as u32)
    }

    /// Compacts both arenas and rewrites every handle.
    ///
    /// Returns the old-index -> new-handle map. The caller must replace all
    /// handles it holds: handles carry no generation counter, so a handle not
    /// covered by the map may silently address another object.
    pub fn compact(&mut self) -> Remap {
        let node_map_raw = self.nodes.compact();
        let element_map_raw = self.elements.compact();

        let node_map: Vec<Option<NodeId>> = node_map_raw
            .iter()
            .map(|entry| entry.map(NodeId::new))
            .collect();
        let element_map: Vec<Option<ElementId>> = element_map_raw
            .iter()
            .map(|entry| entry.map(ElementId::new))
            .collect();

        for (_, element) in self.elements.iter_mut() {
            for node in element.terminals.iter_mut().flatten() {
                *node = node_map[node.index as usize].expect("terminal points at an occupied node");
            }
        }

        for (_, node) in self.nodes.iter_mut() {
            let mut rebuilt = Set::new();
            for terminal in node.terminals.iter() {
                let element = element_map[terminal.element_id.index as usize]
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
    use super::{ElementId, ElementTerminal, ModelError, Netlist, NodeId};
    use crate::model::ElementData;

    fn netlist_with_resistor() -> (Netlist, NodeId, NodeId, ElementId) {
        let mut netlist = Netlist::new();
        let a = netlist.add_node();
        let b = netlist.add_node();
        let element = netlist.add_element(ElementData::resistor(1.0));
        netlist.connect(element, 0, a).unwrap();
        netlist.connect(element, 1, b).unwrap();
        (netlist, a, b, element)
    }

    #[test]
    fn add_connect_disconnect_keeps_indices_consistent() {
        let (mut netlist, a, b, element) = netlist_with_resistor();
        assert_eq!(
            netlist.nodes.get(a.index).unwrap().terminals.as_slice(),
            &[ElementTerminal::new(element, 0)]
        );
        assert_eq!(netlist.terminal_node(element, 1), Some(b));
        assert_eq!(
            netlist.connect(element, 0, b),
            Err(ModelError::TerminalAlreadyConnected)
        );
        assert_eq!(
            netlist.disconnect(element, 0, b),
            Err(ModelError::TerminalNotConnected)
        );
        netlist.disconnect(element, 1, b).unwrap();
        assert_eq!(netlist.terminal_node(element, 1), None);
        assert!(netlist.nodes.get(b.index).unwrap().terminals.is_empty());
        assert_eq!(
            netlist.connect(element, 5, a),
            Err(ModelError::TerminalOutOfRange)
        );
        netlist.disconnect(element, 0, a).unwrap();
        netlist.remove_node(b).unwrap();
        netlist.remove_node(a).unwrap();
        assert_eq!(netlist.node_count(), 0);
    }

    #[test]
    fn remove_node_requires_empty_terminals() {
        let (mut netlist, a, _, element) = netlist_with_resistor();
        assert_eq!(netlist.remove_node(a), Err(ModelError::NodeNotEmpty));
        netlist.remove_element(element).unwrap();
        netlist.remove_node(a).unwrap();
        assert_eq!(netlist.element_count(), 0);
        assert_eq!(
            netlist.remove_element(element),
            Err(ModelError::ElementVacant)
        );
    }

    #[test]
    fn preferred_reference_round_trip() {
        let mut netlist = Netlist::new();
        let node = netlist.add_node();
        assert!(!netlist.is_preferred_reference(node));
        assert_eq!(netlist.set_preferred_reference(node, true), Ok(true));
        assert!(netlist.is_preferred_reference(node));
        assert_eq!(netlist.set_preferred_reference(node, true), Ok(false));
        let removed = netlist.add_node();
        netlist.remove_node(removed).unwrap();
        assert_eq!(
            netlist.set_preferred_reference(removed, true),
            Err(ModelError::NodeVacant)
        );
    }

    #[test]
    fn compact_remaps_handles() {
        let (mut netlist, a, b, element) = netlist_with_resistor();
        // Leave a hole at node 0 and element 0 by rebuilding around them.
        netlist.remove_element(element).unwrap();
        netlist.remove_node(a).unwrap();
        let remap = netlist.compact();
        assert_eq!(remap.nodes.len(), 2);
        assert_eq!(remap.nodes[0], None);
        assert_eq!(remap.nodes[1], Some(NodeId::new(0)));
        assert_eq!(remap.elements, vec![None]);
        assert_eq!(netlist.nodes.len(), 1);
        assert!(netlist.nodes.get(0).is_some());
        let _ = b;
    }

    #[test]
    fn replace_element_data_requires_same_terminals() {
        let (mut netlist, _, _, element) = netlist_with_resistor();
        netlist
            .replace_element_data(element, ElementData::resistor(2.0))
            .unwrap();
        let mutual = crate::linalg::Mat::from_rows(&[&[1.0, 0.0], &[0.0, 1.0]]).unwrap();
        assert_eq!(
            netlist
                .replace_element_data(element, ElementData::mutual_network(vec![0.0], 1.0, mutual)),
            Err(ModelError::TerminalCountChanged)
        );
    }
}
