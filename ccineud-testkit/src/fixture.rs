//! Content fixtures.
//!
//! A fixture owns the registry data and, when a harness is built, hands it to
//! `Game` through a `ContentSource`; only the presentation metadata is kept in
//! the harness side. Fixtures never call the semantic registry validator: that
//! is the job of `Game` at boot, exactly as in production.

use ccineud_common::registry::prelude::*;
use ccineud_common::registry::{
    column, DataTable, Registry, RegistryView, SurfaceAppearance, TilePlace,
};
use ccineud_util::Id;

/// The presentation metadata of a fixture (the payload of `RegistryMeta`).
#[derive(Clone, Debug, PartialEq)]
pub struct RegistryMetaView {
    /// Registry schema version.
    pub schema: u16,
    /// Content hash.
    pub content: u64,
    /// Presentation subset.
    pub view: RegistryView,
}

/// One content fixture.
#[derive(Debug)]
pub struct Fixture {
    /// Human-readable fixture name (also used in failure messages).
    pub name: &'static str,
    /// The registry data.
    pub registry: Registry,
}

impl Fixture {
    /// The first-version content pack.
    pub fn baseline() -> Fixture {
        Fixture {
            name: "baseline",
            registry: ccineud_common::content::build(),
        }
    }

    /// A tiny hand-computable registry: one two-terminal element, one
    /// grounding grid, one two-anchor tower, one line definition, one map prop,
    /// one tile, one uniform map, one scene preset, one metric and one statistic
    /// rule.
    ///
    /// The electrical world is deliberately minimal but solvable: two copies of
    /// `element.minimal` tied together and grounded through
    /// `element.grounding.minimal` give the core a potential reference, so the
    /// usual edit/save/simulation assertions can run on a world whose golden
    /// values are easy to read.
    pub fn minimal() -> Fixture {
        Fixture {
            name: "minimal",
            registry: build_minimal(),
        }
    }

    /// `baseline` plus a small content extension: a surge arrester, a
    /// 64-anchor tower, a new tile/spec/preset, a new map prop, a new metric and
    /// a new statistic rule. The engine code is unchanged; only content grows.
    pub fn extended() -> Fixture {
        Fixture {
            name: "extended",
            registry: build_extended(),
        }
    }

    /// `baseline` plus a high-dimension electrical definition and a
    /// 64-anchor tower for plan-expansion and assembly scaling checks.
    pub fn stress() -> Fixture {
        Fixture {
            name: "stress",
            registry: build_stress(),
        }
    }

    /// `baseline` with different voltage/frequency/loading thresholds.
    ///
    /// The voltage table keeps one narrow band and adds bands over the ordinary
    /// nominal ranges, so a world built from the baseline content still finds a
    /// band for every valid nominal while the limits differ from `baseline`.
    pub fn alternate_thresholds() -> Fixture {
        let mut registry = ccineud_common::content::build();
        registry.rules.thresholds.voltage = vec![
            VoltageLimit {
                nominal: (100.0, 300.0),
                plus: 0.02,
                minus: 0.02,
            },
            VoltageLimit {
                nominal: (1000.0, 10000.0),
                plus: 0.02,
                minus: 0.02,
            },
            VoltageLimit {
                nominal: (10000.0, 1.0e9),
                plus: 0.02,
                minus: 0.02,
            },
        ];
        registry.rules.thresholds.frequency = (49.0, 51.0);
        registry.rules.thresholds.loading_warn = 0.5;
        registry.rules.thresholds.loading_error = 0.9;
        registry.content = registry.compute_content_hash();
        Fixture {
            name: "alternate_thresholds",
            registry,
        }
    }

