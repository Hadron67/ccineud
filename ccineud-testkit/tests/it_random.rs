//! `IT-RAND`: deterministic random edit sequences.
//!
//! The fixed seed set runs on every PR; the 4096-seed long run is `#[ignore]`
//! and belongs to the nightly stage. No system randomness is used: every
//! failure prints its seed and can be replayed exactly.

use ccineud_common::proto::{CmdOp, DocId, ObjId};
use ccineud_common::registry::{ConductorType, DiagramPos, Key, ParamSet, TileRect};
use ccineud_main::id::ObjSlot;
use ccineud_main::model::{Element, Line};
use ccineud_testkit::{Fixture, Harness, NewFileSpec, Rng};

fn random_cell(rng: &mut Rng) -> TileRect {
    let x = 100 + 40 * rng.below(3) as i32;
    let y = 100 + 40 * rng.below(3) as i32;
    TileRect::new(x, y, 8, 2)
}

fn element_ids(harness: &Harness, doc: DocId) -> Vec<ObjId> {
    let model = &harness.session(doc).world.model;
    model
        .elements()
        .filter_map(|(handle, _)| model.element_id(handle))
        .collect()
}

fn line_ids(harness: &Harness, doc: DocId) -> Vec<ObjId> {
    let model = &harness.session(doc).world.model;
    model
        .lines()
        .filter_map(|(handle, _)| model.line_id(handle))
        .collect()
}

fn port_count(harness: &Harness, doc: DocId, obj: ObjId) -> Option<usize> {
    let model = &harness.session(doc).world.model;
    let handle = match model.obj(obj) {
        Some(ObjSlot::Element(handle)) => handle,
        _ => return None,
    };
    Some(model.element(handle)?.ports.len())
}

fn pin_of(harness: &Harness, doc: DocId, obj: ObjId, index: usize) -> Option<ObjId> {
    let model = &harness.session(doc).world.model;
    let handle = match model.obj(obj) {
        Some(ObjSlot::Element(handle)) => handle,
        _ => return None,
    };
    let element = model.element(handle)?;
    model.pin_id(*element.ports.get(index)?)
}

