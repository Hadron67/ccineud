//! `Scenario` smoke tests and the randomised edit-sequence foundation
//! (`IT-RAND` seed scaffolding, `IT-ASM-008` equivalence under random edits).

use ccineud_common::proto::{CmdOp, ObjId, ObjKind};
use ccineud_common::registry::{DiagramPos, StateValue, TileRect};
use ccineud_main::model::Line;
use ccineud_main::model::Element;
use ccineud_testkit::{Fixture, Harness, NewFileSpec, Rng, Scenario};

#[test]
fn it_scen_001_the_builder_drives_the_protocol_path() {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let mut scenario = Scenario::new(&mut harness, doc);
    let bus = scenario.element(
        "element.bus",
        TileRect::new(100, 100, 8, 2),
        (DiagramPos::new(0, 0), 0),
    );
    let breaker = scenario.element(
        "element.breaker",
        TileRect::new(140, 100, 2, 2),
        (DiagramPos::new(80, 0), 0),
    );
    let line = scenario.line(bus, 0, breaker, 0, "element.line.overhead", 0);
    scenario.tap(bus, 0, DiagramPos::new(0, 20));
    scenario.state(breaker, 0, StateValue::Bool(false));
    scenario.group(&[bus, breaker], None);
    scenario.undo(1);
    scenario.redo(1);

    let model = scenario.model();
    assert_eq!(model.counts().0, 2);
    assert_eq!(model.counts().1, 1);
    assert_eq!(
        scenario.kind(bus),
        Some(ObjKind::Element)
    );
    assert_eq!(scenario.kind(line), Some(ObjKind::Line));
    assert_eq!(
        model
            .line(match model.obj(line) {
                Some(ccineud_main::id::ObjSlot::Line(handle)) => handle,
                other => panic!("line expected: {other:?}"),
            })
            .expect("line")
            .length_km
            .is_finite(),
        true
    );
    drop(scenario);
    harness.assert_invariants();
    assert!(harness.session(doc).binding_report().valid);
}

fn random_cell(rng: &mut Rng) -> TileRect {
    let x = 100 + 40 * rng.below(3) as i32;
    let y = 100 + 40 * rng.below(3) as i32;
    TileRect::new(x, y, 8, 2)
}

fn element_ids(harness: &Harness, doc: ccineud_common::proto::DocId) -> Vec<ObjId> {
    let model = &harness.session(doc).world.model;
    model
        .elements()
        .filter_map(|(handle, _)| model.element_id(handle))
        .collect()
}

fn line_ids(harness: &Harness, doc: ccineud_common::proto::DocId) -> Vec<ObjId> {
    let model = &harness.session(doc).world.model;
    model
        .lines()
        .filter_map(|(handle, _)| model.line_id(handle))
        .collect()
}

/// Builds one random command; failures are tolerated by the caller (the point
/// is that a *rejected* edit never breaks the incremental assembly).
fn random_command(harness: &Harness, doc: ccineud_common::proto::DocId, rng: &mut Rng) -> Option<CmdOp> {
    let registry = harness.registry().clone();
    let bus_def = *registry
        .by_key
        .get(&ccineud_common::registry::Key::new("element.bus"))
        .expect("bus");
    let breaker_def = *registry
        .by_key
        .get(&ccineud_common::registry::Key::new("element.breaker"))
        .expect("breaker");
    let elements = element_ids(harness, doc);
    let lines = line_ids(harness, doc);
    match rng.below(8) {
        0 | 1 => {
            let def = if rng.below(2) == 0 { bus_def } else { breaker_def };
            let preset = registry.element_def(def)?.presets.first()?.clone();
            let rect = if def == bus_def {
                random_cell(rng)
            } else {
                let cell = random_cell(rng);
                TileRect::new(cell.x, cell.y, 2, 2)
            };
            Some(CmdOp::Place {
                def,
                preset: 0,
                diagram: Some((DiagramPos::new(0, 0), 0)),
                map: (rect, 0),
                dims: preset.dims,
                params: preset.params,
                states: preset.states,
                group: None,
                name: String::new(),
            })
        }
        2 => {
            let obj = *rng.pick(&elements)?;
            Some(CmdOp::MoveMap {
                obj,
                tiles: random_cell(rng),
                rot: 0,
            })
        }
        3 => {
            let with_ports: Vec<ObjId> = {
                let model = &harness.session(doc).world.model;
                elements
                    .iter()
                    .copied()
                    .filter(|obj| {
                        matches!(model.obj(*obj), Some(ccineud_main::id::ObjSlot::Element(handle)) if model.element(handle).map(|e| !e.ports.is_empty()).unwrap_or(false))
                    })
                    .collect()
            };
            if with_ports.len() < 2 {
                return None;
            }
            let a = *rng.pick(&with_ports)?;
            let b = *rng.pick(&with_ports)?;
            if a == b {
                return None;
            }
            let (a_pin, b_pin) = {
                let model = &harness.session(doc).world.model;
                let mut pins = |obj: ObjId| -> Option<ObjId> {
                    let handle = match model.obj(obj) {
                        Some(ccineud_main::id::ObjSlot::Element(handle)) => handle,
                        _ => return None,
                    };
                    let element = model.element(handle)?;
                    if element.ports.is_empty() {
                        return None;
                    }
                    let index = rng.below(element.ports.len() as u32) as usize;
                    model.pin_id(element.ports[index])
                };
                (pins(a)?, pins(b)?)
            };
            let line_def = *registry
                .by_key
                .get(&ccineud_common::registry::Key::new("element.line.overhead"))
                .expect("line");
            Some(CmdOp::DrawLine {
                a: a_pin,
                b: b_pin,
                def: line_def,
                conductor: ccineud_common::registry::ConductorType(0),
                route: Vec::new(),
                params: ccineud_common::registry::ParamSet::default(),
            })
        }
        4 => {
            let line = *rng.pick(&lines)?;
            Some(CmdOp::RemoveLine { line })
        }
        5 => {
            let obj = *rng.pick(&elements)?;
            Some(CmdOp::Rename {
                obj,
                name: format!("random-{obj:?}"),
            })
        }
        6 => Some(CmdOp::Undo { count: 1 }),
        _ => Some(CmdOp::Redo { count: 1 }),
    }
}

