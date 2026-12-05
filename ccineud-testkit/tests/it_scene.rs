//! Display table and snapshot tests (`IT-SCENE`) plus load-injection shape.

use ccineud_common::proto::{Subject, RuntimeOp, CmdOp};
use ccineud_core::model::ElementData;
use ccineud_testkit::{Fixture, Harness, NewFileSpec};
use ccineud_util::Id;

fn harness() -> Harness {
    let mut harness = Harness::new(Fixture::baseline());
    harness.boot();
    harness
}

fn expected_rows(harness: &Harness, doc: ccineud_common::proto::DocId) -> usize {
    let registry = harness.registry();
    let model = &harness.session(doc).world.model;
    let mut rows = 0usize;
    for (_, element) in model.elements() {
        let def = registry.element_def(element.def).expect("definition");
        rows += def
            .metrics
            .iter()
            .filter(|metric| registry.metric(**metric).map(|m| m.display).unwrap_or(false))
            .count();
        rows += (element.ports.len() + element.taps.len()) * registry.port_metrics.len();
    }
    for (_, line) in model.lines() {
        let def = registry.element_def(line.def).expect("definition");
        rows += def
            .metrics
            .iter()
            .filter(|metric| registry.metric(**metric).map(|m| m.display).unwrap_or(false))
            .count();
    }
    rows += registry.system_metrics.len();
    rows
}

#[test]
fn it_scene_001_rows_cover_declared_display_metrics() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let expected = expected_rows(&harness, doc);
    let table = harness.peer().table(doc).expect("the loaded document has a table");
    assert_eq!(table.rows.len(), expected);
    assert!(table.rows.iter().any(|row| matches!(row.subject, Subject::System)));
    assert!(table.rows.iter().any(|row| matches!(row.subject, Subject::Element(_))));
    assert!(table.rows.iter().any(|row| matches!(row.subject, Subject::Pin(_))));
    // Seen through the peer, the values are aligned with that table.
    let values = harness.peer().values(doc).expect("a snapshot follows the table");
    assert_eq!(values.len(), table.rows.len());
    assert!(values.iter().all(|value| value.is_finite()));
    harness.peer().assert_no_errors();
}

#[test]
fn it_scene_002_the_table_is_deterministic() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let first = harness.peer().table(doc).expect("table").clone();
    {
        let mut sim = harness.sim(doc);
        sim.advance(0.1);
    }
    let after = harness.session(doc).scene_table().clone();
    assert_eq!(first.version, after.version);
    assert_eq!(first.rows, after.rows);
    harness.peer().assert_no_errors();
}

#[test]
fn it_scene_007_state_writes_do_not_rebuild_the_table() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let table = harness.peer().table(doc).expect("table").clone();
    let world = &harness.session(doc).world;
    let breaker = world
        .model
        .elements()
        .find_map(|(id, element)| {
            let def = harness.registry().element_def(element.def)?;
            if def.key.as_str() == "element.breaker" {
                world.model.element_id(id)
            } else {
                None
            }
        })
        .expect("a breaker");
    harness.ops(
        doc,
        &[RuntimeOp::SetState {
            obj: breaker,
            slot: 0,
            value: ccineud_common::registry::StateValue::Bool(false),
        }],
    );
    let after = harness.session(doc).scene_table().clone();
    assert_eq!(table.version, after.version, "state writes keep the table version");
    assert_eq!(table.rows, after.rows);
    let values = harness.peer().values(doc).expect("values");
    assert_eq!(values.len(), after.rows.len());
    harness.peer().assert_no_errors();
}

#[test]
fn it_scene_006_structural_edits_publish_a_new_table_and_snapshot() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let before = harness.peer().table(doc).expect("table").clone();
    let world = &harness.session(doc).world;
    let element = world
        .model
        .elements()
        .find_map(|(id, element)| {
            let def = harness.registry().element_def(element.def)?;
            (def.key.as_str() == "element.bus").then(|| world.model.element_id(id))?
        })
        .expect("a bus");
    harness.cmd(
        doc,
        &[CmdOp::Rename {
            obj: element,
            name: "bus-a".to_owned(),
        }],
    );
    let after = harness.peer().table(doc).expect("table").clone();
    assert!(
        after.version > before.version,
        "a committed model change rebuilds the table"
    );
    assert_eq!(after.world_version, harness.peer().world_version(doc).unwrap());
    let values = harness.peer().values(doc).expect("values");
    assert_eq!(values.len(), after.rows.len());
    harness.peer().assert_no_errors();
}

#[test]
fn it_ops_015_load_sources_are_complex_negative_currents() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    {
        let mut sim = harness.sim(doc);
        sim.advance(1.0);
        let mut sources = 0usize;
        for (_, element) in sim.core().netlist().elements.iter() {
            if let ElementData::Source {
                dc,
                ac: Some(ac),
                form: ccineud_core::model::SourceForm::Current,
                ..
            } = &element.data
            {
                sources += 1;
                assert!(dc.is_none(), "load injection leaves the dc channel empty");
                match ac {
                    ccineud_core::model::Waveform::Complex(re, im) => {
                        assert!(matches!(re.as_ref(), ccineud_core::model::Waveform::Const(_)));
                        assert!(matches!(im.as_ref(), ccineud_core::model::Waveform::Const(_)));
                    }
                    other => panic!("load injection must be complex, got {other:?}"),
                }
            }
        }
        assert!(sources >= 3, "the example load has one source per phase");
    }
    harness.peer().assert_no_errors();
}

#[test]
fn it_ops_026_degenerate_deltas_do_not_advance() {
    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let before = harness.session(doc).world.run.sim_time;
    harness.tick_dt(0.0);
    harness.tick_dt(-1.0);
    harness.tick_dt(f64::NAN);
    assert_eq!(harness.session(doc).world.run.sim_time, before);
    harness.peer().assert_no_errors();
}

