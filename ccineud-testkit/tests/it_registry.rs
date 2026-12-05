//! `IT-REG`: fixtures, registry determinism and startup validation.

use ccineud_common::proto::DocId;
use ccineud_common::registry::{DiagramPos, TileRect};
use ccineud_main::error::ErrorCode;
use ccineud_main::id::ObjSlot;
use ccineud_main::runtime::AppMode;
use ccineud_testkit::{AlternatingContent, Fixture, Harness, NewFileSpec, Scenario};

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

use ccineud_common::proto::{self, CmdOp, FileOp, MainMsg, ObjId, RouteNodeWire};
use ccineud_common::registry::{
    CmpOp, ConductorType, DataTable, DiagramGrid, DimDef, Dims, ElementDef, Expr, ExprProgram,
    GeoPos, GeoPos3, GlobalId, Instr, Key, L10nKey, LayerDef, LimitKind, Metric, MetricSource,
    NetDef, ParamDef, ParamSet, ParamType, ParamValue, PlaceRules, Predicate, Registry, Role,
    RuleSet, StateSet, StateSlotDef, StateType, StateValue, TagSet, Visuals,
};
use ccineud_main::plan::{compile, PlanCache};
use ccineud_main::prim::{compile_expr, eval, EvalEnv, Ty, Val};
use ccineud_testkit::Rng;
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

// ---------------------------------------------------------------------------
// IT-REG 009/008 extensions: visuals, fixture locals and non-finite literals
// ---------------------------------------------------------------------------

use ccineud_common::registry::{
    Cap, Join, MapPrim, MapPreset, Paint, PrimDef, Rgba, SceneLocalId, SceneOp, SceneRoute, Shape,
    SymbolVariant, VariantCond,
};

fn preset_mut<'a>(
    registry: &'a mut ccineud_common::registry::Registry,
    key: &str,
) -> &'a mut MapPreset {
    registry
        .map_presets
        .iter_mut()
        .find(|preset| preset.key.as_str() == key)
        .unwrap_or_else(|| panic!("preset {key}"))
}

fn fixture_mut<'a>(
    registry: &'a mut ccineud_common::registry::Registry,
    key: &str,
) -> &'a mut Vec<SceneOp> {
    &mut preset_mut(registry, key).startup.fixture
}

fn first_connect(fixture: &mut [SceneOp]) -> &mut ccineud_common::registry::SceneConnect {
    fixture
        .iter_mut()
        .find_map(|op| match op {
            SceneOp::Connect(connect) => Some(connect),
            SceneOp::Place(_) => None,
        })
        .expect("the example fixture connects something")
}

#[test]
fn it_reg_009_symbol_shapes_paints_and_variants_are_checked() {
    // A polyline needs at least two points.
    let mut registry = Fixture::baseline().registry;
    let small = Shape::Polyline {
        points: vec![ccineud_common::registry::symbol::Pt { x: 0.0, y: 0.0 }],
        width: 1.0,
        paint: Paint::Solid(Rgba::rgb(0, 0, 0)),
        dash: None,
        cap: Cap::Butt,
        join: Join::Miter,
    };
    registry.symbols[0].shapes = vec![small];
    assert_rule(&registry, 6);

    // A circle needs a positive radius.
    let mut registry = Fixture::baseline().registry;
    for shape in &mut registry.symbols[0].shapes {
        if let Shape::Circle { r, .. } = shape {
            *r = 0.0;
        }
    }
    assert_rule(&registry, 6);

    // Paints must resolve.
    let mut registry = Fixture::baseline().registry;
    let paint = Paint::Hatch(Id::new(99));
    let circle = Shape::Circle {
        center: ccineud_common::registry::symbol::Pt { x: 0.0, y: 0.0 },
        r: 1.0,
        fill: paint,
        stroke: None,
    };
    registry.symbols[0].shapes = vec![circle];
    assert_rule(&registry, 6);

    let mut registry = Fixture::baseline().registry;
    let circle = Shape::Circle {
        center: ccineud_common::registry::symbol::Pt { x: 0.0, y: 0.0 },
        r: 1.0,
        fill: Paint::ByState(99),
        stroke: None,
    };
    registry.symbols[0].shapes = vec![circle];
    assert_rule(&registry, 6);

    // A state variant must name a real state slot of the owner.
    let mut registry = Fixture::baseline().registry;
    registry.symbols[0].variants.push(SymbolVariant {
        when: VariantCond::State {
            slot: 99,
            equals: StateValue::Bool(true),
        },
        shapes: Vec::new(),
    });
    assert_rule(&registry, 6);

    // The map model must be extrudeable and finite.
    let mut registry = Fixture::baseline().registry;
    if let Some(map) = def_mut(&mut registry, "element.bus").visuals.map.as_mut() {
        map.footprint.truncate(2);
    }
    assert_rule(&registry, 6);

    let mut registry = Fixture::baseline().registry;
    if let Some(map) = def_mut(&mut registry, "element.bus").visuals.map.as_mut() {
        map.height = f32::NAN;
    }
    assert_rule(&registry, 6);

    let mut registry = Fixture::baseline().registry;
    if let Some(map) = def_mut(&mut registry, "element.bus").visuals.map.as_mut() {
        map.extras.push(MapPrim::Billboard {
            symbol: Id::new(99),
            size: (1.0, 1.0),
        });
    }
    assert_rule(&registry, 6);

    // A prop needs a map model.
    let mut registry = Fixture::baseline().registry;
    def_mut(&mut registry, "prop.tree").visuals.map = None;
    assert_rule(&registry, 6);
}

