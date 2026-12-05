//! Core-handle to model-subject mapping for diagnostics and alarms.
//!
//! Core diagnostics point at netlist handles (`ElementId`, `NodeId`); the
//! renderer only knows `ObjId`-based subjects. The binding table is the reverse
//! index: a core part belongs to one model element or line group, and an
//! internal network belongs to one element. Handles that the binding table does
//! not know (the two global nodes, stale handles) map to nothing instead of
//! guessing.

use ccineud_common::proto::Subject;
use ccineud_core::diag::Diagnostic;
use ccineud_core::ids::{ElementId, NodeId};

use crate::assemble::{Assembly, NodeKey, PartKey};
use crate::model::WorldModel;

/// The model subjects a core diagnostic points at, sorted and deduplicated.
pub fn diagnostic_subjects(
    model: &WorldModel,
    assembly: &Assembly,
    diagnostic: &Diagnostic,
) -> Vec<Subject> {
    let mut subjects: Vec<Subject> = Vec::new();
    for element in &diagnostic.elements {
        if let Some(subject) = element_subject(model, assembly, *element) {
            subjects.push(subject);
        }
    }
    for node in &diagnostic.nodes {
        if let Some(subject) = node_subject(model, assembly, *node) {
            subjects.push(subject);
        }
    }
    subjects.sort_by_key(subject_key);
    subjects.dedup();
    subjects
}

/// The subject of one core element handle: its owning model element, or the
/// lead line of the owning line group.
pub fn element_subject(
    model: &WorldModel,
    assembly: &Assembly,
    element: ElementId,
) -> Option<Subject> {
    for unit in &assembly.binding.units {
        for (key, handle) in &unit.parts {
            if *handle != element {
                continue;
            }
            return match *key {
                PartKey::Prim { element, .. } => {
                    model.element_id(element).map(Subject::Element)
                }
                PartKey::LineGroupPart { group, .. } => {
                    model.line_id(group).map(Subject::Line)
                }
            };
        }
    }
    None
}

/// The subject of one core node handle, if it is a model-owned network.
pub fn node_subject(model: &WorldModel, assembly: &Assembly, node: NodeId) -> Option<Subject> {
    if node.index() == assembly.binding.earth || node.index() == assembly.binding.ground {
        return None;
    }
    for unit in &assembly.binding.units {
        for (key, handle) in &unit.nodes {
            if *handle != node {
                continue;
            }
            return match *key {
                NodeKey::ElementDefNet { element, .. } => {
                    model.element_id(element).map(Subject::Element)
                }
            };
        }
    }
    None
}

fn subject_key(subject: &Subject) -> (u8, u64) {
    match subject {
        Subject::System => (0, 0),
        Subject::Element(object) => (1, object.0),
        Subject::Pin(object) => (2, object.0),
        Subject::Line(object) => (3, object.0),
    }
}
