//! `IT-DET`: same-script determinism, cross-instance normalisation and the
//! first golden trace.
//!
//! The script runs on the `minimal` fixture so the golden dump stays small and
//! hand-inspectable. It places three objects, draws two lines and executes one
//! hundred small edits, then asserts the normalised trace replays identically
//! in the same instance and in a second instance with a different `ObjId` base.

use ccineud_common::proto::{CmdOp, DocId, ObjId, RuntimeOp};
use ccineud_common::registry::{DiagramPos, ParamSet, ParamValue, StateValue, TileRect};
use ccineud_testkit::{assert_golden, Fixture, Harness, NewFileSpec, Scenario};

struct World {
    doc: DocId,
    a: ObjId,
    b: ObjId,
    ground: ObjId,
}

fn build_world(harness: &mut Harness) -> World {
    let doc = harness.new_file(&NewFileSpec::preset("preset.minimal"));
    let mut scenario = Scenario::new(harness, doc);
    let a = scenario.element(
        "element.minimal",
        TileRect::new(0, 0, 2, 1),
        (DiagramPos::new(0, 0), 0),
    );
    let b = scenario.element(
        "element.minimal",
        TileRect::new(6, 0, 2, 1),
        (DiagramPos::new(80, 0), 0),
    );
    let ground = scenario.element(
        "element.grounding.minimal",
        TileRect::new(0, 4, 1, 1),
        (DiagramPos::new(0, 40), 0),
    );
    scenario.line(a, 0, b, 0, "line.minimal", 0);
    scenario.line(b, 1, ground, 0, "line.minimal", 0);
    scenario.state(a, 0, StateValue::Bool(false));
    World {
        doc,
        a,
        b,
        ground,
    }
}

fn assert_ok(harness: &mut Harness, doc: DocId, op: CmdOp) {
    let ack = harness.cmd(doc, &[op]);
    assert!(ack.error.is_none(), "command failed: {:?}", ack.error);
}

fn run_script(harness: &mut Harness) -> World {
    let world = build_world(harness);
    let _ = (world.b, world.ground);
    for cycle in 0..25 {
        assert_ok(
            harness,
            world.doc,
            CmdOp::Rename {
                obj: world.a,
                name: format!("unit-{cycle}"),
            },
        );
        assert_ok(
            harness,
            world.doc,
            CmdOp::SetParams {
                obj: world.a,
                params: ParamSet::from_values(vec![ParamValue::Real(2.0 + f64::from(cycle))]),
            },
        );
        assert_ok(
            harness,
            world.doc,
            CmdOp::MoveDiagram {
                obj: world.a,
                pos: DiagramPos::new(cycle + 1, 0),
                rot: 0,
            },
        );
        assert_ok(
            harness,
            world.doc,
            CmdOp::MoveMap {
                obj: world.a,
                tiles: TileRect::new(400 + cycle, 0, 2, 1),
                rot: 0,
            },
        );
    }
    harness.assert_invariants();
    world
}

#[test]
fn it_det_001_same_instance_replay_has_the_same_trace() {
    let mut harness = Harness::new(Fixture::minimal());
    harness.boot();

    harness.clear_trace();
    let first = run_script(&mut harness);
    let first_dump = harness.trace_dump();
    let first_trace = harness.trace().clone();
    harness.close_doc(first.doc, false).expect("close");

    harness.clear_trace();
    let second = run_script(&mut harness);
    let second_dump = harness.trace_dump();
    first_trace.assert_same(harness.trace());
    assert_eq!(first_dump, second_dump);
    harness.close_doc(second.doc, false).expect("close");

    // The golden file is the hand-inspectable form of the first run. Keep it
    // as a separate artifact so protocol-shape changes show up in review.
    assert_golden("det_minimal", &first_dump);
}

#[test]
fn it_det_002_cross_instance_traces_normalise_object_ids() {
    let mut low = Harness::new_with_id_base(Fixture::minimal(), 0);
    low.boot();
    low.clear_trace();
    let low_world = run_script(&mut low);
    let low_dump = low.trace_dump();
    low.close_doc(low_world.doc, false).expect("close");

    let mut high = Harness::new_with_id_base(Fixture::minimal(), 10_000);
    high.boot();
    high.clear_trace();
    let high_world = run_script(&mut high);
    let high_dump = high.trace_dump();
    high.close_doc(high_world.doc, false).expect("close");

    assert_eq!(
        low_dump, high_dump,
        "normalised traces differ across object-id bases"
    );
}

#[test]
fn it_det_004_same_model_reassembles_identically() {
    let mut harness = Harness::new(Fixture::minimal());
    harness.boot();
    let world = build_world(&mut harness);
    let first = harness.sim(world.doc).rebuild_and_compare();
    assert!(
        first.equal,
        "incremental and full assembly differ: {:?}",
        first.differences
    );
    let second = harness.sim(world.doc).rebuild_and_compare();
    assert!(second.equal);
    assert_eq!(first, second);
}

/// The snapshot values of a document, sampled from the shared scene path.
fn sample_values(harness: &mut Harness, doc: DocId) -> Vec<f32> {
    harness
        .sim(doc)
        .sample()
        .map(|sample| sample.values)
        .expect("the document samples a scene")
}

