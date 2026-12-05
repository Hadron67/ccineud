//! `IT-ASM` / `IT-BIND`: assembly, incremental maintenance and the ownership
//! table.
//!
//! The protocol path opens documents and drives edits that must be visible to a
//! renderer; the direct `Sim` path inspects the assembly and compares it with a
//! full reassembly. Invariants (`INV-MODEL-*`, `INV-ASM-*`) run after every
//! step.

use ccineud_common::proto::{CmdOp, ObjId, ObjKind, ObjRef, RouteNodeWire};
use ccineud_core::model::ElementData;
use ccineud_common::registry::{
    ConductorType, DiagramPos, Dims, ElementDef, GeoPos, Key, ParamSet, StateValue, TileRect,
};
use ccineud_main::model::{Element, RouteNode};
use ccineud_main::testkit::{LinePartRef, NodeRef, PartRef, UnitRef};
use ccineud_testkit::{Fixture, Harness, NewFileSpec};
use ccineud_util::Id;

fn def_of(registry: &ccineud_common::registry::Registry, key: &str) -> Id<ElementDef> {
    *registry
        .by_key
        .get(&Key::new(key))
        .unwrap_or_else(|| panic!("{key}"))
}

fn place_op(
    registry: &ccineud_common::registry::Registry,
    def: Id<ElementDef>,
    rect: TileRect,
    diagram: Option<(DiagramPos, u8)>,
) -> CmdOp {
    let preset = registry
        .element_def(def)
        .expect("definition")
        .presets
        .first()
        .expect("preset")
        .clone();
    CmdOp::Place {
        def,
        preset: 0,
        diagram,
        map: (rect, 0),
        dims: preset.dims,
        params: preset.params,
        states: preset.states,
        group: None,
        name: String::new(),
    }
}

fn line_op(registry: &ccineud_common::registry::Registry, a: ObjId, b: ObjId) -> CmdOp {
    let def = def_of(registry, "element.line.overhead");
    CmdOp::DrawLine {
        a,
        b,
        def,
        conductor: ConductorType(0),
        route: Vec::new(),
        params: ParamSet::default(),
    }
}

fn element_of_def(model: &ccineud_main::model::WorldModel, def: Id<ElementDef>) -> Id<Element> {
    let mut found = None;
    for (handle, element) in model.elements() {
        if element.def == def {
            assert!(found.is_none(), "more than one element");
            found = Some(handle);
        }
    }
    found.expect("element of the definition")
}

fn elements_of_def(
    model: &ccineud_main::model::WorldModel,
    def: Id<ElementDef>,
) -> Vec<Id<Element>> {
    let mut handles: Vec<_> = model
        .elements()
        .filter(|(_, element)| element.def == def)
        .map(|(handle, _)| handle)
        .collect();
    handles.sort();
    handles
}

fn pin(model: &ccineud_main::model::WorldModel, element: Id<Element>, port: usize) -> ObjId {
    let value = model.element(element).expect("element");
    model.pin_id(value.ports[port]).expect("pin id")
}

fn assert_ok(ack: &ccineud_testkit::AckView) {
    assert!(ack.error.is_none(), "command failed: {:?}", ack.error);
}

