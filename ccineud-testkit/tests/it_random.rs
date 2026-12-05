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
