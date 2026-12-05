//! Simulation, display-table and snapshot tests.

use std::collections::BTreeSet;

use ccineud_common::proto::{DocId, DocState, RuntimeOp, SolverView, Subject};
use ccineud_main::game::SolverState;
use ccineud_main::testkit::SolverConfigPatch;
use ccineud_testkit::{Fixture, Harness, NewFileSpec};

fn harness() -> Harness {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    harness
}

/// Restores the default Newton ladder after `force_solver_failure`.
fn restore_solver(harness: &mut Harness, doc: DocId) {
    harness
        .sim(doc)
        .set_solver_config(SolverConfigPatch {
            atol: Some(1e-9),
            rtol: Some(1e-9),
            max_iter: Some(20),
            max_attempts: Some(8),
            ..SolverConfigPatch::default()
        })
        .expect("the default Newton ladder is accepted");
}

/// The current name of one element.
fn element_name(
    harness: &Harness,
    doc: DocId,
    obj: ccineud_common::proto::ObjId,
) -> Option<String> {
    match harness.session(doc).world.model.obj(obj)? {
        ccineud_main::id::ObjSlot::Element(handle) => harness
            .session(doc)
            .world
            .model
            .element(handle)
            .map(|element| element.name.clone()),
        _ => None,
    }
}

/// Advances the core clock by `dt` without running the shared step wrapper,
/// which is what a partially accepted failed advance leaves behind.
fn advance_core_only(harness: &mut Harness, doc: DocId, dt: f64) {
    harness
        .session_mut(doc)
        .world
        .sim
        .core
        .advance_for(dt)
        .expect("the raw core advance succeeds");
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

#[test]
fn it_ops_027_the_model_clock_tracks_the_core_clock() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    {
        let mut sim = harness.sim(doc);
        let summary = sim.advance(0.5);
        assert_eq!(summary.steps, 5, "diagnostics: {:?}", summary.diagnostics);
        assert_eq!(summary.solver, SolverState::Ok);
    }
    // A later sub-step inside one `advance_for` can fail after leading ones were
    // accepted; the core clock then sits at the last accepted tick while the
    // model clock still points at the start of the step. Reproduce that shape.
    let before_step = harness.session(doc).world.run.sim_time;
    advance_core_only(&mut harness, doc, 0.05);
    let accepted = harness.session(doc).world.sim.core.state().t;
    assert!(
        (accepted - (before_step + 0.05)).abs() < 1e-9,
        "core time {accepted}"
    );
    assert!(
        (harness.session(doc).world.run.sim_time - before_step).abs() < 1e-9,
        "the model clock is still at the start of the failed step"
    );

    // The failed step stops at the last accepted tick and the model clock
    // follows it instead of staying behind.
    harness.session_mut(doc).force_solver_failure();
    harness.tick_dt(0.1);
    assert_eq!(harness.doc_state(doc), DocState::Failed);
    let failed_at = harness.session(doc).world.run.sim_time;
    assert!(
        (failed_at - accepted).abs() < 1e-9,
        "the model clock follows the last accepted tick: {failed_at} vs {accepted}"
    );
    assert!(!harness.diag(doc).is_empty(), "the failure is reported as a diagnostic");
    assert!(
        matches!(
            harness.peer().doc(doc).and_then(|mirror| mirror.sim.clone()),
            Some(SolverView::Failed { .. })
        ),
        "the status reports the failed solver"
    );

    // The error diagnostic becomes an error-level alarm in the periodic pass,
    // and time stays frozen until something repairs the world.
    harness.tick_dt(1.0);
    assert!(
        harness.alarms(doc).values().any(|alarm| alarm.level == 2),
        "alarms after the failure: {:?}",
        harness.alarms(doc)
    );
    for _ in 0..3 {
        harness.tick_dt(0.1);
    }
    assert_eq!(harness.session(doc).world.run.sim_time, failed_at);
    assert_eq!(harness.doc_state(doc), DocState::Failed);

    let obj = harness
        .objects(doc)
        .into_iter()
        .find(|(_, kind)| *kind == ccineud_common::proto::ObjKind::Element)
        .map(|(obj, _)| obj)
        .expect("the example grid has elements");

    // Editing and undoing stay available while the solver is failed; the
    // automatic retry fails again and no time passes.
    let original = element_name(&harness, doc, obj).expect("the element has a name");
    let ack = harness.cmd(
        doc,
        &[ccineud_common::proto::CmdOp::Rename {
            obj,
            name: "still-broken".to_owned(),
        }],
    );
    assert!(ack.error.is_none(), "{:?}", ack.error);
    assert_eq!(harness.doc_state(doc), DocState::Failed);
    assert_eq!(harness.session(doc).world.run.sim_time, failed_at);
    assert_eq!(element_name(&harness, doc, obj).as_deref(), Some("still-broken"));

    let ack = harness.cmd(doc, &[ccineud_common::proto::CmdOp::Undo { count: 1 }]);
    assert!(ack.error.is_none(), "{:?}", ack.error);
    assert_eq!(element_name(&harness, doc, obj).as_deref(), Some(original.as_str()));
    assert_eq!(harness.doc_state(doc), DocState::Failed);
    assert_eq!(harness.session(doc).world.run.sim_time, failed_at);

    // A repairable world retries once after the next successful batch and
    // continues from the last accepted tick.
    restore_solver(&mut harness, doc);
    let ack = harness.cmd(
        doc,
        &[ccineud_common::proto::CmdOp::Rename {
            obj,
            name: "repaired".to_owned(),
        }],
    );
    assert!(ack.error.is_none(), "{:?}", ack.error);
    assert_eq!(harness.doc_state(doc), DocState::Running);
    let resumed = harness.session(doc).world.run.sim_time;
    // The retry runs one 0.1 s step from the last accepted tick; the same tick's
    // wall-clock pass may add a whole step of its own, but the clock only ever
    // moves in 0.1 s steps.
    let gain = resumed - failed_at;
    let steps = (gain / 0.1).round();
    assert!(steps >= 1.0, "the retry advanced the clock: gain {gain}");
    assert!(
        (gain - steps * 0.1).abs() < 1e-9,
        "the clock only moves in 0.1 s steps: gain {gain}"
    );
    assert!(
        (resumed - harness.session(doc).world.sim.core.state().t).abs() < 1e-9,
        "the two clocks stay one source"
    );
    assert!(matches!(
        harness.peer().doc(doc).and_then(|mirror| mirror.sim.clone()),
        Some(SolverView::Ok)
    ));
    harness.peer().assert_no_errors();
}

