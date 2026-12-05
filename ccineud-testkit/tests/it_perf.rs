//! `IT-PERF`: scale and long-run probes.
//!
//! Every test here is `#[ignore]`; the PR stage runs the regular suites. The
//! assertions are bounded (counts, monotonic time, ring capacity) rather than
//! machine-specific latencies, so the same cases can run on any reference
//! machine without flaky failures.

use std::time::{Duration, Instant};

use ccineud_common::proto::{CmdOp, DocId, ObjKind, RenderMsg, RuntimeOp};
use ccineud_common::registry::{ChunkKey, DiagramPos, Key, TileRect};
use ccineud_testkit::{Fixture, Harness, NewFileSpec, Scenario};

fn minimal_world() -> (Harness, DocId) {
    let mut harness = Harness::new(Fixture::minimal());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.minimal"));
    let mut scenario = Scenario::new(&mut harness, doc);
    let a = scenario.element(
        "element.minimal",
        TileRect::new(0, 0, 2, 1),
        (DiagramPos::new(0, 0), 0),
    );
    let ground = scenario.element(
        "element.grounding.minimal",
        TileRect::new(0, 4, 1, 1),
        (DiagramPos::new(0, 40), 0),
    );
    scenario.line(a, 1, ground, 0, "line.minimal", 0);
    drop(scenario);
    (harness, doc)
}

#[test]
#[ignore = "performance/long-run probe: release nightly"]
fn it_perf_002_high_speed_advances_without_truncation() {
    let (mut harness, doc) = minimal_world();
    let ack = harness.ops(doc, &[RuntimeOp::SetSpeed { speed: 600 }]);
    assert!(ack.error.is_none());
    // 10 wall seconds at 600x is roughly 6000 simulation seconds; the step
    // budget is not truncated per tick.
    harness.tick_many(600, 1.0 / 60.0);
    let run = &harness.session(doc).world.run;
    assert!(run.sim_time >= 5_900.0, "sim time {}", run.sim_time);
    assert!(run.sim_time <= 6_100.0, "sim time {}", run.sim_time);
    assert!(run.sim_time.is_finite());
}

#[test]
#[ignore = "performance/long-run probe: release nightly"]
fn it_perf_006_plan_cache_is_keyed_by_definition_and_dims() {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let before = harness.debug().docs.first().map(|doc| doc.plans).unwrap_or(0);
    let mut scenario = Scenario::new(&mut harness, doc);
    for index in 0..5 {
        scenario.element(
            "element.bus",
            TileRect::new(100 + index * 10, 100, 8, 2),
            (DiagramPos::new(index as i32 * 60, 0), 0),
        );
    }
    drop(scenario);
    let after = harness.debug().docs.first().map(|doc| doc.plans).unwrap_or(0);
    assert_eq!(before, 0, "the empty document already has plans");
    assert_eq!(
        after, 1,
        "five instances with the same (definition, dims) must share one plan"
    );
}

#[test]
#[ignore = "performance/long-run probe: release nightly"]
fn it_perf_012_one_hour_simulation_keeps_the_rings_bounded() {
    let (mut harness, doc) = minimal_world();
    let summary = harness.sim(doc).advance(3600.0);
    assert!(summary.steps > 0);
    assert!((harness.session(doc).world.run.sim_time - 3600.0).abs() < 1.0);
    let run = &harness.session(doc).world.run;
    assert!(run.history.len() <= 600, "history has {} samples", run.history.len());
    assert!(run.log.len() <= 256, "log has {} entries", run.log.len());
    harness.assert_invariants();
}

/// One `Place` for a fixture definition, using its first preset.
fn place_op(harness: &Harness, key: &str, map: TileRect, diagram: DiagramPos) -> CmdOp {
    let registry = harness.registry();
    let def = *registry
        .by_key
        .get(&Key::new(key))
        .unwrap_or_else(|| panic!("definition {key}"));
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
        diagram: Some((diagram, 0)),
        map: (map, 0),
        dims: preset.dims,
        params: preset.params,
        states: preset.states,
        group: None,
        name: String::new(),
    }
}

#[test]
#[ignore = "performance/long-run probe: release nightly"]
fn it_perf_005_place_and_remove_cycles_keep_the_arenas_bounded() {
    let (mut harness, doc) = minimal_world();
    let baseline = harness.debug().docs[0].counts;
    let next_before = harness.session(doc).world.model.next_obj;
    let place = place_op(
        &harness,
        "element.minimal",
        TileRect::new(400, 400, 2, 1),
        DiagramPos::new(0, 0),
    );

    // Ten thousand cycles through the shared edit path: each cycle adds an
    // element (and its pins) and removes it again. Only occupied slots matter;
    // the arenas may keep holes.
    {
        let mut sim = harness.sim(doc);
        for cycle in 0..10_000 {
            let placed = sim.apply(&[place.clone()]);
            assert!(
                placed.error.is_none(),
                "cycle {cycle}: the placement failed: {:?}",
                placed.error
            );
            let obj = placed
                .created()
                .into_iter()
                .find(|created| created.kind == ObjKind::Element)
                .unwrap_or_else(|| panic!("cycle {cycle}: no element was created"))
                .obj;
            let removed = sim.apply(&[CmdOp::Remove { obj }]);
            assert!(
                removed.error.is_none(),
                "cycle {cycle}: the removal failed: {:?}",
                removed.error
            );
        }
    }

    assert_eq!(
        harness.debug().docs[0].counts,
        baseline,
        "the occupied slots did not return to the baseline"
    );
    assert!(
        harness.session(doc).world.model.next_obj > next_before,
        "the object id counter did not advance"
    );
    harness.assert_invariants();
}

