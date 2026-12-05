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
    // Opening renumbers objects from the process-wide high-water mark, so the
    // saved ids are not reused; the world itself must be complete.
    let model = &harness.session(reopened).world.model;
    assert_eq!(model.counts().0, 1, "the reopened world lost its element");
    assert!(model.obj(a).is_none(), "opening reused a saved ObjId");
    let new_obj = harness
        .objects(reopened)
        .into_iter()
        .find(|(_, kind)| *kind == ccineud_common::proto::ObjKind::Element)
        .map(|(obj, _)| obj)
        .expect("the reopened world has an element");
    assert!(new_obj.0 > a.0);
}

#[test]
fn it_reg_012_extended_fixture_places_the_new_content() {
    let mut harness = Harness::new(Fixture::extended());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.extended"));
    let mut scenario = Scenario::new(&mut harness, doc);
    let a = scenario.element(
        "element.arrester.ext",
        TileRect::new(0, 0, 1, 1),
        (DiagramPos::new(0, 0), 0),
    );
    let b = scenario.element(
        "element.arrester.ext",
        TileRect::new(4, 0, 1, 1),
        (DiagramPos::new(60, 0), 0),
    );
    scenario.line(a, 0, b, 0, "element.line.overhead", 0);
    let tower = scenario.structure("element.tower.ext64", TileRect::new(10, 0, 1, 1));
    let rock = scenario.prop("prop.rock.ext", TileRect::new(10, 4, 1, 1));
    assert!(scenario.kind(tower).is_some());
    assert!(scenario.kind(rock).is_some());
    drop(scenario);
    harness.assert_invariants();
    assert!(harness.session(doc).binding_report().valid);
}

#[test]
fn it_reg_018_stress_fixture_places_a_high_dimension_element() {
    let mut harness = Harness::new(Fixture::stress());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.stress"));
    let started = std::time::Instant::now();
    let mut scenario = Scenario::new(&mut harness, doc);
    let big = scenario.element(
        "element.stress",
        TileRect::new(0, 0, 32, 4),
        (DiagramPos::new(0, 0), 0),
    );
    let tower = scenario.structure("element.tower.stress", TileRect::new(60, 0, 1, 1));
    assert!(scenario.kind(tower).is_some());
    let handle = scenario.element_handle(big).expect("stress element");
    assert_eq!(scenario.model().element(handle).expect("element").ports.len(), 128);
    drop(scenario);
    harness.assert_invariants();
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "high-dimension placement took too long: {:?}",
        started.elapsed()
    );
}

#[test]
fn it_reg_024_alternate_thresholds_fixture_changes_only_the_rules() {
    let baseline = Fixture::baseline();
    let alternate = Fixture::alternate_thresholds();
    assert_ne!(baseline.registry.content, alternate.registry.content);
    assert_eq!(
        baseline.registry.element_defs.len(),
        alternate.registry.element_defs.len()
    );
    assert_eq!(alternate.registry.rules.thresholds.frequency, (49.0, 51.0));
    let mut harness = Harness::new(Fixture::alternate_thresholds());
    harness.boot();
    let _doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    harness.assert_invariants();
}

// ---------------------------------------------------------------------------
// IT-REG 004..011, 015, 017, 019, 021, 023: targeted registry negatives
// ---------------------------------------------------------------------------

use ccineud_common::proto::{self, FileOp, MainMsg};
use ccineud_common::registry::{
    DataTable, DiagramGrid, ElementDef, Expr, LayerDef, NetDef, TagSet,
};
use ccineud_main::plan::{compile, PlanCache};
use ccineud_util::Id;

fn def_mut<'a>(registry: &'a mut ccineud_common::registry::Registry, key: &str) -> &'a mut ElementDef {
    let id = *registry
        .by_key
        .get(&ccineud_common::registry::Key::new(key))
        .unwrap_or_else(|| panic!("definition {key}"));
    &mut registry.element_defs[id.index() as usize]
}


fn assert_rule(registry: &ccineud_common::registry::Registry, rule: u8) {
    let items = ccineud_main::registry::validate(registry);
    assert!(
        items.iter().any(|item| item.rule.0 == rule),
        "rule {rule} missing; saw {:?}",
        items
            .iter()
            .map(|item| (item.rule.0, item.detail.clone()))
            .collect::<Vec<_>>()
    );
}

