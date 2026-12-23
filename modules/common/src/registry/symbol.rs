//! Single-line diagram models: drawing metadata, port anchors and labels.
//!
//! A model belongs to the client's [`crate::registry::ResourcePack`] and is
//! keyed by the SVG file stem. Each model directly owns its guarded drawing
//! instructions in the game frame, its text label overrides, port anchors,
//! parameter declarations and port grouping; the file syntax is interpreted by
//! `crate::resource_models`.
//!
//! A model is self-describing: its `params` list declares the behavior
//! parameters its label expressions may read, in the model's own order. Labels
//! are compiled once against that declaration when the resource pack loads.
//! Whether an element definition can use the model is decided per document by
//! [`crate::registry::bindings::ResourceBindings`], which matches the model's
//! parameters against the element definition by name and type.
//!
//! Port groups: `port_group[i]` is the group of external port `i`.
//! `port_group_def[g]` records the group's merge group and its main port.
//! When a port group is merged, all its ports resolve to the anchor and
//! direction of the main port; unmerged ports keep their own anchors.

use ccineud_codec_macros::{
    Computed as DeriveComputed, Decode as DeriveDecode, Encode as DeriveEncode,
};
use ccineud_resources::registry::{RegistryId, RegistryType};
use ccineud_resources::shape::{DrawInst, SymbolShape};
use ccineud_util::math::{Rect, Vec2};
use ccineud_util::str::Str;

use crate::expression::Function;
use crate::registry::model::ModelParam;

use super::L10nKey;

/// Temporary content-table entry holding one single-line drawing.
///
/// The resource layer's [`SymbolShape`] is a generic drawing value and no
/// longer carries registry entry type identity. Until a model embeds its
/// drawing directly, the resource pack keeps its drawings in a table of these
/// entries and the model's `drawing` field addresses a slot.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub struct SymbolShapeEntry(pub SymbolShape);

impl RegistryType for SymbolShapeEntry {
    const TYPE_NAME: &'static str = "SymbolShape";
}

/// One part of a symbol text label.
///
/// A label is composed at draw time: literals are copied unchanged, localized
/// parts resolve through the localized table, and expression parts are
/// evaluated and formatted. The expression language therefore never
/// concatenates strings by itself.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub enum TextPart {
    /// Literal text.
    Literal(Str),
    /// Localized text by resource table slot.
    L10n(RegistryId<L10nKey>),
    /// Numeric expression formatted with a fixed number of decimals.
    Number {
        /// Single-output numeric program.
        expr: Function,
        /// Digits after the decimal point.
        decimals: u8,
    },
    /// Text expression, inserted unchanged.
    Text {
        /// Single-output [`crate::expression::Value::Text`] program.
        expr: Function,
    },
}

/// A symbol text label: localized and expression-valued parts.
#[derive(Clone, Debug, Default, PartialEq, DeriveEncode, DeriveDecode)]
pub struct TextLabel {
    /// Parts in drawing order.
    pub parts: Vec<TextPart>,
}

/// Where one external port attaches to the symbol.
///
/// Anchors are ordered like [`super::element::ElementDef::ports`], so anchor `i`
/// is port `i`. A direction of length zero means "any direction" (the router may
/// leave in any direction).
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub struct SymbolPort {
    /// Position in symbol-local metres.
    pub pos: Vec2<f32>,
    /// Preferred outgoing direction, usually a unit vector.
    pub direction: Vec2<f32>,
}

/// One port group of the model.
#[derive(Copy, Clone, Debug, PartialEq, Eq, DeriveEncode, DeriveDecode)]
pub struct PortGroupDef {
    /// Groups of one element with the same merge-group number are merged and
    /// unmerged as one unit, while remaining separate terminals.
    pub merge_group: u16,
    /// External port index of the group's main port. When the group is merged
    /// every port of the group resolves to this port's anchor and direction.
    pub main_port: u16,
}

/// One single-line diagram model of a [`crate::registry::ResourcePack`].
///
/// Only the non-derived fields are stored and encoded; `params` is laid out
/// before the label expressions that read it, and `bounds` is rebuilt from the
/// embedded drawing and port anchors after every decode.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode, DeriveComputed)]
#[codec(check = self.check_decode())]
pub struct OneLineModelDef {
    /// Guarded drawing instructions in the game model frame.
    pub drawing: SymbolShape,
    /// Behavior parameters the model's expressions read, in model order.
    pub params: Vec<ModelParam>,
    /// Text part overrides keyed by SVG text element `id`, sorted by `id`.
    pub labels: Vec<(Box<str>, TextLabel)>,
    /// Port anchors, one per declared port, ordered by port index.
    pub ports: Vec<SymbolPort>,
    /// Bounding box computed from the embedded drawing and the port anchors.
    #[codec(computed = symbol_bounds(&drawing, &ports))]
    pub bounds: Rect,
    /// Port group index of each external port, in port order.
    pub port_group: Vec<u16>,
    /// Merge groups and main ports of the port groups, indexed by group index.
    pub port_group_def: Vec<PortGroupDef>,
}