#[test]
fn it_ops_016_the_injection_refresh_is_budgeted_ordered_and_triggered() {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    // One bus with 100 residential loads: 300 sources, more than one budget.
    let world = ccineud_testkit::scale_world(&mut harness, doc, 101, 100);
    assert_eq!(world.loads.len(), 100);
    let expected = ccineud_testkit::injection_sources(&harness, doc);
    assert_eq!(expected.len(), 300);
    let index_of = |key: &ccineud_main::sim::SourceKey| {
        expected
            .binary_search(&(key.element.index(), key.prim, key.sub))
            .expect("the refreshed source is a model source")
    };

    // The first refresh runs before the first solution: every load sees a zero
    // voltage, so the low-voltage guard freezes all of them and writes nothing.
    {
        let mut sim = harness.sim(doc);
        let summary = sim.advance(0.1);
        assert_eq!(summary.steps, 1, "diagnostics: {:?}", summary.diagnostics);
        assert_eq!(summary.solver, SolverState::Ok);
        let report = sim.inject_report().clone();
        // The first window is all of one budget: it visits 256 of the 300
        // sources and freezes every one of them without writing.
        assert_eq!(report.frozen, 256);
        assert_eq!(report.updated, 0);
        assert!(!report.scanned_all, "one window is smaller than the source list");
        assert!(report.forced && report.periodic, "a fresh world forces the pass");
        assert_eq!(report.offset, 0);
    }

    let mut reports = Vec::new();
    for _ in 0..2 {
        let mut sim = harness.sim(doc);
        let summary = sim.advance(0.1);
        assert_eq!(summary.steps, 1, "diagnostics: {:?}", summary.diagnostics);
        assert_eq!(summary.solver, SolverState::Ok);
        reports.push(sim.inject_report().clone());
    }

    // Every call respects the budget and walks the sorted list from a rotation
    // offset that is a pure function of the step number.
    let mut first_touched = BTreeSet::new();
    for (index, report) in reports.iter().enumerate() {
        let step = index + 1;
        assert!(report.updated <= 256, "step {step}: {}", report.updated);
        assert_eq!(report.offset as usize, (step * 256) % expected.len());
        assert_eq!(report.frozen, 0, "the solved world has no frozen source");
        let indices: Vec<usize> = report.refreshed.iter().map(index_of).collect();
        assert!(!indices.is_empty(), "the solved world refreshes its sources");
        assert_cyclic_ascending(&indices, expected.len(), step);
        for index in indices {
            first_touched.insert(index);
        }
    }
    // The windows cover the whole list: no source starves.
    assert_eq!(first_touched.len(), expected.len());
    assert_eq!(reports[0].updated, 256, "the first solved window is full");
    assert!(!reports[0].scanned_all, "the budget stops the window");

    // The forced pass ends once the rotation covered the list; later steps
    // refresh by the 0.5 % threshold only, plus the five-second window.
    let mut periodic_at = Vec::new();
    let mut step = 3;
    while step < 60 {
        let before = harness.session(doc).world.run.sim_time;
        let mut sim = harness.sim(doc);
        let summary = sim.advance(0.1);
        assert_eq!(summary.steps, 1, "diagnostics: {:?}", summary.diagnostics);
        let report = sim.inject_report().clone();
        assert!(!report.forced, "the forced pass must be over at step {step}");
        assert!(report.updated <= 256);
        let indices: Vec<usize> = report.refreshed.iter().map(index_of).collect();
        assert_cyclic_ascending(&indices, expected.len(), step);
        if report.periodic {
            periodic_at.push(before);
        }
        step += 1;
    }
    assert_eq!(periodic_at.len(), 1, "one five-second refresh in 6 s: {periodic_at:?}");
    assert!(
        (periodic_at[0] - 5.0).abs() < 1e-6,
        "the five-second refresh fires at 5 s, got {}",
        periodic_at[0]
    );
    harness.assert_invariants();
}

/// Asserts that the refreshed indices ascend in the rotation order.
fn assert_cyclic_ascending(indices: &[usize], len: usize, step: usize) {
    assert!(
        ccineud_testkit::is_cyclic_ascending(indices, len),
        "step {step}: the window is not in rotation order: {indices:?}"
    );
}
