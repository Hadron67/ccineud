//! The client-owned resource pack and its built-in art.
//!
//! The resource pack is not part of the world and never reaches main. It is
//! replaced as a whole when the host reloads resources; lookups borrow from the
//! current pack and the view never keeps a borrow across frames.
//!
//! [`builtin_pack`] builds the pack the client ships with. It covers every key of
//! the first behavior pack: element metadata, one-line models and placeholder
//! models for every built-in element, the localization entries their
//! definitions refer to, and the strings the new-document dialog and the wire
//! tool need. Keys added by another content pack resolve to `None`; the views
//! then fall back to placeholders instead of panicking.
//!
//! Art conventions: symbols live in the schematic plane (x along the conductor,
//! y up), are about two metres wide and put the two port anchors at `(-1, 0)`
//! and `(1, 0)`. Models live in model-local metres (x along the conductor, y
//! depth, z up) with the origin on the ground under the body; their visible
//! terminals are solid assemblies mounted on the body, and each external-port
//! anchor is a point on the exposed face of its terminal. Symbol and model
//! bounds are computed from the geometry, so a hit box or camera fit never
//! falls behind the art.

use ccineud_common::expression::{FormalArg, Function, FunctionType, Inst, ParamSource, Type};
use ccineud_common::math::{BoundingBox, Vec3};
use ccineud_common::registry::element::ElementMeta;
use ccineud_common::registry::model::{Model3DDef, ModelPort, ModelPortId, ModelShape};
use ccineud_common::registry::symbol::{
    DrawInst, OneLineModelDef, PortGroupDef, StrokeStyle, SymbolPort, SymbolShape, SymbolVariant,
    TextAlign, TextLabel, TextPart,
};
use ccineud_common::registry::{L10nKey, Registry, RegistryBuilder, RegistryKey, ResourcePack};
use ccineud_util::math::{Rect, Rgba, Vec2};
use ccineud_util::str::Str;

/// The current resource pack.
pub struct Resources {
    pack: ResourcePack,
    generation: u64,
}

impl Resources {
    /// Wraps a resource pack.
    pub fn new(pack: ResourcePack) -> Resources {
        Resources {
            pack,
            generation: 0,
        }
    }

    /// Replaces the whole pack; no incremental update is attempted.
    pub fn replace(&mut self, pack: ResourcePack) {
        self.pack = pack;
        self.generation = self.generation.wrapping_add(1);
    }

    /// Generation counter incremented on every whole-pack replacement.
    ///
    /// Derived clients compare it with the generation of their last refresh to
    /// decide that their cached geometry must be rebuilt.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The whole pack, for geometry resolution that walks the tables directly
    /// (for example `ccineud_common::world::geometry::line_route`).
    pub fn pack(&self) -> &ResourcePack {
        &self.pack
    }

    /// Localized text of `key`.
    pub fn text(&self, key: &RegistryKey<L10nKey>) -> Option<&str> {
        self.pack.l10n.resolve(key).map(L10nKey::as_str)
    }

    /// Display metadata of the element definition named by its stable key.
    pub fn element_meta(&self, key: &str) -> Option<&ElementMeta> {
        let id = self.pack.element_meta.find(key)?;
        self.pack.element_meta.get(id)
    }

    /// Single-line model of the element definition named by its stable key.
    pub fn one_line_model(&self, key: &str) -> Option<&OneLineModelDef> {
        let id = self.pack.one_line_model.find(key)?;
        self.pack.one_line_model.get(id)
    }

    /// 3D model of the element definition named by its stable key.
    pub fn model(&self, key: &str) -> Option<&Model3DDef> {
        let id = self.pack.model.find(key)?;
        self.pack.model.get(id)
    }
}

/// Builds the client's built-in resource pack.
///
/// The tables are keyed like the first behavior pack, so each definition binds
/// its resources by stable key. Building is deterministic: every table is filled
/// in source order and sealed by [`RegistryBuilder`].
pub fn builtin_pack() -> ResourcePack {
    ResourcePack {
        l10n: build_l10n(),
        element_meta: build_element_meta(),
        one_line_model: build_one_line_models(),
        model: build_models(),
    }
}

/// Seals a table whose keys are fixed in this module.
///
/// A duplicate or empty key is a coding error in the built-in pack; failing the
/// first lookup would hide it until a view misses a resource.
fn seal<T>(builder: RegistryBuilder<T>) -> Registry<T> {
    builder
        .finish()
        .expect("built-in resource keys are unique and non-empty")
}

/// Ink colour of the built-in one-line symbols: near-black, so the art reads on
/// the light schematic background.
const SYMBOL_INK: Rgba = Rgba::rgb(32, 32, 32);

/// Stroke width of the built-in one-line symbols, in symbol-local metres.
const SYMBOL_STROKE: f32 = 0.06;

/// Concrete colour of the placeholder model bases.
const CONCRETE: Rgba = Rgba::rgb(150, 152, 148);

/// Painted-steel colour of the placeholder model bodies.
const STEEL: Rgba = Rgba::rgb(108, 120, 132);

/// Copper colour of the visible model terminals.
const COPPER: Rgba = Rgba::rgb(176, 104, 48);

/// Glazed insulator colour of the terminal bushings.
const INSULATOR: Rgba = Rgba::rgb(126, 92, 74);

