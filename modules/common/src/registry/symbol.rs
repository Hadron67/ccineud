//! Single-line diagram symbols: the drawing metadata and port anchors the
//! single-line view uses.
//!
//! A symbol model belongs to the client's [`crate::registry::ResourcePack`] and
//! is keyed by the stable key of the element definition it represents. The
//! actual drawing instructions live in the resource layer's `symbol_shape`
//! table (parsed from SVG files); a variant references them through a
//! [`RegistryId`], optionally overrides text element parts through `labels`,
//! carries its port anchors and its computed bounds.
//!
//! Variant selection contract: variants are tried in declaration order, the
//! first whose `predicate` evaluates to true wins, and the last variant must
//! have `predicate == None` so that a symbol is always renderable. The
//! predicate is evaluated against the element's parameters and declared output
//! values.

use ccineud_resources::registry::RegistryId;
use ccineud_resources::shape::SymbolShape;
use ccineud_resources_macros::Load as DeriveLoad;
use ccineud_util::io::Error as CodecError;
use ccineud_util::math::{Rect, Vec2};
use ccineud_util::str::Str;

use crate::expression::Function;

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
#[derive(Clone, Debug, Default, PartialEq, DeriveLoad)]
pub struct TextLabel {
    /// Parts in drawing order.
    pub parts: Vec<TextPart>,
}

/// Where one external port of the owning definition attaches to the symbol.
///
/// Anchors are ordered like [`super::element::ElementDef::ports`], so anchor `i`
/// is port `i`. A direction of length zero means "any direction" (the router may
/// leave in any direction).
#[derive(Clone, Debug, PartialEq, DeriveLoad)]
pub struct SymbolPort {
    /// Position in symbol-local metres.
    pub pos: Vec2<f32>,
    /// Preferred outgoing direction, usually a unit vector.
    pub direction: Vec2<f32>,
}

/// One selectable drawing variant of a symbol.
#[derive(Clone, Debug, PartialEq)]
pub struct SymbolVariant {
    /// Selector; `None` marks the unconditional fallback variant, which must be
    /// the last one.
    pub predicate: Option<Function>,
    /// Drawing table slot of this variant's [`SymbolShape`].
    pub drawing: RegistryId<SymbolShape>,
    /// Text part overrides keyed by SVG text element `id`, sorted by `id`.
    pub labels: Vec<(Box<str>, TextLabel)>,
    /// Port anchors, one per external port of the owning definition.
    pub ports: Vec<SymbolPort>,
    /// Bounding box computed from the referenced drawing and the port anchors.
    pub bounds: Rect,
}

/// Merge grouping of one port group of the owning element.
#[derive(Copy, Clone, Debug, PartialEq, Eq, DeriveLoad)]
pub struct PortGroupDef {
    /// Groups of one element with the same merge-group number are merged and
    /// unmerged as one unit, while remaining separate terminals.
    pub merge_group: u16,
}

/// One single-line diagram model of a [`crate::registry::ResourcePack`].
///
/// The model is bound to an element definition by its stable key. It carries
/// the selectable drawing variants and the element-level port grouping that
/// decides which ports a merged single-line symbol collapses. The port group
/// mapping is ordered like the owning definition's ports and is shared by all
/// variants.
#[derive(Clone, Debug, PartialEq)]
pub struct OneLineModelDef {
    /// Displayed name (resource localization table slot).
    pub name: RegistryId<L10nKey>,
    /// Variants in selection order; never empty, last has `predicate == None`.
    pub variants: Vec<SymbolVariant>,
    /// Port group index of each external port, in definition port order.
    pub port_group: Vec<u16>,
    /// Merge groups of the port groups, indexed by port group index.
    pub port_group_def: Vec<PortGroupDef>,
}

impl OneLineModelDef {
    /// Picks the first variant whose predicate holds for the given object.
    ///
    /// `select` maps a predicate program to its truth value; main supplies a
    /// closure that evaluates it against the object's parameters and declared
    /// outputs. The fallback variant makes the result always `Some` for a
    /// validated symbol.
    pub fn select_variant(
        &self,
        mut select: impl FnMut(&Function) -> bool,
    ) -> Option<&SymbolVariant> {
        self.variants
            .iter()
            .find(|variant| match &variant.predicate {
                Some(predicate) => select(predicate),
                None => true,
            })
    }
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

/// Encoded in declaration order: `predicate`, `drawing`, `labels`, `ports`,
/// `bounds`.
impl ccineud_util::io::Encode for SymbolVariant {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.predicate.encode(sink)?;
        self.drawing.encode(sink)?;
        let count = u32::try_from(self.labels.len()).map_err(|_| CodecError::Unsupported)?;
        count.encode(sink)?;
        for (id, label) in &self.labels {
            id.as_ref().encode(sink)?;
            label.encode(sink)?;
        }
        self.ports.encode(sink)?;
        self.bounds.encode(sink)
    }
}

impl ccineud_util::io::Decode for SymbolVariant {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let predicate = Option::<Function>::decode(source)?;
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
        Ok(SymbolVariant {
            predicate,
            drawing,
            labels,
            ports,
            bounds,
        })
    }
}

/// Encoded in declaration order: `name`, `variants`, `port_group`,
/// `port_group_def`.
impl ccineud_util::io::Encode for OneLineModelDef {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.name.encode(sink)?;
        self.variants.encode(sink)?;
        self.port_group.encode(sink)?;
        self.port_group_def.encode(sink)
    }
}

impl ccineud_util::io::Decode for OneLineModelDef {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(OneLineModelDef {
            name: RegistryId::<L10nKey>::decode(source)?,
            variants: Vec::<SymbolVariant>::decode(source)?,
            port_group: Vec::<u16>::decode(source)?,
            port_group_def: Vec::<PortGroupDef>::decode(source)?,
        })
    }
}

/// Encoded as one `u16`: `merge_group`.
impl ccineud_util::io::Encode for PortGroupDef {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.merge_group.encode(sink)
    }
}

impl ccineud_util::io::Decode for PortGroupDef {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(PortGroupDef {
            merge_group: u16::decode(source)?,
        })
    }
}
