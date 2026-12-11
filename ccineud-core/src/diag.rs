//! Check diagnostics and run-time warnings.
//!
//! This module only holds records that the boundary layer displays: the issues
//! found by the structural check and the typed warnings raised while running.
//! Errors that abort an API call live with the operation that can fail
//! (`world`, `run`, `solve`, `interface`, `config`); a check result is always a
//! list, because one pass reports every problem it can find and the UI
//! highlights each target handle.
//!
//! Codes are deliberately coarse: the UI localises by category and the
//! `message` carries the concrete reason. New categories may be appended, but
//! the existing ones keep their meaning.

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

/// Kind of one run-time warning.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum WarningKind {
    /// A limiter is pinned at its bound.
    LimitSaturated,
    /// A step was rejected and retried with a smaller step size.
    StepRejected,
    /// The reference-frequency update had no reporting element.
    FrequencyUpdateSkipped,
}

impl WarningKind {
    /// English fallback message.
    pub fn message(self) -> &'static str {
        match self {
            WarningKind::LimitSaturated => "a limiter is pinned at its bound",
            WarningKind::StepRejected => "a step was rejected and retried with a smaller step",
            WarningKind::FrequencyUpdateSkipped => {
                "the reference frequency was not updated: no element reports one"
            }
        }
    }
}

/// One run-time warning, optionally attributed to an element.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    /// What happened.
    pub kind: WarningKind,
    /// Element that caused it, when the warning belongs to one.
    pub element: Option<Id<Element>>,
}

impl Warning {
    /// Builds a warning without a target.
    pub const fn new(kind: WarningKind) -> Warning {
        Warning {
            kind,
            element: None,
        }
    }

    /// Attributes the warning to an element.
    #[must_use]
    pub fn with_element(mut self, element: Id<Element>) -> Warning {
        self.element = Some(element);
        self
    }
}

impl std::fmt::Display for Warning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.kind.message())
    }
}

#[cfg(test)]
mod tests {
    use super::{Diagnostic, IssueCode, Warning, WarningKind};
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

    #[test]
    fn warnings_have_fallback_messages() {
        for kind in [
            WarningKind::LimitSaturated,
            WarningKind::StepRejected,
            WarningKind::FrequencyUpdateSkipped,
        ] {
            assert!(!kind.message().is_empty());
            assert_eq!(Warning::new(kind).to_string(), kind.message());
        }
        let warning = Warning::new(WarningKind::StepRejected).with_element(Id::<Element>::new(3));
        assert_eq!(warning.element, Some(Id::<Element>::new(3)));
    }
}
