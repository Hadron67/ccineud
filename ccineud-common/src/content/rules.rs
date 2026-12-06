//! SCAFFOLDING ITEM
//!
//! Metrics, alarm rules, data tables and presets of the first content pack.
//!
//! Rules are the only place the game decides what "overload" or "undervoltage"
//! means; main evaluates them generically by tag, metric and expression. Data
//! tables catalogue real equipment parameter sets and feed both the property form
//! and the new-document dialog.

use crate::registry::element::TagDef;
use crate::registry::rule::{DataPresetDef, DataTableDef, MetricDef, RuleDef};
use crate::registry::{L10nKey, Registry, RegistryBuilder};

use super::ContentError;

/// SCAFFOLDING ITEM
///
/// Builds the metric table.
///
/// Expected contents: voltage magnitude, line current, active and reactive power,
/// loading ratio, frequency and cumulative energy.
pub(super) fn metrics(
    l10n: &Registry<L10nKey>,
    tags: &Registry<TagDef>,
) -> Result<Registry<MetricDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    // TODO: add one MetricDef per measured quantity.
    builder.finish().map_err(ContentError::from)
}

/// SCAFFOLDING ITEM
///
/// Builds the rule table.
///
/// Expected contents: overvoltage, undervoltage, overload, reverse power,
/// ungrounded island and the tutorial completion goals. Every rule targets a tag
/// set or a metric; none names an element definition.
pub(super) fn rules(
    l10n: &Registry<L10nKey>,
    tags: &Registry<TagDef>,
    metrics: &Registry<MetricDef>,
) -> Result<Registry<RuleDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    // TODO: add one RuleDef per alarm and goal.
    builder.finish().map_err(ContentError::from)
}

/// SCAFFOLDING ITEM
///
/// Builds the data table table.
///
/// Expected contents: the transformer catalogue (rating, voltage ratio, impedance,
/// losses), the generator catalogue and the line catalogue. Rows are fixed by
/// content; a save stores the chosen row's values, not the row index.
pub(super) fn tables(l10n: &Registry<L10nKey>) -> Result<Registry<DataTableDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    // TODO: add one DataTableDef per catalogue.
    builder.finish().map_err(ContentError::from)
}

/// SCAFFOLDING ITEM
///
/// Builds the data preset table.
///
/// Each preset names one row of one table and is offered as a quick choice in the
/// property form.
pub(super) fn presets(
    l10n: &Registry<L10nKey>,
    tables: &Registry<DataTableDef>,
) -> Result<Registry<DataPresetDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    // TODO: add one DataPresetDef per catalogue row worth exposing.
    builder.finish().map_err(ContentError::from)
}
