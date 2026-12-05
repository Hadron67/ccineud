//! Alarm rules, history and the diagnostic/solver failure path (`IT-ALARM`,
//! `IT-OPS-018/019`).

use ccineud_common::proto::{CmdOp, DocState, LogKind, ObjId};
use ccineud_common::registry::{
    AlarmLevel, AlarmRule, AlarmSubject, CmpOp, ExprProgram, GroupBy, Instr, L10nKey, ParamSet,
    ParamValue, TagFilter,
};
use ccineud_main::testkit::SolverConfigPatch;
use ccineud_testkit::{Fixture, Harness, NewFileSpec};
use ccineud_util::Id;

/// The baseline content plus one element alarm rule over the residential load
/// power: triggered while `p_kw > 10`, grouped per element definition.
fn load_alarm_fixture() -> Fixture {
    let mut registry = ccineud_common::content::build();
    let load_metric = registry
        .metrics
        .iter()
        .position(|metric| metric.key.as_str() == "metric.element.load")
        .expect("baseline content declares the load statistic metric");
    let load_metric = Id::new(load_metric as u32);
    let program = ExprProgram::new(vec![
        Instr::Arg(0),
        Instr::Push(10.0),
        Instr::Cmp(CmpOp::Gt),
    ]);
    registry.programs.push(program);
    let program = Id::new((registry.programs.len() - 1) as u32);
    let mut load_tags = ccineud_common::registry::TagSet::new();
    load_tags.insert(registry.tag_id("load").expect("the load tag exists"));
    let filter = TagFilter {
        all: load_tags,
        ..TagFilter::default()
    };
    registry.rules.alarms.push(AlarmRule {
        code: 42,
        level: AlarmLevel::Warning,
        subject: AlarmSubject::Element,
        filter,
        program,
        args: vec![load_metric],
        group: Some(GroupBy::ElementDef),
        text_key: L10nKey::new("alarm.load_unpowered"),
    });
    Fixture {
        name: "load-alarm",
        registry,
    }
}

fn harness() -> Harness {
    let mut harness = Harness::new(load_alarm_fixture());
    harness.boot();
    harness
}

fn residential_load(harness: &Harness, doc: ccineud_common::proto::DocId) -> (ObjId, ParamSet) {
    let session = harness.session(doc);
    for (handle, element) in session.world.model.elements() {
        let matches = session
            .registry
            .element_def(element.def)
            .map(|def| def.key.as_str() == "element.load.residential")
            .unwrap_or(false);
        if matches {
            let obj = session
                .world
                .model
                .element_id(handle)
                .expect("live element has an object id");
            return (obj, element.params.clone());
        }
    }
    panic!("the example grid has a residential load");
}

fn with_load_power(params: &ParamSet, p_kw: f64) -> ParamSet {
    let mut values = params.values.clone();
    values[0] = ParamValue::Real(p_kw);
    ParamSet::from_values(values)
}

#[test]
fn it_alarm_006_load_rule_is_grouped_and_keeps_its_identity() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let (load, params) = residential_load(&harness, doc);
    for _ in 0..4 {
        harness.tick();
    }
    let alarms = harness.alarms(doc);
    assert_eq!(alarms.len(), 1, "one grouped load alarm, not one per load");
    let alarm = alarms.values().next().expect("one alarm");
    assert_eq!(alarm.code, 42);
    assert_eq!(alarm.level, 1, "warning level");
    assert_eq!(alarm.subjects, vec![ccineud_common::proto::Subject::Element(load)]);
    assert_eq!(alarm.params, vec![1.0], "grouped alarm carries the count");
    let id = alarm.id;
    let since = alarm.since;
    assert!(since.is_finite());

    // The condition persists: same id, same start time.
    for _ in 0..3 {
        harness.tick();
    }
    let again = harness.alarms(doc);
    assert_eq!(again.len(), 1);
    let again = again.values().next().expect("still one alarm");
    assert_eq!(again.id, id);
    assert_eq!(again.since, since);

    // Dropping the load power clears it; raising it again resurrects the same
    // id with a new start time.
    let ack = harness.cmd(
        doc,
        &[CmdOp::SetParams {
            obj: load,
            params: with_load_power(&params, 5.0),
        }],
    );
    assert!(ack.error.is_none(), "set params: {:?}", ack.error);
    assert!(harness.alarms(doc).is_empty(), "the load alarm cleared");

    harness.tick();
    let ack = harness.cmd(
        doc,
        &[CmdOp::SetParams {
            obj: load,
            params: with_load_power(&params, 30.0),
        }],
    );
    assert!(ack.error.is_none(), "set params back: {:?}", ack.error);
    let alarms = harness.alarms(doc);
    assert_eq!(alarms.len(), 1);
    let alarm = alarms.values().next().expect("alarm returned");
    assert_eq!(alarm.id, id, "the id only depends on (code, subjects)");
    assert!(alarm.since >= since);
    harness.assert_invariants();
}

#[test]
fn it_alarm_012_edits_append_log_entries() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let (load, _) = residential_load(&harness, doc);
    let before = harness.logs(doc).len();
    let ack = harness.cmd(
        doc,
        &[CmdOp::Rename {
            obj: load,
            name: "居民楼".to_owned(),
        }],
    );
    assert!(ack.error.is_none());
    let logs = harness.logs(doc);
    assert!(logs.len() > before, "the edit appended a log entry");
    let entry = logs.last().expect("at least one entry");
    assert_eq!(entry.kind, LogKind::Edit);
    assert!(entry.subjects.contains(&load));
    assert!(entry.sim_time.is_finite());
}