#[test]
fn it_det_003_resuming_a_saved_world_matches_the_live_run() {
    let mut harness = Harness::new(Fixture::minimal());
    harness.boot();
    let world = build_world(&mut harness);
    // Freeze wall-driven stepping so both paths run the same explicit steps.
    let ack = harness.ops(world.doc, &[RuntimeOp::SetSpeed { speed: 0 }]);
    assert!(ack.error.is_none());

    {
        let mut sim = harness.sim(world.doc);
        assert_eq!(sim.advance(1.0).steps, 10);
    }
    let checkpoint = harness.save_as(world.doc, "det-003").expect("checkpoint save");

    // Continue in place for 300 steps, then take the reference snapshot.
    {
        let mut sim = harness.sim(world.doc);
        assert_eq!(sim.advance(30.0).steps, 300);
    }
    let live = sample_values(&mut harness, world.doc);

    // The same 300 steps from the saved checkpoint must give identical values.
    harness.close_doc(world.doc, false).expect("discard close");
    let resumed_doc = harness.open_file(checkpoint).expect("reopen the checkpoint");
    {
        let mut sim = harness.sim(resumed_doc);
        assert_eq!(sim.advance(30.0).steps, 300);
    }
    let resumed = sample_values(&mut harness, resumed_doc);

    assert_eq!(live.len(), resumed.len(), "the table sizes differ");
    for (index, (live, resumed)) in live.iter().zip(&resumed).enumerate() {
        assert_eq!(
            live.to_bits(),
            resumed.to_bits(),
            "row {index} differs between the live run and the resumed run: {live} vs {resumed}"
        );
    }
    harness.assert_invariants();
}

/// The storage keys of a workspace: the index, the settings and one file.
fn storage_snapshot(harness: &Harness, file: &str) -> Vec<(String, Option<Vec<u8>>)> {
    ["files", "settings", file]
        .into_iter()
        .map(|key| (key.to_owned(), harness.storage_bytes(key)))
        .collect()
}

fn first_element(harness: &Harness, doc: DocId) -> ObjId {
    use ccineud_common::proto::ObjKind;
    harness
        .objects(doc)
        .into_iter()
        .find(|(_, kind)| *kind == ObjKind::Element)
        .map(|(obj, _)| obj)
        .expect("the example grid has elements")
}

#[test]
fn it_det_011_a_recorded_stream_replays_into_the_same_trace_and_files() {
    let mut recorded = Harness::new(Fixture::baseline());
    recorded.boot();
    recorded.start_recording();

    // Empty workspace → new file → edit and runtime operations → tab switch →
    // save → close → open → quit.
    let doc = recorded.new_file(&NewFileSpec::preset("preset.example"));
    let ack = recorded.cmd(
        doc,
        &[CmdOp::Rename {
            obj: first_element(&recorded, doc),
            name: "replayed".to_owned(),
        }],
    );
    assert!(ack.error.is_none(), "{:?}", ack.error);
    let ack = recorded.ops(
        doc,
        &[
            RuntimeOp::SetSpeed { speed: 10 },
            RuntimeOp::SetPaused { paused: false },
            RuntimeOp::SetLoadLevel { scale: 1.0 },
        ],
    );
    assert!(ack.error.is_none(), "{:?}", ack.error);
    recorded.tick_many(24, 0.05);

    let file = recorded.save_as(doc, "det-011").expect("save as");
    let other = recorded.new_file(&NewFileSpec::preset("preset.empty"));
    recorded.activate(doc);
    recorded.tick_many(6, 0.05);
    recorded.close_doc(other, false).expect("discard close");
    let reopened = recorded.open_file(file).expect("open");
    recorded.activate(reopened);
    recorded.tick_many(12, 0.05);
    let ack = recorded.ops(reopened, &[RuntimeOp::SetSpeed { speed: 0 }]);
    assert!(ack.error.is_none(), "{:?}", ack.error);
    recorded.save(reopened).expect("save");
    assert!(recorded.quit(true), "the recorded run exits");

    let replay = recorded.stop_recording();
    assert!(!replay.is_empty());
    let expected_dump = recorded.trace_dump();
    let expected_files = storage_snapshot(&recorded, &ccineud_main::file::file_key(file));
    let expected_ticks = recorded.tick_count();

    // The text form is the inspectable artifact; it has to round-trip exactly.
    let text = replay.to_text();
    let parsed = ccineud_testkit::ReplayFile::from_text(&text).expect("the text form parses");
    assert_eq!(parsed, replay);

    let mut replayed = Harness::new(Fixture::baseline());
    replayed.boot();
    parsed.replay(&mut replayed).expect("the stream replays");
    assert_eq!(replayed.tick_count(), expected_ticks, "the tick schedule matches");
    assert!(replayed.exited(), "the recorded quit exits the replay");
    assert_eq!(
        replayed.trace_dump(),
        expected_dump,
        "the replayed message stream differs"
    );
    assert_eq!(
        storage_snapshot(&replayed, &ccineud_main::file::file_key(file)),
        expected_files,
        "the replayed files differ"
    );
    replayed.assert_invariants();
}