/// Builds the localization table.
///
/// Every key is the stable key a behavior definition or a UI label refers to;
/// the payload is the default Simplified Chinese text.
fn build_l10n() -> Registry<L10nKey> {
    let mut builder = RegistryBuilder::new();

    // Element display names and descriptions, bound through `element_meta`.
    builder.add("l10n.element.bus.name", L10nKey::from_lit("母线"));
    builder.add(
        "l10n.element.bus.desc",
        L10nKey::from_lit("连接同一电压下各支路的等电位导体。"),
    );
    builder.add("l10n.element.breaker.name", L10nKey::from_lit("断路器"));
    builder.add(
        "l10n.element.breaker.desc",
        L10nKey::from_lit("接通或断开一条支路；断开时以极大电阻近似绝缘。"),
    );
    builder.add("l10n.element.load.name", L10nKey::from_lit("负荷"));
    builder.add(
        "l10n.element.load.desc",
        L10nKey::from_lit("以电阻和电容吸收有功与无功功率的用电设备。"),
    );
    builder.add("l10n.element.generator.name", L10nKey::from_lit("发电机"));
    builder.add(
        "l10n.element.generator.desc",
        L10nKey::from_lit("向电网注入有功功率的同步发电机。"),
    );
    builder.add(
        "l10n.element.generator.star.name",
        L10nKey::from_lit("星形三相发电机"),
    );
    builder.add(
        "l10n.element.generator.star.desc",
        L10nKey::from_lit("三个绕组共用一个内部中性点的三相同步发电机。"),
    );
    builder.add(
        "l10n.element.generator.delta.name",
        L10nKey::from_lit("三角形三相发电机"),
    );
    builder.add(
        "l10n.element.generator.delta.desc",
        L10nKey::from_lit("三个绕组内部首尾相接的三相同步发电机。"),
    );
    builder.add(
        "l10n.element.breaker.3p.name",
        L10nKey::from_lit("三相断路器"),
    );
    builder.add(
        "l10n.element.breaker.3p.desc",
        L10nKey::from_lit("三相同步投切的三极断路器。"),
    );
    builder.add("l10n.element.grounding.name", L10nKey::from_lit("接地线"));
    builder.add(
        "l10n.element.grounding.desc",
        L10nKey::from_lit("通过参数化接地电阻连接公共地的单端口元件。"),
    );
    builder.add(
        "l10n.element.transformer.dyn11.name",
        L10nKey::from_lit("Dyn11 变压器"),
    );
    builder.add(
        "l10n.element.transformer.dyn11.desc",
        L10nKey::from_lit("高压侧三角形、低压侧星形的三相双绕组变压器。"),
    );

    // Line type name and description.
    builder.add("l10n.line.overhead.name", L10nKey::from_lit("架空线路"));
    builder.add(
        "l10n.line.overhead.desc",
        L10nKey::from_lit("具有串联电阻与电感的架空输电线路。"),
    );

    // Terrain preset and tile names.
    builder.add("l10n.preset.flat.name", L10nKey::from_lit("平坦地形"));
    builder.add("l10n.tile.grassland.name", L10nKey::from_lit("草地"));
    builder.add("l10n.tile.water.name", L10nKey::from_lit("水域"));

    // Parameter and tag names referred to by definitions.
    builder.add("l10n.param.breaker.closed", L10nKey::from_lit("闭合"));
    for (key, text) in [
        ("l10n.param.generator.flux", "磁链幅值"),
        ("l10n.param.generator.p", "极对数"),
        ("l10n.param.generator.j", "转子惯量"),
        ("l10n.param.generator.d", "阻尼系数"),
        ("l10n.param.generator.k_g", "调差系数"),
        ("l10n.param.generator.p_m", "机械功率"),
        ("l10n.param.generator.t_max", "最大机械转矩"),
        ("l10n.param.generator.omega_ref", "参考机械角速度"),
        ("l10n.param.generator.freq_weight", "频率权重"),
        ("l10n.param.grounding.resistance", "接地电阻"),
        ("l10n.param.transformer.ratio", "高低压侧线电压比"),
        ("l10n.param.transformer.leakage", "漏抗系数"),
        ("l10n.param.transformer.magnetizing", "励磁电感"),
    ] {
        builder.add(key, L10nKey::from_lit(text));
    }
    builder.add(
        "l10n.tag.device.desc",
        L10nKey::from_lit("可放置为电网设备的元件。"),
    );

    // Symbol and model display names.
    builder.add("l10n.symbol.bus.name", L10nKey::from_lit("母线符号"));
    builder.add("l10n.symbol.breaker.name", L10nKey::from_lit("断路器符号"));
    builder.add("l10n.symbol.load.name", L10nKey::from_lit("负荷符号"));
    builder.add(
        "l10n.symbol.generator.name",
        L10nKey::from_lit("发电机符号"),
    );
    // The `G` inside the generator circle is a text part, not art, so it is an
    // entry like every other label instead of a hard-coded string.
    builder.add("l10n.symbol.generator.glyph", L10nKey::from_lit("G"));
    builder.add(
        "l10n.symbol.generator.star.name",
        L10nKey::from_lit("星形三相发电机符号"),
    );
    builder.add("l10n.symbol.generator.star.glyph", L10nKey::from_lit("Y"));
    builder.add(
        "l10n.symbol.generator.delta.name",
        L10nKey::from_lit("三角形三相发电机符号"),
    );
    builder.add("l10n.symbol.generator.delta.glyph", L10nKey::from_lit("Δ"));
    builder.add(
        "l10n.symbol.breaker.3p.name",
        L10nKey::from_lit("三相断路器符号"),
    );
    builder.add(
        "l10n.symbol.grounding.name",
        L10nKey::from_lit("接地线符号"),
    );
    builder.add(
        "l10n.symbol.transformer.dyn11.name",
        L10nKey::from_lit("Dyn11 变压器符号"),
    );
    builder.add("l10n.model.bus.name", L10nKey::from_lit("母线模型"));
    builder.add("l10n.model.breaker.name", L10nKey::from_lit("断路器模型"));
    builder.add("l10n.model.load.name", L10nKey::from_lit("负荷模型"));
    builder.add("l10n.model.generator.name", L10nKey::from_lit("发电机模型"));
    builder.add(
        "l10n.model.generator.star.name",
        L10nKey::from_lit("星形三相发电机模型"),
    );
    builder.add(
        "l10n.model.generator.delta.name",
        L10nKey::from_lit("三角形三相发电机模型"),
    );
    builder.add(
        "l10n.model.breaker.3p.name",
        L10nKey::from_lit("三相断路器模型"),
    );
    builder.add("l10n.model.grounding.name", L10nKey::from_lit("接地线模型"));
    builder.add(
        "l10n.model.transformer.dyn11.name",
        L10nKey::from_lit("Dyn11 变压器模型"),
    );

    // New-document dialog and wire-tool strings.
    builder.add("l10n.ui.new_document.title", L10nKey::from_lit("新建文档"));
    builder.add("l10n.ui.new_document.pack", L10nKey::from_lit("内容包"));
    builder.add("l10n.ui.new_document.preset", L10nKey::from_lit("地形预设"));
    builder.add("l10n.ui.wire.select", L10nKey::from_lit("请先选择导线"));

    seal(builder)
}

/// Builds the element metadata table, keyed by the stable key of each element
/// definition.
fn build_element_meta() -> Registry<ElementMeta> {
    let mut builder = RegistryBuilder::new();

    let describe = |name: &'static str, desc: &'static str| ElementMeta {
        name: RegistryKey::from_lit(name),
        desc: RegistryKey::from_lit(desc),
    };
    builder.add(
        "element.bus",
        describe("l10n.element.bus.name", "l10n.element.bus.desc"),
    );
    builder.add(
        "element.breaker",
        describe("l10n.element.breaker.name", "l10n.element.breaker.desc"),
    );
    builder.add(
        "element.load",
        describe("l10n.element.load.name", "l10n.element.load.desc"),
    );
    builder.add(
        "element.generator",
        describe("l10n.element.generator.name", "l10n.element.generator.desc"),
    );
    builder.add(
        "element.generator.star",
        describe(
            "l10n.element.generator.star.name",
            "l10n.element.generator.star.desc",
        ),
    );
    builder.add(
        "element.generator.delta",
        describe(
            "l10n.element.generator.delta.name",
            "l10n.element.generator.delta.desc",
        ),
    );
    builder.add(
        "element.breaker.3p",
        describe(
            "l10n.element.breaker.3p.name",
            "l10n.element.breaker.3p.desc",
        ),
    );
    builder.add(
        "element.grounding",
        describe("l10n.element.grounding.name", "l10n.element.grounding.desc"),
    );
    builder.add(
        "element.transformer.dyn11",
        describe(
            "l10n.element.transformer.dyn11.name",
            "l10n.element.transformer.dyn11.desc",
        ),
    );

    seal(builder)
}

/// Anchors shared by every built-in two-terminal symbol.
fn symbol_ports() -> Vec<SymbolPort> {
    vec![
        SymbolPort {
            pos: Vec2::new(-1.0, 0.0),
            direction: Vec2::new(-1.0, 0.0),
        },
        SymbolPort {
            pos: Vec2::new(1.0, 0.0),
            direction: Vec2::new(1.0, 0.0),
        },
    ]
}

