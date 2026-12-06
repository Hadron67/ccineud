//! SCAFFOLDING ITEM
//!
//! Line definitions of the first content pack.
//!
//! A line is an electrical branch with per-length parameters plus the routing
//! style its path is generated with. The definition does not carry the path: a
//! drawn line instance owns it.

use crate::registry::element::TagDef;
use crate::registry::line::LineDef;
use crate::registry::model::ModelDef;
use crate::registry::symbol::OneLineSymbolDef;
use crate::registry::{L10nKey, Registry, RegistryBuilder};

use super::ContentError;

/// SCAFFOLDING ITEM
///
/// Builds the line definition table.
///
/// Expected contents: overhead HVAC line (three-phase, orthogonal routing),
/// underground cable, HVDC link and the single-phase sandbox wire. Each declares
/// resistance, reactance and susceptance per kilometre plus its geometry style.
pub(super) fn build(
    l10n: &Registry<L10nKey>,
    tags: &Registry<TagDef>,
    symbols: &Registry<OneLineSymbolDef>,
    models: &Registry<ModelDef>,
) -> Result<Registry<LineDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    // TODO: add one LineDef per line kind.
    builder.finish().map_err(ContentError::from)
}