#[test]
fn it_asm_001_the_example_scene_has_two_global_nodes_and_a_valid_binding() {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    harness.assert_invariants();

    let report = harness.session(doc).binding_report();
    assert!(report.valid, "{:?}", report.problems);
    assert!(report.world_version_ok);
    assert!(report.earth_preferred);
    assert!(report.units >= 6, "one unit per element at least");

    let summary = harness.sim(doc).assembly();
    assert_ne!(summary.earth, summary.ground);
    let elements: Vec<_> = summary
        .units
        .iter()
        .filter(|unit| matches!(unit.unit, UnitRef::Element(_)))
        .collect();
    assert_eq!(elements.len(), 6, "the example scene has six elements");
    // The bus is pure structure (no primitives); the other five own parts.
    assert_eq!(
        elements
            .iter()
            .filter(|unit| unit.parts.is_empty())
            .count(),
        1,
        "only the bus has an empty element unit"
    );
    assert!(!summary.groups.is_empty(), "the example scene has line groups");

    // Every group's parts follow its mode.
    for group in &summary.groups {
        let unit = summary
            .units
            .iter()
            .find(|unit| unit.unit == UnitRef::LineGroup(group.lead))
            .expect("group unit");
        match group.mode {
            ccineud_main::model::line_groups::LineMode::Mutual => {
                assert_eq!(unit.parts.len(), 3);
            }
            ccineud_main::model::line_groups::LineMode::Resistive => {
                assert_eq!(unit.parts.len(), group.members.len());
            }
        }
    }

    let equivalence = harness.sim(doc).rebuild_and_compare();
    assert!(equivalence.equal, "{:?}", equivalence.differences);

    // The peer saw the same object count as the model.
    let objects = harness.objects(doc);
    let model = &harness.session(doc).world.model;
    assert_eq!(objects.len(), model.objects.len());
    for (obj, kind) in objects {
        assert_eq!(model.obj_kind(obj), Some(kind), "object {obj:?}");
    }
}

#[test]
fn it_asm_002_a_short_three_phase_group_is_resistive() {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let registry = harness.registry().clone();
    let bus = def_of(&registry, "element.bus");
    let ack = harness.cmd(
        doc,
        &[
            place_op(&registry, bus, TileRect::new(100, 100, 8, 2), Some((DiagramPos::new(0, 0), 0))),
            place_op(&registry, bus, TileRect::new(110, 100, 8, 2), Some((DiagramPos::new(60, 0), 0))),
        ],
    );
    assert_ok(&ack);
    assert_eq!(ack.delta.len(), 8, "two elements and their six pins");

    let model = &harness.session(doc).world.model;
    let buses = elements_of_def(model, bus);
    let ops: Vec<CmdOp> = (0..3)
        .map(|phase| line_op(&registry, pin(model, buses[0], phase), pin(model, buses[1], phase)))
        .collect();
    let ack = harness.cmd(doc, &ops);
    assert_ok(&ack);
    assert_eq!(ack.delta.len(), 3);

    let summary = harness.sim(doc).assembly();
    assert_eq!(summary.groups.len(), 1);
    let group = &summary.groups[0];
    assert_eq!(
        group.mode,
        ccineud_main::model::line_groups::LineMode::Resistive
    );
    assert_eq!(group.members.len(), 3);
    assert!(group.length_km < 1.0);
    let unit = summary
        .units
        .iter()
        .find(|unit| unit.unit == UnitRef::LineGroup(group.lead))
        .expect("group unit");
    assert_eq!(unit.parts.len(), 3, "one resistor per phase");
    for (part, _) in &unit.parts {
        assert!(matches!(part, PartRef::Line { part: LinePartRef::Resistor(_), .. }));
    }
    // Each short member becomes a resistor ``R = max(r0 * length_km, 1e-6)``.
    {
        let session = harness.session(doc);
        let netlist = session.core().netlist();
        for (part, handle) in &unit.parts {
            let PartRef::Line {
                part: LinePartRef::Resistor(phase),
                ..
            } = part
            else {
                panic!("unexpected part {part:?}");
            };
            let member = group.members[*phase as usize];
            let length = match session.world.model.obj(member) {
                Some(ccineud_main::id::ObjSlot::Line(handle)) => {
                    session.world.model.line(handle).expect("line").length_km
                }
                other => panic!("line expected: {other:?}"),
            };
            let element = netlist.elements.get(*handle).expect("a core element");
            match &element.data {
                ElementData::Resistor { r } => approx(*r, (0.131 * length).max(1.0e-6)),
                other => panic!("resistor expected: {other:?}"),
            }
        }
    }
    let report = harness.session(doc).binding_report();
    assert!(report.valid, "{:?}", report.problems);
    let equivalence = harness.sim(doc).rebuild_and_compare();
    assert!(equivalence.equal, "{:?}", equivalence.differences);
}