    /// A registry that deliberately violates one startup rule.
    ///
    /// Rules 1..=6 and 8..=11 have a direct data representation and are
    /// violated one at a time. Rule 7 ("no cross-instance references") is a
    /// construction invariant of the typed indices used by `BuildSpec`: a
    /// definition can only name its own primitives and networks, so no registry
    /// can violate it. `invalid(7)` therefore returns the valid minimal
    /// registry; the caller should treat rule 7 as covered by construction.
    ///
    /// The fixture never validates; the violation is detected by the same
    /// startup path as production content.
    pub fn invalid(rule: u8) -> Fixture {
        let mut registry = build_minimal();
        match rule {
            1 => {
                // A port bound to a network slot that does not exist.
                let def = minimal_def_mut(&mut registry, "element.minimal");
                def.build.port_binds.push(PortBind { port: 0, net: 99 });
            }
            2 => {
                // A primitive expression that references a missing parameter.
                let def = minimal_def_mut(&mut registry, "element.minimal");
                def.build.prims[0] = PrimDef::Resistor {
                    r: Expr::Param(Id::new(99)),
                    a: 0,
                    b: 1,
                };
            }
            3 => {
                // A state slot whose default does not match its schema type.
                let def = minimal_def_mut(&mut registry, "element.minimal");
                def.states[0].default = StateValue::Real(1.0);
            }
            4 => {
                // A definition declaring a metric that does not exist.
                let def = minimal_def_mut(&mut registry, "element.minimal");
                def.metrics.push(Id::new(99));
            }
            5 => {
                // An empty footprint.
                let def = minimal_def_mut(&mut registry, "element.minimal");
                def.place.footprint = (0, 0);
            }
            6 => {
                // A symbol index outside the symbol table.
                let def = minimal_def_mut(&mut registry, "element.minimal");
                def.visuals.symbol = Id::new(99);
            }
            7 => {}
            8 => {
                // A scene preset pointing at a missing map specification.
                let preset = registry
                    .map_presets
                    .iter_mut()
                    .find(|preset| preset.key.as_str() == "preset.minimal")
                    .expect("minimal preset");
                preset.map = Id::new(99);
            }
            9 => {
                // An electrical element declaring a route anchor.
                let def = minimal_def_mut(&mut registry, "element.minimal");
                def.route_ports.push(RoutePortDef {
                    key: Key::new("route.invalid"),
                    name_key: L10nKey::new("route.invalid"),
                    circuit: 0,
                    phase: 0,
                    pos_x: Expr::lit(0.0),
                    pos_y: Expr::lit(0.0),
                    height: Expr::lit(1.0),
                });
            }
            10 => {
                // An earth net on a definition without the grounding tag.
                let def = minimal_def_mut(&mut registry, "element.minimal");
                def.build.nets.push(NetDef::Earth);
            }
            11 => {
                // A line definition without a conductor table.
                let def = minimal_def_mut(&mut registry, "line.minimal");
                def.conductor_table = None;
            }
            other => panic!("unknown startup rule {other}"),
        }
        Fixture {
            name: "invalid",
            registry,
        }
    }

    /// The content hash and schema of the fixture.
    pub fn meta(&self) -> RegistryMetaView {
        RegistryMetaView {
            schema: self.registry.schema,
            content: self.registry.content,
            view: self.registry.view(),
        }
    }

    /// The harness-side view: name and presentation metadata only.
    pub fn view(&self) -> FixtureView {
        FixtureView {
            name: self.name,
            meta: self.meta(),
        }
    }
}

/// The part of a fixture the harness keeps after handing the registry over.
#[derive(Clone, Debug, PartialEq)]
pub struct FixtureView {
    /// Fixture name.
    pub name: &'static str,
    /// The registry metadata sent through `RegistryMeta`.
    pub meta: RegistryMetaView,
}

// ---------------------------------------------------------------------------
// the minimal registry
// ---------------------------------------------------------------------------

