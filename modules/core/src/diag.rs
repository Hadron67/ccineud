//! Check diagnostics.
//!
//! This module only holds the records the structural check produces. Errors
//! that abort an API call live with the operation that can fail
//! (`world`, `run`, `solve`, `interface`, `config`); a check result is always a
//! list, because one pass reports every problem it can find and the UI
//! highlights each target handle.
//!
//! Codes are deliberately coarse: the UI localises by category and the
//! `message` carries the concrete reason. New categories may be appended, but
//! the existing ones keep their meaning.
//!
//! # Contract
//!
//! * A diagnostic lists every node and element the caller should highlight; a
//!   problem of one element reports that element.
//! * `message` is a non-empty English fallback with the specific reason. The UI
//!   does not parse it; it localizes `code` and may show the message as a
//!   fallback.
//! * A check never stops at the first problem: `load`, `finish_edits` and
//!   `compact` fail with the whole list and change nothing.
//! * Diagnostics are produced only by the structural check and the
//!   initial-value plan validation. The core produces no run-time warnings;
//!   limits and saturation are interpreted by the upper layer from the declared
//!   output columns.
//!
//! The categories map to the check families:
//!
//! | code | typical cause |
//! |:--|:--|
//! | [`IssueCode::InvalidParameter`] | a declared scalar is out of range or not finite |
//! | [`IssueCode::InvalidElement`] | the declaration cannot be expanded, plan rows/terms disagree, measurements are inconsistent |
//! | [`IssueCode::InvalidConnection`] | vacant handle, terminal out of range, two-way index mismatch |
//! | [`IssueCode::InvalidTopology`] | floating potential, ideal-voltage-source loop, zero-impedance loop |
//! | [`IssueCode::InvalidInitialValue`] | an initial-value entry has an invalid target/segment/index |
//! | [`IssueCode::UndeclaredChannel`] | a non-zero initial value on a channel not declared in `InitialPlan::channels` |

use crate::model::{Element, Node};
use ccineud_util::id::Id;

/// Category of one structural-check issue.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum IssueCode {
    /// A declared parameter is out of range or not finite.
    InvalidParameter,
    /// An element declaration cannot be built or contradicts its own data,
    /// including measurements and assembly plans.
    InvalidElement,
    /// A handle or terminal reference is vacant or inconsistent.
    InvalidConnection,
    /// The circuit topology cannot be solved (floating potentials, loops of
    /// ideal voltage sources or zero-impedance edges).
    InvalidTopology,
    /// One initial-value entry is invalid.
    InvalidInitialValue,
    /// A non-zero initial value targets a channel the plan did not declare.
    UndeclaredChannel,
}

/// One issue found by the structural check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// Coarse, stable category; the UI localises by this.
    pub code: IssueCode,
    /// Nodes to highlight.
    pub nodes: Vec<Id<Node>>,
    /// Elements to highlight.
    pub elements: Vec<Id<Element>>,
    /// English fallback with the concrete reason; never empty.
    pub message: String,
}

impl Diagnostic {
    /// Builds a diagnostic; every diagnostic carries a fallback message.
    pub fn new(code: IssueCode, message: impl Into<String>) -> Diagnostic {
        Diagnostic {
            code,
            nodes: Vec::new(),
            elements: Vec::new(),
            message: message.into(),
        }
    }

    /// Adds a node to highlight.
    pub fn with_node(mut self, node: Id<Node>) -> Diagnostic {
        self.nodes.push(node);
        self
    }

    /// Adds an element to highlight.
    pub fn with_element(mut self, element: Id<Element>) -> Diagnostic {
        self.elements.push(element);
        self
    }

    /// Adds several elements to highlight.
    pub fn with_elements(mut self, elements: impl IntoIterator<Item = Id<Element>>) -> Diagnostic {
        self.elements.extend(elements);
        self
    }
}

/// A list of check issues.
///
/// This is the result of the check entry points and the payload of the
/// compile/commit errors; it is not a general-purpose error type.
pub type Diagnostics = Vec<Diagnostic>;

#[cfg(test)]
mod tests {
    use super::{Diagnostic, IssueCode};
    use crate::model::{Element, Node};
    use ccineud_util::id::Id;

    #[test]
    fn diagnostics_carry_their_targets_and_message() {
        let diagnostic = Diagnostic::new(IssueCode::InvalidParameter, "r is not finite")
            .with_node(Id::<Node>::new(1))
            .with_element(Id::<Element>::new(2));
        assert_eq!(diagnostic.code, IssueCode::InvalidParameter);
        assert_eq!(diagnostic.nodes, [Id::<Node>::new(1)]);
        assert_eq!(diagnostic.elements, [Id::<Element>::new(2)]);
        assert_eq!(diagnostic.message, "r is not finite");
    }
}
