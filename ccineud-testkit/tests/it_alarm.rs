//! Alarm rules, history and the diagnostic/solver failure path (`IT-ALARM`,
//! `IT-OPS-018/019`).

use ccineud_common::proto::{CmdOp, DocId, DocState, LogKind, ObjId, Subject};
use ccineud_common::registry::{
    AlarmLevel, AlarmRule, AlarmSubject, CmpOp, DiagramPos, ExprProgram, GroupBy, Instr, L10nKey,
    LimitKind, Metric, MetricSource, ParamSet, ParamValue, Role, TagFilter, TagSet, UnitDef,
};
use ccineud_main::testkit::SolverConfigPatch;
use ccineud_testkit::{Fixture, Harness, NewFileSpec, Scenario};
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
    // The rule reads the load metric, so every definition the filter can match
    // has to declare it.
    let load_tag = registry.tag_id("load").expect("the load tag exists");
    for def in &mut registry.element_defs {
        if def.tags.contains(load_tag) && !def.metrics.contains(&load_metric) {
            def.metrics.push(load_metric);
        }
    }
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
    registry.content = registry.compute_content_hash();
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

#[test]
fn it_alarm_009_core_diagnostics_map_to_model_subjects() {
    use ccineud_common::proto::Subject;
    use ccineud_core::diag::{Code, Diagnostic};
    use ccineud_core::ids::{ElementId, NodeId};
    use ccineud_main::assemble::{NodeKey, PartKey, UnitKey};

    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));

    // Pick one element primitive and one of its internal nodes from the live
    // binding table.
    let (element_obj, element_id, node_id) = {
        let world = &harness.session(doc).world;
        let unit = world
            .sim
            .assembly
            .binding
            .units
            .iter()
            .find(|unit| {
                matches!(unit.unit, UnitKey::Element(_))
                    && unit
                        .parts
                        .iter()
                        .any(|(key, _)| matches!(key, PartKey::Prim { .. }))
                    && !unit.nodes.is_empty()
            })
            .expect("a model element unit with a primitive and a node");
        let (part_key, element_id) = unit
            .parts
            .iter()
            .find(|(key, _)| matches!(key, PartKey::Prim { .. }))
            .expect("an element primitive");
        let (node_key, node_id) = unit.nodes.first().expect("an internal node");
        let element_handle = match part_key {
            PartKey::Prim { element, .. } => *element,
            PartKey::LineGroupPart { .. } => unreachable!(),
        };
        let node_element = match node_key {
            NodeKey::ElementDefNet { element, .. } => *element,
        };
        (
            world.model.element_id(element_handle).expect("element id"),
            *element_id,
            (*node_id, world.model.element_id(node_element).expect("node element id")),
        )
    };
    let (node_id, node_obj) = node_id;

    // Handles the binding table does not know map to nothing; the diagnostic
    // itself is still reported with its code and message fallback.
    let unknown = Diagnostic::error(Code::LimitSaturated)
        .with_element(ElementId::new(0xffff_ff00))
        .with_node(NodeId::new(0xffff_ff00));
    harness.session_mut(doc).world.sim.diagnostics = vec![unknown];
    harness.cmd(doc, &[]);
    let items = harness.diag(doc).to_vec();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].code, Code::LimitSaturated.as_u16());
    assert!(items[0].subjects.is_empty(), "unknown handles stay unmapped");

    // A known element handle maps to its owning object; the node maps to the
    // same element, and the subject list is deduplicated.
    let diagnostic = Diagnostic::error(Code::LimitSaturated)
        .with_element(element_id)
        .with_node(node_id);
    harness.session_mut(doc).world.sim.diagnostics = vec![diagnostic];
    harness.cmd(doc, &[]);
    let items = harness.diag(doc).to_vec();
    assert_eq!(
        items[0].subjects,
        vec![Subject::Element(element_obj)],
        "element and node map to the same element subject"
    );
    assert_eq!(node_obj, element_obj, "the node belongs to the element");

    // The synthesized error alarm carries the same subjects.
    let alarm = harness
        .alarms(doc)
        .values()
        .find(|alarm| alarm.code == Code::LimitSaturated.as_u16())
        .expect("a synthesized error alarm")
        .clone();
    assert_eq!(alarm.level, 2, "error level");
    assert_eq!(alarm.subjects, items[0].subjects);

    // Clearing the diagnostics clears the item and the alarm.
    harness.session_mut(doc).world.sim.diagnostics.clear();
    harness.cmd(doc, &[]);
    assert!(harness.diag(doc).is_empty());
    assert!(harness
        .alarms(doc)
        .values()
        .all(|alarm| alarm.code != Code::LimitSaturated.as_u16()));
}

// ---------------------------------------------------------------------------
// IT-ALARM-008/017: subjects/params/text keys and level aggregation
// ---------------------------------------------------------------------------

/// Presses a rule over the residential load power into the baseline registry.
fn push_load_rule(
    registry: &mut ccineud_common::registry::Registry,
    metric: Id<ccineud_common::registry::Metric>,
    filter: TagFilter,
    threshold: f64,
    code: u16,
    level: AlarmLevel,
    text_key: &str,
) {
    registry.programs.push(ExprProgram::new(vec![
        Instr::Arg(0),
        Instr::Push(threshold),
        Instr::Cmp(CmpOp::Gt),
    ]));
    let program = Id::new((registry.programs.len() - 1) as u32);
    registry.rules.alarms.push(AlarmRule {
        code,
        level,
        subject: AlarmSubject::Element,
        filter,
        program,
        args: vec![metric],
        group: None,
        text_key: L10nKey::new(text_key),
    });
}

