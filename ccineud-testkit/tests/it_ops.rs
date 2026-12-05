//! Simulation, display-table and snapshot tests.

use ccineud_common::proto::{RuntimeOp, Subject};
use ccineud_main::game::SolverState;
use ccineud_testkit::{Fixture, Harness, NewFileSpec};

fn harness() -> Harness {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    harness
}

#[test]
fn it_ops_001_the_example_grid_advances_and_samples_finite_values() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    {
        let before = harness.session(doc).world.run.sim_time;
        let mut sim = harness.sim(doc);
        let summary = sim.advance(1.0);
        assert_eq!(summary.steps, 10, "one second is ten 0.1 s steps");
        assert_eq!(summary.solver, SolverState::Ok, "diagnostics: {:?}", summary.diagnostics);
        assert!((summary.sim_time - before - 1.0).abs() < 1e-9, "before {before} after {}", summary.sim_time);
        let rows = {
            let table = sim.table();
            assert!(!table.rows.is_empty(), "the example grid has display rows");
            assert!(table.rows.iter().any(|row| matches!(row.subject, Subject::System)));
            table.rows.len()
        };
        let sample = sim.sample().expect("snapshot available");
        assert_eq!(sample.values.len(), rows);
        assert!(sample.values.iter().all(|value| value.is_finite()));
        let non_zero = sample.values.iter().filter(|value| **value != 0.0).count();
        println!(
            "rows {} non-zero {} first values {:?}",
            sample.values.len(),
            non_zero,
            &sample.values[..sample.values.len().min(20)]
        );
        assert!(non_zero > 0, "the solved example grid has non-zero display values");
        let stats = sim.stats().expect("stats available");
        assert_eq!(stats.values.len(), 1);
        assert!(stats.sandbox.elements > 0);
        assert!(stats.sandbox.lines > 0);
    }
    harness.peer().assert_no_errors();
}

#[test]
fn it_ops_010_speed_pause_and_resume_control_the_step_count() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let before = harness.session(doc).world.run.sim_time;
    // Ten 0.1 s ticks at 1x run exactly ten steps.
    for _ in 0..10 {
        harness.tick_dt(0.1);
    }
    let after_1x = harness.session(doc).world.run.sim_time;
    println!("before {before} after_1x {after_1x}");
    assert!((after_1x - before - 1.0).abs() < 0.11, "1x should advance about 1 s");

    harness.ops(doc, &[RuntimeOp::SetSpeed { speed: 10 }]);
    let after_speed = harness.session(doc).world.run.sim_time;
    for _ in 0..10 {
        harness.tick_dt(0.1);
    }
    let after_10x = harness.session(doc).world.run.sim_time;
    println!("after_10x {after_10x}");
    assert!(
        (after_10x - after_speed - 10.0).abs() < 0.11,
        "10x should advance 10 s, got {}",
        after_10x - after_speed
    );

    harness.ops(doc, &[RuntimeOp::SetPaused { paused: true }]);
    let paused_at = harness.session(doc).world.run.sim_time;
    for _ in 0..5 {
        harness.tick_dt(0.1);
    }
    assert_eq!(harness.session(doc).world.run.sim_time, paused_at);

    harness.ops(doc, &[RuntimeOp::SetPaused { paused: false }]);
    for _ in 0..5 {
        harness.tick_dt(0.1);
    }
    assert!(harness.session(doc).world.run.sim_time > paused_at);
    harness.peer().assert_no_errors();
}

#[test]
fn it_ops_025_a_large_delta_is_clamped() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let before = harness.session(doc).world.run.sim_time;
    harness.tick_dt(10.0);
    let advanced = harness.session(doc).world.run.sim_time - before;
    println!("advanced {advanced}");
    assert!(advanced <= 0.31, "10 s wall delta is clamped to 0.25 s, got {advanced}");
    harness.peer().assert_no_errors();
}