#[test]
fn it_reg_009_fixture_locals_are_resolved_in_order() {
    let mut registry = Fixture::baseline().registry;
    {
        let fixture = fixture_mut(&mut registry, "preset.example");
        let ids: Vec<SceneLocalId> = fixture
            .iter()
            .filter_map(|op| match op {
                SceneOp::Place(obj) => Some(obj.id),
                SceneOp::Connect(_) => None,
            })
            .collect();
        assert!(ids.len() >= 2, "the fixture places several objects");
        // Give the second object the first one's local id.
        if let Some(SceneOp::Place(obj)) = fixture
            .iter_mut()
            .filter(|op| matches!(op, SceneOp::Place(_)))
            .nth(1)
        {
            obj.id = ids[0];
        }
    }
    assert_rule(&registry, 8);

    let mut registry = Fixture::baseline().registry;
    first_connect(fixture_mut(&mut registry, "preset.example")).a.obj = SceneLocalId(99);
    assert_rule(&registry, 8);

    let mut registry = Fixture::baseline().registry;
    first_connect(fixture_mut(&mut registry, "preset.example")).a.port = 99;
    assert_rule(&registry, 8);

    let mut registry = Fixture::baseline().registry;
    first_connect(fixture_mut(&mut registry, "preset.example")).conductor = ConductorType(99);
    assert_rule(&registry, 8);

    let mut registry = Fixture::baseline().registry;
    first_connect(fixture_mut(&mut registry, "preset.example")).params =
        ParamSet::from_values(vec![ParamValue::Real(1.0)]);
    assert_rule(&registry, 8);

    // A route may only reference earlier structure objects, once each.
    let mut registry = Fixture::baseline().registry;
    first_connect(fixture_mut(&mut registry, "preset.example")).route = vec![
        SceneRoute::Tower {
            obj: SceneLocalId(1),
            route_port: 0,
        },
        SceneRoute::Tower {
            obj: SceneLocalId(1),
            route_port: 1,
        },
    ];
    assert_rule(&registry, 8);

    let mut registry = Fixture::baseline().registry;
    first_connect(fixture_mut(&mut registry, "preset.example")).route = vec![SceneRoute::Tower {
        obj: SceneLocalId(99),
        route_port: 0,
    }];
    assert_rule(&registry, 8);

    // A waypoint has to be finite.
    let mut registry = Fixture::baseline().registry;
    first_connect(fixture_mut(&mut registry, "preset.example")).route =
        vec![SceneRoute::Waypoint(ccineud_common::registry::GeoPos {
            x: f64::NAN,
            y: 0.0,
        })];
    assert_rule(&registry, 8);

    // The programmatic rules are checked too.
    let mut registry = Fixture::baseline().registry;
    preset_mut(&mut registry, "preset.seed").startup.rules[0].spacing = 0;
    assert_rule(&registry, 8);
}

#[test]
fn it_reg_025_non_finite_literals_are_rejected() {
    // Rule 2: a plan expression carrying NaN.
    let mut registry = Fixture::minimal().registry;
    let def = def_mut(&mut registry, "element.minimal");
    def.build.prims[0] = PrimDef::Resistor {
        r: Expr::lit(f64::NAN),
        a: 0,
        b: 1,
    };
    assert_rule(&registry, 2);

    // Rule 5: a map anchor with a non-finite literal.
    let mut registry = Fixture::baseline().registry;
    def_mut(&mut registry, "element.bus").visuals.map_ports[0].x = Expr::lit(f64::INFINITY);
    assert_rule(&registry, 5);

    // Rule 9: a route anchor with a non-finite literal.
    let mut registry = Fixture::minimal().registry;
    def_mut(&mut registry, "element.tower.minimal").route_ports[0].height = Expr::lit(f64::NAN);
    assert_rule(&registry, 9);

    // Rule 4: a program that pushes a non-finite constant.
    let mut registry = Fixture::baseline().registry;
    assert!(!registry.programs.is_empty(), "the baseline has rule programs");
    registry.programs[0].instrs[0] = Instr::Push(f64::NAN);
    assert_rule(&registry, 4);
}

// ---------------------------------------------------------------------------
// IT-REG-016: line geometry golden values
// ---------------------------------------------------------------------------

fn element_handle(
    model: &ccineud_main::model::WorldModel,
    obj: ObjId,
) -> Id<ccineud_main::model::Element> {
    match model.obj(obj) {
        Some(ObjSlot::Element(handle)) => handle,
        other => panic!("{obj:?} is not an element: {other:?}"),
    }
}

fn pin_map(harness: &Harness, doc: DocId, element: ObjId, port: usize) -> Option<GeoPos3> {
    let model = &harness.session(doc).world.model;
    let handle = element_handle(model, element);
    let pin = model
        .element(handle)
        .and_then(|element| element.ports.get(port))
        .copied()
        .unwrap_or_else(|| panic!("{element:?} has no port {port}"));
    model.pin(pin).and_then(|pin| pin.map)
}

fn pin_object(harness: &Harness, doc: DocId, element: ObjId, port: usize) -> ObjId {
    let model = &harness.session(doc).world.model;
    let handle = element_handle(model, element);
    let pin = model
        .element(handle)
        .and_then(|element| element.ports.get(port))
        .copied()
        .unwrap_or_else(|| panic!("{element:?} has no port {port}"));
    model.pin_id(pin).expect("the port pin is registered")
}

fn assert_anchor(actual: Option<GeoPos3>, x: f64, y: f64, z: f64, what: &str) {
    let actual = actual.unwrap_or_else(|| panic!("{what}: the port has no map anchor"));
    assert!(
        (actual.x - x).abs() < 1e-9 && (actual.y - y).abs() < 1e-9 && (actual.z - z).abs() < 1e-9,
        "{what}: {actual:?} != ({x}, {y}, {z})"
    );
}

fn planar_km(a: (f64, f64), b: (f64, f64)) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt() / 1000.0
}

fn draw_routed(
    harness: &mut Harness,
    doc: DocId,
    a: ObjId,
    b: ObjId,
    def: Id<ElementDef>,
    route: Vec<RouteNodeWire>,
) -> ccineud_testkit::AckView {
    harness.cmd(
        doc,
        &[CmdOp::DrawLine {
            a,
            b,
            def,
            conductor: ConductorType(0),
            route,
            params: ParamSet::default(),
        }],
    )
}