#[test]
fn it_rand_001_random_edit_sequences_stay_equivalent() {
    for seed in 0..4u64 {
        let mut harness = Harness::new(Fixture::baseline());
        harness.boot();
        let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
        let mut rng = Rng::new(0x5eed_0000 + seed);
        for step in 0..24 {
            let command = random_command(&harness, doc, &mut rng);
            if let Some(command) = command {
                let outcome = {
                    let mut sim = harness.sim(doc);
                    let outcome = sim.apply(&[command]);
                    let report = sim.binding();
                    assert!(
                        report.valid,
                        "seed {seed} step {step}: {:?}",
                        report.problems
                    );
                    let equivalence = sim.rebuild_and_compare();
                    assert!(
                        equivalence.equal,
                        "seed {seed} step {step}: {:?}",
                        equivalence.differences
                    );
                    outcome
                };
                let _ = outcome;
            }
            harness.assert_invariants();
        }
        let model = &harness.session(doc).world.model;
        let elements: Vec<&Element> = model.elements().map(|(_, element)| element).collect();
        let lines: Vec<&Line> = model.lines().map(|(_, line)| line).collect();
        for element in &elements {
            assert!(element.placement.map.0.w > 0);
        }
        for line in &lines {
            assert!(line.length_km.is_finite() && line.length_km >= 0.0);
        }
    }
}

#[test]
fn it_rand_002_a_rejected_edit_does_not_corrupt_the_assembly() {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let registry = harness.registry().clone();
    let bus = *registry
        .by_key
        .get(&ccineud_common::registry::Key::new("element.bus"))
        .expect("bus");
    let preset = registry
        .element_def(bus)
        .expect("bus def")
        .presets
        .first()
        .expect("preset")
        .clone();
    // The first placement goes through the protocol so the peer mirror exists.
    let ack = harness.cmd(
        doc,
        &[CmdOp::Place {
            def: bus,
            preset: 0,
            diagram: Some((DiagramPos::new(0, 0), 0)),
            map: (TileRect::new(100, 100, 8, 2), 0),
            dims: preset.dims.clone(),
            params: preset.params.clone(),
            states: preset.states.clone(),
            group: None,
            name: String::new(),
        }],
    );
    assert!(ack.error.is_none());
    // Direct inspections and a rejected edit afterwards.
    let mut sim = harness.sim(doc);
    let overlap = sim.apply(&[CmdOp::Place {
        def: bus,
        preset: 0,
        diagram: Some((DiagramPos::new(0, 0), 0)),
        map: (TileRect::new(102, 100, 8, 2), 0),
        dims: preset.dims,
        params: preset.params,
        states: preset.states,
        group: None,
        name: String::new(),
    }]);
    assert!(overlap.error.is_some());
    let unknown = sim.apply(&[CmdOp::Remove { obj: ObjId(9_999) }]);
    assert!(unknown.error.is_some());
    assert_eq!(sim.world().model.counts().0, 1);
    assert!(sim.binding().valid);
    assert!(sim.rebuild_and_compare().equal);

    // Undo through the same direct path keeps the model consistent.
    let undo = sim.apply(&[CmdOp::Undo { count: 1 }]);
    assert!(undo.error.is_none());
    assert_eq!(sim.world().model.counts().0, 0);
    assert!(sim.binding().valid);
    assert!(sim.rebuild_and_compare().equal);
    drop(sim);
    harness.assert_invariants();
}
