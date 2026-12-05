//! Display table and snapshot tests (`IT-SCENE`) plus load-injection shape.

use ccineud_common::proto::{Subject, RuntimeOp, CmdOp};
use ccineud_core::model::ElementData;
use ccineud_testkit::{Fixture, Harness, NewFileSpec};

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
