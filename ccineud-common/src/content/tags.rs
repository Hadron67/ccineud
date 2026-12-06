//! SCAFFOLDING ITEM
//!
//! Tag definitions: the coarse categories rules and the UI dispatch on.
//!
//! Tags are deliberately few and stable. A rule targets tags, never element
//! definitions, so adding an element with an existing tag set needs no rule
//! change.

use crate::registry::element::TagDef;
use crate::registry::{L10nKey, Registry, RegistryBuilder};

use super::ContentError;

/// SCAFFOLDING ITEM
///
/// Builds the tag table.
///
/// Expected groups: voltage classes (`tag.voltage.hv`, `.mv`, `.lv`), device
/// roles (`tag.role.generator`, `.load`, `.source`, `.transformer`, `.breaker`),
/// and map object roles (`tag.map.building`, `.equipment`, `.decoration`).
pub(super) fn build(l10n: &Registry<L10nKey>) -> Result<Registry<TagDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    // TODO: add one TagDef per tag, resolving its description in `l10n`.
    builder.finish().map_err(ContentError::from)
}