#[test]
fn it_reg_004_line_definitions_are_checked() {
    let mut registry = Fixture::baseline().registry;
    def_mut(&mut registry, "element.line.overhead").conductor_table = None;
    assert_rule(&registry, 11);

    let mut registry = Fixture::baseline().registry;
    let table = def_mut(&mut registry, "element.line.overhead")
        .conductor_table
        .expect("conductor table");
    registry.tables[table as usize].rows[0][0] = -1.0;
    assert_rule(&registry, 11);

    let mut registry = Fixture::baseline().registry;
    let table = def_mut(&mut registry, "element.line.overhead")
        .conductor_table
        .expect("conductor table");
    registry.tables[table as usize].rows[0][0] = 0.0;
    registry.tables[table as usize].rows[0][1] = 0.0;
    assert_rule(&registry, 11);

    let mut registry = Fixture::baseline().registry;
    let table = def_mut(&mut registry, "element.line.overhead")
        .conductor_table
        .expect("conductor table");
    registry.tables[table as usize].rows[0][3] = 1.5;
    assert_rule(&registry, 11);

    let mut registry = Fixture::baseline().registry;
    let table = def_mut(&mut registry, "element.line.overhead")
        .conductor_table
        .expect("conductor table");
    registry.tables[table as usize].rows[0].truncate(7);
    assert_rule(&registry, 11);

    let mut registry = Fixture::baseline().registry;
    let line = def_mut(&mut registry, "element.line.overhead");
    line.route_ports.push(ccineud_common::registry::RoutePortDef {
        key: ccineud_common::registry::Key::new("route.line"),
        name_key: ccineud_common::registry::L10nKey::new("route.line"),
        circuit: 0,
        phase: 0,
        pos_x: Expr::lit(0.0),
        pos_y: Expr::lit(0.0),
        height: Expr::lit(1.0),
    });
    assert_rule(&registry, 11);
}

#[test]
fn it_reg_005_route_anchor_constraints_are_checked() {
    let mut registry = Fixture::baseline().registry;
    let bus = def_mut(&mut registry, "element.bus");
    bus.route_ports.push(ccineud_common::registry::RoutePortDef {
        key: ccineud_common::registry::Key::new("route.bus"),
        name_key: ccineud_common::registry::L10nKey::new("route.bus"),
        circuit: 0,
        phase: 0,
        pos_x: Expr::lit(0.0),
        pos_y: Expr::lit(0.0),
        height: Expr::lit(1.0),
    });
    assert_rule(&registry, 9);

    let mut registry = Fixture::baseline().registry;
    let tower = def_mut(&mut registry, "element.tower");
    let duplicate = tower.route_ports[0].clone();
    tower.route_ports.push(duplicate);
    assert_rule(&registry, 9);

    let mut registry = Fixture::baseline().registry;
    def_mut(&mut registry, "element.tower").route_ports.clear();
    assert_rule(&registry, 9);

    let mut registry = Fixture::baseline().registry;
    def_mut(&mut registry, "element.tower").route_ports[0].pos_x = Expr::State(Id::new(0));
    assert_rule(&registry, 9);

    let mut registry = Fixture::baseline().registry;
    def_mut(&mut registry, "element.tower").route_ports[0].pos_x = Expr::Dim(Id::new(0));
    assert_rule(&registry, 9);
}

#[test]
fn it_reg_006_conductor_table_columns_are_checked() {
    let mut registry = Fixture::baseline().registry;
    let table = def_mut(&mut registry, "element.line.overhead")
        .conductor_table
        .expect("conductor table");
    registry.tables[table as usize] = DataTable {
        key: ccineud_common::registry::Key::new("table.conductor"),
        columns: vec![0; 8],
        rows: vec![vec![0.1, 0.3, 1.0e-8, 0.0, 0.0, 600.0, 0.03]],
    };
    assert_rule(&registry, 11);
}

#[test]
fn it_reg_007_grounding_slots_and_tags_are_checked() {
    let mut registry = Fixture::baseline().registry;
    def_mut(&mut registry, "element.bus").build.nets.push(NetDef::Earth);
    assert_rule(&registry, 10);

    let mut registry = Fixture::baseline().registry;
    def_mut(&mut registry, "element.grounding").tags = TagSet::new();
    assert_rule(&registry, 10);

    let mut registry = Fixture::baseline().registry;
    def_mut(&mut registry, "element.grounding").build.nets.push(NetDef::Earth);
    assert_rule(&registry, 1);

    let mut registry = Fixture::baseline().registry;
    def_mut(&mut registry, "element.grounding")
        .build
        .nets
        .push(NetDef::WorldGround);
    assert_rule(&registry, 1);
}