fn build_minimal() -> Registry {
    let mut b = RegistryBuilder::new(&["grounding", "land", "tree", "tower", "wire"]);

    let unit = b.push_unit(UnitDef {
        key: Key::new("unit.kv"),
        decimals: 2,
    });

    // r0, x0, c0, kx, kc, ampacity, sag ratio, mutual threshold.
    let conductor = b.push_table(DataTable {
        key: Key::new("table.conductor.minimal"),
        columns: vec![column::REAL; 8],
        rows: vec![vec![0.1, 0.3, 1.0e-8, 0.0, 0.0, 600.0, 0.03, 1.0]],
    });

    let pin_voltage = b.push_metric(Metric {
        key: Key::new("metric.minimal.pin_voltage"),
        name_key: L10nKey::new("metric.minimal.pin_voltage"),
        unit,
        decimals: 2,
        source: MetricSource::PinVoltage {
            qty: VoltageQty::Rms,
        },
        display: true,
    });

    let sym_element = b.push_symbol(symbol(
        "element.minimal",
        &[Shape::Polyline {
            points: vec![pt(-20.0, 0.0), pt(20.0, 0.0)],
            width: 3.0,
            paint: Paint::Theme(ThemeSlot::Stroke),
            dash: None,
            cap: Cap::Butt,
            join: Join::Miter,
        }],
        &[PortMark { x: -20, y: 0 }, PortMark { x: 20, y: 0 }],
    ));
    let sym_grounding = b.push_symbol(symbol(
        "element.grounding.minimal",
        &[
            Shape::Polyline {
                points: vec![pt(0.0, -12.0), pt(0.0, 0.0)],
                width: 2.0,
                paint: Paint::Theme(ThemeSlot::Stroke),
                dash: None,
                cap: Cap::Butt,
                join: Join::Miter,
            },
            Shape::Polyline {
                points: vec![pt(-10.0, 0.0), pt(10.0, 0.0)],
                width: 3.0,
                paint: Paint::Theme(ThemeSlot::Stroke),
                dash: None,
                cap: Cap::Butt,
                join: Join::Miter,
            },
        ],
        &[PortMark { x: 0, y: -16 }],
    ));
    let sym_tower = b.push_symbol(symbol(
        "element.tower.minimal",
        &[Shape::Polyline {
            points: vec![pt(-8.0, 16.0), pt(0.0, -16.0), pt(8.0, 16.0)],
            width: 2.0,
            paint: Paint::Theme(ThemeSlot::Stroke),
            dash: None,
            cap: Cap::Butt,
            join: Join::Miter,
        }],
        &[],
    ));
    let sym_line = b.push_symbol(symbol(
        "line.minimal",
        &[Shape::Polyline {
            points: vec![pt(-20.0, 0.0), pt(20.0, 0.0)],
            width: 1.5,
            paint: Paint::Theme(ThemeSlot::Stroke),
            dash: None,
            cap: Cap::Butt,
            join: Join::Miter,
        }],
        &[],
    ));
    let sym_prop = b.push_symbol(symbol(
        "prop.minimal",
        &[Shape::Circle {
            center: pt(0.0, 0.0),
            r: 8.0,
            fill: Paint::Solid(Rgba::rgb(70, 110, 60)),
            stroke: None,
        }],
        &[],
    ));

    // A two-terminal element: one resistor between two internal networks.
    b.push_element_def(ElementDef {
        key: Key::new("element.minimal"),
        role: Role::Element,
        name_key: L10nKey::new("element.minimal"),
        tags: b.tags(&["wire"]),
        presets: vec![preset(
            "preset.minimal.element",
            Dims::new(vec![]),
            vec![ParamValue::Real(1.0)],
            vec![StateValue::Bool(true)],
        )],
        dims: Vec::new(),
        params: vec![param(
            "param.resistance",
            ParamType::Real,
            None,
            0.001,
            1.0e6,
        )],
        states: vec![state("state.closed", StateType::Bool, StateValue::Bool(true))],
        build: BuildSpec {
            prims: vec![PrimDef::Resistor {
                r: Expr::Param(Id::new(0)),
                a: 0,
                b: 1,
            }],
            nets: vec![
                NetDef::Internal { conns: Vec::new() },
                NetDef::Internal { conns: Vec::new() },
            ],
            port_binds: vec![PortBind { port: 0, net: 0 }, PortBind { port: 1, net: 1 }],
        },
        behaviors: Vec::new(),
        ports: vec![
            PortDef {
                name_key: L10nKey::new("port.minimal.0"),
            },
            PortDef {
                name_key: L10nKey::new("port.minimal.1"),
            },
        ],
        taps: Vec::new(),
        route_ports: Vec::new(),
        metrics: vec![pin_voltage],
        conductor_table: None,
        visuals: Visuals {
            symbol: sym_element,
            map: Some(box_map(4.0, 3.0)),
            ports: vec![PortMark { x: -20, y: 0 }, PortMark { x: 20, y: 0 }],
            map_ports: vec![
                MapPortMark {
                    x: Expr::lit(-2.0),
                    y: Expr::lit(0.0),
                    z: Expr::lit(3.0),
                },
                MapPortMark {
                    x: Expr::lit(2.0),
                    y: Expr::lit(0.0),
                    z: Expr::lit(3.0),
                },
            ],
            size: (40, 20),
            audio: None,
        },
        place: PlaceRules {
            footprint: (2, 1),
            predicate: Predicate::Free,
            rotate: true,
        },
        anim: Vec::new(),
    });

    // The ground reference: one resistor from the global grounding node to
    // earth.
    b.push_element_def(ElementDef {
        key: Key::new("element.grounding.minimal"),
        role: Role::Element,
        name_key: L10nKey::new("element.grounding.minimal"),
        tags: b.tags(&["grounding"]),
        presets: vec![preset(
            "preset.minimal.grounding",
            Dims::new(vec![]),
            vec![ParamValue::Real(0.5)],
            Vec::new(),
        )],
        dims: Vec::new(),
        params: vec![param(
            "param.rg_ohm",
            ParamType::Real,
            None,
            0.001,
            1.0e6,
        )],
        states: Vec::new(),
        build: BuildSpec {
            prims: vec![PrimDef::Resistor {
                r: Expr::Param(Id::new(0)),
                a: 0,
                b: 1,
            }],
            nets: vec![NetDef::WorldGround, NetDef::Earth],
            port_binds: vec![PortBind { port: 0, net: 0 }],
        },
        behaviors: Vec::new(),
        ports: vec![PortDef {
            name_key: L10nKey::new("port.grounding.minimal"),
        }],
        taps: vec![0],
        route_ports: Vec::new(),
        metrics: Vec::new(),
        conductor_table: None,
        visuals: Visuals {
            symbol: sym_grounding,
            map: Some(box_map(3.0, 0.6)),
            ports: vec![PortMark { x: 0, y: -16 }],
            map_ports: vec![MapPortMark {
                x: Expr::lit(0.0),
                y: Expr::lit(0.0),
                z: Expr::lit(1.0),
            }],
            size: (28, 28),
            audio: None,
        },
        place: PlaceRules {
            footprint: (1, 1),
            predicate: Predicate::Free,
            rotate: false,
        },
        anim: Vec::new(),
    });

    // A structure element with two overhead anchors.
    b.push_element_def(ElementDef {
        key: Key::new("element.tower.minimal"),
        role: Role::Element,
        name_key: L10nKey::new("element.tower.minimal"),
        tags: b.tags(&["tower"]),
        presets: vec![preset(
            "preset.minimal.tower",
            Dims::new(vec![]),
            vec![ParamValue::Real(30.0), ParamValue::Real(5.0)],
            Vec::new(),
        )],
        dims: Vec::new(),
        params: vec![
            param("param.height", ParamType::Real, None, 5.0, 200.0),
            param("param.arm", ParamType::Real, None, 0.0, 50.0),
        ],
        states: Vec::new(),
        build: BuildSpec::default(),
        behaviors: Vec::new(),
        ports: Vec::new(),
        taps: Vec::new(),
        route_ports: vec![
            RoutePortDef {
                key: Key::new("route.left"),
                name_key: L10nKey::new("route.left"),
                circuit: 0,
                phase: 0,
                pos_x: Expr::Param(Id::new(1)).neg(),
                pos_y: Expr::lit(0.0),
                height: Expr::Param(Id::new(0)),
            },
            RoutePortDef {
                key: Key::new("route.right"),
                name_key: L10nKey::new("route.right"),
                circuit: 0,
                phase: 1,
                pos_x: Expr::Param(Id::new(1)),
                pos_y: Expr::lit(0.0),
                height: Expr::Param(Id::new(0)),
            },
        ],
        metrics: Vec::new(),
        conductor_table: None,
        visuals: Visuals {
            symbol: sym_tower,
            map: Some(box_map(2.0, 30.0)),
            ports: Vec::new(),
            map_ports: Vec::new(),
            size: (20, 36),
            audio: None,
        },
        place: PlaceRules {
            footprint: (1, 1),
            predicate: Predicate::Free,
            rotate: true,
        },
        anim: Vec::new(),
    });

    b.push_element_def(ElementDef {
        key: Key::new("line.minimal"),
        role: Role::Line,
        name_key: L10nKey::new("line.minimal"),
        tags: b.tags(&[]),
        presets: vec![preset(
            "preset.minimal.line",
            Dims::new(vec![]),
            Vec::new(),
            Vec::new(),
        )],
        dims: Vec::new(),
        params: Vec::new(),
        states: Vec::new(),
        build: BuildSpec::default(),
        behaviors: Vec::new(),
        ports: Vec::new(),
        taps: Vec::new(),
        route_ports: Vec::new(),
        metrics: Vec::new(),
        conductor_table: Some(conductor),
        visuals: Visuals {
            symbol: sym_line,
            map: None,
            ports: Vec::new(),
            map_ports: Vec::new(),
            size: (40, 4),
            audio: None,
        },
        place: PlaceRules {
            footprint: (1, 1),
            predicate: Predicate::Free,
            rotate: false,
        },
        anim: Vec::new(),
    });

    b.push_element_def(ElementDef {
        key: Key::new("prop.minimal"),
        role: Role::Prop,
        name_key: L10nKey::new("prop.minimal"),
        tags: b.tags(&["tree"]),
        presets: vec![preset(
            "preset.minimal.prop",
            Dims::new(vec![]),
            vec![ParamValue::Real(6.0)],
            Vec::new(),
        )],
        dims: Vec::new(),
        params: vec![param("param.height", ParamType::Real, None, 1.0, 40.0)],
        states: Vec::new(),
        build: BuildSpec::default(),
        behaviors: Vec::new(),
        ports: Vec::new(),
        taps: Vec::new(),
        route_ports: Vec::new(),
        metrics: Vec::new(),
        conductor_table: None,
        visuals: Visuals {
            symbol: sym_prop,
            map: Some(box_map(2.0, 5.0)),
            ports: Vec::new(),
            map_ports: Vec::new(),
            size: (16, 16),
            audio: None,
        },
        place: PlaceRules {
            footprint: (1, 1),
            predicate: Predicate::Free,
            rotate: false,
        },
        anim: Vec::new(),
    });

    let grass = b.push_tile(Tile {
        key: Key::new("tile.grass"),
        appearance: solid(66, 122, 64),
        tags: b.tags(&["land"]),
        place: TilePlace::default(),
    });
    let map = b.push_map_spec(MapSpec {
        key: Key::new("map.minimal"),
        generator: TileGenerator::Uniform(grass),
        layers: Vec::new(),
        elevation: None,
        tiles: Vec::new(),
        fallback: Some(grass),
    });
    b.push_map_preset(MapPreset {
        key: Key::new("preset.minimal"),
        name_key: L10nKey::new("preset.minimal"),
        map,
        startup: StartupScene::default(),
    });

    b.set_port_metrics(vec![pin_voltage]);
    b.set_rules(RuleSet {
        stats: vec![StatRule {
            key: Key::new("stat.minimal"),
            filter: TagFilter::default(),
            metric: pin_voltage,
            op: AggOp::Avg,
        }],
        ..RuleSet::default()
    });

    b.build()
}

