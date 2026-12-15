//! Element definitions of the first content pack.
//!
//! Every definition wires electrical primitives through internal networks and
//! exposes them as external connection groups. Expression formal arguments are
//! bound to the definition's own [`crate::registry::param::ParamDef`] indices, so
//! main can evaluate them when an instance is placed and when a parameter changes.
//!
//! A building is an element definition with no ports and no primitives; that is
//! why there is no separate map-object definition kind.
//!
//! Element display names, descriptions, symbols and 3D models live in the
//! client's resource pack under the same stable key as the definition; this
//! builder does not produce them.
//!
//! Output columns are declared by definitions but the skeleton defines none yet
//! (`doc/todo.md`).

use std::collections::HashSet;

use crate::expression::{FormalArg, Function, FunctionType, Inst, ParamSource, Type, Value};
use crate::math::{BoundingBox, Vec3};
use crate::registry::element::{ElementDef, ElementPrimitive, GeneratorArgs, InternalNet, PortDef};
use crate::registry::param::ParamDef;
use crate::registry::tag::{TagDef, TagSet};
use crate::registry::{L10nKey, Registry, RegistryBuilder, RegistryKey};
use ccineud_util::str::Str;

use super::ContentError;

fn inst(value: f64) -> Function {
    Function::new(
        FunctionType {
            formal_args: Vec::new(),
            outputs: vec![Type::F64],
        },
        vec![Inst::PushF64(value)],
    )
}

fn count(value: u32) -> Function {
    Function::new(
        FunctionType {
            formal_args: Vec::new(),
            outputs: vec![Type::U32],
        },
        vec![Inst::PushU32(value)],
    )
}

fn port(net: u16) -> PortDef {
    PortDef {
        nets: HashSet::from([InternalNet::new(net)]),
    }
}

fn footprint(width: f32, depth: f32, height: f32) -> BoundingBox {
    BoundingBox {
        lower: Vec3::new(-width / 2.0, -depth / 2.0, 0.0),
        upper: Vec3::new(width / 2.0, depth / 2.0, height),
    }
}

fn def(
    bounding_box: BoundingBox,
    ports: Vec<PortDef>,
    primitives: Vec<ElementPrimitive>,
) -> ElementDef {
    ElementDef {
        bounding_box,
        tags: TagSet::new(),
        ports,
        waypoint_count: 0,
        primitives,
        params: Vec::new(),
        outputs: Vec::new(),
    }
}

fn closed_param() -> ParamDef {
    ParamDef {
        name: Str::Static("closed"),
        display_name: RegistryKey::<L10nKey>::from_lit("l10n.param.breaker.closed"),
        typ: Type::Bool,
        default: Value::Bool(true),
        min: None,
        max: None,
        unit: None,
    }
}

fn f64_param(
    name: &'static str,
    display_name: &'static str,
    default: f64,
    min: Option<f64>,
) -> ParamDef {
    ParamDef {
        name: Str::Static(name),
        display_name: RegistryKey::<L10nKey>::from_lit(display_name),
        typ: Type::F64,
        default: Value::F64(default),
        min: min.map(Value::F64),
        max: None,
        unit: None,
    }
}

fn u32_param(name: &'static str, display_name: &'static str, default: u32) -> ParamDef {
    ParamDef {
        name: Str::Static(name),
        display_name: RegistryKey::<L10nKey>::from_lit(display_name),
        typ: Type::U32,
        default: Value::U32(default),
        min: None,
        max: None,
        unit: None,
    }
}

/// An `F64` expression that reads the definition parameter at `index`.
fn param_f64(index: u32) -> Function {
    Function::new(
        FunctionType {
            formal_args: vec![FormalArg {
                typ: Type::F64,
                source: ParamSource::Param(index),
            }],
            outputs: vec![Type::F64],
        },
        vec![Inst::Param(0)],
    )
}

/// A `U32` expression that reads the definition parameter at `index`.
fn param_u32(index: u32) -> Function {
    Function::new(
        FunctionType {
            formal_args: vec![FormalArg {
                typ: Type::U32,
                source: ParamSource::Param(index),
            }],
            outputs: vec![Type::U32],
        },
        vec![Inst::Param(0)],
    )
}