#[test]
fn it_reg_008_map_specs_and_presets_are_checked() {
    let mut registry = Fixture::baseline().registry;
    registry.map_presets[0].map = Id::new(99);
    assert_rule(&registry, 8);

    let mut registry = Fixture::baseline().registry;
    let spec = registry
        .map_specs
        .iter_mut()
        .find(|spec| spec.key.as_str() == "map.valley")
        .expect("valley spec");
    spec.elevation = None;
    assert_rule(&registry, 8);

    let mut registry = Fixture::baseline().registry;
    let spec = registry
        .map_specs
        .iter_mut()
        .find(|spec| spec.key.as_str() == "map.valley")
        .expect("valley spec");
    spec.elevation = Some(Id::new(99));
    assert_rule(&registry, 8);

    let mut registry = Fixture::baseline().registry;
    let spec = registry
        .map_specs
        .iter_mut()
        .find(|spec| spec.key.as_str() == "map.valley")
        .expect("valley spec");
    spec.fallback = Some(Id::new(99));
    assert_rule(&registry, 8);

    let mut registry = Fixture::baseline().registry;
    let spec = registry
        .map_specs
        .iter_mut()
        .find(|spec| spec.key.as_str() == "map.uniform")
        .expect("uniform spec");
    spec.layers.push(LayerDef::ValueNoise {
        salt: 1,
        scale: 1.0,
        octaves: 1,
        gain: 0.5,
        lacunarity: 2.0,
    });
    assert_rule(&registry, 8);

    let mut registry = Fixture::baseline().registry;
    let tree = *registry
        .by_key
        .get(&ccineud_common::registry::Key::new("prop.tree"))
        .expect("tree");
    let preset = registry
        .map_presets
        .iter_mut()
        .find(|preset| preset.key.as_str() == "preset.seed")
        .expect("seed preset");
    preset.startup.rules[0].def = tree;
    preset.startup.rules[0].diagram = Some(DiagramGrid {
        origin: ccineud_common::registry::DiagramPos::new(0, 0),
        step: ccineud_common::registry::DiagramPos::new(1, 1),
        columns: 1,
        rotation: 0,
    });
    assert_rule(&registry, 8);
}

#[test]
fn it_reg_009_symbol_ownership_is_checked() {
    let mut registry = Fixture::baseline().registry;
    let owner = registry.symbols[0].owner.clone();
    registry.symbols[1].owner = owner;
    assert_rule(&registry, 6);

    let mut registry = Fixture::baseline().registry;
    registry.symbols[0].owner = ccineud_common::registry::Key::new("missing.owner");
    assert_rule(&registry, 6);

    let mut registry = Fixture::baseline().registry;
    def_mut(&mut registry, "element.bus").visuals.symbol = Id::new(99);
    assert_rule(&registry, 6);
}

#[test]
fn it_reg_010_every_definition_preset_compiles() {
    let registry = Fixture::baseline().registry;
    let mut combinations = 0usize;
    for (index, def) in registry.element_defs.iter().enumerate() {
        for preset in &def.presets {
            compile(Id::new(index as u32), def, preset.dims.as_slice()).unwrap_or_else(|error| {
                panic!(
                    "{} preset {} failed to compile: {error:?}",
                    def.key.as_str(),
                    preset.key.as_str()
                )
            });
            combinations += 1;
        }
    }
    assert!(combinations > 0);
}

#[test]
fn it_reg_011_plan_compilation_is_deterministic() {
    let registry = Fixture::baseline().registry;
    let (index, def) = registry
        .element_defs
        .iter()
        .enumerate()
        .find(|(_, def)| def.key.as_str() == "element.bus")
        .expect("bus");
    let dims = def.presets[0].dims.clone();
    let first = compile(Id::new(index as u32), def, dims.as_slice()).expect("first");
    let second = compile(Id::new(index as u32), def, dims.as_slice()).expect("second");
    assert_eq!(format!("{first:?}"), format!("{second:?}"));
}