/// One stroke of the symbol ink.
fn symbol_stroke(width: f32) -> Option<StrokeStyle> {
    Some(StrokeStyle {
        color: SYMBOL_INK,
        width,
    })
}

/// Builds one fallback symbol from its display list.
///
/// The variant carries no predicate: it is the unconditional last variant, so a
/// symbol is always renderable independent of the element parameters.
fn build_symbol(
    name: &'static str,
    draw_insts: Vec<DrawInst>,
    ports: Vec<SymbolPort>,
) -> OneLineModelDef {
    let port_group: Vec<u16> = (0..ports.len()).map(|index| index as u16).collect();
    let port_group_def: Vec<PortGroupDef> = (0..ports.len())
        .map(|index| PortGroupDef {
            merge_group: index as u16,
        })
        .collect();
    build_symbol_model(
        name,
        vec![make_variant(None, draw_insts, ports)],
        port_group,
        port_group_def,
    )
}

fn build_symbol_model(
    name: &'static str,
    variants: Vec<SymbolVariant>,
    port_group: Vec<u16>,
    port_group_def: Vec<PortGroupDef>,
) -> OneLineModelDef {
    OneLineModelDef {
        name: RegistryKey::from_lit(name),
        variants,
        port_group,
        port_group_def,
    }
}

/// Builds one symbol variant and derives its bounds from its art and anchors.
fn make_variant(
    predicate: Option<Function>,
    draw_insts: Vec<DrawInst>,
    ports: Vec<SymbolPort>,
) -> SymbolVariant {
    let bounds = symbol_bounds(&draw_insts, &ports);
    SymbolVariant {
        predicate,
        shapes: vec![SymbolShape { draw_insts }],
        ports,
        bounds,
    }
}

/// Predicate matching `PortGroupMerged(group)`.
fn port_group_merged_predicate(group: u32) -> Function {
    Function::new(
        FunctionType {
            formal_args: vec![FormalArg {
                typ: Type::Bool,
                source: ParamSource::PortGroupMerged(group),
            }],
            outputs: vec![Type::Bool],
        },
        vec![Inst::Param(0)],
    )
}

fn anchor(pos: Vec2<f32>, direction: Vec2<f32>) -> SymbolPort {
    SymbolPort { pos, direction }
}

/// Stroke lines from one body centre to a set of port anchors.
fn stub_insts(center: Vec2<f32>, ports: &[SymbolPort], mut insts: Vec<DrawInst>) -> Vec<DrawInst> {
    insts.push(DrawInst::BeginPath {
        stroke: symbol_stroke(SYMBOL_STROKE),
        fill: None,
    });
    for port in ports {
        insts.push(DrawInst::MoveTo(center));
        insts.push(DrawInst::LineTo(port.pos));
    }
    insts.push(DrawInst::EndPath);
    insts
}

fn generator_insts(ports: &[SymbolPort], glyph: &'static str) -> Vec<DrawInst> {
    let mut insts = vec![
        DrawInst::Circle {
            centre: Vec2::ZERO,
            radius: 0.4,
            stroke: symbol_stroke(SYMBOL_STROKE),
            fill: None,
        },
        DrawInst::Text {
            pos: Vec2::ZERO,
            size: 0.42,
            align: TextAlign::Center,
            label: TextLabel {
                parts: vec![TextPart::L10n(Str::Static(glyph))],
            },
            color: SYMBOL_INK,
        },
    ];
    insts = stub_insts(Vec2::ZERO, ports, insts);
    insts
}

fn breaker_3p_insts(ports: &[SymbolPort], half_height: f32) -> Vec<DrawInst> {
    let mut insts = vec![
        DrawInst::BeginPath {
            stroke: symbol_stroke(SYMBOL_STROKE),
            fill: None,
        },
        DrawInst::MoveTo(Vec2::new(-0.3, -half_height)),
        DrawInst::LineTo(Vec2::new(0.3, -half_height)),
        DrawInst::LineTo(Vec2::new(0.3, half_height)),
        DrawInst::LineTo(Vec2::new(-0.3, half_height)),
        DrawInst::LineTo(Vec2::new(-0.3, -half_height)),
        DrawInst::EndPath,
    ];
    insts = stub_insts(Vec2::ZERO, ports, insts);
    insts
}

fn transformer_insts(ports: &[SymbolPort]) -> Vec<DrawInst> {
    let mut insts = Vec::new();
    for centre in [Vec2::new(-0.25, 0.0), Vec2::new(0.25, 0.0)] {
        insts.push(DrawInst::Circle {
            centre,
            radius: 0.3,
            stroke: symbol_stroke(SYMBOL_STROKE),
            fill: None,
        });
    }
    stub_insts(Vec2::ZERO, ports, insts)
}

fn grounding_insts(ports: &[SymbolPort]) -> Vec<DrawInst> {
    let mut insts = vec![
        DrawInst::BeginPath {
            stroke: symbol_stroke(SYMBOL_STROKE),
            fill: None,
        },
        DrawInst::MoveTo(Vec2::new(0.0, 1.0)),
        DrawInst::LineTo(Vec2::new(0.0, -0.2)),
        DrawInst::MoveTo(Vec2::new(-0.35, -0.2)),
        DrawInst::LineTo(Vec2::new(0.35, -0.2)),
        DrawInst::MoveTo(Vec2::new(-0.22, -0.36)),
        DrawInst::LineTo(Vec2::new(0.22, -0.36)),
        DrawInst::MoveTo(Vec2::new(-0.1, -0.52)),
        DrawInst::LineTo(Vec2::new(0.1, -0.52)),
        DrawInst::EndPath,
    ];
    let _ = ports;
    insts.push(DrawInst::BeginPath {
        stroke: symbol_stroke(SYMBOL_STROKE),
        fill: None,
    });
    for port in ports {
        insts.push(DrawInst::MoveTo(Vec2::new(0.0, 1.0)));
        insts.push(DrawInst::LineTo(port.pos));
    }
    insts.push(DrawInst::EndPath);
    insts
}

