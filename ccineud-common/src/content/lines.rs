//! Line definitions of the first content pack.
//!
//! A line is an electrical branch with per-length parameters. The definition does
//! not carry geometry: a drawn line instance stores its two element ports and the
//! element waypoints its route passes through.

use crate::expression::{Inst, Function, FunctionType, Type};
use crate::registry::line::{Characteristics, LineDef};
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

/// Builds the line definition table.
pub(super) fn build(
    l10n: &Registry<L10nKey>,
    _tags: &Registry<TagDef>,
) -> Result<Registry<LineDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    builder.add(
        "line.overhead",
        LineDef {
            name: lookup(l10n, "l10n.line.overhead.name")?,
            desc: lookup(l10n, "l10n.line.overhead.desc")?,
            tags: TagSet::new(),
            params: Vec::new(),
            outputs: Vec::new(),
            characteristics: Characteristics {
                resistance: inst(0.1),
                l_per_km: inst(0.001),
            },
        },
    );
    builder.finish().map_err(ContentError::from)
}