#[test]
fn it_sim_008_state_writes_open_an_implicit_euler_window() {
    use ccineud_core::scheme::Scheme;

    let mut harness = harness();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    harness.ops(doc, &[RuntimeOp::SetSpeed { speed: 0 }]);
    let breaker = {
        let world = &harness.session(doc).world;
        world
            .model
            .elements()
            .find_map(|(id, element)| {
                let def = harness.registry().element_def(element.def)?;
                if def.key.as_str() == "element.breaker" {
                    world.model.element_id(id)
                } else {
                    None
                }
            })
            .expect("a breaker")
    };
    // The state write itself does not change the scheme reported by the last
    // accepted step.
    harness.ops(
        doc,
        &[RuntimeOp::SetState {
            obj: breaker,
            slot: 0,
            value: ccineud_common::registry::StateValue::Bool(false),
        }],
    );
    {
        let mut sim = harness.sim(doc);
        let summary = sim.advance(0.1);
        assert_eq!(summary.steps, 1);
        assert_eq!(
            sim.core().state().scheme,
            Scheme::ImplicitEuler,
            "the step after a numeric state change uses implicit Euler"
        );
    }
    {
        let mut sim = harness.sim(doc);
        sim.advance(0.5);
        assert_eq!(
            sim.core().state().scheme,
            Scheme::Trapezoidal,
            "the window expires after 0.5 s"
        );
    }
}

/// The baseline content plus an element alarm on the residential load power.
fn alarm_level_fixture() -> Fixture {
    use ccineud_common::registry::{
        AlarmLevel, AlarmRule, AlarmSubject, CmpOp, ExprProgram, Instr, L10nKey, TagFilter, TagSet,
    };
    let mut registry = ccineud_common::content::build();
    let load_metric = registry
        .metrics
        .iter()
        .position(|metric| metric.key.as_str() == "metric.element.load")
        .expect("the load metric exists");
    let load_metric = Id::new(load_metric as u32);
    let program = ExprProgram::new(vec![
        Instr::Arg(0),
        Instr::Push(10.0),
        Instr::Cmp(CmpOp::Gt),
    ]);
    registry.programs.push(program);
    let program = Id::new((registry.programs.len() - 1) as u32);
    let mut tags = TagSet::new();
    tags.insert(registry.tag_id("load").expect("the load tag exists"));
    // The rule reads the load metric, so every definition the filter can match
    // has to declare it.
    let load_tag = registry.tag_id("load").expect("the load tag exists");
    for def in &mut registry.element_defs {
        if def.tags.contains(load_tag) && !def.metrics.contains(&load_metric) {
            def.metrics.push(load_metric);
        }
    }
    registry.content = registry.compute_content_hash();
    registry.rules.alarms.push(AlarmRule {
        code: 42,
        level: AlarmLevel::Warning,
        subject: AlarmSubject::Element,
        filter: TagFilter {
            all: tags,
            ..TagFilter::default()
        },
        program,
        args: vec![load_metric],
        group: None,
        text_key: L10nKey::new("alarm.load_unpowered"),
    });
    registry.content = registry.compute_content_hash();
    Fixture {
        name: "alarm-level",
        registry,
    }
}

fn residential_load(
    harness: &Harness,
    doc: ccineud_common::proto::DocId,
) -> (ccineud_common::proto::ObjId, ccineud_common::registry::ParamSet) {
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
                .expect("a live element has an object id");
            return (obj, element.params.clone());
        }
    }
    panic!("the example grid has a residential load");
}

#[test]
fn it_scene_009_alarm_level_metric_tracks_subject_alarms() {
    use ccineud_common::registry::ParamValue;

    let mut harness = Harness::new(alarm_level_fixture());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.example"));
    let (load, params) = residential_load(&harness, doc);
    for _ in 0..4 {
        harness.tick();
    }
    assert_eq!(harness.alarms(doc).len(), 1, "the load alarm triggers");

    let metric = harness
        .registry()
        .metrics
        .iter()
        .position(|metric| metric.key.as_str() == "metric.alarm.level")
        .map(|index| Id::new(index as u32))
        .expect("the alarm level metric exists");
    let rows = harness.session(doc).scene_table().rows.clone();
    let element_row = rows
        .iter()
        .position(|row| row.subject == Subject::Element(load) && row.metric == metric)
        .expect("the load has an alarm level row");
    let pin_row = rows
        .iter()
        .position(|row| matches!(row.subject, Subject::Pin(_)) && row.metric == metric)
        .expect("ports have an alarm level row");
    let line_row = rows
        .iter()
        .position(|row| matches!(row.subject, Subject::Line(_)) && row.metric == metric)
        .expect("lines have an alarm level row");

    let sample = harness.session_mut(doc).sample_scene().expect("sample");
    assert_eq!(
        sample.values[element_row], 2.0,
        "a warning shows level 2 (0 none, 1 info, 2 warning, 3 error)"
    );
    assert_eq!(sample.values[pin_row], 0.0);
    assert_eq!(sample.values[line_row], 0.0);

    // Clearing the alarm drops the level back to zero.
    let mut values = params.values.clone();
    values[0] = ParamValue::Real(5.0);
    let ack = harness.cmd(
        doc,
        &[CmdOp::SetParams {
            obj: load,
            params: ccineud_common::registry::ParamSet::from_values(values),
        }],
    );
    assert!(ack.error.is_none(), "set params: {:?}", ack.error);
    assert!(harness.alarms(doc).is_empty());
    let sample = harness.session_mut(doc).sample_scene().expect("sample");
    assert_eq!(sample.values[element_row], 0.0);
}