// ---------------------------------------------------------------------------
// extended and stress fixtures
// ---------------------------------------------------------------------------

fn append_symbol(registry: &mut Registry, symbol: SymbolDef) -> Id<SymbolDef> {
    let id = Id::new(registry.symbols.len() as u32);
    registry.symbols.push(symbol);
    id
}

fn append_metric(registry: &mut Registry, metric: Metric) -> Id<Metric> {
    let id = Id::new(registry.metrics.len() as u32);
    registry.metrics.push(metric);
    id
}

fn append_def(registry: &mut Registry, def: ElementDef) -> Id<ElementDef> {
    let id = Id::new(registry.element_defs.len() as u32);
    registry.by_key.insert(def.key.clone(), id);
    registry.element_defs.push(def);
    id
}

fn build_extended() -> Registry {
    let mut registry = ccineud_common::content::build();

    let sym_arrester = append_symbol(
        &mut registry,
        symbol(
            "element.arrester.ext",
            &[Shape::Polyline {
                points: vec![pt(-16.0, 0.0), pt(16.0, 0.0)],
                width: 3.0,
                paint: Paint::Theme(ThemeSlot::Warning),
                dash: None,
                cap: Cap::Butt,
                join: Join::Miter,
            }],
            &[PortMark { x: -16, y: 0 }, PortMark { x: 16, y: 0 }],
        ),
    );
    let sym_tower = append_symbol(
        &mut registry,
        symbol(
            "element.tower.ext64",
            &[Shape::Polyline {
                points: vec![pt(-12.0, 20.0), pt(0.0, -20.0), pt(12.0, 20.0)],
                width: 2.0,
                paint: Paint::Theme(ThemeSlot::Stroke),
                dash: None,
                cap: Cap::Butt,
                join: Join::Miter,
            }],
            &[],
        ),
    );
    let sym_rock = append_symbol(
        &mut registry,
        symbol(
            "prop.rock.ext",
            &[Shape::Circle {
                center: pt(0.0, 0.0),
                r: 9.0,
                fill: Paint::Solid(Rgba::rgb(120, 120, 110)),
                stroke: None,
            }],
            &[],
        ),
    );

    let arrester_metric = append_metric(
        &mut registry,
        Metric {
            key: Key::new("metric.extended.arrester_r"),
            name_key: L10nKey::new("metric.extended.arrester_r"),
            unit: Id::new(0),
            decimals: 2,
            source: MetricSource::Param {
                param: Id::new(0),
            },
            display: false,
        },
    );

    append_def(
        &mut registry,
        ElementDef {
            key: Key::new("element.arrester.ext"),
            role: Role::Element,
            name_key: L10nKey::new("element.arrester.ext"),
            tags: TagSet::new(),
            presets: vec![preset(
                "preset.arrester.ext",
                Dims::new(vec![]),
                vec![ParamValue::Real(1.0)],
                Vec::new(),
            )],
            dims: Vec::new(),
            params: vec![param(
                "param.resistance",
                ParamType::Real,
                None,
                0.001,
                1.0e6,
            )],
            states: Vec::new(),
            build: BuildSpec {
                prims: vec![PrimDef::Resistor {
                    r: Expr::Param(Id::new(0)),
                    a: 0,
                    b: 1,
                }],
                nets: vec![
                    NetDef::Internal { conns: Vec::new() },
                    NetDef::Internal { conns: Vec::new() },
                ],
                port_binds: vec![PortBind { port: 0, net: 0 }, PortBind { port: 1, net: 1 }],
            },
            behaviors: Vec::new(),
            ports: vec![
                PortDef {
                    name_key: L10nKey::new("port.arrester.ext.0"),
                },
                PortDef {
                    name_key: L10nKey::new("port.arrester.ext.1"),
                },
            ],
            taps: Vec::new(),
            route_ports: Vec::new(),
            metrics: vec![arrester_metric],
            conductor_table: None,
            visuals: Visuals {
                symbol: sym_arrester,
                map: Some(box_map(2.0, 3.0)),
                ports: vec![PortMark { x: -16, y: 0 }, PortMark { x: 16, y: 0 }],
                map_ports: vec![
                    MapPortMark {
                        x: Expr::lit(-1.0),
                        y: Expr::lit(0.0),
                        z: Expr::lit(3.0),
                    },
                    MapPortMark {
                        x: Expr::lit(1.0),
                        y: Expr::lit(0.0),
                        z: Expr::lit(3.0),
                    },
                ],
                size: (32, 16),
                audio: None,
            },
            place: PlaceRules {
                footprint: (1, 1),
                predicate: Predicate::Free,
                rotate: false,
            },
            anim: Vec::new(),
        },
    );

    let route_ports = (0..64)
        .map(|index| RoutePortDef {
            key: Key::new(&format!("route.ext.{index}")),
            name_key: L10nKey::new(&format!("route.ext.{index}")),
            circuit: (index / 8) as u16,
            phase: (index % 8) as u8,
            pos_x: Expr::lit(f64::from(index % 8) * 2.0 - 8.0),
            pos_y: Expr::lit(0.0),
            height: Expr::lit(24.0),
        })
        .collect();
    append_def(
        &mut registry,
        ElementDef {
            key: Key::new("element.tower.ext64"),
            role: Role::Element,
            name_key: L10nKey::new("element.tower.ext64"),
            tags: TagSet::new(),
            presets: vec![preset(
                "preset.tower.ext64",
                Dims::new(vec![]),
                Vec::new(),
                Vec::new(),
            )],
            dims: Vec::new(),
            params: Vec::new(),
            states: Vec::new(),
            build: BuildSpec::default(),
            behaviors: Vec::new(),
            ports: Vec::new(),
            taps: Vec::new(),
            route_ports,
            metrics: Vec::new(),
            conductor_table: None,
            visuals: Visuals {
                symbol: sym_tower,
                map: Some(box_map(2.0, 24.0)),
                ports: Vec::new(),
                map_ports: Vec::new(),
                size: (28, 44),
                audio: None,
            },
            place: PlaceRules {
                footprint: (1, 1),
                predicate: Predicate::Free,
                rotate: true,
            },
            anim: Vec::new(),
        },
    );

    append_def(
        &mut registry,
        ElementDef {
            key: Key::new("prop.rock.ext"),
            role: Role::Prop,
            name_key: L10nKey::new("prop.rock.ext"),
            tags: TagSet::new(),
            presets: vec![preset(
                "preset.rock.ext",
                Dims::new(vec![]),
                vec![ParamValue::Real(1.0)],
                Vec::new(),
            )],
            dims: Vec::new(),
            params: vec![param("param.size", ParamType::Real, None, 0.1, 10.0)],
            states: Vec::new(),
            build: BuildSpec::default(),
            behaviors: Vec::new(),
            ports: Vec::new(),
            taps: Vec::new(),
            route_ports: Vec::new(),
            metrics: Vec::new(),
            conductor_table: None,
            visuals: Visuals {
                symbol: sym_rock,
                map: Some(box_map(1.5, 2.0)),
                ports: Vec::new(),
                map_ports: Vec::new(),
                size: (18, 18),
                audio: None,
            },
            place: PlaceRules {
                footprint: (1, 1),
                predicate: Predicate::Free,
                rotate: false,
            },
            anim: Vec::new(),
        },
    );

    let water = Id::new(registry.tiles.len() as u32);
    registry.tiles.push(Tile {
        key: Key::new("tile.water.ext"),
        appearance: solid(30, 80, 160),
        tags: TagSet::new(),
        place: TilePlace::default(),
    });
    let map = Id::new(registry.map_specs.len() as u32);
    registry.map_specs.push(MapSpec {
        key: Key::new("map.extended"),
        generator: TileGenerator::Seed(0x5eed_1234),
        layers: vec![LayerDef::ValueNoise {
            salt: 7,
            scale: 32.0,
            octaves: 3,
            gain: 0.5,
            lacunarity: 2.0,
        }],
        elevation: Some(Id::new(0)),
        tiles: Vec::new(),
        fallback: Some(water),
    });
    registry.map_presets.push(MapPreset {
        key: Key::new("preset.extended"),
        name_key: L10nKey::new("preset.extended"),
        map,
        startup: StartupScene::default(),
    });
    registry.rules.stats.push(StatRule {
        key: Key::new("stat.extended"),
        filter: TagFilter::default(),
        metric: arrester_metric,
        op: AggOp::Avg,
    });
    registry.content = registry.compute_content_hash();
    registry
}

