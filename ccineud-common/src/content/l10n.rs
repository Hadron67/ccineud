//! SCAFFOLDING ITEM
//!
//! Localization entries: the default Simplified Chinese text of every stable
//! localization key.
//!
//! Every other table references entries by the stable key of this table, so this
//! is the first builder to run. A missing entry is a content error, not a
//! fallback: the UI must never show a raw key.

use crate::registry::{L10nKey, Registry, RegistryBuilder};

use super::ContentError;

/// SCAFFOLDING ITEM
///
/// Builds the localization table.
///
/// Expected contents: names and descriptions for every element, line, map object,
/// tile type, map specification, scene preset, tag, metric, rule and data table;
/// command, panel and tutorial strings live in the renderer's own translation
/// files and are not duplicated here.
pub(super) fn build() -> Result<Registry<L10nKey>, ContentError> {
    let mut builder = RegistryBuilder::new();
    // TODO: add the default zh-CN texts, keyed by their stable identifiers.
    builder.finish().map_err(ContentError::from)
}