/// Three load-power rules with distinct levels and thresholds:
/// `44` warns above 5 kW, `42` warns above 10 kW, `43` errors above 20 kW.
fn severity_alarm_fixture() -> Fixture {
    let mut registry = ccineud_common::content::build();
    let metric = registry
        .metrics
        .iter()
        .position(|metric| metric.key.as_str() == "metric.element.load")
        .map(|index| Id::new(index as u32))
        .expect("the load metric exists");
    let load_tag = registry.tag_id("load").expect("the load tag exists");
    for def in &mut registry.element_defs {
        if def.tags.contains(load_tag) && !def.metrics.contains(&metric) {
            def.metrics.push(metric);
        }
    }
    let mut tags = ccineud_common::registry::TagSet::new();
    tags.insert(load_tag);
    let filter = TagFilter {
        all: tags,
        ..TagFilter::default()
    };
    push_load_rule(
        &mut registry,
        metric,
        filter.clone(),
        5.0,
        44,
        AlarmLevel::Warning,
        "alarm.load_base",
    );
    push_load_rule(
        &mut registry,
        metric,
        filter.clone(),
        10.0,
        42,
        AlarmLevel::Warning,
        "alarm.load_warn",
    );
    push_load_rule(
        &mut registry,
        metric,
        filter,
        20.0,
        43,
        AlarmLevel::Error,
        "alarm.load_error",
    );
    registry.content = registry.compute_content_hash();
    Fixture {
        name: "severity-alarm",
        registry,
    }
}

#[test]
fn it_alarm_008_subjects_params_and_text_keys_are_resolvable() {
    let mut harness = Harness::new(severity_alarm_fixture());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let (load, _params) = residential_load(&harness, doc);
    for _ in 0..4 {
        harness.tick();
    }

    let alarms: Vec<ccineud_common::proto::Alarm> =
        harness.alarms(doc).values().cloned().collect();
    assert_eq!(alarms.len(), 3, "the 30 kW preset trips all three rules");
    let registry = harness.registry().clone();
    for alarm in &alarms {
        // Subjects are real object ids, not table indices.
        assert_eq!(alarm.subjects.len(), 1, "{alarm:?}");
        let subject = match &alarm.subjects[0] {
            ccineud_common::proto::Subject::Element(obj) => *obj,
            other => panic!("a load alarm points at an element: {other:?}"),
        };
        assert_eq!(subject, load, "{alarm:?}");
        assert!(
            harness.session(doc).world.model.obj(subject).is_some(),
            "the subject resolves in the model"
        );

        // Parameters are the numeric metric readings, not opaque bytes.
        assert_eq!(alarm.params.len(), 1, "{alarm:?}");
        assert!(alarm.params[0].is_finite(), "{alarm:?}");
        assert_eq!(alarm.params[0], 30.0, "the rule reads p_kw");

        // The alarm code resolves to the rule that produced it, and that rule
        // declares a text key.
        let rule = registry
            .rules
            .alarms
            .iter()
            .find(|rule| rule.code == alarm.code)
            .unwrap_or_else(|| panic!("no rule for code {}", alarm.code));
        assert!(
            rule.text_key.as_str().starts_with("alarm."),
            "rule {} text key {:?}",
            rule.code,
            rule.text_key
        );
        let expected = match alarm.code {
            44 => "alarm.load_base",
            42 => "alarm.load_warn",
            43 => "alarm.load_error",
            other => panic!("unexpected alarm code {other}"),
        };
        assert_eq!(rule.text_key.as_str(), expected);
    }
    harness.assert_invariants();
}