/// Parameters of the multi-phase generators, in the same order as
/// [`generator_args`] reads them.
fn generator_params() -> Vec<ParamDef> {
    vec![
        f64_param("flux", "l10n.param.generator.flux", 1.0, None),
        u32_param("p", "l10n.param.generator.p", 1),
        f64_param("j", "l10n.param.generator.j", 1.0, None),
        f64_param("d", "l10n.param.generator.d", 0.0, None),
        f64_param("k_g", "l10n.param.generator.k_g", 0.0, None),
        f64_param("p_m", "l10n.param.generator.p_m", 0.0, None),
        f64_param("t_max", "l10n.param.generator.t_max", 0.0, None),
        f64_param("omega_ref", "l10n.param.generator.omega_ref", 0.0, None),
        f64_param("freq_weight", "l10n.param.generator.freq_weight", 1.0, None),
    ]
}

/// Generator arguments bound to [`generator_params`]' declaration order.
fn generator_args() -> GeneratorArgs {
    GeneratorArgs {
        flux: param_f64(0),
        p: param_u32(1),
        j: param_f64(2),
        d: param_f64(3),
        k_g: param_f64(4),
        p_m: param_f64(5),
        t_max: param_f64(6),
        omega_ref: param_f64(7),
        freq_weight: param_f64(8),
    }
}

/// Pushes `n = ratio * sqrt(3)` on the Dyn11 matrix expression stack.
fn push_dyn11_turns_ratio(insts: &mut Vec<Inst>) {
    insts.push(Inst::Param(0));
    insts.push(Inst::PushF64(3.0));
    insts.push(Inst::Sqrt);
    insts.push(Inst::Mul);
}

/// Pushes `1 + leakage` on the Dyn11 matrix expression stack.
fn push_dyn11_leakage_factor(insts: &mut Vec<Inst>) {
    insts.push(Inst::PushF64(1.0));
    insts.push(Inst::Param(1));
    insts.push(Inst::Add);
}

/// `l0` of the Dyn11 transformer is the magnetizing parameter.
fn dyn11_magnetizing() -> Function {
    Function::new(
        FunctionType {
            formal_args: vec![FormalArg {
                typ: Type::F64,
                source: ParamSource::Param(2),
            }],
            outputs: vec![Type::F64],
        },
        vec![Inst::Param(0)],
    )
}

/// Six-winding L0 matrix of the Dyn11 transformer, row-major.
///
/// Rows 0..3 are the high-voltage delta windings in the order
/// `(HA, HB)`, `(HB, HC)`, `(HC, HA)`; rows 3..6 are the low-voltage star
/// windings `(LA, N)`, `(LB, N)`, `(LC, N)`. Each phase contributes the block
/// `[[n^2 (1 + leakage), n], [n, 1 + leakage]]` with `n = ratio * sqrt(3)`;
/// all other entries are zero. The expression has no `Dup`, so each entry
/// recomputes its operands from the formal arguments.
fn dyn11_matrix() -> Function {
    let mut insts = Vec::new();
    for row in 0..6usize {
        for column in 0..6usize {
            if row == column {
                if row < 3 {
                    push_dyn11_turns_ratio(&mut insts);
                    push_dyn11_turns_ratio(&mut insts);
                    insts.push(Inst::Mul);
                    push_dyn11_leakage_factor(&mut insts);
                    insts.push(Inst::Mul);
                } else {
                    push_dyn11_leakage_factor(&mut insts);
                }
            } else if (row < 3 && column == row + 3) || (row >= 3 && column + 3 == row) {
                push_dyn11_turns_ratio(&mut insts);
            } else {
                insts.push(Inst::PushF64(0.0));
            }
        }
    }
    insts.push(Inst::BuildMatrix { rows: 6, cols: 6 });
    Function::new(
        FunctionType {
            formal_args: vec![
                FormalArg {
                    typ: Type::F64,
                    source: ParamSource::Param(0),
                },
                FormalArg {
                    typ: Type::F64,
                    source: ParamSource::Param(1),
                },
            ],
            outputs: vec![Type::Matrix { rows: 6, cols: 6 }],
        },
        insts,
    )
}

