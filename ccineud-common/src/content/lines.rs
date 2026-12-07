//! SCAFFOLDING ITEM
//!
//! Line definitions of the first content pack.
//!
//! A line is an electrical branch with per-length parameters. The definition does
//! not carry geometry: a drawn line instance stores its two element ports and the
//! element waypoints its route passes through.

use crate::registry::line::LineDef;
use crate::registry::tag::TagDef;
use crate::registry::{L10nKey, Registry, RegistryBuilder};

use super::ContentError;

/// SCAFFOLDING ITEM
///
/// Builds the line definition table.
///
/// Expected contents: overhead HVAC line, underground cable, HVDC link and the
/// single-phase sandbox wire. Each declares its parameters and the resistance and
/// inductance per kilometre as expression programs over those parameters.
pub(super) fn build(
    l10n: &Registry<L10nKey>,
    tags: &Registry<TagDef>,
) -> Result<Registry<LineDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    // TODO: add one LineDef per line kind, including its characteristics program.
    builder.finish().map_err(ContentError::from)
}