#[test]
fn it_alarm_017_levels_aggregate_and_the_list_orders_by_level_and_time() {
    let mut harness = Harness::new(severity_alarm_fixture());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let (load, params) = residential_load(&harness, doc);
    for _ in 0..4 {
        harness.tick();
    }

    // Only the lowest threshold trips: one warning row, level 2 on the object.
    let ack = harness.cmd(
        doc,
        &[CmdOp::SetParams {
            obj: load,
            params: with_load_power(&params, 6.0),
        }],
    );
    assert!(ack.error.is_none(), "{:?}", ack.error);
    let alarms = harness.alarms(doc);
    assert_eq!(alarms.len(), 1);
    let base_since = alarms
        .values()
        .next()
        .expect("the base warning")
        .since;
    assert_eq!(harness.session(doc).alarms().level_of(load), 1);
    let ordered: Vec<u16> = harness
        .session(doc)
        .alarms()
        .ordered()
        .iter()
        .map(|alarm| alarm.code)
        .collect();
    assert_eq!(ordered, vec![44]);

    // Advancing the clock makes the next alarm start strictly later.
    for _ in 0..12 {
        harness.tick();
    }

    // A second warning joins; same level, so the older condition leads.
    let ack = harness.cmd(
        doc,
        &[CmdOp::SetParams {
            obj: load,
            params: with_load_power(&params, 15.0),
        }],
    );
    assert!(ack.error.is_none(), "{:?}", ack.error);
    assert_eq!(harness.alarms(doc).len(), 2);
    assert_eq!(harness.session(doc).alarms().level_of(load), 1);
    let ordered: Vec<u16> = harness
        .session(doc)
        .alarms()
        .ordered()
        .iter()
        .map(|alarm| alarm.code)
        .collect();
    assert_eq!(ordered, vec![44, 42], "older warning first");
    let (base_since_again, warn_since) = {
        let table = harness.session(doc).alarms();
        let base = table
            .ordered()
            .into_iter()
            .find(|alarm| alarm.code == 44)
            .expect("the base warning persists");
        let warn = table
            .ordered()
            .into_iter()
            .find(|alarm| alarm.code == 42)
            .expect("the second warning");
        (base.since, warn.since)
    };
    assert_eq!(base_since_again, base_since, "a persisting alarm keeps `since`");
    assert!(
        warn_since > base_since,
        "the newer alarm starts later: {warn_since} > {base_since}"
    );

    // The error joins and leads the list; the object shows one highest level.
    let ack = harness.cmd(
        doc,
        &[CmdOp::SetParams {
            obj: load,
            params: with_load_power(&params, 30.0),
        }],
    );
    assert!(ack.error.is_none(), "{:?}", ack.error);
    assert_eq!(harness.alarms(doc).len(), 3);
    assert_eq!(
        harness.session(doc).alarms().level_of(load),
        2,
        "one highest level per object"
    );
    let ordered: Vec<u16> = harness
        .session(doc)
        .alarms()
        .ordered()
        .iter()
        .map(|alarm| alarm.code)
        .collect();
    assert_eq!(ordered, vec![43, 44, 42]);

    // Clearing the conditions removes every row, and the peer mirror sees the
    // removals (a removal of an unknown id is a protocol problem).
    let ack = harness.cmd(
        doc,
        &[CmdOp::SetParams {
            obj: load,
            params: with_load_power(&params, 5.0),
        }],
    );
    assert!(ack.error.is_none(), "{:?}", ack.error);
    assert!(harness.alarms(doc).is_empty(), "badges cleared");
    assert!(harness.session(doc).alarms().is_empty());
    assert!(harness.session(doc).alarms().ordered().is_empty());
    assert_eq!(harness.session(doc).alarms().level_of(load), 0);
    harness.assert_invariants();
}

// ---------------------------------------------------------------------------
// IT-ALARM-001/002/016: the threshold table drives voltage and frequency alarms
// ---------------------------------------------------------------------------

fn unit_id(registry: &ccineud_common::registry::Registry, key: &str) -> Id<UnitDef> {
    registry
        .units
        .iter()
        .position(|unit| unit.key.as_str() == key)
        .map(|index| Id::new(index as u32))
        .unwrap_or_else(|| panic!("the baseline content declares {key}"))
}

/// Adds two element-level rules over every bus to `base`:
///
/// - `10`: warning while the deviation is above `Limit(VoltagePlus)`,
/// - `11`: error while the deviation magnitude is above `Limit(VoltageMinus)`.
///
/// `Limit(VoltagePlus/Minus)` pops the rated voltage from the program stack, so
/// the rule reads it as an argument. The fixture maps two bus parameters onto
/// the rule inputs: `param.nominal_kv` (through `metric.fixture.rated_kv` /
/// `metric.fixture.rated_v`, the second one in volts, the unit of
/// `Thresholds.voltage`) is the rating, and `param.ampacity` is a controllable
/// deviation magnitude in percent. Driving the rule from parameters rather than
/// from a live voltage keeps every boundary case exact: the example grid has no
/// stable operating point whose voltage sits on a band edge, and the rule
/// layer is what this case is about.
fn voltage_alarm_fixture(base: Fixture) -> Fixture {
    let Fixture { mut registry, .. } = base;
    let kv = unit_id(&registry, "unit.kv");
    let pct = unit_id(&registry, "unit.pct");
    let rated_kv = Id::new(registry.metrics.len() as u32);
    registry.metrics.push(Metric {
        key: ccineud_common::registry::Key::new("metric.fixture.rated_kv"),
        name_key: L10nKey::new("metric.fixture.rated_kv"),
        unit: kv,
        decimals: 2,
        source: MetricSource::Param { param: Id::new(0) },
        display: false,
    });
    let reading = Id::new(registry.metrics.len() as u32);
    registry.metrics.push(Metric {
        key: ccineud_common::registry::Key::new("metric.fixture.reading"),
        name_key: L10nKey::new("metric.fixture.reading"),
        unit: pct,
        decimals: 2,
        source: MetricSource::Param { param: Id::new(1) },
        display: false,
    });
    registry.programs.push(ExprProgram::new(vec![
        Instr::Arg(0),
        Instr::Push(1000.0),
        Instr::Mul,
    ]));
    let program = Id::new((registry.programs.len() - 1) as u32);
    let rated_v = Id::new(registry.metrics.len() as u32);
    registry.metrics.push(Metric {
        key: ccineud_common::registry::Key::new("metric.fixture.rated_v"),
        name_key: L10nKey::new("metric.fixture.rated_v"),
        unit: kv,
        decimals: 0,
        source: MetricSource::Derived {
            program,
            args: vec![rated_kv],
        },
        display: false,
    });
    let bus = registry.tag_id("bus").expect("the bus tag exists");
    for def in &mut registry.element_defs {
        if def.tags.contains(bus) {
            def.metrics.push(rated_kv);
            def.metrics.push(reading);
            def.metrics.push(rated_v);
        }
    }
    let mut tags = TagSet::new();
    tags.insert(bus);
    let filter = TagFilter {
        all: tags,
        ..TagFilter::default()
    };
    // The reading is a percentage; the table stores a fraction. Exactly at the
    // boundary the strict comparison stays false.
    push_voltage_rule(
        &mut registry,
        vec![
            Instr::Arg(0),
            Instr::Push(100.0),
            Instr::Div,
            Instr::Arg(1),
            Instr::Limit(LimitKind::VoltagePlus),
            Instr::Cmp(CmpOp::Gt),
        ],
        &[reading, rated_v],
        &filter,
        10,
        AlarmLevel::Warning,
        "alarm.voltage_high",
    );
    push_voltage_rule(
        &mut registry,
        vec![
            Instr::Arg(0),
            Instr::Push(100.0),
            Instr::Div,
            Instr::Neg,
            Instr::Arg(1),
            Instr::Limit(LimitKind::VoltageMinus),
            Instr::Neg,
            Instr::Cmp(CmpOp::Lt),
        ],
        &[reading, rated_v],
        &filter,
        11,
        AlarmLevel::Error,
        "alarm.voltage_low",
    );
    registry.content = registry.compute_content_hash();
    Fixture {
        name: "voltage-alarm",
        registry,
    }
}