#[test]
fn it_reg_015_map_generation_is_deterministic() {
    let registry = Fixture::baseline().registry;
    let spec = &registry.map_specs[1];
    let keys = [
        ccineud_common::registry::ChunkKey::new(0, 0),
        ccineud_common::registry::ChunkKey::new(-1, 3),
        ccineud_common::registry::ChunkKey::new(2, -2),
    ];
    for key in keys {
        let first = ccineud_common::registry::mapgen::generate_chunk(spec, 0x5eed, key, &registry);
        let second = ccineud_common::registry::mapgen::generate_chunk(spec, 0x5eed, key, &registry);
        assert_eq!(first, second, "chunk {key:?} is not deterministic");
    }
}

#[test]
fn it_reg_017_plan_cache_reuses_and_clears() {
    let registry = Fixture::baseline().registry;
    let (index, def) = registry
        .element_defs
        .iter()
        .enumerate()
        .find(|(_, def)| def.key.as_str() == "element.bus")
        .expect("bus");
    let mut cache = PlanCache::new();
    assert!(cache.get(Id::new(index as u32), def, &[3]).is_ok());
    assert_eq!(cache.len(), 1);
    assert!(cache.get(Id::new(index as u32), def, &[3]).is_ok());
    assert_eq!(cache.len(), 1);
    assert!(cache.get(Id::new(index as u32), def, &[1]).is_ok());
    assert_eq!(cache.len(), 2);
    cache.clear();
    assert!(cache.is_empty());
}

#[test]
fn it_reg_019_units_labels_and_text_keys_are_complete() {
    let registry = Fixture::baseline().registry;
    for metric in &registry.metrics {
        assert!(
            registry.unit(metric.unit).is_some(),
            "metric {} references a missing unit",
            metric.key.as_str()
        );
        assert!(!metric.name_key.as_str().is_empty());
    }
    for alarm in &registry.rules.alarms {
        assert!(!alarm.text_key.as_str().is_empty());
    }
    for stat in &registry.rules.stats {
        assert!(!stat.key.as_str().is_empty());
    }
    for objective in &registry.rules.objectives {
        assert!(!objective.text_key.as_str().is_empty());
    }
}

#[test]
fn it_reg_021_reload_content_requires_an_empty_workspace() {
    let mut harness = Harness::new(Fixture::minimal());
    harness.boot();
    let req = harness.send_file_cmd(FileOp::ReloadContent);
    assert_eq!(harness.wait_file_result(req), Ok(()));
    let doc = harness.new_file(&NewFileSpec::preset("preset.minimal"));
    let req = harness.send_file_cmd(FileOp::ReloadContent);
    assert_eq!(
        harness.wait_file_result(req),
        Err(ccineud_common::proto::ErrorCode::DOCUMENTS_OPEN)
    );
    assert!(harness.game().registry().is_some());
    assert!(harness.session(doc).binding_report().valid);
}

#[test]
fn it_reg_023_map_anchors_are_checked() {
    let mut registry = Fixture::baseline().registry;
    def_mut(&mut registry, "element.bus").visuals.map = None;
    assert_rule(&registry, 5);

    let mut registry = Fixture::baseline().registry;
    def_mut(&mut registry, "element.bus").visuals.map_ports.pop();
    assert_rule(&registry, 5);

    let mut registry = Fixture::baseline().registry;
    def_mut(&mut registry, "element.bus").visuals.map_ports[0].x = Expr::State(Id::new(0));
    assert_rule(&registry, 5);
}

#[test]
fn it_reg_013_registry_meta_round_trips() {
    let registry = Fixture::baseline().registry;
    let message = MainMsg::RegistryMeta {
        schema: registry.schema,
        content: registry.content,
        view: registry.view(),
    };
    let bytes = proto::encode_main(&message, 7);
    let (seq, decoded) = proto::decode_main(&bytes).expect("decode");
    assert_eq!(seq, 7);
    match decoded {
        MainMsg::RegistryMeta {
            schema,
            content,
            view,
        } => {
            assert_eq!(schema, registry.schema);
            assert_eq!(content, registry.content);
            assert_eq!(view.element_defs.len(), registry.element_defs.len());
            assert_eq!(view.map_presets.len(), registry.map_presets.len());
        }
        other => panic!("unexpected message: {other:?}"),
    }
    let again = proto::encode_main(&message, 7);
    assert_eq!(bytes, again);
}