/// Builds the single-line symbol table.
///
/// The placeholder art is deliberately schematic: a bus is a heavy bar, a
/// breaker a square, a load a downward arrow and a generator a circle with `G`.
/// All four end at the shared terminal anchors, so lines meet the art at the same
/// points the definition declares.
fn build_one_line_models() -> Registry<OneLineModelDef> {
    let mut builder = RegistryBuilder::new();

    // Bus: a heavy equipotential bar with a filled end terminal at each anchor.
    builder.add(
        "element.bus",
        build_symbol(
            "l10n.symbol.bus.name",
            vec![
                DrawInst::BeginPath {
                    stroke: symbol_stroke(0.14),
                    fill: None,
                },
                DrawInst::MoveTo(Vec2::new(-1.0, 0.0)),
                DrawInst::LineTo(Vec2::new(1.0, 0.0)),
                DrawInst::EndPath,
                DrawInst::Circle {
                    centre: Vec2::new(-1.0, 0.0),
                    radius: 0.08,
                    stroke: None,
                    fill: Some(SYMBOL_INK),
                },
                DrawInst::Circle {
                    centre: Vec2::new(1.0, 0.0),
                    radius: 0.08,
                    stroke: None,
                    fill: Some(SYMBOL_INK),
                },
            ],
            symbol_ports(),
        ),
    );

    // Breaker: an open square body between two terminal stubs.
    builder.add(
        "element.breaker",
        build_symbol(
            "l10n.symbol.breaker.name",
            vec![
                DrawInst::BeginPath {
                    stroke: symbol_stroke(SYMBOL_STROKE),
                    fill: None,
                },
                DrawInst::MoveTo(Vec2::new(-1.0, 0.0)),
                DrawInst::LineTo(Vec2::new(-0.3, 0.0)),
                DrawInst::MoveTo(Vec2::new(0.3, 0.0)),
                DrawInst::LineTo(Vec2::new(1.0, 0.0)),
                DrawInst::EndPath,
                DrawInst::BeginPath {
                    stroke: symbol_stroke(SYMBOL_STROKE),
                    fill: None,
                },
                DrawInst::MoveTo(Vec2::new(-0.3, -0.3)),
                DrawInst::LineTo(Vec2::new(0.3, -0.3)),
                DrawInst::LineTo(Vec2::new(0.3, 0.3)),
                DrawInst::LineTo(Vec2::new(-0.3, 0.3)),
                DrawInst::LineTo(Vec2::new(-0.3, -0.3)),
                DrawInst::EndPath,
            ],
            symbol_ports(),
        ),
    );

    // Load: a filled downward triangle with two terminal stubs.
    builder.add(
        "element.load",
        build_symbol(
            "l10n.symbol.load.name",
            vec![
                DrawInst::BeginPath {
                    stroke: symbol_stroke(SYMBOL_STROKE),
                    fill: None,
                },
                DrawInst::MoveTo(Vec2::new(-1.0, 0.0)),
                DrawInst::LineTo(Vec2::new(-0.15, 0.0)),
                DrawInst::MoveTo(Vec2::new(0.15, 0.0)),
                DrawInst::LineTo(Vec2::new(1.0, 0.0)),
                DrawInst::EndPath,
                DrawInst::BeginPath {
                    stroke: symbol_stroke(SYMBOL_STROKE),
                    fill: Some(SYMBOL_INK),
                },
                DrawInst::MoveTo(Vec2::new(-0.3, 0.35)),
                DrawInst::LineTo(Vec2::new(0.3, 0.35)),
                DrawInst::LineTo(Vec2::new(0.0, -0.35)),
                DrawInst::LineTo(Vec2::new(-0.3, 0.35)),
                DrawInst::EndPath,
            ],
            symbol_ports(),
        ),
    );

    // Generator: a circle with a `G` label and two terminal stubs.
    builder.add(
        "element.generator",
        build_symbol(
            "l10n.symbol.generator.name",
            vec![
                DrawInst::BeginPath {
                    stroke: symbol_stroke(SYMBOL_STROKE),
                    fill: None,
                },
                DrawInst::MoveTo(Vec2::new(-1.0, 0.0)),
                DrawInst::LineTo(Vec2::new(-0.4, 0.0)),
                DrawInst::MoveTo(Vec2::new(0.4, 0.0)),
                DrawInst::LineTo(Vec2::new(1.0, 0.0)),
                DrawInst::EndPath,
                DrawInst::Circle {
                    centre: Vec2::new(0.0, 0.0),
                    radius: 0.4,
                    stroke: symbol_stroke(SYMBOL_STROKE),
                    fill: None,
                },
                DrawInst::Text {
                    pos: Vec2::new(0.0, 0.0),
                    size: 0.42,
                    align: TextAlign::Center,
                    label: TextLabel {
                        parts: vec![TextPart::L10n(Str::Static("l10n.symbol.generator.glyph"))],
                    },
                    color: SYMBOL_INK,
                },
            ],
            symbol_ports(),
        ),
    );

    // Star generator: phases A/B/C share one port group, the neutral port is a
    // separate group and never merges with them.
    let star_merged_ports = vec![
        anchor(Vec2::new(-1.0, 0.0), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(-1.0, 0.0), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(-1.0, 0.0), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(1.0, 0.0), Vec2::new(1.0, 0.0)),
    ];
    let star_plain_ports = vec![
        anchor(Vec2::new(-1.0, 0.6), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(-1.0, 0.0), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(-1.0, -0.6), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(1.0, 0.0), Vec2::new(1.0, 0.0)),
    ];
    builder.add(
        "element.generator.star",
        build_symbol_model(
            "l10n.symbol.generator.star.name",
            vec![
                make_variant(
                    Some(port_group_merged_predicate(0)),
                    generator_insts(&star_merged_ports, "l10n.symbol.generator.star.glyph"),
                    star_merged_ports.clone(),
                ),
                make_variant(
                    Some(port_group_merged_predicate(1)),
                    generator_insts(&star_plain_ports, "l10n.symbol.generator.star.glyph"),
                    star_plain_ports.clone(),
                ),
                make_variant(
                    None,
                    generator_insts(&star_plain_ports, "l10n.symbol.generator.star.glyph"),
                    star_plain_ports,
                ),
            ],
            vec![0, 0, 0, 1],
            vec![
                PortGroupDef { merge_group: 0 },
                PortGroupDef { merge_group: 1 },
            ],
        ),
    );

    // Delta generator: the three line terminals share one port group.
    let delta_merged_ports = vec![
        anchor(Vec2::new(-1.0, 0.0), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(-1.0, 0.0), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(-1.0, 0.0), Vec2::new(-1.0, 0.0)),
    ];
    let delta_plain_ports = vec![
        anchor(Vec2::new(-1.0, 0.6), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(-1.0, 0.0), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(-1.0, -0.6), Vec2::new(-1.0, 0.0)),
    ];
    builder.add(
        "element.generator.delta",
        build_symbol_model(
            "l10n.symbol.generator.delta.name",
            vec![
                make_variant(
                    Some(port_group_merged_predicate(0)),
                    generator_insts(&delta_merged_ports, "l10n.symbol.generator.delta.glyph"),
                    delta_merged_ports,
                ),
                make_variant(
                    None,
                    generator_insts(&delta_plain_ports, "l10n.symbol.generator.delta.glyph"),
                    delta_plain_ports,
                ),
            ],
            vec![0, 0, 0],
            vec![PortGroupDef { merge_group: 0 }],
        ),
    );

    // Three-phase breaker: three inputs share group 0 and three outputs share
    // group 1; both groups belong to the same merge group.
    let breaker_plain_ports = vec![
        anchor(Vec2::new(-1.0, 0.5), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(-1.0, 0.0), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(-1.0, -0.5), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(1.0, 0.5), Vec2::new(1.0, 0.0)),
        anchor(Vec2::new(1.0, 0.0), Vec2::new(1.0, 0.0)),
        anchor(Vec2::new(1.0, -0.5), Vec2::new(1.0, 0.0)),
    ];
    let breaker_merged_ports = vec![
        anchor(Vec2::new(-1.0, 0.0), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(-1.0, 0.0), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(-1.0, 0.0), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(1.0, 0.0), Vec2::new(1.0, 0.0)),
        anchor(Vec2::new(1.0, 0.0), Vec2::new(1.0, 0.0)),
        anchor(Vec2::new(1.0, 0.0), Vec2::new(1.0, 0.0)),
    ];
    builder.add(
        "element.breaker.3p",
        build_symbol_model(
            "l10n.symbol.breaker.3p.name",
            vec![
                make_variant(
                    Some(port_group_merged_predicate(0)),
                    breaker_3p_insts(&breaker_merged_ports, 0.3),
                    breaker_merged_ports,
                ),
                make_variant(
                    None,
                    breaker_3p_insts(&breaker_plain_ports, 0.65),
                    breaker_plain_ports,
                ),
            ],
            vec![0, 0, 0, 1, 1, 1],
            vec![
                PortGroupDef { merge_group: 0 },
                PortGroupDef { merge_group: 0 },
            ],
        ),
    );

    // Grounding wire: one port, no merge variant needed.
    let grounding_ports = vec![anchor(Vec2::new(0.0, 1.0), Vec2::new(0.0, 1.0))];
    builder.add(
        "element.grounding",
        build_symbol_model(
            "l10n.symbol.grounding.name",
            vec![make_variant(
                None,
                grounding_insts(&grounding_ports),
                grounding_ports,
            )],
            vec![0],
            vec![PortGroupDef { merge_group: 0 }],
        ),
    );

    // Dyn11 transformer: high-voltage and low-voltage phase groups share one
    // merge group, while the neutral port is its own port group and merge
    // group.
    let transformer_plain_ports = vec![
        anchor(Vec2::new(-1.0, 0.6), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(-1.0, 0.0), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(-1.0, -0.6), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(1.0, 0.6), Vec2::new(1.0, 0.0)),
        anchor(Vec2::new(1.0, 0.0), Vec2::new(1.0, 0.0)),
        anchor(Vec2::new(1.0, -0.6), Vec2::new(1.0, 0.0)),
        anchor(Vec2::new(1.0, -1.2), Vec2::new(1.0, 0.0)),
    ];
    let transformer_merged_ports = vec![
        anchor(Vec2::new(-1.0, 0.0), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(-1.0, 0.0), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(-1.0, 0.0), Vec2::new(-1.0, 0.0)),
        anchor(Vec2::new(1.0, 0.0), Vec2::new(1.0, 0.0)),
        anchor(Vec2::new(1.0, 0.0), Vec2::new(1.0, 0.0)),
        anchor(Vec2::new(1.0, 0.0), Vec2::new(1.0, 0.0)),
        anchor(Vec2::new(1.0, -1.2), Vec2::new(1.0, 0.0)),
    ];
    builder.add(
        "element.transformer.dyn11",
        build_symbol_model(
            "l10n.symbol.transformer.dyn11.name",
            vec![
                make_variant(
                    Some(port_group_merged_predicate(0)),
                    transformer_insts(&transformer_merged_ports),
                    transformer_merged_ports,
                ),
                make_variant(
                    Some(port_group_merged_predicate(2)),
                    transformer_insts(&transformer_plain_ports),
                    transformer_plain_ports.clone(),
                ),
                make_variant(
                    None,
                    transformer_insts(&transformer_plain_ports),
                    transformer_plain_ports,
                ),
            ],
            vec![0, 0, 0, 1, 1, 1, 2],
            vec![
                PortGroupDef { merge_group: 0 },
                PortGroupDef { merge_group: 0 },
                PortGroupDef { merge_group: 1 },
            ],
        ),
    );

    seal(builder)
}

