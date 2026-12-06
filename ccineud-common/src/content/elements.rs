//! SCAFFOLDING ITEM
//!
//! Element definitions of the first content pack.
//!
//! Every definition wires electrical primitives through internal networks and
//! exposes them as external connection groups. The expression parameters refer to
//! the definition's own [`crate::registry::param::ParamDef`] keys, so main can
//! evaluate them when an instance is placed and when a parameter changes.

use crate::registry::element::{ElementDef, TagDef};
use crate::registry::model::ModelDef;
use crate::registry::symbol::OneLineSymbolDef;
use crate::registry::{L10nKey, Registry, RegistryBuilder};

use super::ContentError;

/// SCAFFOLDING ITEM
///
/// Builds the element definition table.
///
/// Expected contents: bus bar, branch, transformer (two- and three-winding),
/// voltage-source converter, line-commutated converter, synchronous generator,
/// breaker, disconnector, load, shunt, grounding transformer and the ideal
/// source used by sandbox experiments. Each definition declares its parameters
/// with units and bounds, its state variables and its dimensions.
pub(super) fn build(
    l10n: &Registry<L10nKey>,
    tags: &Registry<TagDef>,
    symbols: &Registry<OneLineSymbolDef>,
    models: &Registry<ModelDef>,
) -> Result<Registry<ElementDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    // TODO: add one ElementDef per device kind.
    builder.finish().map_err(ContentError::from)
}
