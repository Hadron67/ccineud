//! The first-version content pack.
//!
//! Content is data: element definitions, tiles, symbols, metrics, rules, data
//! tables, map specifications and scene presets. `ccineud-main` validates and
//! interprets it; adding an element, tile, symbol or scene never touches engine
//! code. The builder here only assembles the registry, exactly like an external
//! content package would.

use ccineud_util::Id;

use crate::registry::prelude::*;
use crate::registry::{
    column, DataTable, ElementDefNetRef, ElementDefPartRef, MapPresetView, ScenePlacement,
    SurfaceAppearance, TilePlace, VisualsView,
};
use crate::registry::{Metric, MetricSource, Registry, RuleSet, VoltageLimit};

/// Builds the first-version registry.
pub fn build() -> Registry {
    let mut b = RegistryBuilder::new(&[
        "building", "bus", "dwelling", "generator", "grounding", "load", "road", "switch",
        "tower", "transformer", "tree", "urban", "water",
    ]);

    // ---- units ----
    let u_kv = b.push_unit(unit("unit.kv", 2));
    let u_a = b.push_unit(unit("unit.a", 1));
    let u_mw = b.push_unit(unit("unit.mw", 3));
    let u_mvar = b.push_unit(unit("unit.mvar", 3));
    let u_pct = b.push_unit(unit("unit.pct", 1));
    let u_hz = b.push_unit(unit("unit.hz", 3));
    let _u_km = b.push_unit(unit("unit.km", 3));
    let u_count = b.push_unit(unit("unit.count", 0));

    // ---- data tables ----
    // Conductor rows: r0 (ohm/km), x0 (ohm/km), c0 (F/km), kx, kc, ampacity (A),
    // sag ratio, mutual threshold (km).
    let conductor = b.push_table(DataTable {
        key: Key::new("table.conductor"),
        columns: vec![column::REAL; 8],
        rows: vec![
            vec![0.131, 0.401, 9.0e-9, 0.0, 0.0, 600.0, 0.03, 1.0],
            vec![0.075, 0.35, 1.2e-8, 0.0, 0.0, 900.0, 0.025, 1.0],
            vec![0.21, 0.12, 2.4e-7, 0.0, 0.0, 400.0, 0.0, 0.3],
        ],
    });

    // ---- metrics ----
    let m_pin_v = b.push_metric(Metric {
        key: Key::new("metric.pin.voltage"),
        name_key: L10nKey::new("metric.pin.voltage"),
        unit: u_kv,
        decimals: 2,
        source: MetricSource::PinVoltage {
            qty: VoltageQty::Rms,
        },
        display: true,
    });
    let m_pin_dev = b.push_metric(Metric {
        key: Key::new("metric.pin.deviation"),
        name_key: L10nKey::new("metric.pin.deviation"),
        unit: u_pct,
        decimals: 1,
        source: MetricSource::PinVoltage {
            qty: VoltageQty::Deviation,
        },
        display: true,
    });
    let m_pin_i = b.push_metric(Metric {
        key: Key::new("metric.pin.current"),
        name_key: L10nKey::new("metric.pin.current"),
        unit: u_a,
        decimals: 1,
        source: MetricSource::PinCurrent,
        display: true,
    });
    let m_pin_connected = b.push_metric(Metric {
        key: Key::new("metric.pin.connected"),
        name_key: L10nKey::new("metric.pin.connected"),
        unit: u_count,
        decimals: 0,
        source: MetricSource::PinConnected,
        display: true,
    });
    let _m_alarm = b.push_metric(Metric {
        key: Key::new("metric.alarm.level"),
        name_key: L10nKey::new("metric.alarm.level"),
        unit: u_count,
        decimals: 0,
        source: MetricSource::AlarmLevel,
        display: true,
    });
    let _m_line_v = b.push_metric(Metric {
        key: Key::new("metric.line.voltage"),
        name_key: L10nKey::new("metric.line.voltage"),
        unit: u_kv,
        decimals: 2,
        source: MetricSource::LineVoltage {
            end: End::From,
            qty: VoltageQty::Rms,
        },
        display: true,
    });
    let _m_line_i = b.push_metric(Metric {
        key: Key::new("metric.line.current"),
        name_key: L10nKey::new("metric.line.current"),
        unit: u_a,
        decimals: 1,
        source: MetricSource::LineCurrent { end: End::From },
        display: true,
    });
    let m_closed = b.push_metric(Metric {
        key: Key::new("metric.switch.closed"),
        name_key: L10nKey::new("metric.switch.closed"),
        unit: u_count,
        decimals: 0,
        source: MetricSource::State { slot: Id::new(0) },
        display: false,
    });
    let m_nodes = b.push_metric(Metric {
        key: Key::new("metric.bus.nodes"),
        name_key: L10nKey::new("metric.bus.nodes"),
        unit: u_count,
        decimals: 0,
        source: MetricSource::ObjectCount {
            role: Role::Element,
            filter: TagFilter {
                all: b.tags(&["bus"]),
                ..TagFilter::default()
            },
        },
        display: false,
    });
    let m_freq = b.push_metric(Metric {
        key: Key::new("metric.system.frequency"),
        name_key: L10nKey::new("metric.system.frequency"),
        unit: u_hz,
        decimals: 3,
        source: MetricSource::System {
            qty: SystemQty::Frequency,
        },
        display: true,
    });
    let m_total_load = b.push_metric(Metric {
        key: Key::new("metric.system.total_load"),
        name_key: L10nKey::new("metric.system.total_load"),
        unit: u_mw,
        decimals: 3,
        source: MetricSource::System {
            qty: SystemQty::TotalLoad,
        },
        display: true,
    });
    let m_total_gen = b.push_metric(Metric {
        key: Key::new("metric.system.total_generation"),
        name_key: L10nKey::new("metric.system.total_generation"),
        unit: u_mw,
        decimals: 3,
        source: MetricSource::System {
            qty: SystemQty::TotalGeneration,
        },
        display: true,
    });
    let _ = (u_mvar, m_nodes);
    b.set_port_metrics(vec![m_pin_v, m_pin_dev, m_pin_i, m_pin_connected]);
    b.set_system_metrics(vec![m_freq, m_total_load, m_total_gen]);

    // ---- tiles ----
    let grass = b.push_tile(Tile {
        key: Key::new("tile.grass"),
        appearance: solid(66, 122, 64),
        tags: b.tags(&["land"]),
        place: TilePlace::default(),
    });
    let concrete = b.push_tile(Tile {
        key: Key::new("tile.concrete"),
        appearance: solid(150, 150, 150),
        tags: b.tags(&["land", "urban"]),
        place: TilePlace::default(),
    });
    let street = b.push_tile(Tile {
        key: Key::new("tile.street"),
        appearance: solid(80, 80, 84),
        tags: b.tags(&["land", "urban", "road"]),
        place: TilePlace {
            allow: None,
            deny: b.tags(&["tower"]),
        },
    });
    let river = b.push_tile(Tile {
        key: Key::new("tile.river"),
        appearance: solid(38, 92, 160),
        tags: b.tags(&["water"]),
        place: TilePlace {
            allow: None,
            deny: b.tags(&["building", "tower", "switch", "transformer"]),
        },
    });
    let _ = (grass, river);

    // ---- symbols ----
    let sym_bus = b.push_symbol(symbol(
        "element.bus",
        &[
            Shape::Polyline {
                points: vec![pt(-40.0, 0.0), pt(40.0, 0.0)],
                width: 4.0,
                paint: Paint::Theme(ThemeSlot::Bus),
                dash: None,
                cap: Cap::Butt,
                join: Join::Miter,
            },
        ],
        &[PortMark { x: -40, y: 0 }, PortMark { x: 0, y: 0 }, PortMark { x: 40, y: 0 }],
    ));
    let sym_breaker = b.push_symbol(symbol(
        "element.breaker",
        &[
            Shape::Circle {
                center: pt(-18.0, 0.0),
                r: 8.0,
                fill: Paint::Theme(ThemeSlot::Background),
                stroke: Some((2.0, Paint::ByState(0))),
            },
            Shape::Circle {
                center: pt(18.0, 0.0),
                r: 8.0,
                fill: Paint::Theme(ThemeSlot::Background),
                stroke: Some((2.0, Paint::ByState(0))),
            },
        ],
        &[PortMark { x: -30, y: 0 }, PortMark { x: 30, y: 0 }],
    ));
    let sym_disconnector = b.push_symbol(symbol(
        "element.disconnector",
        &[Shape::Polyline {
            points: vec![pt(-26.0, 0.0), pt(26.0, 0.0)],
            width: 3.0,
            paint: Paint::Theme(ThemeSlot::Stroke),
            dash: None,
            cap: Cap::Butt,
            join: Join::Miter,
        }],
        &[PortMark { x: -28, y: 0 }, PortMark { x: 28, y: 0 }],
    ));
    let sym_grounding = b.push_symbol(symbol(
        "element.grounding",
        &[
            Shape::Polyline {
                points: vec![pt(0.0, -20.0), pt(0.0, 0.0)],
                width: 2.0,
                paint: Paint::Theme(ThemeSlot::Stroke),
                dash: None,
                cap: Cap::Butt,
                join: Join::Miter,
            },
            Shape::Polyline {
                points: vec![pt(-14.0, 0.0), pt(14.0, 0.0)],
                width: 3.0,
                paint: Paint::Theme(ThemeSlot::Stroke),
                dash: None,
                cap: Cap::Butt,
                join: Join::Miter,
            },
        ],
        &[PortMark { x: 0, y: -24 }],
    ));
    let sym_ground_switch = b.push_symbol(symbol(
        "element.ground_switch",
        &[Shape::Polyline {
            points: vec![pt(0.0, -24.0), pt(0.0, 0.0), pt(-12.0, 8.0)],
            width: 3.0,
            paint: Paint::Theme(ThemeSlot::Stroke),
            dash: None,
            cap: Cap::Butt,
            join: Join::Miter,
        }],
        &[PortMark { x: 0, y: -28 }],
    ));
    let sym_transformer = b.push_symbol(symbol(
        "element.transformer2w",
        &[
            Shape::Circle {
                center: pt(0.0, -10.0),
                r: 12.0,
                fill: Paint::Theme(ThemeSlot::Background),
                stroke: Some((2.0, Paint::Theme(ThemeSlot::Stroke))),
            },
            Shape::Circle {
                center: pt(0.0, 10.0),
                r: 12.0,
                fill: Paint::Theme(ThemeSlot::Background),
                stroke: Some((2.0, Paint::Theme(ThemeSlot::Stroke))),
            },
        ],
        &[PortMark { x: -24, y: -10 }, PortMark { x: -24, y: 10 }],
    ));
    let sym_load = b.push_symbol(symbol(
        "element.load.residential",
        &[Shape::Polygon {
            points: vec![pt(-16.0, -12.0), pt(16.0, -12.0), pt(0.0, 14.0)],
            fill: Paint::Theme(ThemeSlot::Live),
            stroke: None,
        }],
        &[PortMark { x: -20, y: -12 }, PortMark { x: 20, y: -12 }],
    ));
    let sym_generator = b.push_symbol(symbol(
        "element.generator",
        &[Shape::Circle {
            center: pt(0.0, 0.0),
            r: 16.0,
            fill: Paint::Theme(ThemeSlot::Background),
            stroke: Some((2.0, Paint::Theme(ThemeSlot::Live))),
        }],
        &[PortMark { x: -20, y: 0 }, PortMark { x: 20, y: 0 }],
    ));
    let sym_tower = b.push_symbol(symbol(
        "element.tower",
        &[Shape::Polyline {
            points: vec![pt(-10.0, 20.0), pt(0.0, -20.0), pt(10.0, 20.0)],
            width: 2.0,
            paint: Paint::Theme(ThemeSlot::Stroke),
            dash: None,
            cap: Cap::Butt,
            join: Join::Miter,
        }],
        &[],
    ));
    let sym_line = b.push_symbol(symbol(
        "element.line.overhead",
        &[Shape::Polyline {
            points: vec![pt(-16.0, 0.0), pt(16.0, 0.0)],
            width: 1.5,
            paint: Paint::Theme(ThemeSlot::Stroke),
            dash: None,
            cap: Cap::Butt,
            join: Join::Miter,
        }],
        &[],
    ));
    let sym_tree = b.push_symbol(symbol(
        "prop.tree",
        &[Shape::Circle {
            center: pt(0.0, 0.0),
            r: 14.0,
            fill: Paint::Solid(Rgba::rgb(40, 110, 50)),
            stroke: None,
        }],
        &[],
    ));

    // ---- element definitions ----
    let d_bus = b.push_element_def(bus_def(m_el(m_pin_v, m_pin_dev, m_pin_i), sym_bus, &b));
    let d_breaker = b.push_element_def(breaker_def(
        "element.breaker",
        m_el(m_pin_v, m_pin_i, m_closed),
        sym_breaker,
        &b,
    ));
    let _d_disconnector = b.push_element_def(breaker_def(
        "element.disconnector",
        m_el(m_pin_v, m_pin_i, m_closed),
        sym_disconnector,
        &b,
    ));
    let _d_ground_switch = b.push_element_def(ground_switch_def(&b, d_bus, sym_ground_switch));
    let d_grounding = b.push_element_def(grounding_def(&b, sym_grounding));
    let d_transformer = b.push_element_def(transformer_def(&b, sym_transformer));
    let d_load = b.push_element_def(load_def(&b, sym_load));
    let d_generator = b.push_element_def(generator_def(&b, sym_generator));
    let _d_tower = b.push_element_def(tower_def(&b, sym_tower));
    let d_line = b.push_element_def(line_def(&b, sym_line, conductor));
    let d_tree = b.push_element_def(prop_def(&b, sym_tree));

    // ---- map specifications ----
    let uniform = b.push_map_spec(MapSpec {
        key: Key::new("map.uniform"),
        generator: TileGenerator::Uniform(grass),
        layers: Vec::new(),
        elevation: None,
        tiles: Vec::new(),
        fallback: Some(grass),
    });
    let valley = b.push_map_spec(MapSpec {
        key: Key::new("map.valley"),
        generator: TileGenerator::Seed(0x5eed_0001),
        layers: vec![
            LayerDef::ValueNoise {
                salt: 11,
                scale: 24.0,
                octaves: 4,
                gain: 0.5,
                lacunarity: 2.0,
            },
            LayerDef::ValueNoise {
                salt: 29,
                scale: 64.0,
                octaves: 3,
                gain: 0.45,
                lacunarity: 2.0,
            },
        ],
        elevation: Some(Id::new(1)),
        tiles: vec![TileRule {
            when: Predicate::LayerCmp {
                layer: Id::new(0),
                op: CmpKind::Gt,
                value: 0.58,
            },
            tile: river,
        }],
        fallback: Some(grass),
    });
    let _ = (uniform, valley, concrete, street);

    // ---- scene presets ----
    b.push_map_preset(MapPreset {
        key: Key::new("preset.empty"),
        name_key: L10nKey::new("preset.empty"),
        map: Id::new(0),
        startup: StartupScene::default(),
    });
    b.push_map_preset(MapPreset {
        key: Key::new("preset.seed"),
        name_key: L10nKey::new("preset.seed"),
        map: Id::new(1),
        startup: StartupScene {
            region: TileRect::new(-8, -8, 16, 16),
            rules: vec![SceneRule {
                when: Predicate::Free,
                def: d_tree,
                preset: 0,
                spacing: 3,
                density: 0.12,
                max_count: Some(40),
                rotate: true,
                diagram: None,
            }],
            fixture: Vec::new(),
        },
    });
    b.push_map_preset(MapPreset {
        key: Key::new("preset.example"),
        name_key: L10nKey::new("preset.example"),
        map: Id::new(0),
        startup: StartupScene {
            region: TileRect::default(),
            rules: Vec::new(),
            fixture: example_fixture(
                d_bus,
                d_breaker,
                d_load,
                d_grounding,
                d_generator,
                d_transformer,
                d_line,
            ),
        },
    });

    // ---- rules ----
    let rules = baseline_rules(&mut b);
    b.set_rules(rules);

    let mut registry = b.build();
    attach_alarm_level_metric(&mut registry);
    registry
}

