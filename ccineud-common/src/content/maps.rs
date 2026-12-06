//! SCAFFOLDING ITEM
//!
//! Map specifications and scene presets of the first content pack.
//!
//! A specification describes terrain; a preset adds the exact starting grid. The
//! starting scenes here are authored with [`SceneOp`]s, so the tutorial's first
//! network is always the same regardless of the terrain seed.

use crate::registry::element::ElementDef;
use crate::registry::line::LineDef;
use crate::registry::map::{MapPreset, MapSpec};
use crate::registry::object::MapObjectDef;
use crate::registry::tile::TileTypeDef;
use crate::registry::{L10nKey, Registry, RegistryBuilder};

use super::ContentError;

/// SCAFFOLDING ITEM
///
/// Builds the map specification table.
///
/// Expected contents: the sandbox (flat, empty, large), the tutorial valley and
/// the region map used by the first campaign scenario, each with its palette,
/// layers, tile rules and seed.
pub(super) fn specs(
    l10n: &Registry<L10nKey>,
    tiles: &Registry<TileTypeDef>,
) -> Result<Registry<MapSpec>, ContentError> {
    let mut builder = RegistryBuilder::new();
    // TODO: add one MapSpec per terrain recipe.
    builder.finish().map_err(ContentError::from)
}

/// SCAFFOLDING ITEM
///
/// Builds the scene preset table.
///
/// Each preset binds one map specification to a starting scene: the tutorial
/// grid, the sandbox with no objects, and the campaign's initial substation
/// network. Starting scenes reference element, line and object definitions by key
/// so that a definition rename is caught by [`ContentError::MissingReference`].
pub(super) fn presets(
    l10n: &Registry<L10nKey>,
    specs: &Registry<MapSpec>,
    elements: &Registry<ElementDef>,
    lines: &Registry<LineDef>,
    objects: &Registry<MapObjectDef>,
) -> Result<Registry<MapPreset>, ContentError> {
    let mut builder = RegistryBuilder::new();
    // TODO: add one MapPreset per starting scenario, with its SceneOp list.
    builder.finish().map_err(ContentError::from)
}
