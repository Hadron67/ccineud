//! Single-line diagram models: drawing metadata, port anchors and labels.
//!
//! A model belongs to the client's [`crate::registry::ResourcePack`] and is
//! keyed by the SVG file stem. The drawing instructions live in the resource
//! layer's `symbol_shape` table parsed from the same SVG file; the model holds
//! the drawing slot, text label overrides, port anchors, parameter declarations
//! and port grouping.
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

use ccineud_codec_macros::{Decode as DeriveDecode, Encode as DeriveEncode};
use ccineud_resources::registry::{RegistryContext, RegistryId, RegistryType};
use ccineud_resources::shape::SymbolShape;
use ccineud_util::math::{Rect, Vec2};
use ccineud_util::str::Str;

use crate::expression::{Expected, Function, Scope, Type};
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
#[codec(decode_where = C: Scope + RegistryContext)]
pub enum TextPart {
    /// Literal text.
    Literal(Str),
    /// Localized text by resource table slot.
    L10n(RegistryId<L10nKey>),
    /// Numeric expression formatted with a fixed number of decimals.
    Number {
        /// Single-output numeric program.
        #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::F64)))]
        expr: Function,
        /// Digits after the decimal point.
        decimals: u8,
    },
    /// Text expression, inserted unchanged.
    Text {
        /// Single-output [`crate::expression::Value::Text`] program.
        #[codec(decode_ctx = ctx => &mut (&mut *ctx, Expected::Value(Type::Text)))]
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
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
#[codec(decode_where = C: Scope + RegistryContext)]
#[codec(check = self.check_decode())]
pub struct OneLineModelDef {
    /// Drawing table slot of this model's [`SymbolShape`].
    pub drawing: RegistryId<SymbolShapeEntry>,
    /// Text part overrides keyed by SVG text element `id`, sorted by `id`.
    pub labels: Vec<(Box<str>, TextLabel)>,
    /// Port anchors, one per declared port, ordered by port index.
    pub ports: Vec<SymbolPort>,
    /// Bounding box computed from the referenced drawing and the port anchors.
    pub bounds: Rect,
    /// Behavior parameters the model's expressions read, in model order.
    pub params: Vec<ModelParam>,
    /// Port group index of each external port, in port order.
    pub port_group: Vec<u16>,
    /// Merge groups and main ports of the port groups, indexed by group index.
    pub port_group_def: Vec<PortGroupDef>,
}

impl RegistryType for OneLineModelDef {
    const TYPE_NAME: &'static str = "OneLineModelDef";
}

impl OneLineModelDef {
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
