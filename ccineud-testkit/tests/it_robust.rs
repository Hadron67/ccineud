//! `IT-ROBUST`: extreme inputs, message floods and clock degeneracy.
//!
//! These cases only require "reject cleanly, never panic, never corrupt"; they
//! do not assert performance budgets.

use ccineud_common::proto::{CmdOp, FileOp, RenderMsg};
use ccineud_common::registry::{DiagramPos, ParamSet, ParamValue, TileRect};
use ccineud_common::proto::ErrorCode;
use ccineud_testkit::{Fixture, Harness, NewFileSpec, Scenario};
use ccineud_util::Id;

fn minimal_element_rect() -> TileRect {
    TileRect::new(0, 0, 2, 1)
}

#[test]
fn it_robust_001_extreme_inputs_are_rejected_cleanly() {
    let mut harness = Harness::new(Fixture::minimal());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.minimal"));
    let mut scenario = Scenario::new(&mut harness, doc);
    let element = scenario.element(
        "element.minimal",
        minimal_element_rect(),
        (DiagramPos::new(0, 0), 0),
    );
    drop(scenario);
    let registry = harness.registry().clone();
    let def = *registry
        .by_key
        .get(&ccineud_common::registry::Key::new("element.minimal"))
        .expect("minimal def");
    let preset = registry
        .element_def(def)
        .expect("def")
        .presets
        .first()
        .expect("preset")
        .clone();

    // Extreme coordinates / footprint.
    let ack = harness.cmd(
        doc,
        &[CmdOp::Place {
            def,
            preset: 0,
            diagram: Some((DiagramPos::new(i32::MIN, i32::MAX), 0)),
            map: (TileRect::new(i32::MIN, i32::MAX, 2, 1), 0),
            dims: preset.dims.clone(),
            params: preset.params.clone(),
            states: preset.states.clone(),
            group: None,
            name: String::new(),
        }],
    );
    assert!(ack.error.is_some(), "extreme placement was accepted");
    assert_eq!(harness.session(doc).world.model.counts().0, 1);

    // A one-megabyte name.
    let ack = harness.cmd(
        doc,
        &[CmdOp::Rename {
            obj: element,
            name: "x".repeat(1024 * 1024),
        }],
    );
    assert_eq!(ack.error.map(|error| error.code), Some(ErrorCode::NAME_INVALID));

    // Unknown object ids.
    let ack = harness.cmd(
        doc,
        &[CmdOp::Remove {
            obj: ccineud_common::proto::ObjId(u64::MAX),
        }],
    );
    assert_eq!(
        ack.error.map(|error| error.code),
        Some(ErrorCode::UNKNOWN_OBJECT)
    );

    // Empty batches and empty member lists.
    let ack = harness.cmd(doc, &[]);
    assert_eq!(ack.error.map(|error| error.code), Some(ErrorCode::BAD_REQUEST));
    let ack = harness.ops(doc, &[]);
    assert_eq!(ack.error.map(|error| error.code), Some(ErrorCode::BAD_REQUEST));
    let ack = harness.cmd(doc, &[CmdOp::SetGroup { members: Vec::new(), group: None }]);
    assert!(ack.error.is_none(), "empty SetGroup must be a no-op");
    let ack = harness.cmd(
        doc,
        &[CmdOp::MakeBundle {
            members: Vec::new(),
            expanded: true,
        }],
    );
    assert_eq!(ack.error.map(|error| error.code), Some(ErrorCode::BAD_REQUEST));

    harness.assert_invariants();
}

#[test]
fn it_robust_002_non_finite_parameters_are_rejected() {
    let mut harness = Harness::new(Fixture::minimal());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.minimal"));
    let mut scenario = Scenario::new(&mut harness, doc);
    let element = scenario.element(
        "element.minimal",
        minimal_element_rect(),
        (DiagramPos::new(0, 0), 0),
    );
    drop(scenario);
    // The wire codec rejects non-finite floats, so exercise the field-level
    // validation through the shared direct edit path instead of the protocol.
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let outcome = harness.sim(doc).apply(&[CmdOp::SetParams {
            obj: element,
            params: ParamSet::from_values(vec![ParamValue::Real(value)]),
        }]);
        assert_eq!(
            outcome.error.map(|error| error.code),
            Some(ErrorCode::PARAM_NOT_FINITE),
            "value {value} was accepted"
        );
    }
    harness.assert_invariants();
}

#[test]
fn it_robust_004_ten_thousand_messages_are_consumed_without_panic() {
    let mut harness = Harness::new(Fixture::minimal());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.minimal"));
    for _ in 0..10_000 {
        harness.push_render(&RenderMsg::DocUi {
            doc,
            blob: Vec::new(),
        });
    }
    harness.tick();
    assert!(harness.game().session(doc).is_some());
    assert_eq!(harness.active_doc(), Some(doc));
    harness.tick();
    harness.assert_invariants();
}

#[test]
fn it_robust_011_extreme_dt_sequences_do_not_break_the_clock() {
    let mut harness = Harness::new(Fixture::minimal());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.minimal"));
    let mut last = harness.session(doc).world.run.sim_time;
    for delta in [0.0, 1.0e-9, 10.0, -1.0, f64::NAN, 0.25, 0.0, 1.0] {
        harness.tick_dt(delta);
        let now = harness.session(doc).world.run.sim_time;
        assert!(
            now >= last,
            "simulation time went backwards after dt={delta}: {last} -> {now}"
        );
        assert!(now.is_finite(), "simulation time is not finite after dt={delta}");
        last = now;
    }
    harness.assert_invariants();
}

#[test]
fn it_robust_012_object_id_exhaustion_is_reported_and_does_not_wrap() {
    let mut harness = Harness::new_with_id_base(Fixture::baseline(), u64::MAX - 2);
    harness.boot();
    let registry = harness.registry().clone();
    let map = registry
        .map_presets
        .iter()
        .position(|preset| preset.key.as_str() == "preset.example")
        .expect("example preset");
    let req = harness.send_file_cmd(FileOp::New {
        kind: ccineud_common::proto::FileKind::Save,
        map: Id::new(map as u32),
        load_level: 1.0,
        start_of_day: 0.0,
    });
    let result = harness.wait_file_result(req);
    assert_eq!(result, Err(ErrorCode::ID_EXHAUSTED));
    assert!(
        harness.game().workspace().is_empty(),
        "a failed load must not leave a document behind"
    );
}