/// Bounding rectangle of a display list and its anchors.
///
/// Path points and circle extents enter exactly; a text anchor enters with a
/// conservative square of its cap height because the renderer measures the real
/// glyph box with the host font. Strokes are not widened by half their width:
/// the half-width is far below the hit-test tolerance.
fn symbol_bounds(draw_insts: &[DrawInst], ports: &[SymbolPort]) -> Rect {
    let mut bounds = Rect::EMPTY;
    let mut include = |point: Vec2<f32>| {
        bounds.min = Vec2::new(bounds.min.x.min(point.x), bounds.min.y.min(point.y));
        bounds.max = Vec2::new(bounds.max.x.max(point.x), bounds.max.y.max(point.y));
    };
    for inst in draw_insts {
        match inst {
            DrawInst::BeginPath { .. } | DrawInst::EndPath => {}
            DrawInst::MoveTo(point) | DrawInst::LineTo(point) => include(*point),
            DrawInst::Circle { centre, radius, .. } => {
                include(Vec2::new(centre.x - radius, centre.y - radius));
                include(Vec2::new(centre.x + radius, centre.y + radius));
            }
            DrawInst::Text { pos, size, .. } => {
                include(Vec2::new(pos.x - size, pos.y - size));
                include(Vec2::new(pos.x + size, pos.y + size));
            }
        }
    }
    for port in ports {
        include(port.pos);
    }
    bounds
}

/// Builds the 3D model table.
fn build_models() -> Registry<Model3DDef> {
    let mut builder = RegistryBuilder::new();
    builder.add("element.bus", bus_model());
    builder.add("element.breaker", breaker_model());
    builder.add("element.load", load_model());
    builder.add("element.generator", generator_model());
    builder.add(
        "element.generator.star",
        generator_multi_model("l10n.model.generator.star.name", 4),
    );
    builder.add(
        "element.generator.delta",
        generator_multi_model("l10n.model.generator.delta.name", 3),
    );
    builder.add("element.breaker.3p", breaker_3p_model());
    builder.add("element.grounding", grounding_model());
    builder.add("element.transformer.dyn11", transformer_model());
    seal(builder)
}

/// Spreads `count` roof terminals across the roof and returns their anchors.
fn roof_terminals(shapes: &mut Vec<ModelShape>, count: usize, roof: f32) -> Vec<ModelPort> {
    (0..count)
        .map(|index| {
            let x = if count <= 1 {
                0.0
            } else {
                -0.9 + 1.8 * index as f32 / (count - 1) as f32
            };
            roof_terminal(shapes, x, roof)
        })
        .collect()
}

fn generator_multi_model(name: &'static str, port_count: usize) -> Model3DDef {
    let mut shapes = vec![
        ModelShape::Box {
            center: Vec3::new(0.0, 0.0, 0.1),
            size: Vec3::new(1.8, 1.4, 0.2),
            color: CONCRETE,
        },
        ModelShape::Cylinder {
            base: Vec3::new(0.0, 0.0, 0.2),
            radius: 0.8,
            height: 1.6,
            color: STEEL,
        },
    ];
    let ports = roof_terminals(&mut shapes, port_count, 1.8);
    build_model(name, shapes, ports)
}

fn breaker_3p_model() -> Model3DDef {
    let mut shapes = vec![
        ModelShape::Box {
            center: Vec3::new(0.0, 0.0, 0.05),
            size: Vec3::new(2.0, 1.2, 0.1),
            color: CONCRETE,
        },
        ModelShape::Box {
            center: Vec3::new(0.0, 0.0, 0.7),
            size: Vec3::new(1.8, 0.9, 1.2),
            color: STEEL,
        },
    ];
    let ports = roof_terminals(&mut shapes, 6, 1.3);
    build_model("l10n.model.breaker.3p.name", shapes, ports)
}

