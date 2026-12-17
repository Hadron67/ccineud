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

use ccineud_resources::registry::RegistryId;
use ccineud_resources::shape::SymbolShape;
use ccineud_util::io::Error as CodecError;
use ccineud_util::math::{Rect, Vec2};
use ccineud_util::str::Str;

use crate::expression::Function;
use crate::registry::model::ModelParam;

use super::L10nKey;

/// One part of a symbol text label.
///
/// A label is composed at draw time: literals are copied unchanged, localized
/// parts resolve through the localized table, and expression parts are
/// evaluated and formatted. The expression language therefore never
/// concatenates strings by itself.
#[derive(Clone, Debug, PartialEq)]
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
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextLabel {
    /// Parts in drawing order.
    pub parts: Vec<TextPart>,
}

/// Where one external port attaches to the symbol.
///
/// Anchors are ordered like [`super::element::ElementDef::ports`], so anchor `i`
/// is port `i`. A direction of length zero means "any direction" (the router may
/// leave in any direction).
#[derive(Clone, Debug, PartialEq)]
pub struct SymbolPort {
    /// Position in symbol-local metres.
    pub pos: Vec2<f32>,
    /// Preferred outgoing direction, usually a unit vector.
    pub direction: Vec2<f32>,
}

/// One port group of the model.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PortGroupDef {
    /// Groups of one element with the same merge-group number are merged and
    /// unmerged as one unit, while remaining separate terminals.
    pub merge_group: u16,
    /// External port index of the group's main port. When the group is merged
    /// every port of the group resolves to this port's anchor and direction.
    pub main_port: u16,
}

/// One single-line diagram model of a [`crate::registry::ResourcePack`].
#[derive(Clone, Debug, PartialEq)]
pub struct OneLineModelDef {
    /// Drawing table slot of this model's [`SymbolShape`].
    pub drawing: RegistryId<SymbolShape>,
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

/// Text parts are numbered in declaration order: `Literal = 0`, `L10n = 1`,
/// `Number = 2`, `Text = 3`.
impl ccineud_util::io::Encode for TextPart {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        match self {
            TextPart::Literal(text) => {
                0u8.encode(sink)?;
                text.encode(sink)
            }
            TextPart::L10n(id) => {
                1u8.encode(sink)?;
                id.encode(sink)
            }
            TextPart::Number { expr, decimals } => {
                2u8.encode(sink)?;
                expr.encode(sink)?;
                decimals.encode(sink)
            }
            TextPart::Text { expr } => {
                3u8.encode(sink)?;
                expr.encode(sink)
            }
        }
    }
}

impl ccineud_util::io::Decode for TextPart {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(TextPart::Literal(Str::decode(source)?)),
            1 => Ok(TextPart::L10n(RegistryId::<L10nKey>::decode(source)?)),
            2 => Ok(TextPart::Number {
                expr: Function::decode(source)?,
                decimals: u8::decode(source)?,
            }),
            3 => Ok(TextPart::Text {
                expr: Function::decode(source)?,
            }),
            _ => Err(CodecError::Malformed),
        }
    }
}

impl ccineud_util::io::Encode for TextLabel {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.parts.encode(sink)
    }
}

impl ccineud_util::io::Decode for TextLabel {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(TextLabel {
            parts: Vec::decode(source)?,
        })
    }
}

/// Encoded in declaration order: `pos`, `direction`.
impl ccineud_util::io::Encode for SymbolPort {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.pos.encode(sink)?;
        self.direction.encode(sink)
    }
}

impl ccineud_util::io::Decode for SymbolPort {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(SymbolPort {
            pos: Vec2::decode(source)?,
            direction: Vec2::decode(source)?,
        })
    }
}

/// Encoded in declaration order: `merge_group`, `main_port`.
impl ccineud_util::io::Encode for PortGroupDef {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.merge_group.encode(sink)?;
        self.main_port.encode(sink)
    }
}

impl ccineud_util::io::Decode for PortGroupDef {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(PortGroupDef {
            merge_group: u16::decode(source)?,
            main_port: u16::decode(source)?,
        })
    }
}

/// Encoded in declaration order: `drawing`, `labels`, `ports`, `bounds`,
/// `params`, `port_group`, `port_group_def`.
impl ccineud_util::io::Encode for OneLineModelDef {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.drawing.encode(sink)?;
        let count = u32::try_from(self.labels.len()).map_err(|_| CodecError::Unsupported)?;
        count.encode(sink)?;
        for (id, label) in &self.labels {
            id.as_ref().encode(sink)?;
            label.encode(sink)?;
        }
        self.ports.encode(sink)?;
        self.bounds.encode(sink)?;
        self.params.encode(sink)?;
        self.port_group.encode(sink)?;
        self.port_group_def.encode(sink)
    }
}

impl ccineud_util::io::Decode for OneLineModelDef {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let drawing = RegistryId::<SymbolShape>::decode(source)?;
        let count = u32::decode(source)? as usize;
        let mut labels = Vec::with_capacity(count.min(4096));
        for _ in 0..count {
            let id = String::decode(source)?.into_boxed_str();
            let label = TextLabel::decode(source)?;
            labels.push((id, label));
        }
        let ports = Vec::<SymbolPort>::decode(source)?;
        let bounds = Rect::decode(source)?;
        let params = Vec::<ModelParam>::decode(source)?;
        let port_group = Vec::<u16>::decode(source)?;
        let port_group_def = Vec::<PortGroupDef>::decode(source)?;
        if ports.len() != port_group.len() || port_group_def.len() > ports.len() {
            return Err(CodecError::Malformed);
        }
        let mut used = vec![false; port_group_def.len()];
        for (port_index, group) in port_group.iter().enumerate() {
            let index = usize::from(*group);
            if index >= port_group_def.len() {
                return Err(CodecError::Malformed);
            }
            used[index] = true;
            if port_index == usize::from(port_group_def[index].main_port) {
                continue;
            }
            let main = usize::from(port_group_def[index].main_port);
            if main >= ports.len() || port_group[main] != *group {
                return Err(CodecError::Malformed);
            }
        }
        if used.iter().any(|used| !used) {
            return Err(CodecError::Malformed);
        }
        let mut names: Vec<&str> = Vec::with_capacity(params.len());
        for param in &params {
            if param.name.as_str().is_empty()
                || names.iter().any(|name| *name == param.name.as_str())
            {
                return Err(CodecError::Malformed);
            }
            names.push(param.name.as_str());
        }
        Ok(OneLineModelDef {
            drawing,
            labels,
            ports,
            bounds,
            params,
            port_group,
            port_group_def,
        })
    }
}