fn build_stress() -> Registry {
    let mut registry = ccineud_common::content::build();

    let ports = 128usize;
    let nets = 16usize;
    let mut marks = Vec::with_capacity(ports);
    let mut map_marks = Vec::with_capacity(ports);
    for index in 0..ports {
        marks.push(PortMark {
            x: (index as i16 % 16) * 12 - 90,
            y: (index as i16 / 16) * 10 - 40,
        });
        map_marks.push(MapPortMark {
            x: Expr::lit((index % 16) as f64 - 8.0),
            y: Expr::lit((index / 16) as f64 - 4.0),
            z: Expr::lit(5.0),
        });
    }
    let sym = append_symbol(
        &mut registry,
        symbol(
            "element.stress",
            &[Shape::Polyline {
                points: vec![
                    pt(-96.0, -48.0),
                    pt(96.0, -48.0),
                    pt(96.0, 48.0),
                    pt(-96.0, 48.0),
                    pt(-96.0, -48.0),
                ],
                width: 1.0,
                paint: Paint::Solid(Rgba::rgb(80, 80, 80)),
                dash: None,
                cap: Cap::Butt,
                join: Join::Miter,
            }],
            &marks,
        ),
    );
    append_def(
        &mut registry,
        ElementDef {
            key: Key::new("element.stress"),
            role: Role::Element,
            name_key: L10nKey::new("element.stress"),
            tags: TagSet::new(),
            presets: vec![preset(
                "preset.stress.element",
                Dims::new(vec![64]),
                Vec::new(),
                Vec::new(),
            )],
            dims: vec![DimDef {
                key: Key::new("dim.phases"),
                default: 64,
            }],
            params: Vec::new(),
            states: Vec::new(),
            build: BuildSpec {
                prims: Vec::new(),
                nets: (0..nets)
                    .map(|_| NetDef::Internal { conns: Vec::new() })
                    .collect(),
                port_binds: (0..ports)
                    .map(|index| PortBind {
                        port: index as u16,
                        net: (index % nets) as u16,
                    })
                    .collect(),
            },
            behaviors: Vec::new(),
            ports: (0..ports)
                .map(|index| PortDef {
                    name_key: L10nKey::new(&format!("port.stress.{index}")),
                })
                .collect(),
            taps: Vec::new(),
            route_ports: Vec::new(),
            metrics: Vec::new(),
            conductor_table: None,
            visuals: Visuals {
                symbol: sym,
                map: Some(box_map(20.0, 2.0)),
                ports: marks,
                map_ports: map_marks,
                size: (200, 100),
                audio: None,
            },
            place: PlaceRules {
                footprint: (32, 4),
                predicate: Predicate::Free,
                rotate: false,
            },
            anim: Vec::new(),
        },
    );

    let sym_tower = append_symbol(
        &mut registry,
        symbol(
            "element.tower.stress",
            &[Shape::Polyline {
                points: vec![pt(-12.0, 20.0), pt(0.0, -20.0), pt(12.0, 20.0)],
                width: 2.0,
                paint: Paint::Theme(ThemeSlot::Stroke),
                dash: None,
                cap: Cap::Butt,
                join: Join::Miter,
            }],
            &[],
        ),
    );
    let route_ports = (0..64)
        .map(|index| RoutePortDef {
            key: Key::new(&format!("route.stress.{index}")),
            name_key: L10nKey::new(&format!("route.stress.{index}")),
            circuit: (index / 8) as u16,
            phase: (index % 8) as u8,
            pos_x: Expr::lit(f64::from(index % 8) * 2.0 - 8.0),
            pos_y: Expr::lit(0.0),
            height: Expr::lit(24.0),
        })
        .collect();
    append_def(
        &mut registry,
        ElementDef {
            key: Key::new("element.tower.stress"),
            role: Role::Element,
            name_key: L10nKey::new("element.tower.stress"),
            tags: TagSet::new(),
            presets: vec![preset(
                "preset.stress.tower",
                Dims::new(vec![]),
                Vec::new(),
                Vec::new(),
            )],
            dims: Vec::new(),
            params: Vec::new(),
            states: Vec::new(),
            build: BuildSpec::default(),
            behaviors: Vec::new(),
            ports: Vec::new(),
            taps: Vec::new(),
            route_ports,
            metrics: Vec::new(),
            conductor_table: None,
            visuals: Visuals {
                symbol: sym_tower,
                map: Some(box_map(2.0, 24.0)),
                ports: Vec::new(),
                map_ports: Vec::new(),
                size: (28, 44),
                audio: None,
            },
            place: PlaceRules {
                footprint: (1, 1),
                predicate: Predicate::Free,
                rotate: true,
            },
            anim: Vec::new(),
        },
    );
    registry.map_presets.push(MapPreset {
        key: Key::new("preset.stress"),
        name_key: L10nKey::new("preset.stress"),
        map: Id::new(0),
        startup: StartupScene::default(),
    });
    registry.content = registry.compute_content_hash();
    registry
}

