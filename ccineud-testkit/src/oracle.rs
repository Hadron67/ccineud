//! Model and assembly invariants used by the integration tests.
//!
//! The checks mirror the `INV-MODEL`/`INV-ASM` tables: object-id uniqueness and
//! reverse-index closure, reference closure (ports, taps, lines, routes and
//! bundle members), pin ownership and map-anchor rules, and the ownership-table
//! report. They run on the product read-only view, never on private fields.

use std::collections::BTreeSet;

use ccineud_main::id::ObjSlot;
use ccineud_main::model::{BundleMember, PortRef, RouteNode};
use ccineud_main::session::GameSession;

/// Panics with the first violated model invariant.
pub fn assert_session_invariants(session: &GameSession) {
    let model = &session.world.model;
    let mut problems: Vec<String> = Vec::new();

    // INV-MODEL-01/03: unique ids and a closed reverse index.
    let mut ids: BTreeSet<ccineud_common::proto::ObjId> = BTreeSet::new();
    let mut arena_count = 0usize;
    for (handle, _) in model.elements() {
        arena_count += 1;
        check_id(model, model.element_id(handle), &mut ids, "element", &mut problems);
    }
    for (handle, _) in model.lines() {
        arena_count += 1;
        check_id(model, model.line_id(handle), &mut ids, "line", &mut problems);
    }
    for (handle, _) in model.props() {
        arena_count += 1;
        check_id(model, model.prop_id(handle), &mut ids, "prop", &mut problems);
    }
    for (handle, _) in model.pins() {
        arena_count += 1;
        check_id(model, model.pin_id(handle), &mut ids, "pin", &mut problems);
    }
    for (handle, _) in model.bundles() {
        arena_count += 1;
        check_id(model, model.bundle_id(handle), &mut ids, "bundle", &mut problems);
    }
    if arena_count != model.objects.len() {
        problems.push(format!(
            "objects index has {} entries for {arena_count} objects",
            model.objects.len()
        ));
    }

    // INV-MODEL-04/05: references and pin ownership.
    for (handle, element) in model.elements() {
        for (index, pin) in element.ports.iter().enumerate() {
            match model.pin(*pin) {
                None => problems.push(format!("element {:?} port pin is missing", handle)),
                Some(pin) => {
                    if pin.owner != handle {
                        problems.push("a port pin names another owner".to_owned());
                    }
                    if pin.at != PortRef::Port(index as u16) {
                        problems.push("a port pin has the wrong port index".to_owned());
                    }
                    if pin.map.is_none() {
                        problems.push("a fixed port has no map anchor".to_owned());
                    }
                }
            }
        }
        for pin in &element.taps {
            match model.pin(*pin) {
                None => problems.push("a tap pin is missing".to_owned()),
                Some(pin) => {
                    if pin.owner != handle {
                        problems.push("a tap pin names another owner".to_owned());
                    }
                    if !matches!(pin.at, PortRef::TapNet(_)) {
                        problems.push("a tap pin is not a tap".to_owned());
                    }
                    if pin.map.is_some() {
                        problems.push("a tap pin has a map anchor".to_owned());
                    }
                }
            }
        }
        if let Some(bundle) = element.bundle {
            if model.bundle(bundle).is_none() {
                problems.push("an element names a missing bundle".to_owned());
            }
        }
    }

    for (handle, line) in model.lines() {
        let a = model.pin(line.a);
        let b = model.pin(line.b);
        match (a, b) {
            (Some(a), Some(b)) => {
                if a.owner == b.owner {
                    problems.push(format!("line {:?} joins one element", handle));
                }
                if line.a == line.b {
                    problems.push(format!("line {:?} is a self loop", handle));
                }
            }
            _ => problems.push(format!("line {:?} names a missing pin", handle)),
        }
        let mut towers = BTreeSet::new();
        for node in &line.route {
            if let RouteNode::Tower { tower, route_port } = node {
                if !towers.insert(*tower) {
                    problems.push("a line visits the same tower twice".to_owned());
                }
                match model.element(*tower) {
                    None => problems.push("a line names a missing tower".to_owned()),
                    Some(element) => {
                        if session
                            .registry
                            .element_def(element.def)
                            .map(|def| !def.is_structure())
                            .unwrap_or(true)
                        {
                            problems.push("a line routes through an electrical element".to_owned());
                        }
                        if *route_port as usize >= element.route_ports.len() {
                            problems.push("a route port is out of range".to_owned());
                        }
                    }
                }
            }
        }
        if !line.length_km.is_finite() || line.length_km < 0.0 {
            problems.push("a line has an invalid length".to_owned());
        }
    }

    for (handle, prop) in model.props() {
        if prop.placement.0.is_empty() {
            problems.push(format!("prop {:?} has an empty footprint", handle));
        }
    }

    for (handle, bundle) in model.bundles() {
        for member in &bundle.members {
            let valid = match member {
                BundleMember::Element(handle) => model.element(*handle).is_some(),
                BundleMember::Line(handle) => model.line(*handle).is_some(),
                BundleMember::Pin(handle) => model.pin(*handle).is_some(),
            };
            if !valid {
                problems.push(format!("bundle {:?} names a missing member", handle));
            }
        }
    }

    let report = session.binding_report();
    if !report.valid {
        for problem in &report.problems {
            problems.push(format!("binding {}: {}", problem.check, problem.detail));
        }
    }

    // INV-SIM-01: the model time and the core clock are one source. Core keeps
    // the last accepted tick of a failed advance, so the model clock has to
    // follow it there as well.
    let sim_time = session.world.run.sim_time;
    let core_time = session.world.sim.core.state().t;
    if !sim_time.is_finite() {
        problems.push(format!("simulation time is not finite: {sim_time}"));
    } else if (sim_time - core_time).abs() > 1e-9 {
        problems.push(format!(
            "simulation time {sim_time} and core time {core_time} disagree"
        ));
    }

    assert!(
        problems.is_empty(),
        "model invariants failed:\n{}",
        problems
            .iter()
            .map(|problem| format!("- {problem}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

fn check_id(
    model: &ccineud_main::model::WorldModel,
    id: Option<ccineud_common::proto::ObjId>,
    ids: &mut BTreeSet<ccineud_common::proto::ObjId>,
    label: &str,
    problems: &mut Vec<String>,
) {
    match id {
        None => problems.push(format!("a {label} has no object id")),
        Some(id) => {
            if !ids.insert(id) {
                problems.push(format!("duplicate object id {:?}", id));
            }
            match model.obj(id) {
                None => problems.push(format!("{label} {:?} is missing from objects", id)),
                Some(slot) => {
                    let closed = match slot {
                        ObjSlot::Element(handle) => model.element_id(handle) == Some(id),
                        ObjSlot::Line(handle) => model.line_id(handle) == Some(id),
                        ObjSlot::Prop(handle) => model.prop_id(handle) == Some(id),
                        ObjSlot::Pin(handle) => model.pin_id(handle) == Some(id),
                        ObjSlot::Bundle(handle) => model.bundle_id(handle) == Some(id),
                    };
                    if !closed {
                        problems.push(format!("objects entry {:?} does not close", id));
                    }
                }
            }
        }
    }
}
