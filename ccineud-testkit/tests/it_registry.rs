//! `IT-REG`: fixtures, registry determinism and startup validation.

use ccineud_common::registry::{DiagramPos, TileRect};
use ccineud_main::error::ErrorCode;
use ccineud_main::runtime::AppMode;
use ccineud_testkit::{Fixture, Harness, NewFileSpec, Scenario};

#[test]
fn it_reg_001_baseline_construction_is_deterministic() {
    let first = Fixture::baseline();
    let second = Fixture::baseline();
    assert_eq!(first.registry.schema, second.registry.schema);
    assert_eq!(first.registry.content, second.registry.content);
    let first_keys: Vec<String> = first
        .registry
        .element_defs
        .iter()
        .map(|def| def.key.as_str().to_owned())
        .collect();
    let second_keys: Vec<String> = second
        .registry
        .element_defs
        .iter()
        .map(|def| def.key.as_str().to_owned())
        .collect();
    assert_eq!(first_keys, second_keys);
    assert_eq!(first.meta(), second.meta());
}

#[test]
fn it_reg_002_invalid_fixtures_fail_startup_validation() {
    // Rule 7 has no data representation (typed local indices cannot reference
    // another definition), so the constructible violations are 1..=6, 8..=11.
    for rule in [1u8, 2, 3, 4, 5, 6, 8, 9, 10, 11] {
        let harness = Harness::new(Fixture::invalid(rule));
        match harness.game().mode() {
            AppMode::Fatal { error } => {
                assert_eq!(error.code, ErrorCode::CONTENT_INVALID, "rule {rule}");
                assert!(!error.items.is_empty(), "rule {rule}: no items");
                assert!(
                    error.items.iter().all(|item| item.rule.0 == rule),
                    "rule {rule} reported other rules: {:?}",
                    error.items
                );
            }
            other => panic!("invalid({rule}) did not reach Fatal: {other:?}"),
        }
    }
}

#[test]
fn it_reg_003_minimal_fixture_boots_builds_and_runs() {
    let mut harness = Harness::new(Fixture::minimal());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.minimal"));
    let mut scenario = Scenario::new(&mut harness, doc);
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
    drop(scenario);
    harness.assert_invariants();
    assert!(harness.session(doc).binding_report().valid);

    let start = harness.session(doc).world.run.sim_time;
    harness.tick_many(30, 1.0 / 60.0);
    assert!(
        harness.session(doc).world.run.sim_time > start,
        "the minimal world did not advance"
    );
    harness.assert_invariants();
}

#[test]
fn it_reg_004_minimal_fixture_survives_save_and_reopen() {
    let mut harness = Harness::new(Fixture::minimal());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.minimal"));
    let mut scenario = Scenario::new(&mut harness, doc);
    let a = scenario.element(
        "element.minimal",
        TileRect::new(0, 0, 2, 1),
        (DiagramPos::new(0, 0), 0),
    );
    drop(scenario);
    let file = harness.save_as(doc, "minimal").expect("save as");
    harness.close_doc(doc, false).expect("close");
    let reopened = harness.open_file(file).expect("open");
    harness.assert_invariants();
    let model = &harness.session(reopened).world.model;
    assert!(model.obj(a).is_some());
}