#[test]
fn it_ops_018_019_solver_failure_freezes_and_recovers_after_an_edit() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let (load, _) = residential_load(&harness, doc);
    for _ in 0..4 {
        harness.tick();
    }
    assert_eq!(harness.doc_state(doc), DocState::Running);

    // Tighten the Newton limits through the test hook; the next step fails.
    {
        let mut sim = harness.sim(doc);
        sim.force_solver_failure();
    }
    for _ in 0..12 {
        harness.tick();
    }
    assert_eq!(harness.doc_state(doc), DocState::Failed);
    let diag = harness.diag(doc);
    assert!(!diag.is_empty(), "the failed step publishes diagnostics");
    let alarms = harness.alarms(doc);
    assert!(
        alarms.values().any(|alarm| alarm.level == 2),
        "the failure surfaces as an error alarm"
    );
    let frozen = harness.session(doc).world.run.sim_time;
    for _ in 0..6 {
        harness.tick();
    }
    assert_eq!(
        harness.session(doc).world.run.sim_time,
        frozen,
        "a failed document does not advance"
    );

    // Restore the solver limits, then make a successful edit: the batch retries
    // one advance and the document runs again.
    {
        let mut sim = harness.sim(doc);
        sim.set_solver_config(SolverConfigPatch {
            atol: Some(1e-9),
            rtol: Some(1e-9),
            max_iter: Some(20),
            max_attempts: Some(8),
            ..SolverConfigPatch::default()
        })
        .expect("the runtime fields are valid");
    }
    let ack = harness.cmd(
        doc,
        &[CmdOp::Rename {
            obj: load,
            name: "recovered".to_owned(),
        }],
    );
    assert!(ack.error.is_none());
    assert_eq!(harness.doc_state(doc), DocState::Running);
    assert!(
        !harness.alarms(doc).values().any(|alarm| alarm.level == 2),
        "the error alarm clears after recovery"
    );
    let after = harness.session(doc).world.run.sim_time;
    assert!(after > frozen, "time resumes from the last accepted step");
    harness.assert_invariants();
}

#[test]
fn it_ops_014_history_has_one_sample_per_simulation_second() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    {
        let mut sim = harness.sim(doc);
        sim.advance(3.0);
    }
    let samples = harness.history(
        doc,
        ccineud_common::proto::HistoryRange {
            from_sim: 0.0,
            to_sim: 4.0,
        },
    );
    assert_eq!(samples.len(), 3, "samples at 1 s, 2 s and 3 s");
    for (index, sample) in samples.iter().enumerate() {
        let expected = (index + 1) as f64;
        assert!((sample.sim_time - expected).abs() < 1e-9);
        assert_eq!(sample.values.len(), 1, "one value per stat rule");
        assert!(sample.values.iter().all(|value| value.is_finite()));
    }
    let empty = harness.history(
        doc,
        ccineud_common::proto::HistoryRange {
            from_sim: 100.0,
            to_sim: 200.0,
        },
    );
    assert!(empty.is_empty());
}

fn load_object(harness: &Harness, doc: ccineud_common::proto::DocId) -> ObjId {
    let registry = harness.registry();
    let load_tag = registry.tag_id("load").expect("the load tag exists");
    harness
        .session(doc)
        .world
        .model
        .elements()
        .find_map(|(handle, element)| {
            let def = registry.element_def(element.def)?;
            if def.tags.contains(load_tag) {
                harness.session(doc).world.model.element_id(handle)
            } else {
                None
            }
        })
        .expect("the example grid has a load")
}

#[test]
fn it_alarm_015_objectives_complete_and_persist() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));

    // The initial report carries every rule: the instant one is already done,
    // the one-second one waits with its `since` at the load time.
    let states = harness.objectives(doc).clone();
    assert_eq!(states.len(), 2, "both baseline objectives are reported");
    assert!(states[&1].done, "the instant objective completes at load");
    assert!(!states[&2].done, "the duration objective waits");
    assert_eq!(states[&2].since, Some(0.0));

    {
        let mut sim = harness.sim(doc);
        sim.advance(1.2);
    }
    // Any accepted batch refreshes the rules; an empty batch is enough.
    harness.cmd(doc, &[]);
    let states = harness.objectives(doc).clone();
    assert!(states[&2].done, "the duration objective completes");
    assert_eq!(states[&2].since, Some(0.0));
    assert_eq!(
        harness.session(doc).world.run.objectives,
        vec![1, 2],
        "completion is recorded in the run state"
    );

    // Completion only records: removing the load does not revoke it.
    let load = load_object(&harness, doc);
    let ack = harness.cmd(doc, &[CmdOp::Remove { obj: load }]);
    assert!(ack.error.is_none());
    harness.tick();
    assert_eq!(harness.session(doc).world.run.objectives, vec![1, 2]);
    assert!(harness.objectives(doc)[&1].done);

    // Completed objectives travel with the save.
    let file = harness.save_as(doc, "objectives").expect("save as");
    harness.close_doc(doc, false).expect("discard close");
    let opened = harness.open_file(file).expect("open");
    let states = harness.objectives(opened).clone();
    assert_eq!(states.len(), 2);
    assert!(states[&1].done && states[&2].done);
    assert_eq!(harness.session(opened).world.run.objectives, vec![1, 2]);
    harness.assert_invariants();
}
