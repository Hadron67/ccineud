//! `IT-DET`: same-script determinism, cross-instance normalisation and the
//! first golden trace.
//!
//! The script runs on the `minimal` fixture so the golden dump stays small and
//! hand-inspectable. It places three objects, draws two lines and executes one
//! hundred small edits, then asserts the normalised trace replays identically
//! in the same instance and in a second instance with a different `ObjId` base.

use ccineud_common::proto::{CmdOp, DocId, ObjId};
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