#[test]
fn it_reg_016_line_geometry_matches_hand_computed_values() {
    let mut harness = Harness::new(Fixture::minimal());
    harness.boot();
    let doc = harness.new_file(&NewFileSpec::preset("preset.minimal"));
    let (a, b, d, e, tower, grid, tap) = {
        let mut scenario = Scenario::new(&mut harness, doc);
        let a = scenario.element(
            "element.minimal",
            TileRect::new(0, 0, 2, 1),
            (DiagramPos::new(0, 0), 0),
        );
        let b = scenario.element_rotated(
            "element.minimal",
            TileRect::new(20, 0, 2, 1),
            (DiagramPos::new(60, 0), 0),
            2,
        );
        let d = scenario.element_rotated(
            "element.minimal",
            TileRect::new(30, 0, 1, 2),
            (DiagramPos::new(120, 0), 0),
            1,
        );
        let e = scenario.element_rotated(
            "element.minimal",
            TileRect::new(40, 0, 1, 2),
            (DiagramPos::new(180, 0), 0),
            3,
        );
        let tower =
            scenario.structure_rotated("element.tower.minimal", TileRect::new(10, 0, 1, 1), 1);
        let grid = scenario.element(
            "element.grounding.minimal",
            TileRect::new(0, 4, 1, 1),
            (DiagramPos::new(0, 40), 0),
        );
        let tap = scenario.tap(grid, 0, DiagramPos::new(0, 44));
        (a, b, d, e, tower, grid, tap)
    };

    // Pin endpoints come from the map anchors, rotated with the element.
    assert_anchor(pin_map(&harness, doc, a, 0), 14.0, 8.0, 3.0, "a.0");
    assert_anchor(pin_map(&harness, doc, a, 1), 18.0, 8.0, 3.0, "a.1");
    assert_anchor(pin_map(&harness, doc, b, 0), 338.0, 8.0, 3.0, "b.0 (180 degrees)");
    assert_anchor(pin_map(&harness, doc, b, 1), 334.0, 8.0, 3.0, "b.1 (180 degrees)");
    assert_anchor(pin_map(&harness, doc, d, 0), 488.0, 14.0, 3.0, "d.0 (90 degrees)");
    assert_anchor(pin_map(&harness, doc, d, 1), 488.0, 18.0, 3.0, "d.1 (90 degrees)");
    assert_anchor(pin_map(&harness, doc, e, 0), 648.0, 18.0, 3.0, "e.0 (270 degrees)");
    assert_anchor(pin_map(&harness, doc, e, 1), 648.0, 14.0, 3.0, "e.1 (270 degrees)");
    assert_anchor(
        pin_map(&harness, doc, grid, 0),
        8.0,
        72.0,
        1.0,
        "the grounding grid port",
    );
    // A tap has no map anchor; a line ending on it falls back to the element
    // footprint center.
    assert!(
        pin_map(&harness, doc, grid, 0).is_some(),
        "the fixed port keeps its anchor"
    );

    // Anchors are stored unrotated; the tower's rotation is applied when a
    // route resolves them (the tower at (168, 8) rotated 90 degrees puts anchor
    // 0 at (168, 3)).
    let tower_ports = {
        let model = &harness.session(doc).world.model;
        let handle = element_handle(model, tower);
        model.element(handle).expect("tower").route_ports.clone()
    };
    assert!((tower_ports[0].pos.x + 5.0).abs() < 1e-9, "{tower_ports:?}");
    assert!((tower_ports[0].pos.y - 0.0).abs() < 1e-9, "{tower_ports:?}");
    assert!((tower_ports[0].height - 30.0).abs() < 1e-9, "{tower_ports:?}");

    let line_def = *harness
        .registry()
        .by_key
        .get(&Key::new("line.minimal"))
        .expect("line definition");
    let (a1, b0) = (
        pin_object(&harness, doc, a, 1),
        pin_object(&harness, doc, b, 0),
    );
    let route = vec![
        RouteNodeWire::Waypoint(GeoPos::new(80.0, 0.0)),
        RouteNodeWire::Tower {
            tower,
            route_port: 0,
        },
        RouteNodeWire::Waypoint(GeoPos::new(280.0, 40.0)),
    ];
    let ack = draw_routed(&mut harness, doc, a1, b0, line_def, route);
    assert!(ack.error.is_none(), "{:?}", ack.error);
    let line = ack.created[0].obj;
    let expected = planar_km((18.0, 8.0), (80.0, 0.0))
        + planar_km((80.0, 0.0), (168.0, 3.0))
        + planar_km((168.0, 3.0), (280.0, 40.0))
        + planar_km((280.0, 40.0), (338.0, 8.0));
    let actual = {
        let model = &harness.session(doc).world.model;
        match model.obj(line) {
            Some(ObjSlot::Line(handle)) => model.line(handle).expect("line").length_km,
            other => panic!("{line:?} is not a line: {other:?}"),
        }
    };
    assert!(
        (actual - expected).abs() < 1e-9,
        "waypoint/tower polyline: {actual} != {expected}"
    );

    // A tap endpoint degenerates to the footprint center at ground level.
    let tap_map = {
        let model = &harness.session(doc).world.model;
        match model.obj(tap) {
            Some(ObjSlot::Pin(handle)) => model.pin(handle).expect("tap").map,
            other => panic!("{tap:?} is not a pin: {other:?}"),
        }
    };
    assert!(tap_map.is_none(), "taps must not have a map anchor");
    let a0 = pin_object(&harness, doc, a, 0);
    let ack = draw_routed(&mut harness, doc, tap, a0, line_def, Vec::new());
    assert!(ack.error.is_none(), "{:?}", ack.error);
    let tap_line = ack.created[0].obj;
    let actual = {
        let model = &harness.session(doc).world.model;
        match model.obj(tap_line) {
            Some(ObjSlot::Line(handle)) => model.line(handle).expect("line").length_km,
            other => panic!("{tap_line:?} is not a line: {other:?}"),
        }
    };
    let expected = planar_km((8.0, 72.0), (14.0, 8.0));
    assert!(
        (actual - expected).abs() < 1e-9,
        "tap endpoint: {actual} != {expected}"
    );

    // Route validation rejects bad anchors before touching the model.
    let (a0, b0) = (
        pin_object(&harness, doc, a, 0),
        pin_object(&harness, doc, b, 0),
    );
    let out_of_range = draw_routed(
        &mut harness,
        doc,
        a0,
        b0,
        line_def,
        vec![RouteNodeWire::Tower {
            tower,
            route_port: 9,
        }],
    );
    assert_eq!(
        out_of_range.error.map(|error| error.code),
        Some(ErrorCode::BAD_ROUTE_PORT)
    );
    let duplicate = draw_routed(
        &mut harness,
        doc,
        a0,
        b0,
        line_def,
        vec![
            RouteNodeWire::Tower {
                tower,
                route_port: 0,
            },
            RouteNodeWire::Tower {
                tower,
                route_port: 1,
            },
        ],
    );
    assert_eq!(
        duplicate.error.map(|error| error.code),
        Some(ErrorCode::DUPLICATE_TOWER)
    );
    let not_a_tower = draw_routed(
        &mut harness,
        doc,
        a0,
        b0,
        line_def,
        vec![RouteNodeWire::Tower {
            tower: a,
            route_port: 0,
        }],
    );
    assert_eq!(
        not_a_tower.error.map(|error| error.code),
        Some(ErrorCode::ROLE_MISMATCH)
    );
    // The rejected batches left no lines behind.
    let lines = {
        let model = &harness.session(doc).world.model;
        model.lines().count()
    };
    assert_eq!(lines, 2, "only the two accepted lines exist");
}