#[test]
#[ignore = "performance/long-run probe: release nightly"]
fn it_perf_009_high_dimension_assembly_stays_linear() {
    let mut harness = Harness::new(Fixture::stress());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.stress"));
    let started = Instant::now();
    {
        let mut scenario = Scenario::new(&mut harness, doc);
        for index in 0..8 {
            let big = scenario.element(
                "element.stress",
                TileRect::new(index * 40, 0, 32, 4),
                (DiagramPos::new(index * 100, 0), 0),
            );
            let handle = scenario.element_handle(big).expect("stress element");
            // No capacity constant truncates the fixed ports.
            assert_eq!(
                scenario.model().element(handle).expect("element").ports.len(),
                128
            );
        }
    }
    let elapsed = started.elapsed();
    // A quadratic cliff would blow past this; the bound is deliberately loose
    // and only guards against accidental O(n^2) assembly.
    assert!(
        elapsed < Duration::from_secs(30),
        "eight 128-port elements took {elapsed:?}"
    );
    harness.assert_invariants();
}

#[test]
#[ignore = "performance/long-run probe: release nightly"]
fn it_perf_010_ten_thousand_messages_are_consumed_in_order() {
    let (mut harness, doc) = minimal_world();
    let sim_before = harness.session(doc).world.run.sim_time;
    for index in 0..10_000u32 {
        harness.push_render(&RenderMsg::DocUi {
            doc,
            blob: vec![index as u8],
        });
    }
    // A request queued behind the flood is still answered in the same order:
    // the trailing `DocUi` blob wins and the batch is acknowledged.
    let ack = harness.cmd(
        doc,
        &[CmdOp::SetGroup {
            members: Vec::new(),
            group: None,
        }],
    );
    assert!(ack.error.is_none(), "the trailing batch failed: {:?}", ack.error);
    assert_eq!(
        harness.session(doc).world.ui_blob,
        vec![(10_000u32 - 1) as u8],
        "a `DocUi` message was lost or reordered"
    );
    // Draining the inbox must not stall the clock once it is empty.
    harness.tick_many(12, 1.0 / 60.0);
    assert!(
        harness.session(doc).world.run.sim_time > sim_before,
        "the simulation did not advance after draining the inbox"
    );
    harness.assert_invariants();
}

#[test]
#[ignore = "performance/long-run probe: release nightly"]
fn it_perf_011_large_terrain_requests_are_budgeted() {
    let (mut harness, doc) = minimal_world();
    let visible: Vec<ChunkKey> = (0..1000).map(|x| ChunkKey::new(x, 0)).collect();
    let req = harness.peek_request();
    harness.push_render(&RenderMsg::TerrainRequest {
        doc,
        req,
        focus: ChunkKey::new(0, 0),
        visible,
    });

    let start = harness.peer().terrain_events().len();
    let sim_before = harness.session(doc).world.run.sim_time;
    let mut per_tick = Vec::new();
    let mut delivered = 0usize;
    let mut ticks = 0usize;
    for _ in 0..600 {
        let before = harness.peer().terrain_events().len();
        harness.tick();
        ticks += 1;
        let pushed = harness.peer().terrain_events().len() - before;
        per_tick.push(pushed);
        delivered = harness.peer().terrain_events().len() - start;
        if delivered >= 1000 {
            break;
        }
    }
    assert_eq!(
        per_tick.iter().copied().max().unwrap_or(0),
        2,
        "the per-tick terrain budget was not honoured"
    );
    assert!(
        delivered >= 1000,
        "only {delivered} of 1000 requested chunks were delivered"
    );
    assert!(
        harness.session(doc).world.terrain.loaded_len() >= 1000,
        "the terrain cache did not keep the delivered chunks"
    );
    // Terrain work is interleaved with the simulation instead of blocking it:
    // at 1x the document runs about one simulation second per wall second.
    let sim_time = harness.session(doc).world.run.sim_time;
    let wall = ticks as f64 / 60.0;
    assert!(
        sim_time - sim_before >= wall * 0.9,
        "terrain loading blocked the simulation: {sim_time} after {wall} wall seconds"
    );
    harness.assert_invariants();
}