#[test]
fn it_asm_003_a_long_three_phase_group_is_a_mutual_network() {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let registry = harness.registry().clone();
    let bus = def_of(&registry, "element.bus");
    let ack = harness.cmd(
        doc,
        &[
            place_op(&registry, bus, TileRect::new(100, 100, 8, 2), Some((DiagramPos::new(0, 0), 0))),
            place_op(&registry, bus, TileRect::new(400, 100, 8, 2), Some((DiagramPos::new(60, 0), 0))),
        ],
    );
    assert_ok(&ack);
    let model = &harness.session(doc).world.model;
    let buses = elements_of_def(model, bus);
    let ops: Vec<CmdOp> = (0..3)
        .map(|phase| line_op(&registry, pin(model, buses[0], phase), pin(model, buses[1], phase)))
        .collect();
    assert_ok(&harness.cmd(doc, &ops));

    let sim = harness.sim(doc);
    let summary = sim.assembly();
    assert_eq!(summary.groups.len(), 1);
    let group = &summary.groups[0];
    assert_eq!(
        group.mode,
        ccineud_main::model::line_groups::LineMode::Mutual
    );
    assert_eq!(group.members.len(), 3);
    assert!(group.length_km > 1.0, "{} km", group.length_km);
    let unit = summary
        .units
        .iter()
        .find(|unit| unit.unit == UnitRef::LineGroup(group.lead))
        .expect("group unit");
    let parts: Vec<LinePartRef> = unit
        .parts
        .iter()
        .filter_map(|(part, _)| match part {
            PartRef::Line { part, .. } => Some(*part),
            _ => None,
        })
        .collect();
    assert_eq!(
        parts,
        vec![LinePartRef::Series, LinePartRef::CapFrom, LinePartRef::CapTo]
    );
    drop(sim);
    let report = harness.session(doc).binding_report();
    assert!(report.valid, "{:?}", report.problems);
    let equivalence = harness.sim(doc).rebuild_and_compare();
    assert!(equivalence.equal, "{:?}", equivalence.differences);
}

#[test]
fn it_asm_004_a_structure_element_owns_an_empty_unit() {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let registry = harness.registry().clone();
    let tower = def_of(&registry, "element.tower");
    let mut sim = harness.sim(doc);
    let outcome = sim.apply(&[place_op(
        &registry,
        tower,
        TileRect::new(200, 200, 2, 2),
        None,
    )]);
    assert!(outcome.error.is_none(), "{:?}", outcome.error);
    let model = &sim.world().model;
    let handle = element_of_def(model, tower);
    let obj = model.element_id(handle).expect("tower id");
    let summary = sim.assembly();
    let unit = summary
        .units
        .iter()
        .find(|unit| unit.unit == UnitRef::Element(obj))
        .expect("tower unit");
    assert!(unit.nodes.is_empty());
    assert!(unit.parts.is_empty());
    assert_eq!(
        model
            .element(handle)
            .expect("tower")
            .route_ports
            .len(),
        3,
        "the first-version tower has three anchors"
    );
    let report = sim.binding();
    assert!(report.valid, "{:?}", report.problems);
    let equivalence = sim.rebuild_and_compare();
    assert!(equivalence.equal, "{:?}", equivalence.differences);
    drop(sim);
    harness.assert_invariants();
}