impl RegistryType for OneLineModelDef {
    const TYPE_NAME: &'static str = "OneLineModelDef";
}

impl OneLineModelDef {
    /// Builds a model from its stored fields, recomputes the derived boundary
    /// and runs the semantic checks; handwritten loaders call this instead of
    /// reconstructing `bounds` themselves.
    pub(crate) fn finish(
        drawing: SymbolShape,
        params: Vec<ModelParam>,
        labels: Vec<(Box<str>, TextLabel)>,
        ports: Vec<SymbolPort>,
        port_group: Vec<u16>,
        port_group_def: Vec<PortGroupDef>,
    ) -> Result<OneLineModelDef, Box<str>> {
        let value = OneLineModelDef::compute_fields(
            drawing,
            params,
            labels,
            ports,
            port_group,
            port_group_def,
        )?;
        value.check_decode().map_err(Box::from)?;
        Ok(value)
    }

    fn check_decode(&self) -> Result<(), &'static str> {
        if self.ports.len() != self.port_group.len() || self.port_group_def.len() > self.ports.len()
        {
            return Err("port group table does not match the port list");
        }
        let mut used = vec![false; self.port_group_def.len()];
        for (port_index, group) in self.port_group.iter().enumerate() {
            let index = usize::from(*group);
            if index >= self.port_group_def.len() {
                return Err("port group index is out of range");
            }
            used[index] = true;
            if port_index == usize::from(self.port_group_def[index].main_port) {
                continue;
            }
            let main = usize::from(self.port_group_def[index].main_port);
            if main >= self.ports.len() || self.port_group[main] != *group {
                return Err("port group main port is inconsistent");
            }
        }
        if used.iter().any(|used| !used) {
            return Err("port group is unused");
        }
        for inst in &self.drawing.draw_insts {
            if let DrawInst::BrIf { condition, .. } = inst {
                if usize::from(*condition) >= self.port_group_def.len() {
                    return Err("conditional drawing references an unknown port group");
                }
            }
        }
        let mut names: Vec<&str> = Vec::with_capacity(self.params.len());
        for param in &self.params {
            if param.name.as_str().is_empty()
                || names.iter().any(|name| *name == param.name.as_str())
            {
                return Err("model parameter name is empty or duplicated");
            }
            names.push(param.name.as_str());
        }
        Ok(())
    }
}

/// Bounding box of the embedded drawing and its port anchors.
fn symbol_bounds(shape: &SymbolShape, ports: &[SymbolPort]) -> Result<Rect, Box<str>> {
    let mut min = Vec2::new(f32::INFINITY, f32::INFINITY);
    let mut max = Vec2::new(f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut any = false;
    let mut grow = |x: f32, y: f32| -> Result<(), Box<str>> {
        if !x.is_finite() || !y.is_finite() {
            return Err(Box::from("drawing contains a non-finite coordinate"));
        }
        any = true;
        min.x = min.x.min(x);
        min.y = min.y.min(y);
        max.x = max.x.max(x);
        max.y = max.y.max(y);
        Ok(())
    };
    for inst in &shape.draw_insts {
        match inst {
            DrawInst::BeginPath { .. } | DrawInst::EndPath => {}
            DrawInst::BrIf { .. } => {}
            DrawInst::MoveTo(point) | DrawInst::LineTo(point) => grow(point.x, point.y)?,
            DrawInst::Circle { centre, radius, .. } => {
                if !radius.is_finite() || *radius < 0.0 {
                    return Err(Box::from("circle radius must be finite and non-negative"));
                }
                grow(centre.x - radius, centre.y - radius)?;
                grow(centre.x + radius, centre.y + radius)?;
            }
            DrawInst::Text { pos, size, .. } => {
                if !size.is_finite() || *size < 0.0 {
                    return Err(Box::from("text size must be finite and non-negative"));
                }
                grow(pos.x - size, pos.y - size)?;
                grow(pos.x + size, pos.y + size)?;
            }
        }
    }
    for port in ports {
        grow(port.pos.x, port.pos.y)?;
        grow(port.direction.x, port.direction.y)?;
    }
    if !any || !min.x.is_finite() || !min.y.is_finite() || !max.x.is_finite() || !max.y.is_finite()
    {
        return Err(Box::from("drawing and ports produce no finite bounds"));
    }
    Ok(Rect { min, max })
}
