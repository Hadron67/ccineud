//! SCAFFOLDING ITEM
//!
//! Starting scenes: turning the authored [`Scene`] of a [`MapPreset`] into world
//! objects.
//!
//! A scene is an ordered list of operations, not a generator: main applies it
//! when a document is created, so the starting grid is exact while the terrain
//! under it is procedural. Applying a scene is deterministic and replayable: the
//! same scene against the same registry always yields the same objects with the
//! same handles.
//!
//! Reference contract: [`SceneTerminal::op`] indexes an earlier
//! [`crate::registry::map::SceneOp::PlaceElement`] of the *same* scene and must point strictly
//! backwards; a forward or self reference is rejected before any object is
//! created, so a failed scene never leaves a half-built world.

use crate::registry::map::{MapPreset, Scene, SceneTerminal};
use crate::registry::Registries;
use crate::registry::RegistryKey;
use crate::world::{World, WorldError};

/// SCAFFOLDING ITEM
///
/// Starting-scene failure.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SceneError {
    /// The map specification referenced by the scene does not exist.
    UnknownMap,
    /// A scene operation references a definition that does not exist.
    UnknownProto,
    /// A connect operation references a later (or itself) place operation.
    DanglingTerminal,
    /// A connect operation references a port the element does not declare.
    PortOutOfRange,
    /// The world rejected an operation.
    World(WorldError),
    /// A line path has fewer than two points.
    DegenerateLine,
}

/// SCAFFOLDING ITEM
///
/// Projects a scene: the world operations it will perform, without performing
/// them. Used for validation and for the new-document preview.
pub fn build_start_scene(
    regs: &Registries,
    preset: RegistryKey<MapPreset>,
) -> Result<Scene, SceneError> {
    let _ = (regs, preset);
    todo!("clone the preset's scene and resolve it against the registry")
}

/// SCAFFOLDING ITEM
///
/// Validates a whole scene against the registry and its own reference rules
/// before anything is created.
pub fn validate_scene(regs: &Registries, scene: &Scene) -> Result<(), SceneError> {
    let _ = (regs, scene);
    todo!("walk the operations and resolve every key and terminal")
}

/// SCAFFOLDING ITEM
///
/// Applies a scene to a world.
///
/// Validation runs first ([`validate_scene`]), so a rejected scene leaves the
/// world untouched. Operations are applied in order; `Connect` resolves its
/// terminal references through the element handles produced by the preceding
/// `PlaceElement` operations.
pub fn apply_scene(world: &mut World, scene: &Scene) -> Result<(), SceneError> {
    let _ = (world, scene);
    todo!("validate, then create elements, props and lines and wire the terminals")
}

/// SCAFFOLDING ITEM
///
/// Resolves one scene terminal to a placed element handle.
///
/// Returns [`SceneError::DanglingTerminal`] when the referenced operation does
/// not exist or is not a `PlaceElement`, and [`SceneError::PortOutOfRange`] when
/// the port is outside the definition.
pub fn resolve_terminal(
    regs: &Registries,
    scene: &Scene,
    terminal: SceneTerminal,
) -> Result<(RegistryKey<crate::registry::element::ElementDef>, u16), SceneError> {
    let _ = (regs, scene, terminal);
    todo!()
}
