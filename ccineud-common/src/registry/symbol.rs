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

use ccineud_util::str::Str;

use crate::expression::Function;
use crate::math::{Rect, Rgba, Vec2};

use super::L10nKey;
use super::RegistryKey;

/// Horizontal alignment of a text primitive.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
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
#[derive(Copy, Clone, Debug, PartialEq)]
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
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextLabel {
    /// Parts in drawing order.
    pub parts: Vec<TextPart>,
}

/// One instruction of a symbol's display list.
///
/// The variants mirror SVG's `<path>`, `<circle>` and `<text>` elements, except
/// that a path is built incrementally between [`DrawInst::BeginPath`] and
/// [`DrawInst::EndPath`] instead of being one `d` attribute.
#[derive(Clone, Debug, PartialEq)]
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
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SymbolShape {
    /// Instructions in replay order.
    pub draw_insts: Vec<DrawInst>,
}

/// Where one external port of the owning definition attaches to the symbol.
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
    /// Phase group of the port, used to collapse parallel phase conductors. This
    /// only affects displaying, the engine is agnostic of phases: n phases is
    /// simply n connections.
    ///
    /// When displaying in the single-line diagram, the engine will attempt to
    /// merge ports and lines with the same phase group into one line. After
    /// merging, the port with the highest priority within the group is displayed.
    /// E.g.:
    ///
    /// ```text
    ///           [port1, PG = 0, priority = 2] --------- [port1, PG = 1, priority = 1]
    /// element A [port2, PG = 0, priority = 1] --------- [port2, PG = 1, priority = 3] element B
    ///           [port3, PG = 0, priority = 3] --------- [port3, PG = 1, priority = 2]
    /// ```
    ///
    /// becomes
    ///
    /// ```text
    /// element A [port3] -------------- [port2] element B
    /// ```
    pub phase_group: u32,
    /// Priority of this port inside its phase group; the largest priority of a
    /// connected group is the one drawn.
    pub phase_group_port_priority: u32,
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

/// One single-line symbol of a [`crate::registry::ResourcePack`].
#[derive(Clone, Debug, PartialEq)]
pub struct OneLineSymbolDef {
    /// Displayed name (used in the content browser).
    pub name: RegistryKey<L10nKey>,
    /// Variants in selection order; never empty, last has `predicate == None`.
    pub variants: Vec<SymbolVariant>,
}

impl OneLineSymbolDef {
    /// Picks the first variant whose predicate holds for the given object.
    ///
    /// `select` maps a predicate program to its truth value; main supplies a
    /// closure that evaluates it against the object's parameters and declared
    /// outputs. The fallback variant makes the result always `Some` for a
    /// validated symbol.
    pub fn select_variant(&self, select: impl FnMut(&Function) -> bool) -> Option<&SymbolVariant> {
        let _ = select;
        todo!("walk the variants in order and return the first matching one")
    }
}

impl ccineud_util::io::Encode for TextAlign {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let _ = (self, sink);
        todo!("write the alignment tag: Left = 0, Center = 1, Right = 2")
    }
}

impl ccineud_util::io::Decode for TextAlign {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let _ = source;
        todo!("read the alignment tag and reject unknown tags")
    }
}

/// Encoded in declaration order: `color`, `width`.
impl ccineud_util::io::Encode for StrokeStyle {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let _ = (self, sink);
        todo!("write the stroke style in declaration order")
    }
}

impl ccineud_util::io::Decode for StrokeStyle {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let _ = source;
        todo!("read the stroke style in declaration order")
    }
}

/// Variants are numbered in declaration order: `Literal = 0`, `L10n = 1`,
/// `Number = 2`, `Text = 3`.
impl ccineud_util::io::Encode for TextPart {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let _ = (self, sink);
        todo!("write the text part tag and payload")
    }
}

impl ccineud_util::io::Decode for TextPart {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let _ = source;
        todo!("read the text part tag and payload, rejecting unknown tags")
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
        let _ = (self, sink);
        todo!("write the drawing instruction tag and payload")
    }
}

impl ccineud_util::io::Decode for DrawInst {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let _ = source;
        todo!("read the drawing instruction tag and payload, rejecting unknown tags")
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

/// Encoded in declaration order: `pos`, `direction`, `phase_group`,
/// `phase_group_port_priority`.
impl ccineud_util::io::Encode for SymbolPort {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let _ = (self, sink);
        todo!("write the symbol port in declaration order")
    }
}

impl ccineud_util::io::Decode for SymbolPort {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let _ = source;
        todo!("read the symbol port in declaration order")
    }
}

/// Encoded in declaration order: `predicate`, `shapes`, `ports`, `bounds`.
impl ccineud_util::io::Encode for SymbolVariant {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let _ = (self, sink);
        todo!("write the symbol variant in declaration order")
    }
}

impl ccineud_util::io::Decode for SymbolVariant {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let _ = source;
        todo!("read the symbol variant in declaration order")
    }
}

/// Encoded in declaration order: `name`, `variants`.
impl ccineud_util::io::Encode for OneLineSymbolDef {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        let _ = (self, sink);
        todo!("write the single-line symbol in declaration order")
    }
}

impl ccineud_util::io::Decode for OneLineSymbolDef {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let _ = source;
        todo!("read the single-line symbol in declaration order")
    }
}
