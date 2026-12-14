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
use crate::math::Vec3;
use crate::registry::element::{
    BoundingBox, ElementDef, ElementPrimitive, GeneratorArgs, InternalNet, PortDef,
};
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
    builder.finish().map_err(ContentError::from)
}