#[allow(clippy::too_many_arguments)]
fn push_voltage_rule(
    registry: &mut ccineud_common::registry::Registry,
    instructions: Vec<Instr>,
    args: &[Id<Metric>],
    filter: &TagFilter,
    code: u16,
    level: AlarmLevel,
    text_key: &str,
) {
    registry.programs.push(ExprProgram::new(instructions));
    let program = Id::new((registry.programs.len() - 1) as u32);
    registry.rules.alarms.push(AlarmRule {
        code,
        level,
        subject: AlarmSubject::Element,
        filter: filter.clone(),
        program,
        args: args.to_vec(),
        group: None,
        text_key: L10nKey::new(text_key),
    });
}

/// The bus of the example grid with its parameters.
fn bus_element(harness: &Harness, doc: DocId) -> (ObjId, ParamSet) {
    let session = harness.session(doc);
    for (handle, element) in session.world.model.elements() {
        let matches = session
            .registry
            .element_def(element.def)
            .map(|def| def.key.as_str() == "element.bus")
            .unwrap_or(false);
        if matches {
            let obj = session
                .world
                .model
                .element_id(handle)
                .expect("a live element has an object id");
            return (obj, element.params.clone());
        }
    }
    panic!("the example grid has a bus");
}

/// The bus rating in kV and the deviation magnitude in percent.
fn with_rating(params: &ParamSet, nominal_kv: f64, reading: f64) -> ParamSet {
    let mut values = params.values.clone();
    values[0] = ParamValue::Real(nominal_kv);
    values[1] = ParamValue::Real(reading);
    ParamSet::from_values(values)
}

/// The voltage alarm codes attached to one subject, sorted.
fn voltage_alarm_codes(harness: &Harness, doc: DocId, subject: &Subject) -> Vec<u16> {
    let mut codes: Vec<u16> = harness
        .alarms(doc)
        .values()
        .filter(|alarm| (10..=11).contains(&alarm.code) && alarm.subjects.contains(subject))
        .map(|alarm| alarm.code)
        .collect();
    codes.sort_unstable();
    codes
}

fn apply_rating(harness: &mut Harness, doc: DocId, bus: ObjId, params: &ParamSet, kv: f64, reading: f64) {
    let ack = harness.cmd(
        doc,
        &[CmdOp::SetParams {
            obj: bus,
            params: with_rating(params, kv, reading),
        }],
    );
    assert!(ack.error.is_none(), "{kv} kV / {reading}%: {:?}", ack.error);
    harness.tick_many(2, 0.1);
}

#[test]
fn it_alarm_001_voltage_limits_follow_the_rated_voltage_band() {
    let mut harness = Harness::new(voltage_alarm_fixture(Fixture::baseline()));
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    harness.tick_many(4, 0.1);
    let (bus, params) = bus_element(&harness, doc);
    let subject = Subject::Element(bus);

    // (rating kV, deviation magnitude %, expected codes). The 0.4 kV band is
    // +7% / -10%, the 10 kV band is +-7% and 35 kV and up is +-10%.
    let cases = [
        (0.4, 7.0, vec![]),
        (0.4, 7.0001, vec![10]),
        (0.4, 10.0, vec![10]),
        (0.4, 10.0001, vec![10, 11]),
        (0.4, 0.0, vec![]),
        (10.0, 7.0, vec![]),
        (10.0, 7.0001, vec![10, 11]),
        (35.0, 8.0, vec![]),
        (35.0, 10.0, vec![]),
        (35.0, 10.0001, vec![10, 11]),
    ];
    for (nominal, reading, expected) in cases {
        apply_rating(&mut harness, doc, bus, &params, nominal, reading);
        assert_eq!(
            voltage_alarm_codes(&harness, doc, &subject),
            expected,
            "a {nominal} kV rating read {reading}%"
        );
        // The level comes from the rule: 10 warns, 11 errors.
        for alarm in harness
            .alarms(doc)
            .values()
            .filter(|alarm| (10..=11).contains(&alarm.code))
        {
            let level = if alarm.code == 10 { 1 } else { 2 };
            assert_eq!(alarm.level, level, "rule {} declares its level", alarm.code);
            assert_eq!(alarm.subjects, vec![subject.clone()]);
        }
    }
    harness.assert_invariants();
}