#[test]
fn it_asm_005_rebuilding_one_element_leaves_other_units_untouched() {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let registry = harness.registry().clone();
    let bus = def_of(&registry, "element.bus");
    let mut sim = harness.sim(doc);
    let outcome = sim.apply(&[
        place_op(&registry, bus, TileRect::new(100, 100, 8, 2), Some((DiagramPos::new(0, 0), 0))),
        place_op(&registry, bus, TileRect::new(300, 100, 8, 2), Some((DiagramPos::new(60, 0), 0))),
    ]);
    assert!(outcome.error.is_none());
    let (buses, bus_obj, other_obj, line) = {
        let model = &sim.world().model;
        let buses = elements_of_def(model, bus);
        let line = line_op(&registry, pin(model, buses[0], 0), pin(model, buses[1], 0));
        let first = model.element_id(buses[0]).expect("bus id");
        let second = model.element_id(buses[1]).expect("bus id");
        (buses, first, second, line)
    };
    let outcome = sim.apply(&[line]);
    assert!(outcome.error.is_none());
    let before = sim.assembly();
    let untouched = before
        .units
        .iter()
        .find(|unit| unit.unit == UnitRef::Element(other_obj))
        .expect("second bus unit")
        .clone();
    let _ = buses;

    // Move the first bus: only its unit is rebuilt.
    let outcome = sim.apply(&[CmdOp::MoveMap {
        obj: bus_obj,
        tiles: TileRect::new(100, 140, 8, 2),
        rot: 0,
    }]);
    assert!(outcome.error.is_none());
    let after = sim.assembly();
    let still = after
        .units
        .iter()
        .find(|unit| unit.unit == untouched.unit)
        .expect("second bus unit");
    assert_eq!(still.nodes, untouched.nodes, "nodes keep their handles");
    assert_eq!(still.parts, untouched.parts, "parts keep their handles");
    let report = sim.binding();
    assert!(report.valid, "{:?}", report.problems);
    let equivalence = sim.rebuild_and_compare();
    assert!(equivalence.equal, "{:?}", equivalence.differences);
    drop(sim);
    harness.assert_invariants();
}

#[test]
fn it_asm_006_group_splits_and_undo_merges_it_again() {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let registry = harness.registry().clone();
    let bus = def_of(&registry, "element.bus");
    let breaker = def_of(&registry, "element.breaker");
    let mut sim = harness.sim(doc);
    let outcome = sim.apply(&[
        place_op(&registry, bus, TileRect::new(100, 100, 8, 2), Some((DiagramPos::new(0, 0), 0))),
        place_op(&registry, bus, TileRect::new(300, 100, 8, 2), Some((DiagramPos::new(60, 0), 0))),
        place_op(&registry, breaker, TileRect::new(400, 100, 2, 2), Some((DiagramPos::new(80, 0), 0))),
    ]);
    assert!(outcome.error.is_none());
    let model = &sim.world().model;
    let buses = elements_of_def(model, bus);
    let breakers = elements_of_def(model, breaker);
    let ops: Vec<CmdOp> = (0..3)
        .map(|phase| line_op(&registry, pin(model, buses[0], phase), pin(model, buses[1], phase)))
        .collect();
    let outcome = sim.apply(&ops);
    assert!(outcome.error.is_none());
    assert_eq!(sim.assembly().groups.len(), 1);

    // Reconnecting one line to the breaker splits the group.
    let lines: Vec<Id<ccineud_main::model::Line>> =
        sim.world().model.lines().map(|(handle, _)| handle).collect();
    let line_obj = sim.world().model.line_id(lines[2]).expect("line id");
    let breaker_pin = pin(&sim.world().model, breakers[0], 0);
    let outcome = sim.apply(&[CmdOp::SetLineEnds {
        line: line_obj,
        a: pin(&sim.world().model, buses[0], 2),
        b: breaker_pin,
    }]);
    assert!(outcome.error.is_none(), "{:?}", outcome.error);
    let summary = sim.assembly();
    assert_eq!(summary.groups.len(), 2, "two lines plus one single line");
    let mut member_counts: Vec<usize> =
        summary.groups.iter().map(|group| group.members.len()).collect();
    member_counts.sort();
    assert_eq!(member_counts, vec![1, 2]);
    assert!(sim.binding().valid);
    assert!(sim.rebuild_and_compare().equal);
    drop(sim);
    harness.assert_invariants();

    // Undo merges it back.
    let mut sim = harness.sim(doc);
    let outcome = sim.apply(&[CmdOp::Undo { count: 1 }]);
    assert!(outcome.error.is_none());
    assert_eq!(sim.assembly().groups.len(), 1);
    assert_eq!(sim.assembly().groups[0].members.len(), 3);
    assert!(sim.binding().valid);
    assert!(sim.rebuild_and_compare().equal);
}