// ---------------------------------------------------------------------------
// IT-REG-020: expression/program typing and the AST reference evaluator
// ---------------------------------------------------------------------------

fn oracle_def() -> ElementDef {
    ElementDef {
        key: Key::new("element.oracle"),
        role: Role::Element,
        name_key: L10nKey::new("element.oracle"),
        tags: TagSet::default(),
        presets: Vec::new(),
        dims: vec![DimDef {
            key: Key::new("dim.oracle"),
            default: 3,
        }],
        params: vec![
            ParamDef {
                key: L10nKey::new("param.oracle.real"),
                ty: ParamType::Real,
                unit: None,
                min: None,
                max: None,
                step: None,
                undoable: true,
            },
            ParamDef {
                key: L10nKey::new("param.oracle.int"),
                ty: ParamType::Int,
                unit: None,
                min: None,
                max: None,
                step: None,
                undoable: true,
            },
            ParamDef {
                key: L10nKey::new("param.oracle.bool"),
                ty: ParamType::Bool,
                unit: None,
                min: None,
                max: None,
                step: None,
                undoable: true,
            },
        ],
        states: vec![
            StateSlotDef {
                key: L10nKey::new("state.oracle.real"),
                ty: StateType::Real,
                default: StateValue::Real(1.0),
            },
            StateSlotDef {
                key: L10nKey::new("state.oracle.int"),
                ty: StateType::Int,
                default: StateValue::Int(1),
            },
            StateSlotDef {
                key: L10nKey::new("state.oracle.bool"),
                ty: StateType::Bool,
                default: StateValue::Bool(true),
            },
        ],
        build: Default::default(),
        behaviors: Vec::new(),
        ports: Vec::new(),
        taps: Vec::new(),
        route_ports: Vec::new(),
        metrics: Vec::new(),
        conductor_table: None,
        visuals: Visuals {
            symbol: Id::new(0),
            map: None,
            ports: Vec::new(),
            map_ports: Vec::new(),
            size: (0, 0),
            audio: None,
        },
        place: PlaceRules {
            footprint: (1, 1),
            predicate: Predicate::Free,
            rotate: true,
        },
        anim: Vec::new(),
    }
}

fn oracle_literal(rng: &mut Rng) -> f64 {
    [0.0, 0.5, 1.0, -2.0, 3.25][rng.below(5) as usize]
}

fn gen_leaf(rng: &mut Rng, want: Ty) -> Expr {
    match want {
        Ty::Real => match rng.below(9) {
            0 => Expr::lit(oracle_literal(rng)),
            1 => Expr::Int(rng.range(-5, 5)),
            2 => Expr::Param(Id::new(0)),
            3 => Expr::Param(Id::new(1)),
            4 => Expr::State(Id::new(0)),
            5 => Expr::State(Id::new(1)),
            6 => Expr::Dim(Id::new(0)),
            7 => Expr::Global(GlobalId::LoadLevel),
            _ => Expr::Table {
                table: 0,
                row: match rng.below(2) {
                    0 => Box::new(Expr::Int(rng.range(0, 1))),
                    _ => Box::new(Expr::Param(Id::new(1))),
                },
                col: rng.below(2) as u8,
            },
        },
        Ty::Int => match rng.below(4) {
            0 => Expr::Int(rng.range(-5, 5)),
            1 => Expr::Param(Id::new(1)),
            2 => Expr::State(Id::new(1)),
            _ => Expr::Dim(Id::new(0)),
        },
        Ty::Bool => match rng.below(3) {
            0 => Expr::bool(rng.below(2) == 0),
            1 => Expr::Param(Id::new(2)),
            _ => Expr::State(Id::new(2)),
        },
    }
}

fn gen_compare(rng: &mut Rng) -> CmpOp {
    [
        CmpOp::Lt,
        CmpOp::Le,
        CmpOp::Gt,
        CmpOp::Ge,
        CmpOp::Eq,
        CmpOp::Ne,
    ][rng.below(6) as usize]
}

