//! `IT-ROBUST`: extreme inputs, message floods and clock degeneracy.
//!
//! These cases only require "reject cleanly, never panic, never corrupt"; they
//! do not assert performance budgets.

use ccineud_common::proto::{CmdOp, DocId, FileOp, RenderMsg};
use ccineud_common::registry::{DiagramPos, ParamSet, ParamValue, TileRect};
use ccineud_common::proto::ErrorCode;
use ccineud_testkit::{AckView, Fixture, Harness, NewFileSpec, Scenario};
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

// ---------------------------------------------------------------------------
// IT-ROBUST-006/009: malformed frames and error-code text keys
// ---------------------------------------------------------------------------

use ccineud_common::codec::Encode;

fn custom_frame(kind: u16, seq: u32, payload: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    (payload.len() as u32).encode(&mut bytes);
    kind.encode(&mut bytes);
    0u16.encode(&mut bytes);
    seq.encode(&mut bytes);
    bytes.extend_from_slice(payload);
    bytes
}

#[test]
fn it_robust_006_unknown_frame_kinds_and_enum_tags_are_dropped() {
    let mut harness = Harness::new(Fixture::minimal());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.minimal"));
    let before = harness.session(doc).world.model.clone();

    // Unknown message kind.
    harness.push_raw(custom_frame(999, 1, &[]));

    // Known `Cmd` kind with an unknown `CmdOp` tag.
    let mut payload = Vec::new();
    doc.encode(&mut payload);
    1u32.encode(&mut payload); // request id
    1u32.encode(&mut payload); // one operation
    200u8.encode(&mut payload); // unknown CmdOp tag
    harness.push_raw(custom_frame(103, 2, &payload));

    harness.tick();
    assert_eq!(harness.session(doc).world.model, before);
    assert!(harness.game().session(doc).is_some());
    harness.assert_invariants();
}

#[test]
fn it_robust_009_error_codes_have_text_keys() {
    let codes = [
        ErrorCode::OK,
        ErrorCode::UNKNOWN_OBJECT,
        ErrorCode::OBJ_KIND_MISMATCH,
        ErrorCode::ROLE_MISMATCH,
        ErrorCode::UNKNOWN_ELEMENT_DEF,
        ErrorCode::UNKNOWN_PRESET,
        ErrorCode::UNKNOWN_CONDUCTOR,
        ErrorCode::UNKNOWN_TILE,
        ErrorCode::UNKNOWN_METRIC,
        ErrorCode::UNKNOWN_MAP_PRESET,
        ErrorCode::FIELD_NOT_SUPPORTED,
        ErrorCode::CLIPBOARD_EMPTY,
        ErrorCode::ID_EXHAUSTED,
        ErrorCode::NAME_INVALID,
        ErrorCode::PARAM_COUNT,
        ErrorCode::PARAM_TYPE,
        ErrorCode::PARAM_RANGE,
        ErrorCode::PARAM_STEP,
        ErrorCode::PARAM_NOT_FINITE,
        ErrorCode::PARAM_VALUE_INVALID,
        ErrorCode::DIMS_INVALID,
        ErrorCode::STATE_SLOT_OUT_OF_RANGE,
        ErrorCode::STATE_TYPE_MISMATCH,
        ErrorCode::STATE_OUT_OF_RANGE,
        ErrorCode::TILE_DENIED,
        ErrorCode::FOOTPRINT_OVERLAP,
        ErrorCode::FOOTPRINT_INVALID,
        ErrorCode::COORDINATE_OUT_OF_RANGE,
        ErrorCode::PLACEMENT_MISSING,
        ErrorCode::BAD_REQUEST,
        ErrorCode::DOCUMENTS_OPEN,
        ErrorCode::CONTENT_INVALID,
    ];
    for code in codes {
        let key = code.text_key();
        assert!(!key.is_empty(), "{code:?} has no text key");
        assert!(
            key.starts_with("err."),
            "{code:?} has unexpected text key {key}"
        );
    }

    // A real failure path produces a code whose text key is present too.
    let mut harness = Harness::new(Fixture::minimal());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.minimal"));
    let ack = harness.cmd(
        doc,
        &[CmdOp::Remove {
            obj: ccineud_common::proto::ObjId(u64::MAX),
        }],
    );
    let code = ack.error.expect("the removal must fail").code;
    assert!(code.text_key().starts_with("err."));
}

// ---------------------------------------------------------------------------
// IT-ROBUST-005: request numbers are monotonic and wrap from `u32::MAX` to 1
// ---------------------------------------------------------------------------