fn grounding_model() -> Model3DDef {
    let mut shapes = vec![
        ModelShape::Box {
            center: Vec3::new(0.0, 0.0, 0.05),
            size: Vec3::new(0.7, 0.7, 0.1),
            color: CONCRETE,
        },
        ModelShape::Box {
            center: Vec3::new(0.0, 0.0, 0.55),
            size: Vec3::new(0.5, 0.5, 0.9),
            color: STEEL,
        },
    ];
    let ports = roof_terminals(&mut shapes, 1, 1.0);
    build_model("l10n.model.grounding.name", shapes, ports)
}

fn transformer_model() -> Model3DDef {
    let mut shapes = vec![
        ModelShape::Box {
            center: Vec3::new(0.0, 0.0, 0.05),
            size: Vec3::new(2.3, 1.3, 0.1),
            color: CONCRETE,
        },
        ModelShape::Box {
            center: Vec3::new(0.0, 0.0, 0.75),
            size: Vec3::new(2.0, 1.0, 1.3),
            color: STEEL,
        },
    ];
    let ports = roof_terminals(&mut shapes, 7, 1.4);
    build_model("l10n.model.transformer.dyn11.name", shapes, ports)
}

/// Mounts a terminal on the roof of a body: an insulator bushing carrying a
/// copper terminal head, whose exposed outer face is the attachment point.
///
/// The bushing starts below the roof and the head overlaps the bushing, so the
/// assembly is visibly attached to the body. The anchor leaves along `±x`,
/// away from the body axis.
fn roof_terminal(shapes: &mut Vec<ModelShape>, x: f32, roof: f32) -> ModelPort {
    const BUSHING_HEIGHT: f32 = 0.32;
    const HEAD_HEIGHT: f32 = 0.12;
    const HEAD_SIZE: Vec3<f32> = Vec3::new(0.28, 0.22, HEAD_HEIGHT);
    const EMBED: f32 = 0.03;
    let head_bottom = roof + BUSHING_HEIGHT - EMBED;
    let head_center = Vec3::new(x, 0.0, head_bottom + HEAD_HEIGHT * 0.5);
    shapes.push(ModelShape::Cylinder {
        base: Vec3::new(x, 0.0, roof - EMBED),
        radius: 0.11,
        height: BUSHING_HEIGHT,
        color: INSULATOR,
    });
    shapes.push(ModelShape::Box {
        center: head_center,
        size: HEAD_SIZE,
        color: COPPER,
    });
    let outward = if x < 0.0 { -1.0 } else { 1.0 };
    ModelPort {
        position: Vec3::new(x + outward * HEAD_SIZE.x * 0.5, 0.0, head_center.z),
        normal: Vec3::new(outward, 0.0, 0.0),
        direction: Vec3::new(outward, 0.0, 0.0),
    }
}

/// Clamps the end of the bus bar and returns the attachment point on the
/// clamp's outer face.
fn bus_clamp(shapes: &mut Vec<ModelShape>, x: f32) -> ModelPort {
    const SIZE: Vec3<f32> = Vec3::new(0.16, 0.30, 0.22);
    let outward = if x < 0.0 { -1.0 } else { 1.0 };
    shapes.push(ModelShape::Box {
        center: Vec3::new(x, 0.0, 2.05),
        size: SIZE,
        color: COPPER,
    });
    ModelPort {
        position: Vec3::new(x + outward * SIZE.x * 0.5, 0.0, 2.05),
        normal: Vec3::new(outward, 0.0, 0.0),
        direction: Vec3::new(outward, 0.0, 0.0),
    }
}

/// Assembles a model from its primitives and ports.
///
/// `external_ports` lists the port definitions in terminal order, which is also
/// the order of `ElementDef::ports`; the placeholder content has no waypoints,
/// so `waypoint_ports` stays empty. Bounds are derived from the primitives and
/// the port positions.
fn build_model(
    name: &'static str,
    primitives: Vec<ModelShape>,
    ports: Vec<ModelPort>,
) -> Model3DDef {
    let external_ports = (0..ports.len())
        .map(|index| ModelPortId::new(index as u16))
        .collect();
    let bounds = model_bounds(&primitives, &ports);
    Model3DDef {
        name: RegistryKey::from_lit(name),
        primitives,
        port_defs: ports,
        external_ports,
        waypoint_ports: Vec::new(),
        bounds,
    }
}

/// Bounding box of a model's primitives and attachment points.
///
/// Cylinders contribute the four side extents at both elevations, so the box
/// contains the whole body rather than just its axis.
fn model_bounds(primitives: &[ModelShape], ports: &[ModelPort]) -> BoundingBox {
    let mut bounds = BoundingBox::EMPTY;
    for primitive in primitives {
        match primitive {
            ModelShape::Extrude {
                outline,
                base,
                height,
                ..
            } => {
                for point in outline {
                    bounds.union_point(Vec3::new(point.x, point.y, *base));
                    bounds.union_point(Vec3::new(point.x, point.y, base + height));
                }
            }
            ModelShape::Box { center, size, .. } => {
                let half = size.scale(0.5);
                for x in [-1.0, 1.0] {
                    for y in [-1.0, 1.0] {
                        for z in [-1.0, 1.0] {
                            bounds.union_point(Vec3::new(
                                center.x + x * half.x,
                                center.y + y * half.y,
                                center.z + z * half.z,
                            ));
                        }
                    }
                }
            }
            ModelShape::Cylinder {
                base,
                radius,
                height,
                ..
            } => {
                for x in [-1.0, 1.0] {
                    for y in [-1.0, 1.0] {
                        bounds.union_point(Vec3::new(
                            base.x + x * radius,
                            base.y + y * radius,
                            base.z,
                        ));
                        bounds.union_point(Vec3::new(
                            base.x + x * radius,
                            base.y + y * radius,
                            base.z + height,
                        ));
                    }
                }
            }
            ModelShape::Line { from, to, .. } => {
                bounds.union_point(*from);
                bounds.union_point(*to);
            }
        }
    }
    for port in ports {
        bounds.union_point(port.position);
    }
    bounds
}

/// Bus model: a bus bar on two post insulators, with a clamp at each bar end.
fn bus_model() -> Model3DDef {
    let mut shapes = vec![
        ModelShape::Cylinder {
            base: Vec3::new(-0.9, 0.0, 0.0),
            radius: 0.12,
            height: 2.0,
            color: CONCRETE,
        },
        ModelShape::Cylinder {
            base: Vec3::new(0.9, 0.0, 0.0),
            radius: 0.12,
            height: 2.0,
            color: CONCRETE,
        },
        ModelShape::Box {
            center: Vec3::new(0.0, 0.0, 2.05),
            size: Vec3::new(2.4, 0.22, 0.12),
            color: STEEL,
        },
    ];
    let left = bus_clamp(&mut shapes, -1.16);
    let right = bus_clamp(&mut shapes, 1.16);
    build_model("l10n.model.bus.name", shapes, vec![left, right])
}

/// Breaker model: a steel body on a concrete pad, with roof terminals.
fn breaker_model() -> Model3DDef {
    let mut shapes = vec![
        ModelShape::Box {
            center: Vec3::new(0.0, 0.0, 0.05),
            size: Vec3::new(1.4, 1.0, 0.1),
            color: CONCRETE,
        },
        ModelShape::Box {
            center: Vec3::new(0.0, 0.0, 0.65),
            size: Vec3::new(1.0, 0.7, 1.1),
            color: STEEL,
        },
    ];
    let left = roof_terminal(&mut shapes, -0.3, 1.2);
    let right = roof_terminal(&mut shapes, 0.3, 1.2);
    build_model("l10n.model.breaker.name", shapes, vec![left, right])
}

