//! Line definitions of the first content pack.
//!
//! A line is an electrical branch with per-length parameters. The definition does
//! not carry geometry: a drawn line instance stores its two element ports and the
//! element waypoints its route passes through.
//!
//! Line display names and descriptions still reference the client resource pack
//! through stable localization keys; the server does not resolve them.

use crate::expression::{Function, FunctionType, Inst, Type};
use crate::registry::line::{Characteristics, LineDef};
use crate::registry::tag::{TagDef, TagSet};
use crate::registry::{Registry, RegistryBuilder, RegistryKey};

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

/// Builds the line definition table.
pub(super) fn build(_tags: &Registry<TagDef>) -> Result<Registry<LineDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    builder.add(
        "line.overhead",
        LineDef {
            name: RegistryKey::from_lit("l10n.line.overhead.name"),
            desc: RegistryKey::from_lit("l10n.line.overhead.desc"),
            tags: TagSet::new(),
            params: Vec::new(),
            outputs: Vec::new(),
            characteristics: Characteristics {
                resistance: inst(0.1),
                l_per_km: inst(0.001),
                shunt_capacitance: inst(0.0),
                grounding_resistance: inst(0.0),
            },
        },
    );
    builder.finish().map_err(ContentError::from)
}
