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
//! Output columns are declared by definitions but the skeleton defines none yet
//! (`doc/todo.md`).

use std::collections::HashSet;

use crate::expression::{Inst, Function, FunctionType, Type};
use crate::registry::element::{ElementDef, ElementPrimitive, InternalNet, PortDef, SourceForm};
use crate::registry::model::Model3DDef;
use crate::registry::symbol::OneLineSymbolDef;
use crate::registry::tag::{TagDef, TagSet};
use crate::registry::{L10nKey, Registry, RegistryBuilder};

use super::{lookup, ContentError};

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

fn def(
    l10n: &Registry<L10nKey>,
    symbols: &Registry<OneLineSymbolDef>,
    models: &Registry<Model3DDef>,
    key: &str,
    ports: Vec<PortDef>,
    primitives: Vec<ElementPrimitive>,
) -> Result<ElementDef, ContentError> {
    Ok(ElementDef {
        name: lookup(l10n, &format!("l10n.{key}.name"))?,
        desc: lookup(l10n, &format!("l10n.{key}.desc"))?,
        tags: TagSet::new(),
        ports,
        waypoint_count: 0,
        primitives,
        params: Vec::new(),
        outputs: Vec::new(),
        symbol: lookup(symbols, "symbol.generic")?,
        model: lookup(models, "model.generic")?,
    })
}

/// Builds the element definition table.
///
/// The first skeleton covers a bus, a breaker, a constant-power load and an
/// experimental source; the remaining first-version devices, their parameters,
/// ports and art are content work recorded in `doc/todo.md`.
pub(super) fn build(
    l10n: &Registry<L10nKey>,
    _tags: &Registry<TagDef>,
    symbols: &Registry<OneLineSymbolDef>,
    models: &Registry<Model3DDef>,
) -> Result<Registry<ElementDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    builder.add(
        "element.bus",
        def(
            l10n,
            symbols,
            models,
            "element.bus",
            vec![port(0), port(1)],
            Vec::new(),
        )?,
    );
    builder.add(
        "element.breaker",
        def(
            l10n,
            symbols,
            models,
            "element.breaker",
            vec![port(0), port(1)],
            vec![ElementPrimitive::Resistor {
                r: inst(1e-6),
                in_port: InternalNet::new(0),
                out_port: InternalNet::new(1),
            }],
        )?,
    );
    builder.add(
        "element.load",
        def(
            l10n,
            symbols,
            models,
            "element.load",
            vec![port(0), port(1)],
            vec![ElementPrimitive::Load {
                p: inst(1.0e6),
                q: inst(3.0e5),
                in_port: InternalNet::new(0),
                out_port: InternalNet::new(1),
            }],
        )?,
    );
    builder.add(
        "element.source",
        def(
            l10n,
            symbols,
            models,
            "element.source",
            vec![port(0), port(1)],
            vec![ElementPrimitive::Source {
                form: SourceForm::Voltage,
                dc: Some(inst(10.0e3)),
                ac: None,
                in_port: InternalNet::new(0),
                out_port: InternalNet::new(1),
            }],
        )?,
    );
    builder.finish().map_err(ContentError::from)
}
