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

use crate::expression::{Function, FunctionType, Inst, Type};
use crate::registry::element::{ElementDef, ElementPrimitive, GeneratorArgs, InternalNet, PortDef};
use crate::registry::tag::{TagDef, TagSet};
use crate::registry::{Registry, RegistryBuilder};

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

fn def(ports: Vec<PortDef>, primitives: Vec<ElementPrimitive>) -> ElementDef {
    ElementDef {
        tags: TagSet::new(),
        ports,
        waypoint_count: 0,
        primitives,
        params: Vec::new(),
        outputs: Vec::new(),
    }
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
    builder.add("element.bus", def(vec![port(0), port(1)], Vec::new()));
    builder.add(
        "element.breaker",
        def(
            vec![port(0), port(1)],
            vec![ElementPrimitive::Resistor {
                r: inst(1e-6),
                in_port: InternalNet::new(0),
                out_port: InternalNet::new(1),
            }],
        ),
    );
    builder.add(
        "element.load",
        def(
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
            vec![port(0), port(1)],
            vec![ElementPrimitive::Generator {
                input_port: InternalNet::new(0),
                output_port: InternalNet::new(1),
                args: GeneratorArgs {
                    n: count(1),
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
