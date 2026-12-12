//! Line definitions of the first content pack.
//!
//! A line is an electrical branch with total parameters. Its expressions may
//! bind `ParamSource::LineLength` (metres) and return `length * coefficient` or
//! a constant. The definition does not carry geometry: a drawn line instance
//! stores its two element ports and the element waypoints its route passes
//! through.
//!
//! Line display names and descriptions still reference the client resource pack
//! through stable localization keys; the server does not resolve them.

use crate::expression::{FormalArg, Function, FunctionType, Inst, ParamSource, Type};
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

/// Returns `LineLength * coefficient`; the coefficient carries the unit per
/// metre.
fn scaled(coefficient: f64) -> Function {
    Function::new(
        FunctionType {
            formal_args: vec![FormalArg {
                typ: Type::F64,
                source: ParamSource::LineLength,
            }],
            outputs: vec![Type::F64],
        },
        vec![Inst::Param(0), Inst::PushF64(coefficient), Inst::Mul],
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
                resistance: scaled(1e-4),
                l: scaled(1e-6),
                shunt_capacitance: inst(0.0),
                grounding_resistance: inst(0.0),
            },
        },
    );
    builder.finish().map_err(ContentError::from)
}