#[test]
fn it_asm_007_the_incremental_assembly_stays_equivalent_over_a_script() {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let registry = harness.registry().clone();
    let bus = def_of(&registry, "element.bus");
    let breaker = def_of(&registry, "element.breaker");
    let mut sim = harness.sim(doc);

    let step = |sim: &mut ccineud_testkit::Sim<'_>, label: &str| {
        let report = sim.binding();
        assert!(report.valid, "{label}: {:?}", report.problems);
        let equivalence = sim.rebuild_and_compare();
        assert!(equivalence.equal, "{label}: {:?}", equivalence.differences);
    };

    let outcome = sim.apply(&[
        place_op(&registry, bus, TileRect::new(100, 100, 8, 2), Some((DiagramPos::new(0, 0), 0))),
        place_op(&registry, breaker, TileRect::new(140, 100, 2, 2), Some((DiagramPos::new(80, 0), 0))),
    ]);
    assert!(outcome.error.is_none());
    step(&mut sim, "place");

    let model = &sim.world().model;
    let bus_handle = element_of_def(model, bus);
    let breaker_handle = element_of_def(model, breaker);
    let bus_obj = model.element_id(bus_handle).expect("bus id");
    let line = line_op(&registry, pin(model, bus_handle, 0), pin(model, breaker_handle, 0));
    let outcome = sim.apply(&[line]);
    assert!(outcome.error.is_none());
    step(&mut sim, "line");

    let outcome = sim.apply(&[CmdOp::MoveMap {
        obj: bus_obj,
        tiles: TileRect::new(100, 180, 8, 2),
        rot: 0,
    }]);
    assert!(outcome.error.is_none());
    step(&mut sim, "move");

    let line_obj = sim
        .world()
        .model
        .lines()
        .next()
        .and_then(|(handle, _)| sim.world().model.line_id(handle))
        .expect("line id");
    let outcome = sim.apply(&[CmdOp::SetLineRoute {
        line: line_obj,
        route: vec![RouteNodeWire::Waypoint(GeoPos::new(2000.0, 2400.0))],
    }]);
    assert!(outcome.error.is_none());
    step(&mut sim, "route");

    let outcome = sim.apply(&[CmdOp::SetParams {
        obj: bus_obj,
        params: {
            let def = registry.element_def(bus).expect("bus def");
            let mut params = def
                .presets
                .first()
                .expect("preset")
                .params
                .clone();
            params.values[0] = ccineud_common::registry::ParamValue::Real(110.0);
            params
        },
    }]);
    assert!(outcome.error.is_none(), "{:?}", outcome.error);
    step(&mut sim, "params");

    let outcome = sim.apply(&[CmdOp::RemoveLine { line: line_obj }]);
    assert!(outcome.error.is_none());
    step(&mut sim, "remove line");
    assert_eq!(sim.assembly().groups.len(), 0);

    let outcome = sim.apply(&[CmdOp::Undo { count: 1 }]);
    assert!(outcome.error.is_none());
    step(&mut sim, "undo");
    assert_eq!(sim.assembly().groups.len(), 1);

    // The structure element path: place a tower, route a line through it, move
    // it, then remove it.
    let tower = def_of(&registry, "element.tower");
    let outcome = sim.apply(&[place_op(
        &registry,
        tower,
        TileRect::new(260, 260, 2, 2),
        None,
    )]);
    assert!(outcome.error.is_none());
    let tower_handle = element_of_def(&sim.world().model, tower);
    let tower_obj = sim.world().model.element_id(tower_handle).expect("tower");
    let outcome = sim.apply(&[CmdOp::SetLineRoute {
        line: line_obj,
        route: vec![RouteNodeWire::Tower {
            tower: tower_obj,
            route_port: 0,
        }],
    }]);
    assert!(outcome.error.is_none());
    assert!(matches!(
        sim.world()
            .model
            .line(
                sim.world()
                    .model
                    .obj(line_obj)
                    .and_then(|slot| match slot {
                        ccineud_main::id::ObjSlot::Line(handle) => Some(handle),
                        _ => None,
                    })
                    .expect("line")
            )
            .expect("line")
            .route
            .first(),
        Some(RouteNode::Tower { .. })
    ));
    step(&mut sim, "tower route");

    let length = |sim: &ccineud_testkit::Sim<'_>| -> f64 {
        sim.world()
            .model
            .lines()
            .next()
            .map(|(_, line)| line.length_km)
            .unwrap_or(0.0)
    };
    let before = length(&sim);
    let outcome = sim.apply(&[CmdOp::MoveMap {
        obj: tower_obj,
        tiles: TileRect::new(280, 280, 2, 2),
        rot: 0,
    }]);
    assert!(outcome.error.is_none());
    let after = length(&sim);
    assert!((after - before).abs() > 1e-6, "the tower move changed the length");
    step(&mut sim, "tower move");

    let outcome = sim.apply(&[CmdOp::Remove { obj: tower_obj }]);
    assert!(outcome.error.is_none());
    step(&mut sim, "tower remove");
    assert_eq!(
        sim.world()
            .model
            .lines()
            .next()
            .map(|(_, line)| line
                .route
                .iter()
                .any(|node| matches!(node, RouteNode::Tower { .. }))),
        Some(false)
    );
    drop(sim);
    harness.assert_invariants();
}

