//! Localization entries: the default Simplified Chinese text of every stable
//! localization key.
//!
//! Every other table references entries by the stable key of this table, so this
//! is the first builder to run. A missing entry is a content error, not a
//! fallback: the UI must never show a raw key.

use crate::registry::{L10nKey, Registry, RegistryBuilder};

use super::ContentError;

/// Builds the localization table.
///
/// This is the first content skeleton: the keys are stable, the texts are
/// placeholders that the art/writing pass replaces. Command, panel and tutorial
/// strings live in the renderer's own translation files and are not duplicated
/// here.
pub(super) fn build() -> Result<Registry<L10nKey>, ContentError> {
    let mut builder = RegistryBuilder::new();
    let entries = [
        ("l10n.element.bus.name", "母线"),
        ("l10n.element.bus.desc", "理想导体母线"),
        ("l10n.element.breaker.name", "断路器"),
        ("l10n.element.breaker.desc", "理想开关"),
        ("l10n.element.load.name", "负荷"),
        ("l10n.element.load.desc", "恒功率负荷"),
        ("l10n.element.source.name", "电源"),
        ("l10n.element.source.desc", "实验用理想电源"),
        ("l10n.line.overhead.name", "架空线路"),
        ("l10n.line.overhead.desc", "单导线架空线路"),
        ("l10n.tile.grassland.name", "草地"),
        ("l10n.tile.water.name", "水面"),
        ("l10n.preset.flat.name", "平地"),
        ("l10n.symbol.generic.name", "通用符号"),
        ("l10n.model.generic.name", "通用模型"),
        ("l10n.tag.device.desc", "设备"),
    ];
    for (key, text) in entries {
        builder.add(key, L10nKey::new(text));
    }
    builder.finish().map_err(ContentError::from)
}
