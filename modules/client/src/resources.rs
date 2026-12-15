//! The client-owned resource pack and its built-in art.
//!
//! The resource pack is not part of the world and never reaches main. It is
//! replaced as a whole when the host reloads resources; lookups borrow from the
//! current pack and the view never keeps a borrow across frames.
//!
//! [`builtin_pack`] builds the pack the client ships with. It covers every key of
//! the first behavior pack: element metadata, one-line symbols and placeholder
//! models for `element.bus`, `element.breaker`, `element.load` and
//! `element.generator`, the localization entries their definitions refer to, and
//! the strings the new-document dialog and the wire tool need. Keys added by
//! another content pack resolve to `None`; the views then fall back to
//! placeholders instead of panicking.
//!
//! Art conventions: symbols live in the schematic plane (x along the conductor,
//! y up), are about two metres wide and put the two port anchors at `(-1, 0)`
//! and `(1, 0)`. Models live in model-local metres (x along the conductor, y
//! depth, z up) with the origin on the ground under the body; their visible
//! terminals are solid assemblies mounted on the body, and each external-port
//! anchor is a point on the exposed face of its terminal. Symbol and model
//! bounds are computed from the geometry, so a hit box or camera fit never
//! falls behind the art.

use ccineud_common::math::{BoundingBox, Vec3};
use ccineud_common::registry::element::ElementMeta;
use ccineud_common::registry::model::{Model3DDef, ModelPort, ModelPortId, ModelShape};
use ccineud_common::registry::symbol::{
    DrawInst, OneLineSymbolDef, StrokeStyle, SymbolPort, SymbolShape, SymbolVariant, TextAlign,
    TextLabel, TextPart,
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

    /// Single-line symbol of the element definition named by its stable key.
    pub fn symbol(&self, key: &str) -> Option<&OneLineSymbolDef> {
        let id = self.pack.symbol.find(key)?;
        self.pack.symbol.get(id)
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
        symbol: build_symbols(),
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
    builder.add("l10n.model.bus.name", L10nKey::from_lit("母线模型"));
    builder.add("l10n.model.breaker.name", L10nKey::from_lit("断路器模型"));
    builder.add("l10n.model.load.name", L10nKey::from_lit("负荷模型"));
    builder.add("l10n.model.generator.name", L10nKey::from_lit("发电机模型"));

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

    seal(builder)
}

/// Anchors shared by every built-in symbol.
///
/// Port 0 is in phase group 0 and port 1 in phase group 1: they are the two
/// opposite sides of the device, and schematic merging must never collapse them
/// into one connection. The art is single-conductor placeholder content, so both
/// priorities are zero.
fn symbol_ports() -> Vec<SymbolPort> {
    vec![
        SymbolPort {
            pos: Vec2::new(-1.0, 0.0),
            direction: Vec2::new(-1.0, 0.0),
            phase_group: 0,
            phase_group_port_priority: 0,
        },
        SymbolPort {
            pos: Vec2::new(1.0, 0.0),
            direction: Vec2::new(1.0, 0.0),
            phase_group: 1,
            phase_group_port_priority: 0,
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
) -> OneLineSymbolDef {
    let bounds = symbol_bounds(&draw_insts, &ports);
    OneLineSymbolDef {
        name: RegistryKey::from_lit(name),
        variants: vec![SymbolVariant {
            predicate: None,
            shapes: vec![SymbolShape { draw_insts }],
            ports,
            bounds,
        }],
    }
}

/// Builds the single-line symbol table.
///
/// The placeholder art is deliberately schematic: a bus is a heavy bar, a
/// breaker a square, a load a downward arrow and a generator a circle with `G`.
/// All four end at the shared terminal anchors, so lines meet the art at the same
/// points the definition declares.
fn build_symbols() -> Registry<OneLineSymbolDef> {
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
    seal(builder)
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
                resources.symbol(key).is_some(),
                "element `{key}` has no symbol"
            );
            assert!(
                resources.model(key).is_some(),
                "element `{key}` has no model"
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
                .symbol(key)
                .unwrap_or_else(|| panic!("element `{key}` has no symbol"));
            assert_eq!(
                symbol.variants.len(),
                1,
                "symbol `{key}` has one unconditional placeholder variant"
            );
            let variant = symbol
                .variants
                .last()
                .expect("a symbol has at least one variant");
            assert!(
                variant.predicate.is_none(),
                "the last variant of `{key}` must be the unconditional fallback"
            );
            assert_eq!(
                variant.ports.len(),
                definition.ports.len(),
                "symbol `{key}` declares one anchor per external port"
            );
        }
    }

    #[test]
    fn symbol_bounds_contain_every_shape_point_circle_extent_and_anchor() {
        let resources = resources();
        let behavior = builtin_behavior();
        for key in behavior.element_def.keys() {
            let symbol = resources
                .symbol(key)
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
            assert!(first.symbol.find(key).is_some(), "symbol `{key}`");
            assert!(first.model.find(key).is_some(), "model `{key}`");
        }
        assert_eq!(
            first.symbol.keys().collect::<Vec<_>>(),
            second.symbol.keys().collect::<Vec<_>>(),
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
        assert!(resources.pack().symbol.find("element.bus").is_some());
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