#[test]
fn it_bind_001_the_binding_version_tracks_the_model_version() {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let registry = harness.registry().clone();
    let bus = def_of(&registry, "element.bus");
    let mut sim = harness.sim(doc);
    let outcome = sim.apply(&[place_op(
        &registry,
        bus,
        TileRect::new(100, 100, 8, 2),
        Some((DiagramPos::new(0, 0), 0)),
    )]);
    assert!(outcome.error.is_none());
    let binding_version = |sim: &ccineud_testkit::Sim<'_>| {
        sim.world().sim.assembly.binding.world_version
    };
    assert_eq!(binding_version(&sim), sim.world().model.version);
    let bus_obj = sim
        .world()
        .model
        .element_id(element_of_def(&sim.world().model, bus))
        .expect("bus id");
    let outcome = sim.apply(&[CmdOp::Rename {
        obj: bus_obj,
        name: "bus-1".to_owned(),
    }]);
    assert!(outcome.error.is_none());
    assert_eq!(binding_version(&sim), sim.world().model.version);
    drop(sim);
    let ack = harness.ops(
        doc,
        &[ccineud_common::proto::RuntimeOp::SetSpeed { speed: 10 }],
    );
    assert_ok(&ack);
    let session = harness.session(doc);
    assert_eq!(
        session.world.sim.assembly.binding.world_version,
        session.world.model.version
    );
}

#[test]
fn it_bind_002_a_tampered_binding_is_reported() {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let registry = harness.registry().clone();
    let bus = def_of(&registry, "element.bus");
    {
        let mut sim = harness.sim(doc);
        let outcome = sim.apply(&[place_op(
            &registry,
            bus,
            TileRect::new(100, 100, 8, 2),
            Some((DiagramPos::new(0, 0), 0)),
        )]);
        assert!(outcome.error.is_none());
        assert!(sim.binding().valid);
    }
    {
        let session = harness.session_mut(doc);
        session.world.sim.assembly.binding.world_version += 1;
    }
    let report = harness.session(doc).binding_report();
    assert!(!report.valid);
    assert!(report
        .problems
        .iter()
        .any(|problem| problem.check == "bind.version"));

    // A node handle outside the netlist is caught as well.
    {
        let session = harness.session_mut(doc);
        session.world.sim.assembly.binding.world_version -= 1;
        let unit = session
            .world
            .sim
            .assembly
            .binding
            .units
            .iter_mut()
            .find(|unit| !unit.nodes.is_empty())
            .expect("a unit with a node");
        unit.nodes[0].1 = ccineud_core::ids::NodeId::new(9_999);
    }
    let report = harness.session(doc).binding_report();
    assert!(!report.valid);
    assert!(report
        .problems
        .iter()
        .any(|problem| problem.check == "asm.node"));
    let _ = (
        StateValue::Bool(true),
        Dims::new(vec![3]),
        ObjRef {
            kind: ObjKind::Element,
            obj: ObjId(0),
        },
        NodeRef::Earth,
    );
}