/// Load model: a compact steel cabinet on a pad, with roof terminals.
fn load_model() -> Model3DDef {
    let mut shapes = vec![
        ModelShape::Box {
            center: Vec3::new(0.0, 0.0, 0.05),
            size: Vec3::new(0.8, 0.8, 0.1),
            color: CONCRETE,
        },
        ModelShape::Box {
            center: Vec3::new(0.0, 0.0, 0.65),
            size: Vec3::new(0.7, 0.7, 1.1),
            color: STEEL,
        },
    ];
    let left = roof_terminal(&mut shapes, -0.25, 1.2);
    let right = roof_terminal(&mut shapes, 0.25, 1.2);
    build_model("l10n.model.load.name", shapes, vec![left, right])
}

/// Generator model: a cylindrical stator on a slab, with roof terminals inside
/// the rim of the stator top.
fn generator_model() -> Model3DDef {
    let mut shapes = vec![
        ModelShape::Box {
            center: Vec3::new(0.0, 0.0, 0.1),
            size: Vec3::new(1.6, 1.4, 0.2),
            color: CONCRETE,
        },
        ModelShape::Cylinder {
            base: Vec3::new(0.0, 0.0, 0.2),
            radius: 0.8,
            height: 1.8,
            color: STEEL,
        },
    ];
    let left = roof_terminal(&mut shapes, -0.5, 2.0);
    let right = roof_terminal(&mut shapes, 0.5, 2.0);
    build_model("l10n.model.generator.name", shapes, vec![left, right])
}

#[cfg(test)]
mod tests {
    use ccineud_common::content::{BuiltinContent, ContentSource};
    use ccineud_common::math::Vec3;
    use ccineud_common::registry::model::{Model3DDef, ModelShape};
    use ccineud_common::registry::symbol::{DrawInst, SymbolVariant};
    use ccineud_common::registry::{BehaviorPack, L10nKey, RegistryKey};
    use ccineud_util::math::Vec2;

    use super::{builtin_pack, Resources};
    use crate::schematic::merge::{model_binding_error, select_variant, variant_matches_merge};

    fn builtin_behavior() -> BehaviorPack {
        BuiltinContent::new()
            .build()
            .expect("the built-in behavior pack builds")
    }

    fn resources() -> Resources {
        Resources::new(builtin_pack())
    }

    #[test]
    fn every_element_definition_binds_metadata_symbol_and_model() {
        let resources = resources();
        let behavior = builtin_behavior();
        for key in behavior.element_def.keys() {
            let meta = resources
                .element_meta(key)
                .unwrap_or_else(|| panic!("element `{key}` has no metadata"));
            assert!(
                resources
                    .text(&meta.name)
                    .is_some_and(|text| !text.is_empty()),
                "element `{key}` has no localized name"
            );
            assert!(
                resources
                    .text(&meta.desc)
                    .is_some_and(|text| !text.is_empty()),
                "element `{key}` has no localized description"
            );
            assert!(
                resources.one_line_model(key).is_some(),
                "element `{key}` has no symbol"
            );
            assert!(
                resources.model(key).is_some(),
                "element `{key}` has no model"
            );
        }
    }

    #[test]
    fn builtin_one_line_models_bind_port_groups_and_align_merged_variants() {
        let resources = resources();
        let behavior = builtin_behavior();
        for (id, definition) in behavior.element_def.iter() {
            let key = behavior
                .element_def
                .key_of(id)
                .expect("a definition handle has a key");
            let model = resources
                .one_line_model(key)
                .unwrap_or_else(|| panic!("element `{key}` has no single-line model"));
            assert_eq!(
                model_binding_error(definition.ports.len(), Some(model)),
                None,
                "element `{key}` has an incomplete single-line model binding"
            );
            let params: Vec<_> = definition
                .params
                .iter()
                .map(|param| param.default.clone())
                .collect();
            let variant = select_variant(&resources, key, &params, |_| true)
                .unwrap_or_else(|| panic!("element `{key}` selects no variant when merged"));
            assert!(
                variant_matches_merge(model, variant, |_| true),
                "element `{key}` selects a variant that does not align merged port groups"
            );
        }

        let expected = [
            ("element.generator.star", vec![0, 0, 0, 1], vec![0, 1]),
            ("element.generator.delta", vec![0, 0, 0], vec![0]),
            ("element.breaker.3p", vec![0, 0, 0, 1, 1, 1], vec![0, 0]),
            ("element.grounding", vec![0], vec![0]),
            (
                "element.transformer.dyn11",
                vec![0, 0, 0, 1, 1, 1, 2],
                vec![0, 0, 1],
            ),
        ];
        for (key, port_group, merge_groups) in expected {
            let model = resources
                .one_line_model(key)
                .unwrap_or_else(|| panic!("missing `{key}`"));
            assert_eq!(model.port_group, port_group, "port groups of `{key}`");
            assert_eq!(
                model
                    .port_group_def
                    .iter()
                    .map(|group| group.merge_group)
                    .collect::<Vec<_>>(),
                merge_groups,
                "merge groups of `{key}`"
            );
        }
    }

    #[test]
    fn symbol_fallback_variants_have_one_anchor_per_definition_port() {
        let resources = resources();
        let behavior = builtin_behavior();
        for (id, definition) in behavior.element_def.iter() {
            let key = behavior
                .element_def
                .key_of(id)
                .expect("a definition handle has a key");
            let symbol = resources
                .one_line_model(key)
                .unwrap_or_else(|| panic!("element `{key}` has no symbol"));
            assert!(
                !symbol.variants.is_empty(),
                "symbol `{key}` has at least one variant"
            );
            let variant = symbol
                .variants
                .last()
                .expect("a symbol has at least one variant");
            assert!(
                variant.predicate.is_none(),
                "the last variant of `{key}` must be the unconditional fallback"
            );
            for variant in &symbol.variants {
                assert_eq!(
                    variant.ports.len(),
                    definition.ports.len(),
                    "symbol `{key}` declares one anchor per external port"
                );
            }
            assert_eq!(
                symbol.port_group.len(),
                definition.ports.len(),
                "symbol `{key}` maps one port group per external port"
            );
            assert!(symbol
                .port_group
                .iter()
                .all(|group| usize::from(*group) < symbol.port_group_def.len()));
        }
    }

    #[test]
    fn symbol_bounds_contain_every_shape_point_circle_extent_and_anchor() {
        let resources = resources();
        let behavior = builtin_behavior();
        for key in behavior.element_def.keys() {
            let symbol = resources
                .one_line_model(key)
                .unwrap_or_else(|| panic!("element `{key}` has no symbol"));
            for variant in &symbol.variants {
                for point in variant_points(variant) {
                    assert!(
                        variant.bounds.contains(point),
                        "symbol `{key}` bounds {:?} miss {point:?}",
                        variant.bounds
                    );
                }
            }
        }
    }

