//! Single-line diagram symbols: the SVG-like vector art render draws in the
//! single-line view.
//!
//! Symbols belong to the client's [`crate::registry::ResourcePack`] and are keyed
//! by the stable key of the element definition they represent; the behavior pack
//! stores no symbol reference.
//!
//! A symbol is authored as a *display list* of drawing instructions, in the spirit
//! of SVG but without a document tree: render replays the list with one current
//! path and two optional paints. That is enough for schematic art (buses, breaker
//! squares, disconnector blades, transformer circles, ground symbols) while
//! keeping the format trivial to hash, compare and serialize.
//!
//! Replay contract:
//! * instructions apply in order; `BeginPath` opens a path and sets its paints,
//!   `MoveTo`/`LineTo` extend it, and `EndPath` closes the sub-list. A path is
//!   filled as if it were closed; `Circle` and `Text` are self-contained and may
//!   appear inside or outside a path;
//! * coordinates are symbol-local metres, stroke widths are metres as well, so a
//!   symbol scales uniformly with the camera; render may clamp the width to a
//!   device-pixel minimum;
//! * `BeginPath` and `EndPath` are balanced, and no `MoveTo`/`LineTo` appears
//!   outside a path;
//! * text is a template of localized literals and expression-valued parts,
//!   never a hard-coded string, so one symbol serves all instances of a
//!   definition and render keeps the localization table;
//!
//! A symbol is a list of variants; each variant is a display list plus one anchor
//! per external port of the owning definition. Render only replays the list and
//! picks a variant: it never invents geometry and never branches on the element
//! type.
//!
//! Variant selection contract: variants are tried in declaration order, the first
//! whose `predicate` evaluates to true wins, and the last variant must have
//! `predicate == None` so that a symbol is always renderable. The predicate is
//! evaluated against the element's parameters and declared output values.

use ccineud_pack_macros::Load as DeriveLoad;
use ccineud_util::io::Error as CodecError;
use ccineud_util::math::{Rect, Rgba, Vec2};
use ccineud_util::str::Str;

use crate::expression::Function;

use super::L10nKey;
use super::RegistryKey;

/// Horizontal alignment of a text primitive.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, DeriveLoad)]
pub enum TextAlign {
    /// Left edge at the anchor.
    Left,
    /// Centred on the anchor.
    Center,
    /// Right edge at the anchor.
    Right,
}

/// Stroke paint of one path or circle.
///
/// `width` is in symbol-local metres and must be positive and finite.
#[derive(Copy, Clone, Debug, PartialEq, DeriveLoad)]
pub struct StrokeStyle {
    /// Stroke colour.
    pub color: Rgba,
    /// Stroke width in metres.
    pub width: f32,
}

/// One part of a symbol text label.
///
/// A label is composed at draw time: literals are localized through
/// [`L10nKey`] and expression parts are evaluated and formatted. The expression
/// language therefore never concatenates strings by itself.
#[derive(Clone, Debug, PartialEq)]
pub enum TextPart {
    /// Literal text.
    Literal(Str),
    /// Localized text, with args
    L10n(Str),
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

/// A symbol text label: localized literals interleaved with expression values.
#[derive(Clone, Debug, Default, PartialEq, DeriveLoad)]
pub struct TextLabel {
    /// Parts in drawing order.
    pub parts: Vec<TextPart>,
}

/// One instruction of a symbol's display list.
///
/// The variants mirror SVG's `<path>`, `<circle>` and `<text>` elements, except
/// that a path is built incrementally between [`DrawInst::BeginPath`] and
/// [`DrawInst::EndPath`] instead of being one `d` attribute.
#[derive(Clone, Debug, PartialEq, DeriveLoad)]
pub enum DrawInst {
    /// Opens a path and sets its paints.
    ///
    /// A path with no paint is legal (it draws nothing); a path with neither
    /// stroke nor fill is dropped by render.
    BeginPath {
        /// Stroke paint, when the outline is drawn.
        stroke: Option<StrokeStyle>,
        /// Fill paint, when the interior is filled.
        fill: Option<Rgba>,
    },
    /// Closes the current path.
    EndPath,
    /// Starts a new subpath at `to`.
    MoveTo(Vec2<f32>),
    /// Appends a straight segment to the current subpath.
    LineTo(Vec2<f32>),
    /// Filled and/or stroked circle, self-contained.
    Circle {
        /// Centre in symbol-local metres.
        centre: Vec2<f32>,
        /// Radius in metres; must be positive.
        radius: f32,
        /// Stroke paint, when the outline is drawn.
        stroke: Option<StrokeStyle>,
        /// Fill paint, when the interior is filled.
        fill: Option<Rgba>,
    },
    /// One text label.
    Text {
        /// Anchor position.
        pos: Vec2<f32>,
        /// Cap height in metres.
        size: f32,
        /// Horizontal alignment.
        align: TextAlign,
        /// Localized literals and expression-valued parts.
        label: TextLabel,
        /// Colour.
        color: Rgba,
    },
}

/// One display list of a symbol variant.
///
/// The instructions are stored in replay order; the list is never empty for a
/// renderable variant, and its `BeginPath`/`EndPath` pairs are balanced.
#[derive(Clone, Debug, Default, PartialEq, DeriveLoad)]
pub struct SymbolShape {
    /// Instructions in replay order.
    pub draw_insts: Vec<DrawInst>,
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
    /// Geometry in replay order.
    pub shapes: Vec<SymbolShape>,
    /// Port anchors, one per external port of the owning definition.
    pub ports: Vec<SymbolPort>,
    /// Bounding box used for hit testing and camera fitting; it must contain
    /// every shape and anchor.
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
    /// Displayed name (used in the content browser).
    pub name: RegistryKey<L10nKey>,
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

impl ccineud_util::io::Encode for TextAlign {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        match self {
            TextAlign::Left => 0u8.encode(sink),
            TextAlign::Center => 1u8.encode(sink),
            TextAlign::Right => 2u8.encode(sink),
        }
    }
}

impl ccineud_util::io::Decode for TextAlign {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(TextAlign::Left),
            1 => Ok(TextAlign::Center),
            2 => Ok(TextAlign::Right),
            _ => Err(CodecError::Malformed),
        }
    }
}