fn push_cmd_with_req(harness: &mut Harness, doc: DocId, req: u32, ops: Vec<CmdOp>) -> AckView {
    harness.push_render(&RenderMsg::Cmd { doc, req, ops });
    harness.tick();
    harness
        .peer_mut()
        .take_ack(doc, req)
        .unwrap_or_else(|| panic!("request {req} was not acknowledged"))
}

fn no_op_group() -> CmdOp {
    CmdOp::SetGroup {
        members: Vec::new(),
        group: None,
    }
}

#[test]
fn it_robust_005_duplicate_requests_are_rejected() {
    let mut harness = Harness::new(Fixture::minimal());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.minimal"));
    let element = {
        let mut scenario = Scenario::new(&mut harness, doc);
        let element = scenario.element(
            "element.minimal",
            minimal_element_rect(),
            (DiagramPos::new(0, 0), 0),
        );
        drop(scenario);
        element
    };

    // The first use of a request number is applied.
    let req = harness.peek_request();
    let ack = harness.cmd(
        doc,
        &[CmdOp::Rename {
            obj: element,
            name: "first".to_owned(),
        }],
    );
    assert!(ack.error.is_none(), "the first batch failed: {:?}", ack.error);
    assert_eq!(harness.last_request(), req);
    let version = harness.session(doc).world.model.version;

    // The same number again with a different payload is rejected before it is
    // applied: the model version does not move.
    let ack = push_cmd_with_req(
        &mut harness,
        doc,
        req,
        vec![CmdOp::Rename {
            obj: element,
            name: "second".to_owned(),
        }],
    );
    assert_eq!(
        ack.error.map(|error| error.code),
        Some(ErrorCode::BAD_REQUEST),
        "a duplicate request number was applied"
    );
    assert_eq!(harness.session(doc).world.model.version, version);

    // File commands share the counter and are rejected the same way.
    let file_req = harness.peek_request();
    let files = harness.list_files(None);
    assert!(files.is_empty());
    harness.push_render(&RenderMsg::FileCmd {
        req: file_req,
        op: FileOp::ListFiles { kind: None },
    });
    harness.tick();
    assert_eq!(
        harness.peer_mut().take_file_result(file_req),
        Some(Err(ErrorCode::BAD_REQUEST)),
        "a duplicate file request number was answered"
    );
    harness.assert_invariants();
}

#[test]
fn it_robust_005_out_of_order_requests_are_rejected() {
    let mut harness = Harness::new(Fixture::minimal());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.minimal"));
    let newer = harness.last_request() + 10;

    // Gaps are legal: requests without a receipt (`TerrainRequest`,
    // `RequestHistory`) consume the same counter.
    let ack = push_cmd_with_req(&mut harness, doc, newer, vec![no_op_group()]);
    assert!(ack.error.is_none(), "a forward gap was rejected: {:?}", ack.error);

    // A never-used number behind the high-water mark is still out of order.
    let ack = push_cmd_with_req(&mut harness, doc, newer - 3, vec![no_op_group()]);
    assert_eq!(
        ack.error.map(|error| error.code),
        Some(ErrorCode::BAD_REQUEST),
        "an older request number was applied"
    );
    harness.assert_invariants();
}

#[test]
fn it_robust_005_request_numbers_wrap_to_one() {
    let mut harness = Harness::new(Fixture::minimal());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.minimal"));
    harness.set_last_request(u32::MAX);
    assert_eq!(harness.peek_request(), 1, "the counter must wrap to 1");

    // 0 is never a request number, before or after the wrap.
    let ack = push_cmd_with_req(&mut harness, doc, 0, vec![no_op_group()]);
    assert_eq!(ack.error.map(|error| error.code), Some(ErrorCode::BAD_REQUEST));

    // The wrapped number is accepted, then not reused.
    let ack = harness.cmd(doc, &[no_op_group()]);
    assert!(ack.error.is_none(), "the wrapped number was rejected: {:?}", ack.error);
    let ack = push_cmd_with_req(&mut harness, doc, 1, vec![no_op_group()]);
    assert_eq!(ack.error.map(|error| error.code), Some(ErrorCode::BAD_REQUEST));

    // Pre-wrap numbers are behind the high-water mark again.
    let ack = push_cmd_with_req(&mut harness, doc, u32::MAX, vec![no_op_group()]);
    assert_eq!(ack.error.map(|error| error.code), Some(ErrorCode::BAD_REQUEST));

    // The sequence continues from 2.
    let ack = harness.cmd(doc, &[no_op_group()]);
    assert!(ack.error.is_none(), "the sequence did not continue: {:?}", ack.error);
    harness.assert_invariants();
}