fn gen_expr(rng: &mut Rng, depth: u32, want: Ty) -> Expr {
    if depth == 0 {
        return gen_leaf(rng, want);
    }
    match want {
        Ty::Real => match rng.below(9) {
            0 => gen_leaf(rng, want),
            1 => gen_expr(rng, depth - 1, want).add(gen_expr(rng, depth - 1, want)),
            2 => gen_expr(rng, depth - 1, want).sub(gen_expr(rng, depth - 1, want)),
            3 => gen_expr(rng, depth - 1, want).mul(gen_expr(rng, depth - 1, want)),
            4 => gen_expr(rng, depth - 1, want).div(gen_expr(rng, depth - 1, want)),
            5 => Expr::Min(
                Box::new(gen_expr(rng, depth - 1, want)),
                Box::new(gen_expr(rng, depth - 1, want)),
            ),
            6 => Expr::Max(
                Box::new(gen_expr(rng, depth - 1, want)),
                Box::new(gen_expr(rng, depth - 1, want)),
            ),
            7 => gen_expr(rng, depth - 1, want).neg(),
            _ => Expr::select(
                gen_expr(rng, depth - 1, Ty::Bool),
                gen_expr(rng, depth - 1, Ty::Real),
                gen_expr(rng, depth - 1, Ty::Real),
            ),
        },
        Ty::Int => match rng.below(7) {
            0 => gen_leaf(rng, want),
            1 => gen_expr(rng, depth - 1, want).add(gen_expr(rng, depth - 1, want)),
            2 => gen_expr(rng, depth - 1, want).sub(gen_expr(rng, depth - 1, want)),
            3 => gen_expr(rng, depth - 1, want).div(gen_leaf(rng, want)),
            4 => Expr::Min(
                Box::new(gen_expr(rng, depth - 1, want)),
                Box::new(gen_expr(rng, depth - 1, want)),
            ),
            5 => gen_expr(rng, depth - 1, want).neg(),
            _ => Expr::select(
                gen_expr(rng, depth - 1, Ty::Bool),
                gen_expr(rng, depth - 1, Ty::Int),
                gen_expr(rng, depth - 1, Ty::Int),
            ),
        },
        Ty::Bool => match rng.below(5) {
            0 => gen_leaf(rng, want),
            1 => Expr::Cmp(
                gen_compare(rng),
                Box::new(gen_expr(rng, depth - 1, Ty::Real)),
                Box::new(gen_expr(rng, depth - 1, Ty::Real)),
            ),
            2 => Expr::And(
                Box::new(gen_expr(rng, depth - 1, Ty::Bool)),
                Box::new(gen_expr(rng, depth - 1, Ty::Bool)),
            ),
            3 => Expr::Not(Box::new(gen_expr(rng, depth - 1, Ty::Bool))),
            _ => Expr::select(
                gen_expr(rng, depth - 1, Ty::Bool),
                gen_expr(rng, depth - 1, Ty::Bool),
                gen_expr(rng, depth - 1, Ty::Bool),
            ),
        },
    }
}

struct OracleEnv<'a> {
    def: &'a ElementDef,
    params: &'a ParamSet,
    states: &'a StateSet,
    dims: &'a Dims,
    tables: &'a [DataTable],
    load_level: f64,
}