    #[test]
    fn model_ports_match_the_definition_and_bounds_cover_the_geometry() {
        let resources = resources();
        let behavior = builtin_behavior();
        for (id, definition) in behavior.element_def.iter() {
            let key = behavior
                .element_def
                .key_of(id)
                .expect("a definition handle has a key");
            let model = resources
                .model(key)
                .unwrap_or_else(|| panic!("element `{key}` has no model"));
            assert_eq!(
                model.external_ports.len(),
                definition.ports.len(),
                "model `{key}` declares one external port per definition port"
            );
            for port in &model.external_ports {
                assert!(
                    usize::from(port.index()) < model.port_defs.len(),
                    "model `{key}` references missing model port {}",
                    port.index()
                );
            }
            for point in model_points(model) {
                assert!(
                    model.bounds.contains(point),
                    "model `{key}` bounds {:?} miss {point:?}",
                    model.bounds
                );
            }
            for port in &model.external_ports {
                let position = model.port_defs[usize::from(port.index())].position;
                assert!(
                    model.bounds.contains(position),
                    "model `{key}` bounds {:?} miss external port {position:?}",
                    model.bounds
                );
                assert!(
                    model.primitives.iter().any(|primitive| match primitive {
                        ModelShape::Box { center, size, .. } => {
                            on_box_face(position, *center, *size)
                        }
                        _ => false,
                    }),
                    "model `{key}` external port {position:?} is not on a terminal face"
                );
            }
        }
    }

    /// Whether `point` lies on the boundary of a box, within a small tolerance.
    fn on_box_face(point: Vec3<f32>, center: Vec3<f32>, size: Vec3<f32>) -> bool {
        const EPSILON: f32 = 1e-4;
        let half = size.scale(0.5);
        let offset = Vec3::new(
            (point.x - center.x).abs(),
            (point.y - center.y).abs(),
            (point.z - center.z).abs(),
        );
        let inside = offset.x <= half.x + EPSILON
            && offset.y <= half.y + EPSILON
            && offset.z <= half.z + EPSILON;
        let on_face = (offset.x - half.x).abs() <= EPSILON
            || (offset.y - half.y).abs() <= EPSILON
            || (offset.z - half.z).abs() <= EPSILON;
        inside && on_face
    }

    #[test]
    fn every_behavior_localization_reference_resolves() {
        let resources = resources();
        let behavior = builtin_behavior();

        for (id, tag) in behavior.tag.iter() {
            let key = behavior.tag.key_of(id).expect("a tag handle has a key");
            assert!(
                resources.text(&tag.desc).is_some(),
                "tag `{key}` has no localized description"
            );
        }
        for (_, tile) in behavior.tiles.iter() {
            assert!(
                resources.text(&tile.def.display_name).is_some(),
                "tile `{}` has no localized name",
                tile.key
            );
        }
        for (id, preset) in behavior.map_preset.iter() {
            let key = behavior
                .map_preset
                .key_of(id)
                .expect("a preset handle has a key");
            assert!(
                resources.text(&preset.name).is_some(),
                "preset `{key}` has no localized name"
            );
        }
        for (id, line) in behavior.line_def.iter() {
            let key = behavior
                .line_def
                .key_of(id)
                .expect("a line handle has a key");
            assert!(
                resources
                    .text(&line.name)
                    .is_some_and(|text| !text.is_empty()),
                "line `{key}` has no localized name"
            );
            assert!(
                resources
                    .text(&line.desc)
                    .is_some_and(|text| !text.is_empty()),
                "line `{key}` has no localized description"
            );
        }
    }

    #[test]
    fn a_missing_localization_entry_resolves_to_none() {
        let resources = resources();
        let missing = RegistryKey::<L10nKey>::from_lit("l10n.missing.entry");
        assert_eq!(resources.text(&missing), None);
    }

    #[test]
    fn the_builtin_pack_is_keyed_like_the_behavior_pack() {
        let resources = resources();
        let behavior = builtin_behavior();
        let first = builtin_pack();
        let second = builtin_pack();

        for key in behavior.element_def.keys() {
            assert!(first.element_meta.find(key).is_some(), "meta `{key}`");
            assert!(first.one_line_model.find(key).is_some(), "symbol `{key}`");
            assert!(first.model.find(key).is_some(), "model `{key}`");
        }
        assert_eq!(
            first.one_line_model.keys().collect::<Vec<_>>(),
            second.one_line_model.keys().collect::<Vec<_>>(),
            "symbol keys are stable across builds"
        );
        assert_eq!(
            first.model.keys().collect::<Vec<_>>(),
            second.model.keys().collect::<Vec<_>>(),
            "model keys are stable across builds"
        );
        assert_eq!(
            first.l10n.keys().collect::<Vec<_>>(),
            second.l10n.keys().collect::<Vec<_>>(),
            "localization keys are stable across builds"
        );
        assert!(resources
            .pack()
            .one_line_model
            .find("element.bus")
            .is_some());
    }

    /// Every point one variant's display list can paint, plus its anchors.
    fn variant_points(variant: &SymbolVariant) -> Vec<Vec2<f32>> {
        let mut points = Vec::new();
        for shape in &variant.shapes {
            for inst in &shape.draw_insts {
                match inst {
                    DrawInst::BeginPath { .. } | DrawInst::EndPath => {}
                    DrawInst::MoveTo(point) | DrawInst::LineTo(point) => {
                        points.push(*point);
                    }
                    DrawInst::Circle { centre, radius, .. } => {
                        points.push(Vec2::new(centre.x - radius, centre.y));
                        points.push(Vec2::new(centre.x + radius, centre.y));
                        points.push(Vec2::new(centre.x, centre.y - radius));
                        points.push(Vec2::new(centre.x, centre.y + radius));
                    }
                    DrawInst::Text { pos, .. } => points.push(*pos),
                }
            }
        }
        for port in &variant.ports {
            points.push(port.pos);
        }
        points
    }

    /// Every corner or endpoint a model can paint.
    fn model_points(model: &Model3DDef) -> Vec<Vec3<f32>> {
        let mut points = Vec::new();
        for primitive in &model.primitives {
            match primitive {
                ModelShape::Extrude {
                    outline,
                    base,
                    height,
                    ..
                } => {
                    for point in outline {
                        points.push(Vec3::new(point.x, point.y, *base));
                        points.push(Vec3::new(point.x, point.y, base + height));
                    }
                }
                ModelShape::Box { center, size, .. } => {
                    let half = size.scale(0.5);
                    for x in [-1.0, 1.0] {
                        for y in [-1.0, 1.0] {
                            for z in [-1.0, 1.0] {
                                points.push(Vec3::new(
                                    center.x + x * half.x,
                                    center.y + y * half.y,
                                    center.z + z * half.z,
                                ));
                            }
                        }
                    }
                }
                ModelShape::Cylinder {
                    base,
                    radius,
                    height,
                    ..
                } => {
                    for x in [-1.0, 1.0] {
                        for y in [-1.0, 1.0] {
                            points.push(Vec3::new(
                                base.x + x * radius,
                                base.y + y * radius,
                                base.z,
                            ));
                            points.push(Vec3::new(
                                base.x + x * radius,
                                base.y + y * radius,
                                base.z + height,
                            ));
                        }
                    }
                }
                ModelShape::Line { from, to, .. } => {
                    points.push(*from);
                    points.push(*to);
                }
            }
        }
        points
    }
}