/// Every electrical element/line definition and every port shows the alarm
/// level; structural elements and props never carry alarms, so they stay out of
/// the table. The metric itself is declared above and looked up by key because
/// the registry sorts metrics before this runs.
fn attach_alarm_level_metric(registry: &mut Registry) {
    let metric = match registry
        .metrics
        .iter()
        .position(|metric| metric.key.as_str() == "metric.alarm.level")
    {
        Some(index) => Id::new(index as u32),
        None => return,
    };
    for def in &mut registry.element_defs {
        let electrical = !def.ports.is_empty()
            || !def.build.prims.is_empty()
            || def.role == Role::Line;
        if electrical && !def.metrics.contains(&metric) {
            def.metrics.push(metric);
        }
    }
    if !registry.port_metrics.contains(&metric) {
        registry.port_metrics.push(metric);
    }
    registry.content = registry.compute_content_hash();
}

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

fn unit(key: &str, decimals: u8) -> UnitDef {
    UnitDef {
        key: Key::new(key),
        decimals,
    }
}

fn solid(r: u8, g: u8, bl: u8) -> SurfaceAppearance {
    SurfaceAppearance {
        base: Paint::Solid(Rgba::rgb(r, g, bl)),
        hatch: None,
        scale: 1.0,
    }
}

fn pt(x: f32, y: f32) -> Pt {
    Pt { x, y }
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

fn box_map(size: f32, height: f32, wall: Paint, roof: Paint) -> MapShape {
    let h = size / 2.0;
    MapShape {
        footprint: vec![
            Pt { x: -h, y: -h },
            Pt { x: h, y: -h },
            Pt { x: h, y: h },
            Pt { x: -h, y: h },
        ],
        height,
        wall,
        roof,
        extras: Vec::new(),
    }
}

fn array_visuals(symbol: Id<SymbolDef>, ports: usize, size: (i16, i16), map: MapShape) -> Visuals {
    Visuals {
        symbol,
        map: Some(map),
        ports: (0..ports).map(|i| PortMark {
            x: -(size.0 / 2) + (i as i16) * 8,
            y: 0,
        }).collect(),
        map_ports: (0..ports)
            .map(|i| MapPortMark {
                x: Expr::lit(-6.0 + i as f64 * 3.0),
                y: Expr::lit(0.0),
                z: Expr::lit(8.0),
            })
            .collect(),
        size,
        audio: None,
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

fn m_el(voltage: Id<Metric>, current: Id<Metric>, extra: Id<Metric>) -> Vec<Id<Metric>> {
    vec![voltage, current, extra]
}

/// A bus: one network per conductor, one port per network, taps on each.
fn bus_def(metrics: Vec<Id<Metric>>, symbol: Id<SymbolDef>, b: &RegistryBuilder) -> ElementDef {
    let n = 3usize;
    let nets: Vec<NetDef> = (0..n)
        .map(|_| NetDef::Internal { conns: Vec::new() })
        .collect();
    let ports: Vec<PortDef> = (0..n)
        .map(|i| PortDef {
            name_key: L10nKey::new(&format!("port.bus.{}", i)),
        })
        .collect();
    let port_binds = (0..n)
        .map(|i| PortBind {
            port: i as u16,
            net: i as u16,
        })
        .collect();
    let mut visuals = array_visuals(symbol, n, (80, 12), box_map(10.0, 6.0, Paint::Theme(ThemeSlot::Stroke), Paint::Theme(ThemeSlot::Bus)));
    visuals.map_ports = (0..n)
        .map(|i| MapPortMark {
            x: Expr::lit(-4.0 + i as f64 * 4.0),
            y: Expr::lit(0.0),
            z: Expr::lit(6.0),
        })
        .collect();
    ElementDef {
        key: Key::new("element.bus"),
        role: Role::Element,
        name_key: L10nKey::new("element.bus"),
        tags: b.tags(&["bus"]),
        presets: vec![preset(
            "preset.bus.220kv",
            Dims::new(vec![3]),
            vec![
                ParamValue::Real(220.0),
                ParamValue::Real(2000.0),
            ],
            vec![],
        )],
        dims: vec![DimDef {
            key: Key::new("dim.conductors"),
            default: 3,
        }],
        params: vec![
            param("param.nominal_kv", ParamType::Real, None, 0.4, 1200.0),
            param("param.ampacity", ParamType::Real, None, 0.0, 1.0e6),
        ],
        states: Vec::new(),
        build: BuildSpec {
            prims: Vec::new(),
            nets,
            port_binds,
        },
        behaviors: Vec::new(),
        ports,
        taps: (0..n as u16).collect(),
        route_ports: Vec::new(),
        metrics,
        conductor_table: None,
        visuals,
        place: PlaceRules {
            footprint: (8, 2),
            predicate: Predicate::Free,
            rotate: true,
        },
        anim: Vec::new(),
    }
}

/// A two-terminal switch per pole: parallel resistor and stray capacitor.
fn breaker_def(
    key: &str,
    metrics: Vec<Id<Metric>>,
    symbol: Id<SymbolDef>,
    b: &RegistryBuilder,
) -> ElementDef {
    let poles = 3usize;
    let mut nets = Vec::new();
    let mut prims = Vec::new();
    for _ in 0..poles {
        let a = nets.len() as u16;
        nets.push(NetDef::Internal { conns: Vec::new() });
        let c = nets.len() as u16;
        nets.push(NetDef::Internal { conns: Vec::new() });
        let prim = prims.len() as u16;
        prims.push(PrimDef::Resistor {
            r: Expr::select(Expr::State(Id::new(0)), Expr::lit(2.0e-4), Expr::lit(1.0e9)),
            a,
            b: c,
        });
        prims.push(PrimDef::Capacitor {
            c: Expr::lit(1.0e-10),
            a,
            b: c,
        });
        let _ = prim;
    }
    let ports: Vec<PortDef> = (0..poles * 2)
        .map(|i| PortDef {
            name_key: L10nKey::new(&format!("port.{}.{}", key, i)),
        })
        .collect();
    let port_binds = (0..poles * 2)
        .map(|i| PortBind {
            port: i as u16,
            net: i as u16,
        })
        .collect();
    let mut visuals = array_visuals(
        symbol,
        poles * 2,
        (60, 24),
        box_map(8.0, 5.0, Paint::Theme(ThemeSlot::Stroke), Paint::Theme(ThemeSlot::Stroke)),
    );
    visuals.ports = (0..poles * 2)
        .map(|i| PortMark {
            x: if i % 2 == 0 { -30 } else { 30 },
            y: (i as i16 / 2) * 24 - 24 * (poles as i16 - 1) / 2,
        })
        .collect();
    visuals.map_ports = (0..poles * 2)
        .map(|i| MapPortMark {
            x: Expr::lit(if i % 2 == 0 { -4.0 } else { 4.0 }),
            y: Expr::lit((i / 2) as f64 * 2.0 - 2.0),
            z: Expr::lit(4.0),
        })
        .collect();
    ElementDef {
        key: Key::new(key),
        role: Role::Element,
        name_key: L10nKey::new(key),
        tags: b.tags(&["switch"]),
        presets: vec![preset(
            &format!("{}.220kv", key),
            Dims::new(vec![3]),
            vec![ParamValue::Real(220.0), ParamValue::Real(2000.0)],
            vec![StateValue::Bool(true)],
        )],
        dims: vec![DimDef {
            key: Key::new("dim.poles"),
            default: 3,
        }],
        params: vec![
            param("param.nominal_kv", ParamType::Real, None, 0.4, 1200.0),
            param("param.ampacity", ParamType::Real, None, 0.0, 1.0e6),
        ],
        states: vec![state(
            "state.closed",
            StateType::Bool,
            StateValue::Bool(true),
        )],
        build: BuildSpec {
            prims,
            nets,
            port_binds,
        },
        behaviors: Vec::new(),
        ports,
        taps: Vec::new(),
        route_ports: Vec::new(),
        metrics,
        conductor_table: None,
        visuals,
        place: PlaceRules {
            footprint: (2, 2),
            predicate: Predicate::Free,
            rotate: true,
        },
        anim: Vec::new(),
    }
}

/// A grounding switch: each pole connects its network to the grounding net.
fn ground_switch_def(
    b: &RegistryBuilder,
    _bus_def: Id<ElementDef>,
    symbol: Id<SymbolDef>,
) -> ElementDef {
    let poles = 3usize;
    let mut nets: Vec<NetDef> = (0..poles)
        .map(|_| NetDef::Internal { conns: Vec::new() })
        .collect();
    let ground = nets.len() as u16;
    nets.push(NetDef::WorldGround);
    let mut prims = Vec::new();
    for pole in 0..poles {
        prims.push(PrimDef::Resistor {
            r: Expr::select(Expr::State(Id::new(0)), Expr::lit(2.0e-4), Expr::lit(1.0e9)),
            a: pole as u16,
            b: ground,
        });
    }
    let ports: Vec<PortDef> = (0..poles)
        .map(|i| PortDef {
            name_key: L10nKey::new(&format!("port.ground_switch.{}", i)),
        })
        .collect();
    let port_binds = (0..poles)
        .map(|i| PortBind {
            port: i as u16,
            net: i as u16,
        })
        .collect();
    ElementDef {
        key: Key::new("element.ground_switch"),
        role: Role::Element,
        name_key: L10nKey::new("element.ground_switch"),
        tags: b.tags(&["switch", "grounding"]),
        presets: vec![preset(
            "preset.ground_switch",
            Dims::new(vec![3]),
            vec![ParamValue::Real(220.0)],
            vec![StateValue::Bool(false)],
        )],
        dims: vec![DimDef {
            key: Key::new("dim.poles"),
            default: 3,
        }],
        params: vec![param(
            "param.nominal_kv",
            ParamType::Real,
            None,
            0.4,
            1200.0,
        )],
        states: vec![state(
            "state.closed",
            StateType::Bool,
            StateValue::Bool(false),
        )],
        build: BuildSpec {
            prims,
            nets,
            port_binds,
        },
        behaviors: Vec::new(),
        ports,
        taps: Vec::new(),
        route_ports: Vec::new(),
        metrics: Vec::new(),
        conductor_table: None,
        visuals: array_visuals(
            symbol,
            poles,
            (24, 40),
            box_map(4.0, 3.0, Paint::Theme(ThemeSlot::Stroke), Paint::Theme(ThemeSlot::Stroke)),
        ),
        place: PlaceRules {
            footprint: (2, 2),
            predicate: Predicate::Free,
            rotate: true,
        },
        anim: Vec::new(),
    }
}

/// The grounding grid: one resistor from the grounding node to earth.
fn grounding_def(b: &RegistryBuilder, symbol: Id<SymbolDef>) -> ElementDef {
    let nets = vec![NetDef::WorldGround, NetDef::Earth];
    let prims = vec![PrimDef::Resistor {
        r: Expr::Param(Id::new(0)),
        a: 0,
        b: 1,
    }];
    let ports = vec![PortDef {
        name_key: L10nKey::new("port.grounding.0"),
    }];
    let port_binds = vec![PortBind { port: 0, net: 0 }];
    ElementDef {
        key: Key::new("element.grounding"),
        role: Role::Element,
        name_key: L10nKey::new("element.grounding"),
        tags: b.tags(&["grounding"]),
        presets: vec![preset(
            "preset.grounding",
            Dims::new(vec![]),
            vec![ParamValue::Real(0.5)],
            vec![],
        )],
        dims: Vec::new(),
        params: vec![param("param.rg_ohm", ParamType::Real, None, 0.001, 1.0e6)],
        states: Vec::new(),
        build: BuildSpec {
            prims,
            nets,
            port_binds,
        },
        behaviors: Vec::new(),
        ports,
        taps: vec![0],
        route_ports: Vec::new(),
        metrics: Vec::new(),
        conductor_table: None,
        visuals: array_visuals(
            symbol,
            1,
            (28, 28),
            box_map(6.0, 0.6, Paint::Theme(ThemeSlot::Stroke), Paint::Theme(ThemeSlot::Stroke)),
        ),
        place: PlaceRules {
            footprint: (2, 2),
            predicate: Predicate::Free,
            rotate: false,
        },
        anim: Vec::new(),
    }
}

/// A two-winding Dyn11 transformer.
///
/// The connection is expressed inside the build plan, not by the engine: the
/// high-voltage side is a delta (winding `k` spans phase nets `k` and `k+1`),
/// the low-voltage side is a wye (winding `k` returns to the shared neutral
/// net) and the neutral is grounded through a `Resistor` from the neutral net
/// to the global grounding net (1e-3 ohm solid, 1e12 ohm ungrounded). Each
/// phase is one two-port `MutualNetwork`: port 0 is the low-voltage winding
/// (`lv_k` ↔ neutral), port 1 the high-voltage winding (`hv_k` ↔ `hv_k+1`).
fn transformer_def(b: &RegistryBuilder, symbol: Id<SymbolDef>) -> ElementDef {
    let phases = 3usize;
    // Nets in binding order: HV phases, LV phases, neutral, grounding node.
    let mut nets = Vec::new();
    let mut hv = Vec::with_capacity(phases);
    for _ in 0..phases {
        hv.push(nets.len() as u16);
        nets.push(NetDef::Internal { conns: Vec::new() });
    }
    let mut lv = Vec::with_capacity(phases);
    for _ in 0..phases {
        lv.push(nets.len() as u16);
        nets.push(NetDef::Internal { conns: Vec::new() });
    }
    let neutral = nets.len() as u16;
    nets.push(NetDef::Internal { conns: Vec::new() });
    let ground = nets.len() as u16;
    nets.push(NetDef::WorldGround);

    // Per-unit base on the low-voltage side. `a` is the HV/LV voltage ratio, so
    // in the ideal limit the HV port voltage is `a` times the LV port voltage
    // and `L = [[Lk + Lm, a Lm], [a Lm, a^2 (Lk + Lm)]]`.
    let u1 = Expr::Param(Id::new(0));
    let u2 = Expr::Param(Id::new(1));
    let uk = Expr::Param(Id::new(2));
    let s_mva = Expr::Param(Id::new(3));
    let turns = u1.div(u2.clone());
    let z_base = u2.clone().mul(u2).div(s_mva);
    let l_base = z_base.clone().div(Expr::lit(std::f64::consts::TAU * 50.0));
    let l_leak = uk.clone().mul(Expr::lit(0.5)).mul(l_base.clone());
    let l_mag = Expr::lit(200.0).mul(l_base);
    let l_lv = l_leak.add(l_mag.clone());
    let l_hv = turns.clone().mul(turns.clone()).mul(l_lv.clone());
    let l_mutual = turns.clone().mul(l_mag);
    let r_lv = Expr::lit(0.05).mul(uk).mul(z_base);
    let r_hv = turns.clone().mul(turns).mul(r_lv.clone());

    let mut prims = Vec::with_capacity(phases + 1);
    for phase in 0..phases {
        let hv_from = hv[phase];
        let hv_to = hv[(phase + 1) % phases];
        prims.push(PrimDef::MutualNetwork {
            r: vec![r_lv.clone(), r_hv.clone()],
            l0: Expr::lit(1.0),
            l0_mat: MatSpec::Symmetric(vec![
                l_lv.clone(),
                l_mutual.clone(),
                l_hv.clone(),
            ]),
            // Two ports: LV winding (in, return) then HV delta winding (in, return).
            ports: vec![lv[phase], neutral, hv_from, hv_to],
        });
    }
    prims.push(PrimDef::Resistor {
        r: Expr::Param(Id::new(4)),
        a: neutral,
        b: ground,
    });

    let ports: Vec<PortDef> = (0..phases * 2 + 1)
        .map(|i| PortDef {
            name_key: L10nKey::new(&format!("port.transformer.{}", i)),
        })
        .collect();
    let mut port_binds: Vec<PortBind> = (0..phases)
        .map(|i| PortBind {
            port: i as u16,
            net: hv[i],
        })
        .collect();
    for (i, net) in lv.iter().enumerate() {
        port_binds.push(PortBind {
            port: (phases + i) as u16,
            net: *net,
        });
    }
    port_binds.push(PortBind {
        port: (phases * 2) as u16,
        net: neutral,
    });

    let mut visuals = array_visuals(
        symbol,
        phases * 2 + 1,
        (56, 56),
        box_map(9.0, 7.0, Paint::Theme(ThemeSlot::Stroke), Paint::Theme(ThemeSlot::Stroke)),
    );
    visuals.map_ports = (0..phases * 2 + 1)
        .map(|i| MapPortMark {
            x: Expr::lit(-4.0 + (i % 4) as f64 * 2.6),
            y: Expr::lit(-4.0 + (i / 4) as f64 * 8.0),
            z: Expr::lit(6.0),
        })
        .collect();
    ElementDef {
        key: Key::new("element.transformer2w"),
        role: Role::Element,
        name_key: L10nKey::new("element.transformer2w"),
        tags: b.tags(&["transformer"]),
        presets: vec![preset(
            "preset.transformer.dyn11",
            Dims::new(vec![3]),
            vec![
                ParamValue::Real(10.0),
                ParamValue::Real(0.4),
                ParamValue::Real(0.06),
                ParamValue::Real(0.4),
                ParamValue::Real(1.0e-3),
            ],
            vec![],
        )],
        dims: vec![DimDef {
            key: Key::new("dim.phases"),
            default: 3,
        }],
        params: vec![
            param("param.u1_kv", ParamType::Real, None, 0.4, 1200.0),
            param("param.u2_kv", ParamType::Real, None, 0.4, 1200.0),
            param("param.uk", ParamType::Real, None, 0.001, 0.5),
            param("param.s_mva", ParamType::Real, None, 0.001, 2000.0),
            param(
                "param.neutral_ground_ohm",
                ParamType::Real,
                None,
                1.0e-3,
                1.0e12,
            ),
        ],
        states: Vec::new(),
        build: BuildSpec {
            prims,
            nets,
            port_binds,
        },
        behaviors: Vec::new(),
        ports,
        taps: Vec::new(),
        route_ports: Vec::new(),
        metrics: Vec::new(),
        conductor_table: None,
        visuals,
        place: PlaceRules {
            footprint: (3, 2),
            predicate: Predicate::Free,
            rotate: true,
        },
        anim: Vec::new(),
    }
}

/// A residential load: one current source per phase plus an injection behavior.
fn load_def(b: &RegistryBuilder, symbol: Id<SymbolDef>) -> ElementDef {
    let phases = 3usize;
    // One net per phase plus the shared neutral: the three current sources
    // return to the same neutral net, which is what the four-wire service
    // connects to. Extra neutral nets would be floating nodes.
    let mut nets: Vec<NetDef> = (0..phases)
        .map(|_| NetDef::Internal { conns: Vec::new() })
        .collect();
    let neutral_net = nets.len() as u16;
    nets.push(NetDef::Internal { conns: Vec::new() });
    let mut prims = Vec::new();
    let mut behaviors = Vec::new();
    for phase in 0..phases {
        let phase = phase as u16;
        let prim = prims.len() as u16;
        prims.push(PrimDef::Source {
            form: SourceForm::Current,
            dc: None,
            ac: Some(Waveform::Const(0.0)),
            a: phase,
            b: neutral_net,
        });
        behaviors.push(Behavior::Injection {
            prim,
            p: Expr::Param(Id::new(0))
                .mul(Expr::Global(GlobalId::LoadLevel))
                .mul(Expr::lit(1000.0)),
            q: Expr::Param(Id::new(1))
                .mul(Expr::Global(GlobalId::LoadLevel))
                .mul(Expr::lit(1000.0)),
        });
    }
    let mut ports: Vec<PortDef> = Vec::new();
    let mut port_binds: Vec<PortBind> = Vec::new();
    for phase in 0..phases {
        ports.push(PortDef {
            name_key: L10nKey::new(&format!("port.load.phase{}", phase)),
        });
        port_binds.push(PortBind {
            port: (phase * 2) as u16,
            net: phase as u16,
        });
        ports.push(PortDef {
            name_key: L10nKey::new(&format!("port.load.neutral{}", phase)),
        });
        port_binds.push(PortBind {
            port: (phase * 2 + 1) as u16,
            net: neutral_net,
        });
    }
    let mut visuals = array_visuals(
        symbol,
        phases * 2,
        (40, 40),
        box_map(8.0, 12.0, Paint::Solid(Rgba::rgb(120, 110, 100)), Paint::Solid(Rgba::rgb(90, 80, 70))),
    );
    visuals.ports = (0..phases * 2)
        .map(|i| PortMark {
            x: -20 + (i as i16 % 2) * 40,
            y: -12 + (i as i16 / 2) * 8,
        })
        .collect();
    visuals.map_ports = (0..phases * 2)
        .map(|i| MapPortMark {
            x: Expr::lit(-3.0 + (i % 2) as f64 * 6.0),
            y: Expr::lit(-3.0 + (i / 2) as f64 * 3.0),
            z: Expr::lit(10.0),
        })
        .collect();
    ElementDef {
        key: Key::new("element.load.residential"),
        role: Role::Element,
        name_key: L10nKey::new("element.load.residential"),
        tags: b.tags(&["load", "dwelling", "building"]),
        presets: vec![preset(
            "preset.load.residential",
            Dims::new(vec![3]),
            vec![
                ParamValue::Real(30.0),
                ParamValue::Real(6.0),
                ParamValue::Int(12),
            ],
            vec![StateValue::Bool(true)],
        )],
        dims: vec![DimDef {
            key: Key::new("dim.phases"),
            default: 3,
        }],
        params: vec![
            param("param.p_kw", ParamType::Real, None, 0.0, 1.0e6),
            param("param.q_kvar", ParamType::Real, None, -1.0e6, 1.0e6),
            param("param.households", ParamType::Int, None, 0.0, 1.0e6),
        ],
        states: vec![state(
            "state.connected",
            StateType::Bool,
            StateValue::Bool(true),
        )],
        build: BuildSpec {
            prims,
            nets,
            port_binds,
        },
        behaviors,
        ports,
        taps: Vec::new(),
        route_ports: Vec::new(),
        metrics: Vec::new(),
        conductor_table: None,
        visuals,
        place: PlaceRules {
            footprint: (2, 2),
            predicate: Predicate::Free,
            rotate: true,
        },
        anim: Vec::new(),
    }
}

/// A synchronous generator with a neutral point.
fn generator_def(b: &RegistryBuilder, symbol: Id<SymbolDef>) -> ElementDef {
    let phases = 3usize;
    let mut nets: Vec<NetDef> = (0..phases)
        .map(|_| NetDef::Internal { conns: Vec::new() })
        .collect();
    let neutral = nets.len() as u16;
    nets.push(NetDef::Internal { conns: Vec::new() });
    let ports: Vec<PortDef> = (0..phases + 1)
        .map(|i| PortDef {
            name_key: L10nKey::new(&format!("port.generator.{}", i)),
        })
        .collect();
    let mut port_binds: Vec<PortBind> = (0..phases)
        .map(|i| PortBind {
            port: i as u16,
            net: i as u16,
        })
        .collect();
    port_binds.push(PortBind {
        port: phases as u16,
        net: neutral,
    });
    let prims = vec![PrimDef::Generator {
        n: Id::new(0),
        phi: Expr::Param(Id::new(0)),
        pm: Expr::State(Id::new(0)),
        p: Expr::lit(2.0),
        j: Expr::lit(2.0),
        d: Expr::lit(0.0),
        kg: Expr::lit(0.05),
        t_max: Expr::lit(1.0),
        freq_w: Expr::lit(1.0),
        // The core generator has one voltage edge per phase: terminal `2k` is
        // the phase and `2k+1` its return. Every return is the shared neutral.
        ports: (0..phases as u16)
            .flat_map(|phase| [phase, neutral])
            .collect(),
    }];
    ElementDef {
        key: Key::new("element.generator"),
        role: Role::Element,
        name_key: L10nKey::new("element.generator"),
        tags: b.tags(&["generator"]),
        presets: vec![preset(
            "preset.generator",
            Dims::new(vec![3]),
            vec![ParamValue::Real(0.8)],
            vec![StateValue::Real(0.5)],
        )],
        dims: vec![DimDef {
            key: Key::new("dim.phases"),
            default: 3,
        }],
        params: vec![param("param.flux", ParamType::Real, None, 0.0, 10.0)],
        states: vec![state(
            "state.pm_pu",
            StateType::Real,
            StateValue::Real(0.5),
        )],
        build: BuildSpec {
            prims,
            nets,
            port_binds,
        },
        behaviors: Vec::new(),
        ports,
        taps: Vec::new(),
        route_ports: Vec::new(),
        metrics: Vec::new(),
        conductor_table: None,
        visuals: array_visuals(
            symbol,
            phases + 1,
            (44, 44),
            box_map(10.0, 8.0, Paint::Theme(ThemeSlot::Stroke), Paint::Theme(ThemeSlot::Live)),
        ),
        place: PlaceRules {
            footprint: (3, 3),
            predicate: Predicate::Free,
            rotate: true,
        },
        anim: Vec::new(),
    }
}

/// A structure element with overhead anchors and no electrical side.
fn tower_def(b: &RegistryBuilder, symbol: Id<SymbolDef>) -> ElementDef {
    let route_ports = vec![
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
            key: Key::new("route.middle"),
            name_key: L10nKey::new("route.middle"),
            circuit: 0,
            phase: 1,
            pos_x: Expr::lit(0.0),
            pos_y: Expr::lit(0.0),
            height: Expr::Param(Id::new(0)),
        },
        RoutePortDef {
            key: Key::new("route.right"),
            name_key: L10nKey::new("route.right"),
            circuit: 0,
            phase: 2,
            pos_x: Expr::Param(Id::new(1)),
            pos_y: Expr::lit(0.0),
            height: Expr::Param(Id::new(0)),
        },
    ];
    ElementDef {
        key: Key::new("element.tower"),
        role: Role::Element,
        name_key: L10nKey::new("element.tower"),
        tags: b.tags(&["tower"]),
        presets: vec![preset(
            "preset.tower.steel",
            Dims::new(vec![]),
            vec![ParamValue::Real(30.0), ParamValue::Real(5.0)],
            vec![],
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
        route_ports,
        metrics: Vec::new(),
        conductor_table: None,
        visuals: Visuals {
            symbol,
            map: Some(box_map(6.0, 30.0, Paint::Theme(ThemeSlot::Stroke), Paint::Theme(ThemeSlot::Stroke))),
            ports: Vec::new(),
            map_ports: Vec::new(),
            size: (24, 48),
            audio: None,
        },
        place: PlaceRules {
            footprint: (2, 2),
            predicate: Predicate::Free,
            rotate: true,
        },
        anim: Vec::new(),
    }
}

/// An overhead line definition: the engine fixes the topology, content gives
/// the conductor table.
fn line_def(b: &RegistryBuilder, symbol: Id<SymbolDef>, conductor: u16) -> ElementDef {
    ElementDef {
        key: Key::new("element.line.overhead"),
        role: Role::Line,
        name_key: L10nKey::new("element.line.overhead"),
        tags: b.tags(&[]),
        presets: vec![preset(
            "preset.line.overhead",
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
            symbol,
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
    }
}

/// A map decoration.
fn prop_def(b: &RegistryBuilder, symbol: Id<SymbolDef>) -> ElementDef {
    ElementDef {
        key: Key::new("prop.tree"),
        role: Role::Prop,
        name_key: L10nKey::new("prop.tree"),
        tags: b.tags(&["tree"]),
        presets: vec![preset(
            "preset.tree",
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
            symbol,
            map: Some(MapShape {
                footprint: vec![pt(-3.0, -3.0), pt(3.0, -3.0), pt(3.0, 3.0), pt(-3.0, 3.0)],
                height: 6.0,
                wall: Paint::Solid(Rgba::rgb(80, 60, 40)),
                roof: Paint::Solid(Rgba::rgb(40, 110, 50)),
                extras: Vec::new(),
            }),
            ports: Vec::new(),
            map_ports: Vec::new(),
            size: (16, 16),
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

/// A small authored example grid: generator → bus → breaker → load, grounded.
fn example_fixture(
    bus: Id<ElementDef>,
    breaker: Id<ElementDef>,
    load: Id<ElementDef>,
    grounding: Id<ElementDef>,
    generator: Id<ElementDef>,
    transformer: Id<ElementDef>,
    line: Id<ElementDef>,
) -> Vec<SceneOp> {
    let bus_obj = SceneObject {
        id: SceneLocalId(1),
        def: bus,
        preset: 0,
        dims: Dims::new(vec![3]),
        params: ParamSet::from_values(vec![ParamValue::Real(220.0), ParamValue::Real(2000.0)]),
        states: StateSet::default(),
        map: (TileRect::new(0, 0, 8, 2), 0),
        diagram: Some((DiagramPos::new(0, 0), 0)),
        group: None,
    };
    let gen_obj = SceneObject {
        id: SceneLocalId(2),
        def: generator,
        preset: 0,
        dims: Dims::new(vec![3]),
        params: ParamSet::from_values(vec![ParamValue::Real(0.8)]),
        states: StateSet::from_values(vec![StateValue::Real(0.5)]),
        map: (TileRect::new(-12, 0, 3, 3), 0),
        diagram: Some((DiagramPos::new(-120, 0), 0)),
        group: None,
    };
    let breaker_obj = SceneObject {
        id: SceneLocalId(3),
        def: breaker,
        preset: 0,
        dims: Dims::new(vec![3]),
        params: ParamSet::from_values(vec![ParamValue::Real(220.0), ParamValue::Real(2000.0)]),
        states: StateSet::from_values(vec![StateValue::Bool(true)]),
        map: (TileRect::new(10, 0, 2, 2), 0),
        diagram: Some((DiagramPos::new(80, 0), 0)),
        group: None,
    };
    let trafo_obj = SceneObject {
        id: SceneLocalId(4),
        def: transformer,
        preset: 0,
        dims: Dims::new(vec![3]),
        params: ParamSet::from_values(vec![
            ParamValue::Real(10.0),
            ParamValue::Real(0.4),
            ParamValue::Real(0.06),
            ParamValue::Real(0.4),
            ParamValue::Real(1.0e-3),
        ]),
        states: StateSet::default(),
        map: (TileRect::new(14, 0, 3, 2), 0),
        diagram: Some((DiagramPos::new(160, 0), 0)),
        group: None,
    };
    let load_obj = SceneObject {
        id: SceneLocalId(5),
        def: load,
        preset: 0,
        dims: Dims::new(vec![3]),
        params: ParamSet::from_values(vec![
            ParamValue::Real(30.0),
            ParamValue::Real(6.0),
            ParamValue::Int(12),
        ]),
        states: StateSet::from_values(vec![StateValue::Bool(true)]),
        map: (TileRect::new(18, 0, 2, 2), 0),
        diagram: Some((DiagramPos::new(220, 0), 0)),
        group: None,
    };
    let ground_obj = SceneObject {
        id: SceneLocalId(6),
        def: grounding,
        preset: 0,
        dims: Dims::default(),
        params: ParamSet::from_values(vec![ParamValue::Real(0.5)]),
        states: StateSet::default(),
        map: (TileRect::new(2, -4, 2, 2), 0),
        diagram: Some((DiagramPos::new(0, -80), 0)),
        group: None,
    };
    let mut ops = vec![
        SceneOp::Place(bus_obj),
        SceneOp::Place(gen_obj),
        SceneOp::Place(breaker_obj),
        SceneOp::Place(trafo_obj),
        SceneOp::Place(load_obj),
        SceneOp::Place(ground_obj),
    ];
    let connect = |a: (SceneLocalId, u16), b: (SceneLocalId, u16)| SceneConnect {
        a: SceneEndpoint { obj: a.0, port: a.1 },
        b: SceneEndpoint { obj: b.0, port: b.1 },
        line,
        conductor: ConductorType(0),
        route: Vec::new(),
        params: ParamSet::default(),
    };
    // Three phases: generator → bus → breaker → transformer HV delta, then the
    // transformer LV wye → load phases, with the neutral and the ground tied.
    for phase in 0..3u16 {
        ops.push(SceneOp::Connect(connect(
            (SceneLocalId(2), phase),
            (SceneLocalId(1), phase),
        )));
        ops.push(SceneOp::Connect(connect(
            (SceneLocalId(1), phase),
            (SceneLocalId(3), phase * 2),
        )));
        ops.push(SceneOp::Connect(connect(
            (SceneLocalId(3), phase * 2 + 1),
            (SceneLocalId(4), phase),
        )));
        ops.push(SceneOp::Connect(connect(
            (SceneLocalId(4), 3 + phase),
            (SceneLocalId(5), phase * 2),
        )));
    }
    // Transformer neutral (port 6) → load neutral, and the grounding grid on
    // the bus and the generator neutral.
    ops.push(SceneOp::Connect(connect(
        (SceneLocalId(4), 6),
        (SceneLocalId(5), 1),
    )));
    ops.push(SceneOp::Connect(connect(
        (SceneLocalId(1), 0),
        (SceneLocalId(6), 0),
    )));
    ops.push(SceneOp::Connect(connect(
        (SceneLocalId(2), 3),
        (SceneLocalId(6), 0),
    )));
    ops
}

fn baseline_rules(b: &mut RegistryBuilder) -> RuleSet {
    // Frequency alarms read the band from `RuleSet.thresholds`; the numbers in
    // `features.md` are registry data, not engine constants.
    let frequency_low = b.push_program(ExprProgram::new(vec![
        Instr::Arg(0),
        Instr::Limit(LimitKind::FrequencyLow),
        Instr::Cmp(CmpOp::Lt),
    ]));
    let frequency_high = b.push_program(ExprProgram::new(vec![
        Instr::Arg(0),
        Instr::Limit(LimitKind::FrequencyHigh),
        Instr::Cmp(CmpOp::Gt),
    ]));
    let u_kw = b.push_unit(UnitDef {
        key: Key::new("unit.kw"),
        decimals: 1,
    });
    let load_objective = b.push_program(ExprProgram::new(vec![
        Instr::Stat(0),
        Instr::Push(0.0),
        Instr::Cmp(CmpOp::Gt),
    ]));
    let sustained_load_objective = b.push_program(ExprProgram::new(vec![
        Instr::Stat(0),
        Instr::Push(0.0),
        Instr::Cmp(CmpOp::Gt),
    ]));
    let load_stat_metric = b.push_metric(Metric {
        key: Key::new("metric.element.load"),
        name_key: L10nKey::new("metric.element.load"),
        unit: u_kw,
        decimals: 1,
        source: MetricSource::Param {
            param: Id::new(0),
        },
        display: false,
    });
    let _ = (ElementDefNetRef { net: 0 }, ElementDefPartRef { prim: 0, sub: 0 });
    let mut alarms = Vec::new();
    let freq_metric = b
        .metrics_mut()
        .iter()
        .position(|m| m.key.as_str() == "metric.system.frequency")
        .map(|i| Id::new(i as u32))
        .unwrap_or(Id::new(0));
    alarms.push(AlarmRule {
        code: 1,
        level: AlarmLevel::Warning,
        subject: AlarmSubject::System,
        filter: TagFilter::default(),
        program: frequency_low,
        args: vec![freq_metric],
        group: None,
        text_key: L10nKey::new("alarm.frequency_low"),
    });
    alarms.push(AlarmRule {
        code: 2,
        level: AlarmLevel::Warning,
        subject: AlarmSubject::System,
        filter: TagFilter::default(),
        program: frequency_high,
        args: vec![freq_metric],
        group: None,
        text_key: L10nKey::new("alarm.frequency_high"),
    });
    let stats = vec![StatRule {
        key: Key::new("stat.load"),
        filter: TagFilter {
            all: b.tags(&["load"]),
            ..TagFilter::default()
        },
        metric: load_stat_metric,
        op: AggOp::Sum,
    }];
    RuleSet {
        alarms,
        stats,
        objectives: vec![
            ObjectiveRule {
                code: 1,
                program: load_objective,
                args: Vec::new(),
                duration: None,
                text_key: L10nKey::new("objective.load_connected"),
            },
            ObjectiveRule {
                code: 2,
                program: sustained_load_objective,
                args: Vec::new(),
                duration: Some(1.0),
                text_key: L10nKey::new("objective.load_sustained"),
            },
        ],
        thresholds: Thresholds {
            voltage: vec![
                VoltageLimit {
                    nominal: (0.0, 1000.0),
                    plus: 0.07,
                    minus: 0.10,
                },
                VoltageLimit {
                    nominal: (1000.0, 10000.0),
                    plus: 0.07,
                    minus: 0.07,
                },
                VoltageLimit {
                    nominal: (10000.0, 1.0e9),
                    plus: 0.10,
                    minus: 0.10,
                },
            ],
            frequency: (49.8, 50.2),
            loading_warn: 0.8,
            loading_error: 1.0,
        },
    }
}

/// Keeps the wire view types referenced; the content package only builds the
/// full registry.
#[allow(dead_code)]
fn _wire_views(_: MapPresetView, _: VisualsView, _: ScenePlacement) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_is_deterministic() {
        let a = build();
        let b = build();
        assert_eq!(a.content, b.content);
        assert_eq!(a.schema, b.schema);
        assert!(a.content != 0);
        assert_eq!(a.element_defs.len(), b.element_defs.len());
        for (x, y) in a.element_defs.iter().zip(b.element_defs.iter()) {
            assert_eq!(x.key, y.key);
        }
    }

    #[test]
    fn baseline_has_the_expected_cast() {
        let r = build();
        for key in [
            "element.bus",
            "element.breaker",
            "element.ground_switch",
            "element.grounding",
            "element.transformer2w",
            "element.load.residential",
            "element.generator",
            "element.tower",
            "element.line.overhead",
            "prop.tree",
        ] {
            assert!(
                r.element_def_by_key(&Key::new(key)).is_some(),
                "missing {key}"
            );
        }
        assert_eq!(r.map_specs.len(), 2);
        assert_eq!(r.map_presets.len(), 3);
        assert_eq!(r.tiles.len(), 4);
        assert!(!r.rules.thresholds.voltage.is_empty());
    }

    #[test]
    fn element_definitions_are_sorted_by_key() {
        let r = build();
        let mut keys: Vec<&str> = r.element_defs.iter().map(|d| d.key.as_str()).collect();
        let sorted = {
            let mut copy = keys.clone();
            copy.sort();
            copy
        };
        assert_eq!(keys, sorted);
        keys.clear();
    }

    #[test]
    fn transformer_expresses_delta_wye_and_neutral() {
        let r = build();
        let def = r
            .element_def_by_key(&Key::new("element.transformer2w"))
            .expect("transformer");
        assert_eq!(def.ports.len(), 7, "3 HV + 3 LV + neutral ports");
        assert_eq!(def.ports.len(), def.build.port_binds.len());

        let hv: Vec<u16> = (0..3)
            .map(|port| {
                def.build
                    .port_binds
                    .iter()
                    .find(|b| b.port == port)
                    .expect("HV port")
                    .net
            })
            .collect();
        let lv: Vec<u16> = (3..6)
            .map(|port| {
                def.build
                    .port_binds
                    .iter()
                    .find(|b| b.port == port)
                    .expect("LV port")
                    .net
            })
            .collect();
        let neutral = def
            .build
            .port_binds
            .iter()
            .find(|b| b.port == 6)
            .expect("neutral port")
            .net;
        assert!(matches!(
            def.build.nets[neutral as usize],
            NetDef::Internal { .. }
        ));

        // Three two-port windings: LV wye (phase -> neutral) and HV delta
        // (phase k -> phase k+1), with a symmetric 2x2 inductance matrix.
        let windings: Vec<(u16, u16, u16, u16, usize)> = def
            .build
            .prims
            .iter()
            .filter_map(|prim| match prim {
                PrimDef::MutualNetwork {
                    ports, l0_mat, r, ..
                } => match l0_mat {
                    MatSpec::Symmetric(entries) => {
                        assert_eq!(r.len(), 2);
                        Some((ports[0], ports[1], ports[2], ports[3], entries.len()))
                    }
                    MatSpec::Explicit(entries) => {
                        assert_eq!(entries.len(), 4);
                        Some((ports[0], ports[1], ports[2], ports[3], 4))
                    }
                },
                _ => None,
            })
            .collect();
        assert_eq!(windings.len(), 3);
        for (phase, winding) in windings.iter().enumerate() {
            assert_eq!(winding.0, lv[phase], "LV winding starts on its phase net");
            assert_eq!(winding.1, neutral, "LV winding returns to the neutral");
            assert_eq!(winding.2, hv[phase], "HV winding starts on its phase net");
            assert_eq!(
                winding.3,
                hv[(phase + 1) % 3],
                "HV windings are closed in a delta"
            );
            assert_eq!(winding.4, 3, "2x2 symmetric inductance matrix");
        }

        // The neutral is grounded through one resistor to the grounding node.
        let neutral_ground = def
            .build
            .prims
            .iter()
            .find_map(|prim| match prim {
                PrimDef::Resistor { a, b, .. } => Some((*a, *b)),
                _ => None,
            })
            .expect("neutral grounding resistor");
        assert_eq!(neutral_ground.0, neutral);
        assert!(matches!(
            def.build.nets[neutral_ground.1 as usize],
            NetDef::WorldGround
        ));

        // The preset fills every parameter slot (u1, u2, uk, S, R_ground).
        assert_eq!(def.params.len(), 5);
        for preset in &def.presets {
            assert_eq!(preset.params.len(), def.params.len());
        }
    }
}