/// Builds one random command. `invalid` makes roughly one in ten operations
/// deliberately out of range; the caller only requires that it is rejected
/// without corrupting the assembly.
fn random_command(
    harness: &Harness,
    doc: DocId,
    rng: &mut Rng,
    invalid: bool,
) -> Option<CmdOp> {
    let registry = harness.registry().clone();
    let bus_def = *registry.by_key.get(&Key::new("element.bus"))?;
    let breaker_def = *registry.by_key.get(&Key::new("element.breaker"))?;
    let line_def = *registry.by_key.get(&Key::new("element.line.overhead"))?;
    let elements = element_ids(harness, doc);
    let lines = line_ids(harness, doc);
    if invalid {
        return Some(match rng.below(3) {
            0 => CmdOp::Remove {
                obj: ObjId(u64::MAX),
            },
            1 => {
                let obj = *rng.pick(&elements)?;
                let mut preset = registry.element_def(bus_def)?.presets.first()?.clone();
                preset.params = ParamSet::from_values(vec![
                    ccineud_common::registry::ParamValue::Real(f64::NAN),
                    ccineud_common::registry::ParamValue::Real(1.0e300),
                ]);
                Some(CmdOp::SetParams { obj, params: preset.params })?
            }
            _ => CmdOp::Rename {
                obj: *rng.pick(&elements)?,
                name: "\u{1}".to_owned(),
            },
        });
    }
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
                diagram: Some((DiagramPos::new(rng.range(0, 200), rng.range(0, 200)), 0)),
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
                        matches!(model.obj(*obj), Some(ObjSlot::Element(handle)) if model.element(handle).map(|e| !e.ports.is_empty()).unwrap_or(false))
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
            let a_port = rng.below(port_count(harness, doc, a)? as u32) as usize;
            let b_port = rng.below(port_count(harness, doc, b)? as u32) as usize;
            Some(CmdOp::DrawLine {
                a: pin_of(harness, doc, a, a_port)?,
                b: pin_of(harness, doc, b, b_port)?,
                def: line_def,
                conductor: ConductorType(0),
                route: Vec::new(),
                params: ParamSet::default(),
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

fn run_seed(seed: u64, steps: usize, invalid_ratio: bool) {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let mut rng = Rng::new(0x5eed_0000 + seed);
    for step in 0..steps {
        let invalid = invalid_ratio && rng.below(10) == 0;
        let command = random_command(&harness, doc, &mut rng, invalid);
        if let Some(command) = command {
            {
                let mut sim = harness.sim(doc);
                let outcome = sim.apply(&[command]);
                if invalid {
                    assert!(
                        outcome.error.is_some(),
                        "seed {seed} step {step}: invalid command was accepted"
                    );
                } else {
                    let report = sim.binding();
                    assert!(
                        report.valid,
                        "seed {seed} step {step}: {:?}",
                        report.problems
                    );
                }
                if step % 8 == 0 {
                    let equivalence = sim.rebuild_and_compare();
                    assert!(
                        equivalence.equal,
                        "seed {seed} step {step}: {:?}",
                        equivalence.differences
                    );
                }
            }
            harness.assert_invariants();
        }
    }
    let model = &harness.session(doc).world.model;
    for (_, element) in model.elements() {
        assert!(element.placement.map.0.w > 0);
        let _: &Element = element;
    }
    for (_, line) in model.lines() {
        assert!(line.length_km.is_finite() && line.length_km >= 0.0);
        let _: &Line = line;
    }
}

#[test]
fn it_rand_001_fixed_seed_set_keeps_the_assembly_equivalent() {
    for seed in 0..64u64 {
        run_seed(seed, 200, false);
    }
}

#[test]
fn it_rand_002_rejected_operations_do_not_corrupt_later_edits() {
    for seed in 0..8u64 {
        run_seed(seed, 100, true);
    }
}

fn seed_range() -> (u64, u64) {
    let text = match std::env::var("CCINEUD_FUZZ_SEEDS") {
        Ok(text) => text,
        Err(_) => return (0, 4096),
    };
    let mut parts = text.split("..");
    match (parts.next(), parts.next(), parts.next()) {
        (Some(start), Some(end), None) => {
            let start = start.trim().parse().expect("seed range start");
            let end = end.trim().parse().expect("seed range end");
            (start, end)
        }
        _ => panic!("CCINEUD_FUZZ_SEEDS must look like 0..4096, got {text:?}"),
    }
}

#[test]
#[ignore = "nightly long run: 4096 seeds x 1000 steps"]
fn it_rand_007_long_random_sequences() {
    let (start, end) = seed_range();
    for seed in start..end {
        run_seed(seed, 1000, false);
    }
}

// ---------------------------------------------------------------------------
// IT-RAND-003/004/005/008: contraction, undo/redo, runtime ops, fixtures
// ---------------------------------------------------------------------------

use ccineud_common::proto::RuntimeOp;
use ccineud_common::registry::{ParamValue, StateValue};
use ccineud_main::model::WorldModel;
use ccineud_testkit::Scenario;

fn logical_model(model: &WorldModel) -> String {
    let mut lines = Vec::new();
    for (handle, element) in model.elements() {
        lines.push(format!(
            "E {:?} {:?} {:?} {:?} {:?} {:?} {:?}",
            model.element_id(handle),
            element.def,
            element.name,
            element.placement,
            element.params,
            element.states,
            element.ports
        ));
    }
    for (handle, line) in model.lines() {
        lines.push(format!(
            "L {:?} {:?} {:?} {:?} {:?} {:?}",
            model.line_id(handle),
            line.def,
            line.a,
            line.b,
            line.route,
            line.length_km.to_bits()
        ));
    }
    for (handle, prop) in model.props() {
        lines.push(format!(
            "P {:?} {:?} {:?} {:?}",
            model.prop_id(handle),
            prop.def,
            prop.placement,
            prop.params
        ));
    }
    for (handle, bundle) in model.bundles() {
        lines.push(format!(
            "B {:?} {:?} {:?}",
            model.bundle_id(handle),
            bundle.members,
            bundle.expanded
        ));
    }
    lines.sort();
    lines.join("\n")
}

fn place_minimal(registry: &ccineud_common::registry::Registry, index: i32, name: &str) -> CmdOp {
    let def = *registry
        .by_key
        .get(&Key::new("element.minimal"))
        .expect("minimal def");
    let preset = registry
        .element_def(def)
        .expect("def")
        .presets
        .first()
        .expect("preset")
        .clone();
    CmdOp::Place {
        def,
        preset: 0,
        diagram: Some((DiagramPos::new(index * 60, 0), 0)),
        map: (TileRect::new(index * 3, 0, 2, 1), 0),
        dims: preset.dims,
        params: preset.params,
        states: preset.states,
        group: None,
        name: name.to_owned(),
    }
}

fn target_exists(commands: &[CmdOp]) -> bool {
    let mut harness = Harness::new(Fixture::minimal());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.minimal"));
    for command in commands {
        let outcome = harness.sim(doc).apply(std::slice::from_ref(command));
        if outcome.error.is_some() {
            return false;
        }
    }
    let found = harness
        .session(doc)
        .world
        .model
        .elements()
        .any(|(_, element)| element.name == "target");
    found
}

/// Prefix/chunk halving followed by single-step removal. Iterative on purpose.
fn shrink(commands: Vec<CmdOp>, fails: impl Fn(&[CmdOp]) -> bool) -> Vec<CmdOp> {
    let mut current = commands;
    loop {
        let mut improved = false;
        let mut chunk = (current.len() + 1) / 2;
        while chunk >= 1 {
            let mut start = 0;
            while start < current.len() {
                let end = (start + chunk).min(current.len());
                let mut candidate = current[..start].to_vec();
                candidate.extend_from_slice(&current[end..]);
                if !candidate.is_empty() && fails(&candidate) {
                    current = candidate;
                    improved = true;
                    break;
                }
                start += chunk;
            }
            if improved || chunk == 1 {
                break;
            }
            chunk /= 2;
        }
        if !improved {
            return current;
        }
    }
}

fn scenario_code(registry: &ccineud_common::registry::Registry, command: &CmdOp) -> String {
    match command {
        CmdOp::Place {
            def,
            diagram,
            map,
            name,
            ..
        } => {
            let key = registry
                .element_def(*def)
                .map(|def| def.key.as_str().to_owned())
                .unwrap_or_else(|| "<unknown>".to_owned());
            let (pos, rot) = diagram.unwrap_or((DiagramPos::new(0, 0), 0));
            format!(
                "let obj = scenario.element(\"{key}\", TileRect::new({}, {}, {}, {}), (DiagramPos::new({}, {}), {rot})); // name={name:?}",
                map.0.x, map.0.y, map.0.w, map.0.h, pos.x, pos.y
            )
        }
        CmdOp::Rename { obj, name } => {
            format!("scenario.rename({obj:?}, {name:?});")
        }
        _ => "// unsupported command in the contraction printer".to_owned(),
    }
}

#[test]
fn it_rand_003_failure_sequences_shrink_to_one_step() {
    let registry = Fixture::minimal().registry;
    let sequence: Vec<CmdOp> = (0..16)
        .map(|index| {
            let name = if index == 7 { "target" } else { "other" };
            place_minimal(&registry, index, name)
        })
        .collect();
    assert!(target_exists(&sequence));
    let minimal = shrink(sequence, target_exists);
    assert_eq!(
        minimal.len(),
        1,
        "shrink left {} commands: {:?}",
        minimal.len(),
        minimal
    );
    match &minimal[0] {
        CmdOp::Place { name, .. } => assert_eq!(name, "target"),
        other => panic!("unexpected minimal command: {other:?}"),
    }
    let code = scenario_code(&registry, &minimal[0]);
    assert!(code.contains("Scenario") || code.contains("scenario.element"));
    eprintln!("minimal reproduction:\n{code}");
}

fn undo_depth(harness: &Harness, doc: DocId) -> usize {
    harness
        .debug()
        .docs
        .iter()
        .find(|entry| entry.doc == doc)
        .map(|entry| entry.undo_depth)
        .unwrap_or(0)
}

#[test]
fn it_rand_004_undo_and_redo_restore_the_same_model() {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let initial = harness.session(doc).world.model.clone();

    let bus = {
        let mut scenario = Scenario::new(&mut harness, doc);
        scenario.element(
            "element.bus",
            TileRect::new(100, 100, 8, 2),
            (DiagramPos::new(0, 0), 0),
        )
    };
    let breaker = {
        let mut scenario = Scenario::new(&mut harness, doc);
        scenario.element(
            "element.breaker",
            TileRect::new(120, 100, 2, 2),
            (DiagramPos::new(80, 0), 0),
        )
    };
    {
        let mut scenario = Scenario::new(&mut harness, doc);
        scenario.line(bus, 0, breaker, 0, "element.line.overhead", 0);
    }
    for command in [
        CmdOp::Rename {
            obj: bus,
            name: "bus-1".to_owned(),
        },
        CmdOp::MoveDiagram {
            obj: bus,
            pos: DiagramPos::new(10, 10),
            rot: 0,
        },
        CmdOp::MoveMap {
            obj: bus,
            tiles: TileRect::new(300, 100, 8, 2),
            rot: 0,
        },
    ] {
        let ack = harness.cmd(doc, &[command]);
        assert!(ack.error.is_none());
    }
    let after = harness.session(doc).world.model.clone();
    assert_eq!(undo_depth(&harness, doc), 6);

    let ack = harness.cmd(doc, &[CmdOp::Undo { count: 6 }]);
    assert!(ack.error.is_none());
    assert_eq!(
        logical_model(&harness.session(doc).world.model),
        logical_model(&initial),
        "undo did not restore the initial model"
    );

    let ack = harness.cmd(doc, &[CmdOp::Redo { count: 6 }]);
    assert!(ack.error.is_none());
    assert_eq!(
        logical_model(&harness.session(doc).world.model),
        logical_model(&after),
        "redo did not restore the edited model"
    );
}

#[test]
fn it_rand_005_runtime_operations_do_not_enter_the_undo_stack() {
    let mut harness = Harness::new(Fixture::minimal());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.minimal"));
    let element = {
        let mut scenario = Scenario::new(&mut harness, doc);
        scenario.element(
            "element.minimal",
            TileRect::new(0, 0, 2, 1),
            (DiagramPos::new(0, 0), 0),
        )
    };
    let before = undo_depth(&harness, doc);
    let ack = harness.ops(
        doc,
        &[
            RuntimeOp::SetState {
                obj: element,
                slot: 0,
                value: StateValue::Bool(false),
            },
            RuntimeOp::SetSpeed { speed: 10 },
            RuntimeOp::SetPaused { paused: true },
            RuntimeOp::SetLoadLevel { scale: 1.5 },
        ],
    );
    assert!(ack.error.is_none(), "ops failed: {:?}", ack.error);
    assert_eq!(undo_depth(&harness, doc), before);
    let run = &harness.session(doc).world.run;
    assert_eq!(run.speed, 10);
    assert!(run.paused);
    assert!((f64::from(run.load_level) - 1.5).abs() < 1.0e-6);

    let paused_at = run.sim_time;
    harness.tick_many(10, 1.0 / 60.0);
    assert_eq!(harness.session(doc).world.run.sim_time, paused_at);
    let ack = harness.ops(doc, &[RuntimeOp::SetPaused { paused: false }]);
    assert!(ack.error.is_none());
    harness.tick_many(10, 1.0 / 60.0);
    assert!(harness.session(doc).world.run.sim_time > paused_at);
}

fn run_fixture_smoke(fixture: Fixture, preset: &str, place: &[(&str, TileRect, bool)]) {
    for seed in 0..4u64 {
        let mut harness = Harness::new(fixture_again(&fixture));
        harness.boot();
        let doc = harness.new_file(&NewFileSpec::preset(preset));
        let mut rng = Rng::new(0xabc0_0000 + seed);
        let mut scenario = Scenario::new(&mut harness, doc);
        let mut placed = Vec::new();
        for (key, rect, electrical) in place {
            let obj = if *electrical {
                scenario.element(*key, *rect, (DiagramPos::new(rng.range(0, 200), 0), 0))
            } else {
                scenario.structure(*key, *rect)
            };
            placed.push(obj);
        }
        drop(scenario);
        if let Some(obj) = placed.first().copied() {
            let ack = harness.cmd(
                doc,
                &[CmdOp::Rename {
                    obj,
                    name: format!("seed-{seed}"),
                }],
            );
            assert!(ack.error.is_none());
            let ack = harness.cmd(
                doc,
                &[CmdOp::MoveDiagram {
                    obj,
                    pos: DiagramPos::new(rng.range(0, 400), rng.range(0, 400)),
                    rot: 0,
                }],
            );
            assert!(ack.error.is_none());
        }
        harness.assert_invariants();
        assert!(harness.session(doc).binding_report().valid);
    }
}

/// The harness consumes a fixture; rebuild it from the same constructor.
fn fixture_again(fixture: &Fixture) -> Fixture {
    match fixture.name {
        "minimal" => Fixture::minimal(),
        "extended" => Fixture::extended(),
        "stress" => Fixture::stress(),
        "baseline" => Fixture::baseline(),
        other => panic!("unknown fixture {other}"),
    }
}

#[test]
fn it_rand_008_random_edits_work_on_every_fixture() {
    run_fixture_smoke(
        Fixture::minimal(),
        "preset.minimal",
        &[("element.minimal", TileRect::new(0, 0, 2, 1), true)],
    );
    run_fixture_smoke(
        Fixture::extended(),
        "preset.extended",
        &[
            ("element.arrester.ext", TileRect::new(0, 0, 1, 1), true),
            ("element.tower.ext64", TileRect::new(10, 0, 1, 1), false),
            ("prop.rock.ext", TileRect::new(10, 4, 1, 1), false),
        ],
    );
    run_fixture_smoke(
        Fixture::stress(),
        "preset.stress",
        &[
            ("element.stress", TileRect::new(0, 0, 32, 4), true),
            ("element.tower.stress", TileRect::new(60, 0, 1, 1), false),
        ],
    );
}

// `ParamSet`/`ParamValue` are used by the other IT-RAND cases; keep the imports
// meaningful through a tiny compile-time use.
#[allow(dead_code)]
fn _parameter_helpers() {
    let _ = ParamSet::from_values(vec![ParamValue::Real(1.0)]);
}