/// `preset.example` with a fixed reference frequency and a custom band.
fn frequency_harness(band: (f64, f64)) -> (Harness, DocId) {
    let mut registry = ccineud_common::content::build();
    registry.rules.thresholds.frequency = band;
    registry.content = registry.compute_content_hash();
    let mut harness = Harness::new(Fixture {
        name: "frequency-band",
        registry,
    });
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    // Keep `state.omega` at its reference value so the system frequency is
    // exactly 50 Hz: the update interval is longer than the whole test.
    harness
        .session_mut(doc)
        .set_solver_config(SolverConfigPatch {
            omega_update_interval: Some(3_600.0),
            ..SolverConfigPatch::default()
        })
        .expect("the omega update interval is runtime-tunable");
    harness.tick_many(5, 0.1);
    (harness, doc)
}

fn system_frequency(harness: &mut Harness, doc: DocId) -> f64 {
    let table = harness.session(doc).scene_table().clone();
    let sample = harness.session_mut(doc).sample_scene().expect("a sample");
    let registry = harness.registry().clone();
    table
        .rows
        .iter()
        .zip(&sample.values)
        .find(|(row, _)| {
            matches!(row.subject, Subject::System)
                && registry
                    .metric(row.metric)
                    .map(|metric| metric.key.as_str() == "metric.system.frequency")
                    .unwrap_or(false)
        })
        .map(|(_, value)| f64::from(*value))
        .expect("the world has a system frequency row")
}

#[test]
fn it_alarm_002_frequency_alarms_use_the_threshold_band() {
    // At exactly 50 Hz, a band pinned at 50 Hz is not violated on either side:
    // both comparisons are strict.
    let (mut harness, doc) = frequency_harness((50.0, 50.0));
    assert_eq!(system_frequency(&mut harness, doc), 50.0);
    assert!(harness.alarms(doc).is_empty(), "equal is not above or below");

    // Inside a wider band nothing is raised either.
    let (mut harness, doc) = frequency_harness((49.9, 50.1));
    assert_eq!(system_frequency(&mut harness, doc), 50.0);
    assert!(harness.alarms(doc).is_empty());

    // Above the band: the high rule (code 2) raises a warning for the system.
    let (mut harness, doc) = frequency_harness((49.9, 49.999));
    assert_eq!(system_frequency(&mut harness, doc), 50.0);
    let alarms: Vec<ccineud_common::proto::Alarm> =
        harness.alarms(doc).values().cloned().collect();
    assert_eq!(alarms.len(), 1, "{alarms:?}");
    let alarm = &alarms[0];
    assert_eq!(alarm.code, 2);
    assert_eq!(alarm.level, 1, "the rule declares a warning");
    assert_eq!(alarm.subjects, vec![Subject::System]);
    assert_eq!(alarm.params, vec![50.0], "the rule reports the reading");
    let (id, since) = (alarm.id, alarm.since);

    // A persisting condition keeps its identity and start time.
    harness.tick_many(5, 0.1);
    let again: Vec<ccineud_common::proto::Alarm> =
        harness.alarms(doc).values().cloned().collect();
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].id, id);
    assert_eq!(again[0].since, since);

    // Below the band: the low rule (code 1) raises a warning.
    let (mut harness, doc) = frequency_harness((50.001, 51.0));
    assert_eq!(system_frequency(&mut harness, doc), 50.0);
    let alarms: Vec<ccineud_common::proto::Alarm> =
        harness.alarms(doc).values().cloned().collect();
    assert_eq!(alarms.len(), 1, "{alarms:?}");
    assert_eq!(alarms[0].code, 1);
    assert_eq!(alarms[0].level, 1);
    assert_eq!(alarms[0].subjects, vec![Subject::System]);
    harness.assert_invariants();
}

#[test]
fn it_alarm_016_only_the_threshold_table_decides_the_result() {
    // The same content, the same rating and the same reading; only the table
    // differs. `baseline` allows +-7% on a 10 kV rating while
    // `alternate_thresholds` allows +-2%.
    let mut results = Vec::new();
    for fixture in [Fixture::baseline(), Fixture::alternate_thresholds()] {
        let mut harness = Harness::new(voltage_alarm_fixture(fixture));
        harness.boot();
        let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
        harness.tick_many(4, 0.1);
        let (bus, params) = bus_element(&harness, doc);
        apply_rating(&mut harness, doc, bus, &params, 10.0, 5.0);
        results.push(voltage_alarm_codes(&harness, doc, &Subject::Element(bus)));
        harness.assert_invariants();
    }
    assert!(
        results[0].is_empty(),
        "the baseline band allows +-7%: {:?}",
        results[0]
    );
    assert_eq!(
        results[1],
        vec![10, 11],
        "the alternate band only allows +-2%"
    );
}

