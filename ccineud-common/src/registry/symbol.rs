//! SCAFFOLDING ITEM
//!
//! Single-line diagram symbols: the flat vector art render draws for elements
//! and lines in the main view.
//!
//! A symbol is a list of variants; each variant is a list of vector primitives
//! plus one anchor per external port of the owning definition. Render only
//! triangulates the primitives and picks a variant: it never invents geometry
//! and never branches on the element type.
//!
//! Variant selection contract: variants are tried in declaration order, the
//! first whose `when` evaluates to true wins, and the last variant must have
//! `when == None` so that a symbol is always renderable. The selector is
//! evaluated against the state values in a [`crate::proto::Snapshot`].

use crate::math::{Rect, Rgba, Vec2};

use super::expression::{EvalScope, Expr, Symbol};
use super::L10nKey;
use super::RegistryKey;

/// SCAFFOLDING ITEM
///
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

/// SCAFFOLDING ITEM
///
/// Text content of a symbol text primitive.
#[derive(Clone, Debug, PartialEq)]
pub enum SymbolText {
    /// Static localized text.
    Static(RegistryKey<L10nKey>),
    /// Value of a parameter of the object.
    Param(Symbol),
    /// Value of a state variable of the object.
    State(Symbol),
}

/// SCAFFOLDING ITEM
///
/// One flat vector primitive.
///
/// Coordinates are symbol-local metres. Stroke widths are in metres as well so
/// that a symbol scales uniformly with the camera; render may clamp the result
/// to a device-pixel minimum.
#[derive(Clone, Debug, PartialEq)]
pub enum SymbolShape {
    /// Single segment.
    Line {
        /// Start.
        from: Vec2,
        /// End.
        to: Vec2,
        /// Stroke width.
        width: f32,
        /// Stroke colour.
        color: Rgba,
    },
    /// Polyline, optionally closed.
    Polyline {
        /// Vertices.
        points: Vec<Vec2>,
        /// Stroke width.
        width: f32,
        /// Stroke colour.
        color: Rgba,
        /// Whether the last vertex is joined to the first.
        closed: bool,
    },
    /// Filled triangle.
    Triangle {
        /// First corner.
        a: Vec2,
        /// Second corner.
        b: Vec2,
        /// Third corner.
        c: Vec2,
        /// Fill colour.
        color: Rgba,
    },
    /// Filled quad, corners in order.
    Quad {
        /// Corners.
        corners: [Vec2; 4],
        /// Fill colour.
        color: Rgba,
    },
    /// Circle or disc.
    Circle {
        /// Centre.
        center: Vec2,
        /// Radius.
        radius: f32,
        /// Stroke or fill colour.
        color: Rgba,
        /// Whether the circle is filled.
        filled: bool,
    },
    /// Text label.
    Text {
        /// Anchor position.
        pos: Vec2,
        /// Cap height in metres.
        size: f32,
        /// Horizontal alignment.
        align: TextAlign,
        /// Content.
        text: SymbolText,
        /// Colour.
        color: Rgba,
    },
}

/// SCAFFOLDING ITEM
///
/// Where one external port of the owning definition attaches to the symbol.
///
/// Anchors are ordered like [`super::ElementDef::ports`] and
/// [`super::LineDef`]'s endpoints, so anchor `i` is port `i`. A direction of
/// length zero means "any direction" (the router may leave in any direction).
#[derive(Clone, Debug, PartialEq)]
pub struct SymbolAnchor {
    /// Position in symbol-local metres.
    pub pos: Vec2,
    /// Preferred outgoing direction, usually a unit vector.
    pub direction: Vec2,
}

/// SCAFFOLDING ITEM
///
/// One selectable drawing variant of a symbol.
#[derive(Clone, Debug, PartialEq)]
pub struct SymbolVariant {
    /// Selector; `None` marks the unconditional fallback variant, which must be
    /// the last one.
    pub when: Option<Expr>,
    /// Geometry.
    pub shapes: Vec<SymbolShape>,
    /// Port anchors, one per external port of the owning definition.
    pub anchors: Vec<SymbolAnchor>,
    /// Bounding box used for hit testing and camera fitting; it must contain
    /// every shape and anchor.
    pub bounds: Rect,
}

/// SCAFFOLDING ITEM
///
/// One single-line symbol.
#[derive(Clone, Debug, PartialEq)]
pub struct OneLineSymbolDef {
    /// Displayed name (used in the content browser).
    pub name: RegistryKey<L10nKey>,
    /// Variants in selection order; never empty, last has `when == None`.
    pub variants: Vec<SymbolVariant>,
}

impl OneLineSymbolDef {
    /// SCAFFOLDING ITEM
    ///
    /// Picks the first variant whose selector is true, falling back to the last
    /// variant. Cannot fail: the fallback variant has no selector.
    pub fn select(&self, scope: &dyn EvalScope) -> &SymbolVariant {
        let _ = scope;
        todo!("scan variants, evaluate selectors, fall back to the last one")
    }

    /// SCAFFOLDING ITEM
    ///
    /// Whether every variant declares the same number of anchors.
    pub fn anchor_count(&self) -> Option<u32> {
        let first = self.variants.first()?.anchors.len() as u32;
        if self
            .variants
            .iter()
            .all(|variant| variant.anchors.len() as u32 == first)
        {
            Some(first)
        } else {
            None
        }
    }
}