fn approx(actual: f64, expected: f64) {
    let tolerance = 1e-12_f64.max(expected.abs() * 1e-12);
    assert!(
        (actual - expected).abs() <= tolerance,
        "expected {expected}, got {actual}"
    );
}

#[test]
fn it_asm_008_group_matrices_follow_the_formula() {
    use ccineud_core::model::ElementData;

    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let registry = harness.registry().clone();
    let bus = def_of(&registry, "element.bus");
    assert_ok(&harness.cmd(
        doc,
        &[
            place_op(&registry, bus, TileRect::new(100, 100, 8, 2), Some((DiagramPos::new(0, 0), 0))),
            place_op(&registry, bus, TileRect::new(400, 100, 8, 2), Some((DiagramPos::new(60, 0), 0))),
        ],
    ));
    let model = &harness.session(doc).world.model;
    let buses = elements_of_def(model, bus);
    let ops: Vec<CmdOp> = (0..3)
        .map(|phase| line_op(&registry, pin(model, buses[0], phase), pin(model, buses[1], phase)))
        .collect();
    assert_ok(&harness.cmd(doc, &ops));

    let (group, unit) = {
        let summary = harness.sim(doc).assembly();
        let group = summary.groups.first().expect("group").clone();
        let unit = summary
            .units
            .iter()
            .find(|unit| unit.unit == UnitRef::LineGroup(group.lead))
            .expect("group unit")
            .clone();
        (group, unit)
    };
    assert_eq!(
        group.mode,
        ccineud_main::model::line_groups::LineMode::Mutual
    );
    let ell = group.length_km;
    let omega = std::f64::consts::TAU * 50.0;
    let session = harness.session(doc);
    let netlist = session.core().netlist();
    let mut series = 0;
    let mut caps = 0;
    for (part, handle) in &unit.parts {
        let element = netlist.elements.get(*handle).expect("a core element");
        match (part, &element.data) {
            (
                PartRef::Line {
                    part: LinePartRef::Series,
                    ..
                },
                ElementData::MutualNetwork(network),
            ) => {
                series += 1;
                assert_eq!(network.ports(), 3);
                assert_eq!(network.r().len(), 3);
                for value in network.r() {
                    approx(*value, (0.131 * ell).max(1.0e-6));
                }
                let inductance = network.l0m();
                assert_eq!((inductance.rows, inductance.cols), (3, 3));
                for row in 0..3 {
                    for column in 0..3 {
                        let expected = if row == column {
                            // x0 = 0.401 ohm/km, kx = 0.
                            0.401 * ell / omega
                        } else {
                            0.0
                        };
                        approx(inductance.data[row * 3 + column], expected);
                        approx(
                            inductance.data[row * 3 + column],
                            inductance.data[column * 3 + row],
                        );
                    }
                }
            }
            (
                PartRef::Line {
                    part: LinePartRef::CapFrom | LinePartRef::CapTo,
                    ..
                },
                ElementData::CapacitorNetwork { c },
            ) => {
                caps += 1;
                assert_eq!((c.rows, c.cols), (3, 3));
                for row in 0..3 {
                    for column in 0..3 {
                        let expected = if row == column {
                            // c0 = 9e-9 F/km, half at each end.
                            9.0e-9 * ell / 2.0
                        } else {
                            0.0
                        };
                        approx(c.data[row * 3 + column], expected);
                    }
                }
            }
            _ => panic!("unexpected group part {part:?}"),
        }
    }
    assert_eq!((series, caps), (1, 2));
}