/// Encoded in declaration order: `color`, `width`.
impl ccineud_util::io::Encode for StrokeStyle {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.color.encode(sink)?;
        self.width.encode(sink)
    }
}

impl ccineud_util::io::Decode for StrokeStyle {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(StrokeStyle {
            color: Rgba::decode(source)?,
            width: f32::decode(source)?,
        })
    }
}

/// Variants are numbered in declaration order: `Literal = 0`, `L10n = 1`,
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
            TextPart::L10n(text) => {
                1u8.encode(sink)?;
                text.encode(sink)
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
            1 => Ok(TextPart::L10n(Str::decode(source)?)),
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

/// Variants are numbered in declaration order: `BeginPath = 0`,
/// `EndPath = 1`, `MoveTo = 2`, `LineTo = 3`, `Circle = 4`, `Text = 5`.
impl ccineud_util::io::Encode for DrawInst {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        match self {
            DrawInst::BeginPath { stroke, fill } => {
                0u8.encode(sink)?;
                stroke.encode(sink)?;
                fill.encode(sink)
            }
            DrawInst::EndPath => 1u8.encode(sink),
            DrawInst::MoveTo(to) => {
                2u8.encode(sink)?;
                to.encode(sink)
            }
            DrawInst::LineTo(to) => {
                3u8.encode(sink)?;
                to.encode(sink)
            }
            DrawInst::Circle {
                centre,
                radius,
                stroke,
                fill,
            } => {
                4u8.encode(sink)?;
                centre.encode(sink)?;
                radius.encode(sink)?;
                stroke.encode(sink)?;
                fill.encode(sink)
            }
            DrawInst::Text {
                pos,
                size,
                align,
                label,
                color,
            } => {
                5u8.encode(sink)?;
                pos.encode(sink)?;
                size.encode(sink)?;
                align.encode(sink)?;
                label.encode(sink)?;
                color.encode(sink)
            }
        }
    }
}

impl ccineud_util::io::Decode for DrawInst {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        match u8::decode(source)? {
            0 => Ok(DrawInst::BeginPath {
                stroke: Option::<StrokeStyle>::decode(source)?,
                fill: Option::<Rgba>::decode(source)?,
            }),
            1 => Ok(DrawInst::EndPath),
            2 => Ok(DrawInst::MoveTo(Vec2::decode(source)?)),
            3 => Ok(DrawInst::LineTo(Vec2::decode(source)?)),
            4 => Ok(DrawInst::Circle {
                centre: Vec2::decode(source)?,
                radius: f32::decode(source)?,
                stroke: Option::<StrokeStyle>::decode(source)?,
                fill: Option::<Rgba>::decode(source)?,
            }),
            5 => Ok(DrawInst::Text {
                pos: Vec2::decode(source)?,
                size: f32::decode(source)?,
                align: TextAlign::decode(source)?,
                label: TextLabel::decode(source)?,
                color: Rgba::decode(source)?,
            }),
            _ => Err(CodecError::Malformed),
        }
    }
}

impl ccineud_util::io::Encode for SymbolShape {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.draw_insts.encode(sink)
    }
}

impl ccineud_util::io::Decode for SymbolShape {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(SymbolShape {
            draw_insts: Vec::decode(source)?,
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

/// Encoded in declaration order: `predicate`, `shapes`, `ports`, `bounds`.
impl ccineud_util::io::Encode for SymbolVariant {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.predicate.encode(sink)?;
        self.shapes.encode(sink)?;
        self.ports.encode(sink)?;
        self.bounds.encode(sink)
    }
}

impl ccineud_util::io::Decode for SymbolVariant {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(SymbolVariant {
            predicate: Option::<Function>::decode(source)?,
            shapes: Vec::<SymbolShape>::decode(source)?,
            ports: Vec::<SymbolPort>::decode(source)?,
            bounds: Rect::decode(source)?,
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
            name: RegistryKey::<L10nKey>::decode(source)?,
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