enum OracleTask<'a> {
    Eval(&'a Expr, Ty),
    Apply(&'a Expr, Ty),
}

fn oracle_promote(value: Val, want: Ty) -> Result<Val, ()> {
    match (value, want) {
        (Val::Real(v), Ty::Real) => Ok(Val::Real(v)),
        (Val::Int(v), Ty::Int) => Ok(Val::Int(v)),
        (Val::Bool(v), Ty::Bool) => Ok(Val::Bool(v)),
        (Val::Int(v), Ty::Real) => Ok(Val::Real(f64::from(v))),
        _ => Err(()),
    }
}

fn oracle_numeric(a: Val, b: Val, want: Ty, op: fn(f64, f64) -> f64, int: fn(i32, i32) -> i32) -> Val {
    if want == Ty::Int {
        Val::Int(int(a.to_int(), b.to_int()))
    } else {
        Val::Real(op(a.to_real(), b.to_real()))
    }
}

fn oracle_eval(expr: &Expr, want: Ty, env: &OracleEnv<'_>) -> Result<Val, ()> {
    let mut tasks = vec![OracleTask::Eval(expr, want)];
    let mut values: Vec<Val> = Vec::new();
    while let Some(task) = tasks.pop() {
        match task {
            OracleTask::Eval(node, want) => match node {
                Expr::Lit(v) => {
                    if want != Ty::Real {
                        return Err(());
                    }
                    values.push(Val::Real(*v));
                }
                Expr::Int(v) => values.push(oracle_promote(Val::Int(*v), want)?),
                Expr::Bool(v) => values.push(oracle_promote(Val::Bool(*v), want)?),
                Expr::Param(id) => {
                    let raw = env
                        .params
                        .values
                        .get(id.index() as usize)
                        .cloned()
                        .ok_or(())?;
                    let raw = match raw {
                        ParamValue::Real(v) => Val::Real(v),
                        ParamValue::Int(v) => Val::Int(v),
                        ParamValue::Bool(v) => Val::Bool(v),
                        ParamValue::Enum(v) => Val::Int(i32::from(v)),
                        ParamValue::Table(v) => Val::Int(i32::from(v)),
                        ParamValue::Text(_) => return Err(()),
                    };
                    let _schema = env.def.params.get(id.index() as usize).ok_or(())?;
                    values.push(oracle_promote(raw, want)?);
                }
                Expr::State(id) => {
                    let raw = env
                        .states
                        .values
                        .get(id.index() as usize)
                        .cloned()
                        .ok_or(())?;
                    let raw = match raw {
                        StateValue::Real(v) => Val::Real(v),
                        StateValue::Int(v) => Val::Int(v),
                        StateValue::Bool(v) => Val::Bool(v),
                        StateValue::Enum(v) => Val::Int(i32::from(v)),
                    };
                    values.push(oracle_promote(raw, want)?);
                }
                Expr::Dim(id) => {
                    let value = env
                        .dims
                        .0
                        .get(id.index() as usize)
                        .copied()
                        .unwrap_or(0) as i32;
                    values.push(oracle_promote(Val::Int(value), want)?);
                }
                Expr::Global(GlobalId::LoadLevel) => {
                    if want != Ty::Real {
                        return Err(());
                    }
                    values.push(Val::Real(env.load_level));
                }
                Expr::Table { .. } => {
                    if want != Ty::Real {
                        return Err(());
                    }
                    tasks.push(OracleTask::Apply(node, want));
                    if let Expr::Table { row, .. } = node {
                        tasks.push(OracleTask::Eval(row, Ty::Int));
                    }
                }
                Expr::Neg(inner) => {
                    tasks.push(OracleTask::Apply(node, want));
                    tasks.push(OracleTask::Eval(inner, want));
                }
                Expr::Add(a, b)
                | Expr::Sub(a, b)
                | Expr::Mul(a, b)
                | Expr::Div(a, b)
                | Expr::Min(a, b)
                | Expr::Max(a, b) => {
                    tasks.push(OracleTask::Apply(node, want));
                    tasks.push(OracleTask::Eval(b, want));
                    tasks.push(OracleTask::Eval(a, want));
                }
                Expr::Cmp(_, a, b) => {
                    if want != Ty::Bool {
                        return Err(());
                    }
                    tasks.push(OracleTask::Apply(node, want));
                    tasks.push(OracleTask::Eval(b, Ty::Real));
                    tasks.push(OracleTask::Eval(a, Ty::Real));
                }
                Expr::And(a, b) | Expr::Or(a, b) => {
                    if want != Ty::Bool {
                        return Err(());
                    }
                    tasks.push(OracleTask::Apply(node, want));
                    tasks.push(OracleTask::Eval(b, Ty::Bool));
                    tasks.push(OracleTask::Eval(a, Ty::Bool));
                }
                Expr::Not(inner) => {
                    if want != Ty::Bool {
                        return Err(());
                    }
                    tasks.push(OracleTask::Apply(node, want));
                    tasks.push(OracleTask::Eval(inner, Ty::Bool));
                }
                Expr::Select(cond, a, b) => {
                    tasks.push(OracleTask::Apply(node, want));
                    tasks.push(OracleTask::Eval(b, want));
                    tasks.push(OracleTask::Eval(a, want));
                    tasks.push(OracleTask::Eval(cond, Ty::Bool));
                }
            },
            OracleTask::Apply(node, want) => {
                let value = match node {
                    Expr::Neg(_) => {
                        let inner = values.pop().ok_or(())?;
                        match inner {
                            Val::Int(v) => Val::Int(-v),
                            other => Val::Real(-other.to_real()),
                        }
                    }
                    Expr::Add(..) => {
                        let b = values.pop().ok_or(())?;
                        let a = values.pop().ok_or(())?;
                        oracle_numeric(a, b, want, |x, y| x + y, |x, y| x + y)
                    }
                    Expr::Sub(..) => {
                        let b = values.pop().ok_or(())?;
                        let a = values.pop().ok_or(())?;
                        oracle_numeric(a, b, want, |x, y| x - y, |x, y| x - y)
                    }
                    Expr::Mul(..) => {
                        let b = values.pop().ok_or(())?;
                        let a = values.pop().ok_or(())?;
                        oracle_numeric(a, b, want, |x, y| x * y, |x, y| x * y)
                    }
                    Expr::Div(..) => {
                        let b = values.pop().ok_or(())?;
                        let a = values.pop().ok_or(())?;
                        if want == Ty::Int {
                            Val::Int(match (a, b) {
                                (Val::Int(_), Val::Int(0)) => 0,
                                (Val::Int(x), Val::Int(y)) => x / y,
                                _ => return Err(()),
                            })
                        } else {
                            Val::Real(if b.to_real() == 0.0 {
                                0.0
                            } else {
                                a.to_real() / b.to_real()
                            })
                        }
                    }
                    Expr::Min(..) => {
                        let b = values.pop().ok_or(())?;
                        let a = values.pop().ok_or(())?;
                        oracle_numeric(a, b, want, f64::min, i32::min)
                    }
                    Expr::Max(..) => {
                        let b = values.pop().ok_or(())?;
                        let a = values.pop().ok_or(())?;
                        oracle_numeric(a, b, want, f64::max, i32::max)
                    }
                    Expr::Cmp(op, ..) => {
                        let b = values.pop().ok_or(())?.to_real();
                        let a = values.pop().ok_or(())?.to_real();
                        let result = match op {
                            CmpOp::Lt => a < b,
                            CmpOp::Le => a <= b,
                            CmpOp::Gt => a > b,
                            CmpOp::Ge => a >= b,
                            CmpOp::Eq => a == b,
                            CmpOp::Ne => a != b,
                        };
                        Val::Bool(result)
                    }
                    Expr::And(..) => {
                        let b = values.pop().ok_or(())?.to_bool();
                        let a = values.pop().ok_or(())?.to_bool();
                        Val::Bool(a && b)
                    }
                    Expr::Or(..) => {
                        let b = values.pop().ok_or(())?.to_bool();
                        let a = values.pop().ok_or(())?.to_bool();
                        Val::Bool(a || b)
                    }
                    Expr::Not(_) => Val::Bool(!values.pop().ok_or(())?.to_bool()),
                    Expr::Select(..) => {
                        let no = values.pop().ok_or(())?;
                        let yes = values.pop().ok_or(())?;
                        let cond = values.pop().ok_or(())?.to_bool();
                        if cond {
                            yes
                        } else {
                            no
                        }
                    }
                    Expr::Table { table, col, .. } => {
                        let row = values.pop().ok_or(())?.to_int();
                        Val::Real(
                            env.tables
                                .get(*table as usize)
                                .and_then(|table| table.rows.get(row.max(0) as usize))
                                .and_then(|row| row.get(*col as usize))
                                .copied()
                                .unwrap_or(0.0),
                        )
                    }
                    _ => return Err(()),
                };
                values.push(value);
            }
        }
    }
    values.pop().ok_or(())
}

#[test]
fn it_reg_020_random_expressions_match_the_reference_evaluator() {
    let def = oracle_def();
    let params = ParamSet::from_values(vec![
        ParamValue::Real(2.5),
        ParamValue::Int(3),
        ParamValue::Bool(true),
    ]);
    let states = StateSet::from_values(vec![
        StateValue::Real(1.5),
        StateValue::Int(2),
        StateValue::Bool(false),
    ]);
    let dims = Dims::new(vec![3]);
    let tables = vec![DataTable {
        key: Key::new("table.oracle"),
        columns: vec![0, 0],
        rows: vec![vec![1.0, 2.0], vec![3.0, 4.0]],
    }];
    let thresholds = RuleSet::default().thresholds;
    let env = EvalEnv::plan(&params, &states, &dims, 1.0, &tables, &thresholds);
    let oracle_env = OracleEnv {
        def: &def,
        params: &params,
        states: &states,
        dims: &dims,
        tables: &tables,
        load_level: 1.0,
    };
    let mut rng = Rng::new(0x0bad_5eed);
    let wants = [Ty::Real, Ty::Bool, Ty::Real, Ty::Int];
    let mut stack = Vec::new();
    for case in 0..1000 {
        let want = wants[case % wants.len()];
        let depth = 1 + rng.below(4);
        let expr = gen_expr(&mut rng, depth, want);
        let instrs = compile_expr(Some(&def), &expr, want)
            .unwrap_or_else(|error| panic!("case {case}: {expr:?} failed to compile: {error:?}"));
        assert!(
            !instrs.iter().any(|instr| matches!(
                instr,
                Instr::Arg(_) | Instr::Stat(_) | Instr::Limit(_)
            )),
            "case {case}: a plan program reads a rule-only instruction"
        );
        let compiled = eval(&instrs, &env, &mut stack);
        let reference = oracle_eval(&expr, want, &oracle_env)
            .unwrap_or_else(|_| panic!("case {case} want {want:?}: the reference evaluator rejected {expr:?}"));
        match (compiled, reference) {
            (Val::Real(a), Val::Real(b)) => assert!(
                (a - b).abs() <= 1e-12 * (1.0 + a.abs().max(b.abs())),
                "case {case}: {expr:?} -> {a} != {b}"
            ),
            (a, b) => assert_eq!(a, b, "case {case}: {expr:?}"),
        }
    }
}

fn push_program(registry: &mut Registry, instrs: Vec<Instr>) -> Id<ExprProgram> {
    registry.programs.push(ExprProgram::new(instrs));
    Id::new((registry.programs.len() - 1) as u32)
}

fn push_derived_metric(
    registry: &mut Registry,
    program: Id<ExprProgram>,
    args: Vec<Id<Metric>>,
) -> usize {
    let unit = registry.metrics[0].unit;
    registry.metrics.push(Metric {
        key: Key::new(&format!("metric.oracle.{}", registry.metrics.len())),
        name_key: L10nKey::new("metric.oracle"),
        unit,
        decimals: 0,
        source: MetricSource::Derived { program, args },
        display: false,
    });
    registry.metrics.len() - 1
}

fn rule4_details(registry: &Registry) -> Vec<String> {
    ccineud_main::registry::validate(registry)
        .into_iter()
        .filter(|item| item.rule.0 == 4)
        .map(|item| item.detail)
        .collect()
}

#[test]
fn it_reg_020_programs_are_type_checked_at_startup() {
    // A rule program may only read arguments that exist.
    let mut registry = Fixture::baseline().registry;
    let program = push_program(&mut registry, vec![Instr::Arg(99)]);
    registry.rules.alarms[0].program = program;
    let details = rule4_details(&registry);
    assert!(
        details.iter().any(|detail| detail.contains("missing argument")),
        "{details:?}"
    );

    // A rule program may not read a statistic that does not exist.
    let mut registry = Fixture::baseline().registry;
    let program = push_program(
        &mut registry,
        vec![Instr::Stat(9), Instr::Push(0.0), Instr::Cmp(CmpOp::Gt)],
    );
    registry.rules.alarms[0].program = program;
    let details = rule4_details(&registry);
    assert!(
        details.iter().any(|detail| detail.contains("missing statistic")),
        "{details:?}"
    );

    // A rule program returns bool.
    let mut registry = Fixture::baseline().registry;
    let program = push_program(&mut registry, vec![Instr::Push(1.0)]);
    registry.rules.alarms[0].program = program;
    let details = rule4_details(&registry);
    assert!(
        details.iter().any(|detail| detail.contains("wrong type")),
        "{details:?}"
    );

    // A rule program may not contain plan instructions.
    let mut registry = Fixture::baseline().registry;
    let program = push_program(
        &mut registry,
        vec![Instr::Param(0), Instr::Push(0.0), Instr::Cmp(CmpOp::Gt)],
    );
    registry.rules.alarms[0].program = program;
    let details = rule4_details(&registry);
    assert!(
        details.iter().any(|detail| detail.contains("plan instruction")),
        "{details:?}"
    );

    // A stack that underflows is rejected, as is a program leaving two values.
    let mut registry = Fixture::baseline().registry;
    let program = push_program(&mut registry, vec![Instr::And]);
    registry.rules.alarms[0].program = program;
    let details = rule4_details(&registry);
    assert!(
        details.iter().any(|detail| detail.contains("underflow")),
        "{details:?}"
    );

    let mut registry = Fixture::baseline().registry;
    let program = push_program(&mut registry, vec![Instr::Push(1.0), Instr::Push(2.0)]);
    registry.rules.alarms[0].program = program;
    let details = rule4_details(&registry);
    assert!(
        details.iter().any(|detail| detail.contains("more than one value")),
        "{details:?}"
    );

    // Derived metrics may only read `Arg`; statistics and thresholds belong to
    // rule programs. They also must return a real.
    let mut registry = Fixture::baseline().registry;
    let program = push_program(
        &mut registry,
        vec![Instr::Arg(0), Instr::Stat(0), Instr::Add],
    );
    let _ = push_derived_metric(&mut registry, program, vec![Id::new(0)]);
    let details = rule4_details(&registry);
    assert!(
        details
            .iter()
            .any(|detail| detail.contains("cannot read statistics")),
        "{details:?}"
    );

    let mut registry = Fixture::baseline().registry;
    let program = push_program(
        &mut registry,
        vec![Instr::Arg(0), Instr::Limit(LimitKind::FrequencyLow), Instr::Add],
    );
    let _ = push_derived_metric(&mut registry, program, vec![Id::new(0)]);
    let details = rule4_details(&registry);
    assert!(
        details
            .iter()
            .any(|detail| detail.contains("cannot read thresholds")),
        "{details:?}"
    );

    let mut registry = Fixture::baseline().registry;
    let program = push_program(
        &mut registry,
        vec![Instr::Param(0), Instr::Arg(0), Instr::Add],
    );
    let _ = push_derived_metric(&mut registry, program, vec![Id::new(0)]);
    let details = rule4_details(&registry);
    assert!(
        details.iter().any(|detail| detail.contains("plan instruction")),
        "{details:?}"
    );

    let mut registry = Fixture::baseline().registry;
    let program = push_program(&mut registry, vec![Instr::PushBool(true)]);
    let _ = push_derived_metric(&mut registry, program, vec![Id::new(0)]);
    let details = rule4_details(&registry);
    assert!(
        details.iter().any(|detail| detail.contains("wrong type")),
        "{details:?}"
    );

    // A derived metric may not read a missing argument.
    let mut registry = Fixture::baseline().registry;
    let program = push_program(&mut registry, vec![Instr::Arg(4)]);
    let _ = push_derived_metric(&mut registry, program, vec![Id::new(0)]);
    let details = rule4_details(&registry);
    assert!(
        details.iter().any(|detail| detail.contains("missing argument")),
        "{details:?}"
    );

    // Metric references must be acyclic.
    let mut registry = Fixture::baseline().registry;
    let program = push_program(&mut registry, vec![Instr::Arg(0)]);
    let first = push_derived_metric(&mut registry, program, Vec::new());
    let program = push_program(&mut registry, vec![Instr::Arg(0)]);
    let second = push_derived_metric(&mut registry, program, vec![Id::new(first as u32)]);
    if let MetricSource::Derived { args, .. } = &mut registry.metrics[first].source {
        *args = vec![Id::new(second as u32)];
    }
    let details = rule4_details(&registry);
    assert!(
        details.iter().any(|detail| detail.contains("cycle")),
        "{details:?}"
    );

    // Plan expressions catch missing references and type errors (rule 2).
    let mut registry = Fixture::minimal().registry;
    def_mut(&mut registry, "element.minimal").build.prims[0] = PrimDef::Resistor {
        r: Expr::Param(Id::new(99)),
        a: 0,
        b: 1,
    };
    assert_rule(&registry, 2);

    let mut registry = Fixture::minimal().registry;
    def_mut(&mut registry, "element.minimal").build.prims[0] = PrimDef::Resistor {
        r: Expr::Bool(true),
        a: 0,
        b: 1,
    };
    assert_rule(&registry, 2);
}

// ---------------------------------------------------------------------------
// IT-REG-022: content refresh and the plan cache
// ---------------------------------------------------------------------------

/// The compiled primitive programs of one placed element, from the session's
/// own plan cache.
fn cached_plan_values(harness: &mut Harness, doc: DocId, obj: ObjId) -> Vec<Vec<Instr>> {
    let session = harness.session_mut(doc);
    let handle = element_handle(&session.world.model, obj);
    let (def_id, dims) = {
        let element = session.world.model.element(handle).expect("element");
        (element.def, element.dims.clone())
    };
    let registry = &session.registry;
    let def = registry.element_def(def_id).expect("definition");
    let plan = session
        .world
        .sim
        .assembly
        .plans
        .get(def_id, def, dims.as_slice())
        .expect("plan")
        .clone();
    plan.prims.iter().map(|prim| prim.values.concat()).collect()
}

#[test]
fn it_reg_022_content_refresh_invalidates_plan_caches() {
    let first = Fixture::baseline().registry;
    let mut second = first.clone();
    def_mut(&mut second, "element.grounding").build.prims[0] = PrimDef::Resistor {
        r: Expr::lit(7.5),
        a: 0,
        b: 1,
    };
    second.content = second.compute_content_hash();
    assert_ne!(first.content, second.content);
    assert!(ccineud_main::registry::validate(&first).is_empty());
    assert!(ccineud_main::registry::validate(&second).is_empty());

    let source = AlternatingContent::new(vec![first.clone(), second.clone()]);
    let mut harness = Harness::with_content_source("alternating", &first, Box::new(source));
    harness.boot();
    assert_eq!(harness.registry().content, first.content);

    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    let grid = Scenario::new(&mut harness, doc).element(
        "element.grounding",
        TileRect::new(0, 0, 2, 2),
        (DiagramPos::new(0, 0), 0),
    );
    let old = cached_plan_values(&mut harness, doc, grid);
    assert_eq!(old[0], vec![Instr::Param(0)], "the old registry's plan");

    // Content can only be refreshed with an empty workspace, so the old
    // session (and its plan cache) is gone before the new registry arrives.
    harness.close_doc(doc, false).expect("close");
    assert!(harness.game().workspace().ids().is_empty());
    let req = harness.send_file_cmd(FileOp::ReloadContent);
    assert_eq!(harness.wait_file_result(req), Ok(()));
    assert_eq!(harness.registry().content, second.content);

    let doc = harness.new_file(&NewFileSpec::preset("preset.empty"));
    assert!(
        harness.session(doc).world.sim.assembly.plans.is_empty(),
        "a new session starts with an empty plan cache"
    );
    let grid = Scenario::new(&mut harness, doc).element(
        "element.grounding",
        TileRect::new(0, 0, 2, 2),
        (DiagramPos::new(0, 0), 0),
    );
    let new = cached_plan_values(&mut harness, doc, grid);
    assert_eq!(
        new[0],
        vec![Instr::Push(7.5)],
        "the same (ElementDefId, dims) is recompiled under the new registry"
    );
    assert_eq!(harness.session(doc).world.sim.assembly.plans.len(), 1);
}
