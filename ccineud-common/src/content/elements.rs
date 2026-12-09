//! Element definitions of the first content pack.
//!
//! Every definition wires electrical primitives through internal networks and
//! exposes them as external connection groups. The expression parameters refer to
//! the definition's own [`crate::registry::param::ParamDef`] keys, so main can
//! evaluate them when an instance is placed and when a parameter changes.
//!
//! A building is an element definition with no ports and no primitives; that is
//! why there is no separate map-object definition kind.

use crate::registry::element::ElementDef;
use crate::registry::model::Model3DDef;
use crate::registry::symbol::OneLineSymbolDef;
use crate::registry::tag::TagDef;
use crate::registry::{L10nKey, Registry, RegistryBuilder};

use super::ContentError;

/// Builds the element definition table.
///
/// Expected contents: bus bar, branch, transformer (two- and three-winding),
/// voltage-source converter, line-commutated converter, synchronous generator,
/// breaker, disconnector, load, shunt, grounding transformer, the ideal source
/// used by sandbox experiments, and the buildings and decorations that are
/// elements without ports. Each definition declares its parameters with units and
/// bounds, its external ports, its waypoint count and its primitives.
pub(super) fn build(
    l10n: &Registry<L10nKey>,
    tags: &Registry<TagDef>,
    symbols: &Registry<OneLineSymbolDef>,
    models: &Registry<Model3DDef>,
) -> Result<Registry<ElementDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    // TODO: add one ElementDef per device kind and per building. Ports are
    // fixed: a different terminal or phase count is a separate definition, and
    // extra bus taps are separate fixed-port bus elements joined by wires.
    builder.finish().map_err(ContentError::from)
}
