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
use crate::registry::element::{ElementDef, ElementPrimitive, InternalNet, PortDef, SourceForm};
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
/// The first skeleton covers a bus, a breaker, a constant-power load and an
/// experimental source; the remaining first-version devices, their parameters,
/// ports and art are content work recorded in `doc/todo.md`.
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
            vec![ElementPrimitive::Load {
                p: inst(1.0e6),
                q: inst(3.0e5),
                in_port: InternalNet::new(0),
                out_port: InternalNet::new(1),
            }],
        ),
    );
    builder.add(
        "element.source",
        def(
            vec![port(0), port(1)],
            vec![ElementPrimitive::Source {
                form: SourceForm::Voltage,
                dc: Some(inst(10.0e3)),
                ac: None,
                in_port: InternalNet::new(0),
                out_port: InternalNet::new(1),
            }],
        ),
    );
    builder.finish().map_err(ContentError::from)
}
