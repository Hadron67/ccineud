//! 3D models of the first content pack.
//!
//! Models are extruded vector art plus terminal and waypoint anchors. The tower,
//! conductor, transformer, converter and building models share one format; the
//! anchors are what makes conductor routing exact instead of visual guesswork.

use crate::math::{Aabb, Vec3};
use crate::registry::model::{Model3DDef, ModelPort, ModelPortId};
use crate::registry::{L10nKey, Registry, RegistryBuilder};

use super::{lookup, ContentError};

/// Builds the model table.
///
/// The first skeleton defines one two-port generic model; real geometry and
/// anchors are content work recorded in `doc/todo.md`.
pub(super) fn build(l10n: &Registry<L10nKey>) -> Result<Registry<Model3DDef>, ContentError> {
    let mut builder = RegistryBuilder::new();
    let port = |x: f32| ModelPort {
        position: Vec3::new(x, 0.0, 0.0),
        normal: Vec3::new(if x < 0.0 { -1.0 } else { 1.0 }, 0.0, 0.0),
        direction: Vec3::ZERO,
    };
    builder.add(
        "model.generic",
        Model3DDef {
            name: lookup(l10n, "l10n.model.generic.name")?,
            primitives: Vec::new(),
            port_defs: vec![port(-1.0), port(1.0)],
            external_ports: vec![ModelPortId::new(0), ModelPortId::new(1)],
            waypoint_ports: Vec::new(),
            bounds: Aabb {
                min: Vec3::new(-1.0, -1.0, 0.0),
                max: Vec3::new(1.0, 1.0, 1.0),
            },
        },
    );
    builder.finish().map_err(ContentError::from)
}