/// Closed: an ideal contact; open: a large resistance. The switch is a numeric
/// parameter edit, so main opens an implicit-Euler window on the change.
fn switch_resistance() -> Function {
    Function::new(
        FunctionType {
            formal_args: vec![FormalArg {
                typ: Type::Bool,
                source: ParamSource::Param(0),
            }],
            outputs: vec![Type::F64],
        },
        vec![
            Inst::Param(0),
            Inst::PushF64(1e-6),
            Inst::PushF64(1e12),
            Inst::Select,
        ],
    )
}

/// Builds the element definition table.
///
/// The first skeleton covers a bus, a breaker, an RLC load and a synchronous
/// generator; the remaining first-version devices, their parameters, ports and
/// art are content work recorded in `doc/todo.md`. The load uses the RLC
/// primitives instead of a dedicated constant-power variant, and the first
/// source is the generator primitive, not the reserved `Source` variant.
pub(super) fn build(_tags: &Registry<TagDef>) -> Result<Registry<ElementDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    // A bus is one equipotential conductor; both taps share the same internal
    // net, so connecting anything to either port joins the same node.
    builder.add(
        "element.bus",
        def(footprint(3.0, 1.0, 2.0), vec![port(0), port(0)], Vec::new()),
    );
    builder.add(
        "element.breaker",
        ElementDef {
            bounding_box: footprint(1.0, 1.0, 2.0),
            tags: TagSet::new(),
            ports: vec![port(0), port(1)],
            waypoint_count: 0,
            primitives: vec![ElementPrimitive::Resistor {
                r: switch_resistance(),
                in_port: InternalNet::new(0),
                out_port: InternalNet::new(1),
            }],
            params: vec![closed_param()],
            outputs: Vec::new(),
        },
    );
    builder.add(
        "element.load",
        def(
            footprint(1.0, 1.0, 2.0),
            vec![port(0), port(1)],
            vec![
                ElementPrimitive::Resistor {
                    r: inst(1.0e6),
                    in_port: InternalNet::new(0),
                    out_port: InternalNet::new(1),
                },
                ElementPrimitive::Capacitor {
                    c: inst(1.0e-6),
                    in_port: InternalNet::new(0),
                    out_port: InternalNet::new(1),
                },
            ],
        ),
    );
    builder.add(
        "element.generator",
        def(
            footprint(1.0, 1.0, 2.0),
            vec![port(0), port(1)],
            vec![ElementPrimitive::Generator {
                ports: vec![(InternalNet::new(0), InternalNet::new(1))],
                args: GeneratorArgs {
                    flux: inst(1.0),
                    p: count(1),
                    j: inst(1.0),
                    d: inst(0.0),
                    k_g: inst(0.0),
                    p_m: inst(0.0),
                    t_max: inst(0.0),
                    omega_ref: inst(0.0),
                    freq_weight: inst(1.0),
                },
            }],
        ),
    );
    // Star generator: internal nets A=0, B=1, C=2, N=3. Ports are A, B, C, N.
    // The three generator terminal pairs share the neutral net N.
    builder.add(
        "element.generator.star",
        ElementDef {
            bounding_box: footprint(2.0, 1.0, 2.0),
            tags: TagSet::new(),
            ports: vec![port(0), port(1), port(2), port(3)],
            waypoint_count: 0,
            primitives: vec![ElementPrimitive::Generator {
                ports: vec![
                    (InternalNet::new(0), InternalNet::new(3)),
                    (InternalNet::new(1), InternalNet::new(3)),
                    (InternalNet::new(2), InternalNet::new(3)),
                ],
                args: generator_args(),
            }],
            params: generator_params(),
            outputs: Vec::new(),
        },
    );
    // Delta generator: internal nets A=0, B=1, C=2. Ports are A, B, C. The
    // three generator terminal pairs form the internal delta (A, B), (B, C),
    // (C, A), so no neutral net is exposed.
    builder.add(
        "element.generator.delta",
        ElementDef {
            bounding_box: footprint(2.0, 1.0, 2.0),
            tags: TagSet::new(),
            ports: vec![port(0), port(1), port(2)],
            waypoint_count: 0,
            primitives: vec![ElementPrimitive::Generator {
                ports: vec![
                    (InternalNet::new(0), InternalNet::new(1)),
                    (InternalNet::new(1), InternalNet::new(2)),
                    (InternalNet::new(2), InternalNet::new(0)),
                ],
                args: generator_args(),
            }],
            params: generator_params(),
            outputs: Vec::new(),
        },
    );
    // Three-phase breaker: one independent resistor per phase, with internal
    // nets A=(0,1), B=(2,3), C=(4,5). The external port order is fixed as
    // A_in, B_in, C_in, A_out, B_out, C_out, and all three resistors share the
    // single `closed` parameter.
    builder.add(
        "element.breaker.3p",
        ElementDef {
            bounding_box: footprint(2.0, 1.0, 2.0),
            tags: TagSet::new(),
            ports: vec![port(0), port(2), port(4), port(1), port(3), port(5)],
            waypoint_count: 0,
            primitives: vec![
                ElementPrimitive::Resistor {
                    r: switch_resistance(),
                    in_port: InternalNet::new(0),
                    out_port: InternalNet::new(1),
                },
                ElementPrimitive::Resistor {
                    r: switch_resistance(),
                    in_port: InternalNet::new(2),
                    out_port: InternalNet::new(3),
                },
                ElementPrimitive::Resistor {
                    r: switch_resistance(),
                    in_port: InternalNet::new(4),
                    out_port: InternalNet::new(5),
                },
            ],
            params: vec![closed_param()],
            outputs: Vec::new(),
        },
    );
    // Grounding line: one external port exposes internal net 0, which the
    // Ground primitive connects to earth through the `resistance` parameter.
    builder.add(
        "element.grounding",
        ElementDef {
            bounding_box: footprint(1.0, 1.0, 2.0),
            tags: TagSet::new(),
            ports: vec![port(0)],
            waypoint_count: 0,
            primitives: vec![ElementPrimitive::Ground {
                resistance: param_f64(0),
                net: InternalNet::new(0),
            }],
            params: vec![f64_param(
                "resistance",
                "l10n.param.grounding.resistance",
                0.0,
                Some(0.0),
            )],
            outputs: Vec::new(),
        },
    );
    // Dyn11 transformer: internal nets HA=0, HB=1, HC=2, LA=3, LB=4, LC=5,
    // N=6. The six coupled windings are the high-voltage delta (HA, HB),
    // (HB, HC), (HC, HA) and the low-voltage star (LA, N), (LB, N), (LC, N).
    // Ports are H1(HA), H2(HB), H3(HC), L1(LA), L2(LB), L3(LC), N(N).
    builder.add(
        "element.transformer.dyn11",
        ElementDef {
            bounding_box: footprint(2.0, 1.0, 2.0),
            tags: TagSet::new(),
            ports: vec![
                port(0),
                port(1),
                port(2),
                port(3),
                port(4),
                port(5),
                port(6),
            ],
            waypoint_count: 0,
            primitives: vec![ElementPrimitive::MutualNetwork {
                ports: vec![
                    (InternalNet::new(0), InternalNet::new(1)),
                    (InternalNet::new(1), InternalNet::new(2)),
                    (InternalNet::new(2), InternalNet::new(0)),
                    (InternalNet::new(3), InternalNet::new(6)),
                    (InternalNet::new(4), InternalNet::new(6)),
                    (InternalNet::new(5), InternalNet::new(6)),
                ],
                l0: dyn11_magnetizing(),
                l0_mat: dyn11_matrix(),
            }],
            params: vec![
                f64_param("ratio", "l10n.param.transformer.ratio", 10.0, Some(0.001)),
                f64_param("leakage", "l10n.param.transformer.leakage", 0.05, Some(0.0)),
                f64_param(
                    "magnetizing",
                    "l10n.param.transformer.magnetizing",
                    1.0,
                    Some(0.0001),
                ),
            ],
            outputs: Vec::new(),
        },
    );
    builder.finish().map_err(ContentError::from)
}
