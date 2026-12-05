//! `IT-PERF`: scale and long-run probes.
//!
//! Every test here is `#[ignore]`; the PR stage runs the regular suites. The
//! assertions are bounded (counts, monotonic time, ring capacity) rather than
//! machine-specific latencies, so the same cases can run on any reference
//! machine without flaky failures.

use ccineud_common::proto::RuntimeOp;
use ccineud_common::registry::{DiagramPos, TileRect};
use ccineud_testkit::{Fixture, Harness, NewFileSpec, Scenario};

fn minimal_world() -> (Harness, ccineud_common::proto::DocId) {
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
