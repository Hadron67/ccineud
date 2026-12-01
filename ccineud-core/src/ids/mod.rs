//! Integer handles and the slot containers that own the objects they index.
//!
//! Handles are plain slot indices into a [`Slab`]; they carry no generation.
//! Deleting an object and then inserting a new one may reuse the slot, so an
//! old handle can silently address the new object. Lifetime bookkeeping is the
//! caller's job (see the "约定" section of `doc/ccineud-core.md`).
//!
//! [`Slab`] and [`Entry`] live in `ccineud-util` (shared with the game crates)
//! and are re-exported here, next to the handle types that index them.

mod set;

pub use ccineud_util::{Entry, Slab};
pub use set::Set;

use core::fmt;

/// Handle of a node in the netlist arena.
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct NodeId {
    /// Slot index in [`crate::model::Netlist::nodes`].
    pub index: u32,
}

impl NodeId {
    /// Builds a handle from a raw slot index.
    #[inline]
    pub const fn new(index: u32) -> Self {
        NodeId { index }
    }

    /// Raw slot index.
    #[inline]
    pub const fn index(self) -> u32 {
        self.index
    }
}

impl fmt::Debug for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NodeId({})", self.index)
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "node#{}", self.index)
    }
}

/// Handle of an element in the netlist arena.
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct ElementId {
    /// Slot index in [`crate::model::Netlist::elements`].
    pub index: u32,
}

impl ElementId {
    /// Builds a handle from a raw slot index.
    #[inline]
    pub const fn new(index: u32) -> Self {
        ElementId { index }
    }

    /// Raw slot index.
    #[inline]
    pub const fn index(self) -> u32 {
        self.index
    }
}

impl fmt::Debug for ElementId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ElementId({})", self.index)
    }
}

impl fmt::Display for ElementId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "element#{}", self.index)
    }
}

/// A terminal of an element: the pair `(element, terminal index)`.
///
/// `terminal_id` is the index into `Element::terminals`; it is the identity of
/// the terminal inside its element.
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct ElementTerminal {
    /// Element the terminal belongs to.
    pub element_id: ElementId,
    /// Terminal index inside the element.
    pub terminal_id: u32,
}

impl ElementTerminal {
    /// Builds a terminal reference.
    #[inline]
    pub const fn new(element_id: ElementId, terminal_id: u32) -> Self {
        ElementTerminal {
            element_id,
            terminal_id,
        }
    }
}