fn minimal_def_mut<'a>(registry: &'a mut Registry, key: &str) -> &'a mut ElementDef {
    registry
        .element_defs
        .iter_mut()
        .find(|def| def.key.as_str() == key)
        .unwrap_or_else(|| panic!("minimal definition {key}"))
}

fn pt(x: f32, y: f32) -> Pt {
    Pt { x, y }
}

fn solid(r: u8, g: u8, b: u8) -> SurfaceAppearance {
    SurfaceAppearance {
        base: Paint::Solid(Rgba::rgb(r, g, b)),
        hatch: None,
        scale: 1.0,
    }
}

fn symbol(owner: &str, shapes: &[Shape], ports: &[PortMark]) -> SymbolDef {
    SymbolDef {
        owner: Key::new(owner),
        anchor: (0, 0),
        shapes: shapes.to_vec(),
        variants: Vec::new(),
        ports: ports.to_vec(),
    }
}

fn box_map(size: f32, height: f32) -> MapShape {
    let half = size / 2.0;
    MapShape {
        footprint: vec![
            pt(-half, -half),
            pt(half, -half),
            pt(half, half),
            pt(-half, half),
        ],
        height,
        wall: Paint::Theme(ThemeSlot::Stroke),
        roof: Paint::Theme(ThemeSlot::Stroke),
        extras: Vec::new(),
    }
}

fn param(name: &str, ty: ParamType, unit: Option<Id<UnitDef>>, min: f64, max: f64) -> ParamDef {
    ParamDef {
        key: L10nKey::new(name),
        ty,
        unit,
        min: Some(min),
        max: Some(max),
        step: None,
        undoable: true,
    }
}

fn state(name: &str, ty: StateType, default: StateValue) -> StateSlotDef {
    StateSlotDef {
        key: L10nKey::new(name),
        ty,
        default,
    }
}

fn preset(
    key: &str,
    dims: Dims,
    params: Vec<ParamValue>,
    states: Vec<StateValue>,
) -> Preset {
    Preset {
        key: Key::new(key),
        name_key: L10nKey::new(key),
        dims,
        params: ParamSet::from_values(params),
        states: StateSet::from_values(states),
    }
}