#[test]
fn it_alarm_001_and_016_the_content_pack_declares_the_documented_thresholds() {
    let registry = ccineud_common::content::build();
    let thresholds = &registry.rules.thresholds;
    let band = |kv: f64| {
        thresholds
            .band(kv * 1000.0)
            .map(|band| (band.plus, band.minus))
    };
    assert_eq!(band(0.4), Some((0.07, 0.10)), "0.4 kV is +7% / -10%");
    assert_eq!(band(10.0), Some((0.07, 0.07)), "10 kV is +-7%");
    for kv in [35.0, 110.0, 220.0, 500.0] {
        assert_eq!(band(kv), Some((0.10, 0.10)), "{kv} kV is +-10%");
    }
    assert_eq!(thresholds.frequency, (49.8, 50.2));
    assert_eq!(thresholds.loading_warn, 0.8);
    assert_eq!(thresholds.loading_error, 1.0);

    // The frequency rules read the table; the numbers are not baked in.
    let program = |code: u16| {
        registry
            .rules
            .alarms
            .iter()
            .find(|rule| rule.code == code)
            .and_then(|rule| registry.program(rule.program))
            .map(|program| program.instrs.clone())
            .unwrap_or_else(|| panic!("the content pack declares rule {code}"))
    };
    for (code, limit) in [
        (1, LimitKind::FrequencyLow),
        (2, LimitKind::FrequencyHigh),
    ] {
        let instructions = program(code);
        assert!(
            instructions.contains(&Instr::Limit(limit)),
            "rule {code} reads the threshold table: {instructions:?}"
        );
        assert!(
            instructions
                .iter()
                .all(|instruction| !matches!(instruction, Instr::Push(value) if *value == 49.8 || *value == 50.2)),
            "rule {code} hardcodes a frequency limit: {instructions:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// IT-ALARM-004/005/007: unconnected pins, missing grounding and alarm lifetime
// ---------------------------------------------------------------------------

fn metric_id(registry: &ccineud_common::registry::Registry, key: &str) -> Id<Metric> {
    registry
        .metrics
        .iter()
        .position(|metric| metric.key.as_str() == key)
        .map(|index| Id::new(index as u32))
        .unwrap_or_else(|| panic!("the baseline content declares {key}"))
}

fn tag_set(registry: &ccineud_common::registry::Registry, tags: &[&str]) -> TagSet {
    let mut set = TagSet::new();
    for tag in tags {
        set.insert(
            registry
                .tag_id(tag)
                .unwrap_or_else(|| panic!("the baseline content declares the {tag} tag")),
        );
    }
    set
}

/// Two pin rules over `PinConnected`:
///
/// - `20`: info while the port or tap has no line attached,
/// - `21`: warning for the same condition on load terminals.
///
/// The pair exercises the "one highest level per object" aggregation: a load
/// terminal carries both rows but shows only the warning.
fn unconnected_pin_fixture() -> Fixture {
    let mut registry = ccineud_common::content::build();
    let connected = metric_id(&registry, "metric.pin.connected");
    registry.programs.push(ExprProgram::new(vec![
        Instr::Arg(0),
        Instr::Push(0.0),
        Instr::Cmp(CmpOp::Eq),
    ]));
    let program = Id::new((registry.programs.len() - 1) as u32);
    registry.rules.alarms.push(AlarmRule {
        code: 20,
        level: AlarmLevel::Info,
        subject: AlarmSubject::Pin,
        filter: TagFilter::default(),
        program,
        args: vec![connected],
        group: None,
        text_key: L10nKey::new("alarm.pin_unwired"),
    });
    registry.rules.alarms.push(AlarmRule {
        code: 21,
        level: AlarmLevel::Warning,
        subject: AlarmSubject::Pin,
        filter: TagFilter {
            all: tag_set(&registry, &["load"]),
            ..TagFilter::default()
        },
        program,
        args: vec![connected],
        group: None,
        text_key: L10nKey::new("alarm.service_hanging"),
    });
    registry.content = registry.compute_content_hash();
    Fixture {
        name: "unconnected-pins",
        registry,
    }
}

/// One system rule: warn while no element carries the `grounding` tag.
fn grounding_fixture() -> Fixture {
    let mut registry = ccineud_common::content::build();
    let grounding = tag_set(&registry, &["grounding"]);
    let count = Id::new(registry.metrics.len() as u32);
    registry.metrics.push(Metric {
        key: ccineud_common::registry::Key::new("metric.fixture.grounding_count"),
        name_key: L10nKey::new("metric.fixture.grounding_count"),
        unit: unit_id(&registry, "unit.count"),
        decimals: 0,
        source: MetricSource::ObjectCount {
            role: Role::Element,
            filter: TagFilter {
                all: grounding,
                ..TagFilter::default()
            },
        },
        display: false,
    });
    registry.system_metrics.push(count);
    registry.programs.push(ExprProgram::new(vec![
        Instr::Arg(0),
        Instr::Push(0.0),
        Instr::Cmp(CmpOp::Eq),
    ]));
    let program = Id::new((registry.programs.len() - 1) as u32);
    registry.rules.alarms.push(AlarmRule {
        code: 22,
        level: AlarmLevel::Warning,
        subject: AlarmSubject::System,
        filter: TagFilter::default(),
        program,
        args: vec![count],
        group: None,
        text_key: L10nKey::new("alarm.no_grounding"),
    });
    registry.content = registry.compute_content_hash();
    Fixture {
        name: "grounding-alarm",
        registry,
    }
}

/// The fixed-port pins of one element, in definition order.
fn element_pins(harness: &Harness, doc: DocId, obj: ObjId) -> Vec<ObjId> {
    let session = harness.session(doc);
    let handle = match session.world.model.obj(obj) {
        Some(ccineud_main::id::ObjSlot::Element(handle)) => handle,
        other => panic!("{obj:?} is not an element: {other:?}"),
    };
    session
        .world
        .model
        .element(handle)
        .map(|element| {
            element
                .ports
                .iter()
                .filter_map(|pin| session.world.model.pin_id(*pin))
                .collect()
        })
        .unwrap_or_default()
}

/// Every alarm code attached to one subject, sorted.
fn alarm_codes_on(harness: &Harness, doc: DocId, subject: &Subject) -> Vec<u16> {
    let mut codes: Vec<u16> = harness
        .alarms(doc)
        .values()
        .filter(|alarm| alarm.subjects.contains(subject))
        .map(|alarm| alarm.code)
        .collect();
    codes.sort_unstable();
    codes
}

/// The sampled value of the subject's `metric.alarm.level` display row.
fn alarm_level_row(harness: &mut Harness, doc: DocId, subject: &Subject) -> f64 {
    let table = harness.session(doc).scene_table().clone();
    let sample = harness.session_mut(doc).sample_scene().expect("a sample");
    let registry = harness.registry().clone();
    table
        .rows
        .iter()
        .zip(&sample.values)
        .find(|(row, _)| {
            row.subject == *subject
                && registry
                    .metric(row.metric)
                    .map(|metric| metric.key.as_str() == "metric.alarm.level")
                    .unwrap_or(false)
        })
        .map(|(_, value)| f64::from(*value))
        .unwrap_or_else(|| panic!("{subject:?} has an alarm level row"))
}

/// The unwired pins of `preset.example`: the three-phase service has six fixed
/// ports, of which the odd returns (3 and 5) carry no line.
fn example_free_load_pins(harness: &Harness, doc: DocId) -> Vec<ObjId> {
    let (load, _) = residential_load(harness, doc);
    element_pins(harness, doc, load)
}

fn overhead_line(harness: &Harness) -> Id<ccineud_common::registry::ElementDef> {
    *harness
        .registry()
        .by_key
        .get(&ccineud_common::registry::Key::new("element.line.overhead"))
        .expect("the baseline content declares the overhead line")
}

#[test]
fn it_alarm_004_unconnected_ports_are_pin_alarms() {
    let mut harness = Harness::new(unconnected_pin_fixture());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    harness.tick_many(4, 0.1);
    let load_pins = example_free_load_pins(&harness, doc);
    assert_eq!(load_pins.len(), 6, "the load has three phases and three returns");

    // The service returns 3 and 5 are unwired: an info row from the generic
    // rule and a warning from the load-terminal rule. The other four ports are
    // wired and silent.
    for index in [3usize, 5] {
        let subject = Subject::Pin(load_pins[index]);
        assert_eq!(alarm_codes_on(&harness, doc, &subject), vec![20, 21], "{subject:?}");
        assert_eq!(harness.session(doc).alarms().level_of(load_pins[index]), 1, "the warning wins");
        assert_eq!(harness.session(doc).alarms().display_level_of(load_pins[index]), 2);
        assert_eq!(
            alarm_level_row(&mut harness, doc, &subject),
            2.0,
            "one highest-level row per object"
        );
    }
    for index in [0usize, 1, 2, 4] {
        assert!(
            alarm_codes_on(&harness, doc, &Subject::Pin(load_pins[index])).is_empty(),
            "port {index} is wired"
        );
    }

    // A fresh bus tap is unwired too, and only carries the info row.
    let (bus, _) = bus_element(&harness, doc);
    let tap = {
        let mut scenario = Scenario::new(&mut harness, doc);
        scenario.tap(bus, 0, DiagramPos::new(60, 20))
    };
    harness.tick_many(2, 0.1);
    let tap_subject = Subject::Pin(tap);
    assert_eq!(alarm_codes_on(&harness, doc, &tap_subject), vec![20]);
    assert_eq!(alarm_level_row(&mut harness, doc, &tap_subject), 1.0, "info is display level 1");

    // Wiring the tap to the free return clears both pins.
    let ack = harness.cmd(
        doc,
        &[CmdOp::DrawLine {
            a: tap,
            b: load_pins[5],
            def: overhead_line(&harness),
            conductor: ccineud_common::registry::ConductorType(0),
            route: Vec::new(),
            params: ParamSet::default(),
        }],
    );
    assert!(ack.error.is_none(), "{:?}", ack.error);
    let line = ack.created.first().expect("one line").obj;
    harness.tick_many(2, 0.1);
    assert!(alarm_codes_on(&harness, doc, &tap_subject).is_empty());
    assert!(alarm_codes_on(&harness, doc, &Subject::Pin(load_pins[5])).is_empty());
    assert_eq!(alarm_level_row(&mut harness, doc, &tap_subject), 0.0);

    // Removing the line makes both unwired again.
    let ack = harness.cmd(doc, &[CmdOp::Remove { obj: line }]);
    assert!(ack.error.is_none(), "{:?}", ack.error);
    harness.tick_many(2, 0.1);
    assert_eq!(alarm_codes_on(&harness, doc, &tap_subject), vec![20]);
    assert_eq!(
        alarm_codes_on(&harness, doc, &Subject::Pin(load_pins[5])),
        vec![20, 21]
    );
    harness.assert_invariants();
}

#[test]
fn it_alarm_007_an_alarm_keeps_its_id_across_disappearance() {
    let mut harness = Harness::new(unconnected_pin_fixture());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    harness.tick_many(4, 0.1);
    let load_pins = example_free_load_pins(&harness, doc);
    let subject = Subject::Pin(load_pins[5]);
    let alarm = harness
        .alarms(doc)
        .values()
        .find(|alarm| alarm.code == 20 && alarm.subjects.contains(&subject))
        .expect("the unconnected pin alarm")
        .clone();
    let (id, since) = (alarm.id, alarm.since);

    // A persisting condition keeps both the id and the start time.
    harness.tick_many(5, 0.1);
    let again = harness
        .alarms(doc)
        .values()
        .find(|alarm| alarm.code == 20 && alarm.subjects.contains(&subject))
        .expect("the condition persists")
        .clone();
    assert_eq!(again.id, id);
    assert_eq!(again.since, since);

    // Wiring the pin removes the row, and the peer mirror sees the removal
    // (removing an unknown id is a protocol error).
    let (bus, _) = bus_element(&harness, doc);
    let tap = {
        let mut scenario = Scenario::new(&mut harness, doc);
        scenario.tap(bus, 1, DiagramPos::new(70, 20))
    };
    harness.tick_many(1, 0.1);
    let ack = harness.cmd(
        doc,
        &[CmdOp::DrawLine {
            a: tap,
            b: load_pins[5],
            def: overhead_line(&harness),
            conductor: ccineud_common::registry::ConductorType(0),
            route: Vec::new(),
            params: ParamSet::default(),
        }],
    );
    assert!(ack.error.is_none(), "{:?}", ack.error);
    let line = ack.created.first().expect("one line").obj;
    harness.tick_many(2, 0.1);
    assert!(harness
        .alarms(doc)
        .values()
        .all(|alarm| !(alarm.code == 20 && alarm.subjects.contains(&subject))));

    // Unwiring it again yields the same id (id = f(code, subjects)) but a new
    // start time.
    let ack = harness.cmd(doc, &[CmdOp::Remove { obj: line }]);
    assert!(ack.error.is_none(), "{:?}", ack.error);
    harness.tick_many(2, 0.1);
    let recreated = harness
        .alarms(doc)
        .values()
        .find(|alarm| alarm.code == 20 && alarm.subjects.contains(&subject))
        .expect("the alarm comes back")
        .clone();
    assert_eq!(recreated.id, id, "the id only depends on code and subjects");
    assert!(
        recreated.since > since,
        "the new condition starts later: {} > {since}",
        recreated.since
    );
    harness.assert_invariants();
}

#[test]
fn it_alarm_005_a_missing_grounding_grid_is_a_system_warning() {
    let mut harness = Harness::new(grounding_fixture());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    harness.tick_many(4, 0.1);
    let grounding = harness
        .registry()
        .tag_id("grounding")
        .expect("the grounding tag exists");
    // The grounding rule is code 22; the frequency rules also have `System`
    // subjects, so every assertion below filters by code.
    let grounding_alarms = |harness: &Harness, doc: DocId| -> Vec<ccineud_common::proto::Alarm> {
        harness
            .alarms(doc)
            .values()
            .filter(|alarm| alarm.code == 22)
            .cloned()
            .collect()
    };
    let (removed, rect, diagram) = {
        let session = harness.session(doc);
        let mut found = None;
        for (handle, element) in session.world.model.elements() {
            let def = session.registry.element_def(element.def).expect("a definition");
            if def.tags.contains(grounding) {
                found = Some((
                    session.world.model.element_id(handle).expect("an id"),
                    element.placement.map.0,
                    element.placement.diagram,
                ));
                break;
            }
        }
        found.expect("the example grid has a grounding grid")
    };

    // One grid in the preset: the count rule is satisfied.
    assert!(grounding_alarms(&harness, doc).is_empty());

    // Removing it raises a system warning; the world keeps running.
    let ack = harness.cmd(doc, &[CmdOp::Remove { obj: removed }]);
    assert!(ack.error.is_none(), "{:?}", ack.error);
    harness.tick_many(2, 0.1);
    let alarms = grounding_alarms(&harness, doc);
    assert_eq!(alarms.len(), 1, "{:?}", alarms);
    assert_eq!(alarms[0].level, 1, "a warning");
    assert_eq!(alarms[0].subjects, vec![Subject::System]);
    assert_eq!(alarms[0].params, vec![0.0], "the object count");
    let before = harness.session(doc).world.run.sim_time;
    harness.tick_many(5, 0.1);
    assert_eq!(harness.doc_state(doc), DocState::Running);
    assert!(
        harness.session(doc).world.run.sim_time > before,
        "the simulation is not blocked"
    );

    // A new grounding grid clears the warning.
    {
        let mut scenario = Scenario::new(&mut harness, doc);
        let _new = scenario.element(
            "element.grounding",
            rect,
            diagram.expect("the grid has a diagram position"),
        );
    }
    harness.tick_many(2, 0.1);
    assert!(
        grounding_alarms(&harness, doc).is_empty(),
        "the count rule sees the new grid"
    );
    harness.assert_invariants();
}
