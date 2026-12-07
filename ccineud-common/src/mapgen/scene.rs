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
//! Reference contract: [`SceneTerminal::op`] and
//! [`crate::registry::map::SceneWaypoint::op`] index a strictly earlier
//! [`crate::registry::map::SceneOp::PlaceElement`] of the *same* scene; a forward
//! or self reference is rejected before any object is created, so a failed scene
//! never leaves a half-built world.

use crate::registry::element::{ElementDef, ElementPort};
use crate::registry::map::{MapPreset, Scene, SceneOp, SceneTerminal};
use crate::registry::Registries;
use crate::registry::RegistryKey;
use crate::world::{World, WorldError};

/// SCAFFOLDING ITEM
///
/// Starting-scene failure.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SceneError {
    /// The map specification or scene preset does not exist.
    UnknownMap,
    /// A scene operation references a definition that does not exist.
    UnknownProto,
    /// A connect or line operation references a later (or itself) place
    /// operation.
    DanglingTerminal,
    /// A connect or line operation references a port the element does not
    /// declare.
    PortOutOfRange,
    /// A line operation references a waypoint the element does not declare.
    WaypointOutOfRange,
    /// The world rejected an operation.
    World(WorldError),
}

/// SCAFFOLDING ITEM
///
/// Projects a scene: the world operations it will perform, without performing
/// them. Used for validation and for the new-document preview.
pub fn build_start_scene(
    regs: &Registries,
    preset: RegistryKey<MapPreset>,
) -> Result<Scene, SceneError> {
    let preset = regs.map_preset.get(preset).ok_or(SceneError::UnknownMap)?;
    validate_scene(regs, &preset.start)?;
    Ok(preset.start.clone())
}

/// SCAFFOLDING ITEM
///
/// Validates a whole scene against the registry and its own reference rules
/// before anything is created.
///
/// Contract: every definition key exists, every terminal and waypoint refers to a
/// strictly earlier `PlaceElement`, every port and waypoint is in range, every
/// waypoint appears at most once, and the two line endpoints belong to different
/// elements.
pub fn validate_scene(regs: &Registries, scene: &Scene) -> Result<(), SceneError> {
    let _ = (regs, scene);
    todo!("walk the operations and resolve every key, terminal and waypoint")
}

/// SCAFFOLDING ITEM
///
/// Applies a scene to a world.
///
/// Validation runs first ([`validate_scene`]), so a rejected scene leaves the
/// world untouched. Operations are applied in order; `Connect` resolves its
/// terminal references through the element handles produced by the preceding
/// `PlaceElement` operations, and `PlaceLine` maps its waypoints to the
/// corresponding element slots.
pub fn apply_scene(world: &mut World, scene: &Scene) -> Result<(), SceneError> {
    let _ = (world, scene);
    todo!("validate, then create elements and lines and wire the terminals")
}

/// SCAFFOLDING ITEM
///
/// Resolves one scene terminal to a placed element definition and port.
///
/// Returns [`SceneError::DanglingTerminal`] when the referenced operation does
/// not exist or is not a `PlaceElement`, and [`SceneError::PortOutOfRange`] when
/// the port is outside the definition. The "strictly earlier" rule is checked by
/// [`validate_scene`], which knows the referring operation's index.
pub fn resolve_terminal(
    regs: &Registries,
    scene: &Scene,
    terminal: SceneTerminal,
) -> Result<(RegistryKey<ElementDef>, ElementPort), SceneError> {
    let op = scene
        .ops
        .get(terminal.op as usize)
        .ok_or(SceneError::DanglingTerminal)?;
    let proto = match op {
        SceneOp::PlaceElement { proto, .. } => *proto,
        SceneOp::PlaceLine { .. } | SceneOp::Connect { .. } => {
            return Err(SceneError::DanglingTerminal)
        }
    };
    let def = regs
        .element_def
        .get(proto)
        .ok_or(SceneError::UnknownProto)?;
    if terminal.port.index() as usize >= def.ports.len() {
        return Err(SceneError::PortOutOfRange);
    }
    Ok((proto, terminal.port))
}
