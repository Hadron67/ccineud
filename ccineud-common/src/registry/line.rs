//! SCAFFOLDING ITEM
//!
//! Line (branch) definitions: the electrical parameters of a conductor plus the
//! style its geometry is routed with.
//!
//! A line object in the world carries a definition key, a polyline path and a
//! parameter set. The electrical model treats the path as one branch per span;
//! the pure routing helpers live in [`crate::line_geometry`].

use super::element::TagSet;
use super::expression::Symbol;
use super::model::ModelDef;
use super::param::ParamDef;
use super::symbol::OneLineSymbolDef;
use super::L10nKey;
use super::RegistryKey;

/// SCAFFOLDING ITEM
///
/// Pure geometry style of a line, consumed by [`crate::line_geometry`].
#[derive(Clone, Debug, PartialEq)]
pub struct LineGeometryStyle {
    /// Whether the path is routed with right angles instead of straight
    /// point-to-point segments.
    pub orthogonal: bool,
    /// Number of phases (1 for DC, 3 for AC); the renderer offsets parallel
    /// conductors by [`LineGeometryStyle::phase_spacing`].
    pub phases: u8,
    /// Lateral distance between phase conductors, in metres.
    pub phase_spacing: f32,
    /// Preferred span length between towers, in metres; routing subdivides long
    /// segments to respect it.
    pub span_length: f32,
    /// Vertical sag of a span at midspan, in metres.
    pub sag: f32,
    /// Minimum clearance above the terrain, in metres.
    pub clearance: f32,
}

/// SCAFFOLDING ITEM
///
/// One line definition.
#[derive(Clone, Debug, PartialEq)]
pub struct LineDef {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
    /// Tags for rule and UI dispatch.
    pub tags: TagSet,
    /// Electrical parameters, per unit length where applicable.
    pub params: Vec<ParamDef>,
    /// Routing style.
    pub style: LineGeometryStyle,
    /// Single-line symbol; anchor 0 is the start, anchor 1 the end.
    pub symbol: RegistryKey<OneLineSymbolDef>,
    /// Tower model placed at every span boundary.
    pub tower_model: RegistryKey<ModelDef>,
    /// Conductor model used for the drawn cable.
    pub conductor_model: RegistryKey<ModelDef>,
}

impl LineDef {
    /// SCAFFOLDING ITEM
    ///
    /// Default parameter set of a freshly drawn line.
    pub fn default_params(&self) -> super::param::ParamSet {
        super::param::ParamSet::defaults(&self.params)
    }

    /// SCAFFOLDING ITEM
    ///
    /// Parameter declaration by stable key.
    pub fn param(&self, key: &Symbol) -> Option<&ParamDef> {
        self.params.iter().find(|param| &param.key == key)
    }

    /// SCAFFOLDING ITEM
    ///
    /// The render-facing projection.
    pub fn visual(&self) -> LineVisual {
        LineVisual {
            name: self.name,
            desc: self.desc,
            tags: self.tags.clone(),
            style: self.style.clone(),
            symbol: self.symbol,
            tower_model: self.tower_model,
            conductor_model: self.conductor_model,
        }
    }
}

/// SCAFFOLDING ITEM
///
/// The part of a [`LineDef`] that render is allowed to see.
///
/// Built in lockstep with [`crate::registry::Registries::line_def`].
#[derive(Clone, Debug, PartialEq)]
pub struct LineVisual {
    /// Displayed name.
    pub name: RegistryKey<L10nKey>,
    /// Displayed description.
    pub desc: RegistryKey<L10nKey>,
    /// Tags for UI grouping and filtering.
    pub tags: TagSet,
    /// Routing style.
    pub style: LineGeometryStyle,
    /// Single-line symbol.
    pub symbol: RegistryKey<OneLineSymbolDef>,
    /// Tower model.
    pub tower_model: RegistryKey<ModelDef>,
    /// Conductor model.
    pub conductor_model: RegistryKey<ModelDef>,
}
