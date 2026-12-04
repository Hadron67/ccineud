//! Symbol and map-model art data. The primitive set is closed: new looks are
//! combinations of these shapes, never new engine code.

use crate::codec::{Decode, DecodeError, DecodeErrorKind, Encode, Reader};
use crate::registry::{Key, L10nKey};
use crate::wire_struct;
use ccineud_util::Id;

/// An 8-bit sRGB color.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Rgba {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
    /// Alpha.
    pub a: u8,
}

impl Rgba {
    /// Builds a color.
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Rgba {
        Rgba { r, g, b, a }
    }

    /// Opaque color from RGB.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Rgba {
        Rgba { r, g, b, a: 255 }
    }
}

wire_struct!(Rgba { r: u8, g: u8, b: u8, a: u8 });

/// A point in symbol-local coordinates (1/4 diagram unit).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Pt {
    /// X.
    pub x: f32,
    /// Y.
    pub y: f32,
}

wire_struct!(Pt { x: f32, y: f32 });

/// An axis-aligned rectangle.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Rect {
    /// Left.
    pub x: f32,
    /// Top.
    pub y: f32,
    /// Width.
    pub w: f32,
    /// Height.
    pub h: f32,
}

wire_struct!(Rect { x: f32, y: f32, w: f32, h: f32 });

/// Theme slots a paint may reference.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ThemeSlot {
    /// Outlines and neutral strokes.
    Stroke,
    /// Bus bars.
    Bus,
    /// Energized.
    Live,
    /// De-energized.
    Dead,
    /// Warning.
    Warning,
    /// Error.
    Error,
    /// Informational.
    Info,
    /// Text.
    Text,
    /// Background.
    Background,
    /// Selection highlight.
    Selection,
    /// Ghost preview.
    Ghost,
}

impl Encode for ThemeSlot {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            ThemeSlot::Stroke => 0,
            ThemeSlot::Bus => 1,
            ThemeSlot::Live => 2,
            ThemeSlot::Dead => 3,
            ThemeSlot::Warning => 4,
            ThemeSlot::Error => 5,
            ThemeSlot::Info => 6,
            ThemeSlot::Text => 7,
            ThemeSlot::Background => 8,
            ThemeSlot::Selection => 9,
            ThemeSlot::Ghost => 10,
        });
    }
}

impl Decode for ThemeSlot {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => ThemeSlot::Stroke,
            1 => ThemeSlot::Bus,
            2 => ThemeSlot::Live,
            3 => ThemeSlot::Dead,
            4 => ThemeSlot::Warning,
            5 => ThemeSlot::Error,
            6 => ThemeSlot::Info,
            7 => ThemeSlot::Text,
            8 => ThemeSlot::Background,
            9 => ThemeSlot::Selection,
            10 => ThemeSlot::Ghost,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// A tile fill pattern.
#[derive(Clone, Debug, PartialEq)]
pub struct Hatch {
    /// Stable key.
    pub key: Key,
    /// Line spacing in meters.
    pub spacing: f32,
    /// Line width in meters.
    pub width: f32,
    /// Line direction in radians.
    pub angle: f32,
    /// Paint of the hatch lines.
    pub paint: Paint,
}

wire_struct!(Hatch {
    key: Key,
    spacing: f32,
    width: f32,
    angle: f32,
    paint: Paint,
});

/// How a shape is filled.
#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    /// A fixed color.
    Solid(Rgba),
    /// A theme slot resolved by the renderer.
    Theme(ThemeSlot),
    /// Colored by the connected voltage level.
    ByVoltage,
    /// Colored by a state slot of the owning element definition.
    ByState(u16),
    /// A hatch pattern.
    Hatch(Id<Hatch>),
}

impl Encode for Paint {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Paint::Solid(c) => {
                out.push(0);
                c.encode(out);
            }
            Paint::Theme(slot) => {
                out.push(1);
                slot.encode(out);
            }
            Paint::ByVoltage => out.push(2),
            Paint::ByState(slot) => {
                out.push(3);
                slot.encode(out);
            }
            Paint::Hatch(hatch) => {
                out.push(4);
                hatch.encode(out);
            }
        }
    }
}

impl Decode for Paint {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => Paint::Solid(Rgba::decode(r)?),
            1 => Paint::Theme(ThemeSlot::decode(r)?),
            2 => Paint::ByVoltage,
            3 => Paint::ByState(u16::decode(r)?),
            4 => Paint::Hatch(Id::<Hatch>::decode(r)?),
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// Dash pattern of a stroked polyline.
#[derive(Clone, Debug, PartialEq)]
pub struct Dash {
    /// On length.
    pub on: f32,
    /// Off length.
    pub off: f32,
}

wire_struct!(Dash { on: f32, off: f32 });

/// Line cap style.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Cap {
    /// Butt cap.
    Butt,
    /// Round cap.
    Round,
    /// Square cap.
    Square,
}

impl Encode for Cap {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            Cap::Butt => 0,
            Cap::Round => 1,
            Cap::Square => 2,
        });
    }
}

impl Decode for Cap {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => Cap::Butt,
            1 => Cap::Round,
            2 => Cap::Square,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// Line join style.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Join {
    /// Miter join.
    Miter,
    /// Round join.
    Round,
    /// Bevel join.
    Bevel,
}

impl Encode for Join {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            Join::Miter => 0,
            Join::Round => 1,
            Join::Bevel => 2,
        });
    }
}

impl Decode for Join {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => Join::Miter,
            1 => Join::Round,
            2 => Join::Bevel,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// A 2D affine transform: translation plus rotation in degrees.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Transform2D {
    /// X translation.
    pub tx: f32,
    /// Y translation.
    pub ty: f32,
    /// Rotation in degrees.
    pub rotate: f32,
}

wire_struct!(Transform2D {
    tx: f32,
    ty: f32,
    rotate: f32,
});

/// A drawing primitive of a symbol.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// A stroked polyline.
    Polyline {
        /// Points.
        points: Vec<Pt>,
        /// Stroke width.
        width: f32,
        /// Stroke paint.
        paint: Paint,
        /// Optional dash pattern.
        dash: Option<Dash>,
        /// Cap style.
        cap: Cap,
        /// Join style.
        join: Join,
    },
    /// A filled polygon with an optional outline.
    Polygon {
        /// Points.
        points: Vec<Pt>,
        /// Fill paint.
        fill: Paint,
        /// Optional outline width and paint.
        stroke: Option<(f32, Paint)>,
    },
    /// A circle.
    Circle {
        /// Center.
        center: Pt,
        /// Radius.
        r: f32,
        /// Fill paint.
        fill: Paint,
        /// Optional outline width and paint.
        stroke: Option<(f32, Paint)>,
    },
    /// An arc.
    Arc {
        /// Center.
        center: Pt,
        /// Radius.
        r: f32,
        /// Start angle in degrees.
        from_deg: f32,
        /// End angle in degrees.
        to_deg: f32,
        /// Stroke width.
        width: f32,
        /// Stroke paint.
        paint: Paint,
    },
    /// A rectangle.
    Rect {
        /// Rectangle.
        rect: Rect,
        /// Corner radius.
        radius: f32,
        /// Fill paint.
        fill: Paint,
        /// Optional outline width and paint.
        stroke: Option<(f32, Paint)>,
    },
    /// A group of shapes under one transform.
    Group {
        /// Transform applied to children.
        transform: Transform2D,
        /// Children.
        shapes: Vec<Shape>,
    },
}

impl Encode for Shape {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Shape::Polyline {
                points,
                width,
                paint,
                dash,
                cap,
                join,
            } => {
                out.push(0);
                points.encode(out);
                width.encode(out);
                paint.encode(out);
                dash.encode(out);
                cap.encode(out);
                join.encode(out);
            }
            Shape::Polygon {
                points,
                fill,
                stroke,
            } => {
                out.push(1);
                points.encode(out);
                fill.encode(out);
                stroke.encode(out);
            }
            Shape::Circle {
                center,
                r,
                fill,
                stroke,
            } => {
                out.push(2);
                center.encode(out);
                r.encode(out);
                fill.encode(out);
                stroke.encode(out);
            }
            Shape::Arc {
                center,
                r,
                from_deg,
                to_deg,
                width,
                paint,
            } => {
                out.push(3);
                center.encode(out);
                r.encode(out);
                from_deg.encode(out);
                to_deg.encode(out);
                width.encode(out);
                paint.encode(out);
            }
            Shape::Rect {
                rect,
                radius,
                fill,
                stroke,
            } => {
                out.push(4);
                rect.encode(out);
                radius.encode(out);
                fill.encode(out);
                stroke.encode(out);
            }
            Shape::Group { transform, shapes } => {
                out.push(5);
                transform.encode(out);
                shapes.encode(out);
            }
        }
    }
}

impl Decode for Shape {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => Shape::Polyline {
                points: Vec::<Pt>::decode(r)?,
                width: f32::decode(r)?,
                paint: Paint::decode(r)?,
                dash: Option::<Dash>::decode(r)?,
                cap: Cap::decode(r)?,
                join: Join::decode(r)?,
            },
            1 => Shape::Polygon {
                points: Vec::<Pt>::decode(r)?,
                fill: Paint::decode(r)?,
                stroke: Option::<(f32, Paint)>::decode(r)?,
            },
            2 => Shape::Circle {
                center: Pt::decode(r)?,
                r: f32::decode(r)?,
                fill: Paint::decode(r)?,
                stroke: Option::<(f32, Paint)>::decode(r)?,
            },
            3 => Shape::Arc {
                center: Pt::decode(r)?,
                r: f32::decode(r)?,
                from_deg: f32::decode(r)?,
                to_deg: f32::decode(r)?,
                width: f32::decode(r)?,
                paint: Paint::decode(r)?,
            },
            4 => Shape::Rect {
                rect: Rect::decode(r)?,
                radius: f32::decode(r)?,
                fill: Paint::decode(r)?,
                stroke: Option::<(f32, Paint)>::decode(r)?,
            },
            5 => Shape::Group {
                transform: Transform2D::decode(r)?,
                shapes: Vec::<Shape>::decode(r)?,
            },
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// Level of detail a symbol variant applies to.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DetailLevel {
    /// Full graphics.
    Full,
    /// Compact graphics.
    Compact,
    /// Glyph only.
    Glyph,
}

impl Encode for DetailLevel {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            DetailLevel::Full => 0,
            DetailLevel::Compact => 1,
            DetailLevel::Glyph => 2,
        });
    }
}

impl Decode for DetailLevel {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => DetailLevel::Full,
            1 => DetailLevel::Compact,
            2 => DetailLevel::Glyph,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// Condition under which a symbol variant is used.
#[derive(Clone, Debug, PartialEq)]
pub enum VariantCond {
    /// Always.
    Always,
    /// When a state slot equals a value.
    State {
        /// State slot index.
        slot: u16,
        /// Expected value.
        equals: super::params::StateValue,
    },
    /// At a detail level.
    Detail(DetailLevel),
}

impl Encode for VariantCond {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            VariantCond::Always => out.push(0),
            VariantCond::State { slot, equals } => {
                out.push(1);
                slot.encode(out);
                equals.encode(out);
            }
            VariantCond::Detail(level) => {
                out.push(2);
                level.encode(out);
            }
        }
    }
}

impl Decode for VariantCond {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => VariantCond::Always,
            1 => VariantCond::State {
                slot: u16::decode(r)?,
                equals: super::params::StateValue::decode(r)?,
            },
            2 => VariantCond::Detail(DetailLevel::decode(r)?),
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// A conditional variant of a symbol.
#[derive(Clone, Debug, PartialEq)]
pub struct SymbolVariant {
    /// Condition.
    pub when: VariantCond,
    /// Shapes.
    pub shapes: Vec<Shape>,
}

wire_struct!(SymbolVariant {
    when: VariantCond,
    shapes: Vec<Shape>,
});

/// A port mark: the position of a port relative to the symbol anchor.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PortMark {
    /// X offset in diagram units.
    pub x: i16,
    /// Y offset in diagram units.
    pub y: i16,
}

wire_struct!(PortMark { x: i16, y: i16 });

/// A single-line symbol.
#[derive(Clone, Debug, PartialEq)]
pub struct SymbolDef {
    /// Owning element definition key; the symbol may not be shared.
    pub owner: Key,
    /// Anchor offset.
    pub anchor: (i16, i16),
    /// Default shapes.
    pub shapes: Vec<Shape>,
    /// Variants, first match wins.
    pub variants: Vec<SymbolVariant>,
    /// Port positions.
    pub ports: Vec<PortMark>,
}

wire_struct!(SymbolDef {
    owner: Key,
    anchor: (i16, i16),
    shapes: Vec<Shape>,
    variants: Vec<SymbolVariant>,
    ports: Vec<PortMark>,
});

/// A map-model primitive.
#[derive(Clone, Debug, PartialEq)]
pub enum MapPrim {
    /// An extruded footprint.
    Extrude {
        /// Flat outline, meters.
        footprint: Vec<Pt>,
        /// Extrusion height, meters.
        height: f32,
        /// Paint.
        paint: Paint,
    },
    /// A cylinder.
    Cylinder {
        /// Center in the plane, meters.
        center: Pt,
        /// Radius, meters.
        r: f32,
        /// Height, meters.
        height: f32,
        /// Paint.
        paint: Paint,
    },
    /// A cone.
    Cone {
        /// Center in the plane, meters.
        center: Pt,
        /// Radius, meters.
        r: f32,
        /// Height, meters.
        height: f32,
        /// Paint.
        paint: Paint,
    },
    /// A billboard showing a symbol.
    Billboard {
        /// Symbol index.
        symbol: Id<SymbolDef>,
        /// Billboard size in meters.
        size: (f32, f32),
    },
}

impl Encode for MapPrim {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            MapPrim::Extrude {
                footprint,
                height,
                paint,
            } => {
                out.push(0);
                footprint.encode(out);
                height.encode(out);
                paint.encode(out);
            }
            MapPrim::Cylinder {
                center,
                r,
                height,
                paint,
            } => {
                out.push(1);
                center.encode(out);
                r.encode(out);
                height.encode(out);
                paint.encode(out);
            }
            MapPrim::Cone {
                center,
                r,
                height,
                paint,
            } => {
                out.push(2);
                center.encode(out);
                r.encode(out);
                height.encode(out);
                paint.encode(out);
            }
            MapPrim::Billboard { symbol, size } => {
                out.push(3);
                symbol.encode(out);
                size.encode(out);
            }
        }
    }
}

impl Decode for MapPrim {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => MapPrim::Extrude {
                footprint: Vec::<Pt>::decode(r)?,
                height: f32::decode(r)?,
                paint: Paint::decode(r)?,
            },
            1 => MapPrim::Cylinder {
                center: Pt::decode(r)?,
                r: f32::decode(r)?,
                height: f32::decode(r)?,
                paint: Paint::decode(r)?,
            },
            2 => MapPrim::Cone {
                center: Pt::decode(r)?,
                r: f32::decode(r)?,
                height: f32::decode(r)?,
                paint: Paint::decode(r)?,
            },
            3 => MapPrim::Billboard {
                symbol: Id::<SymbolDef>::decode(r)?,
                size: <(f32, f32)>::decode(r)?,
            },
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// A three-dimensional map model.
#[derive(Clone, Debug, PartialEq)]
pub struct MapShape {
    /// Flat outline, meters.
    pub footprint: Vec<Pt>,
    /// Extrusion height, meters.
    pub height: f32,
    /// Wall paint.
    pub wall: Paint,
    /// Roof paint.
    pub roof: Paint,
    /// Extra primitives.
    pub extras: Vec<MapPrim>,
}

wire_struct!(MapShape {
    footprint: Vec<Pt>,
    height: f32,
    wall: Paint,
    roof: Paint,
    extras: Vec<MapPrim>,
});

/// A port anchor on the map model: local offset and height above ground.
#[derive(Clone, Debug, PartialEq)]
pub struct MapPortMark {
    /// Local x offset, meters, unrotated.
    pub x: super::params::Expr,
    /// Local y offset, meters, unrotated.
    pub y: super::params::Expr,
    /// Height above ground, meters.
    pub z: super::params::Expr,
}

/// Audio cue triggered by an animation rule.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AudioKey {
    /// Breaker closing.
    BreakerClose,
    /// Breaker opening.
    BreakerOpen,
    /// Alarm chime.
    Alarm,
}

impl Encode for AudioKey {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            AudioKey::BreakerClose => 0,
            AudioKey::BreakerOpen => 1,
            AudioKey::Alarm => 2,
        });
    }
}

impl Decode for AudioKey {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => AudioKey::BreakerClose,
            1 => AudioKey::BreakerOpen,
            2 => AudioKey::Alarm,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// A generic animation rule.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AnimKind {
    /// Rotate with the flow.
    Rotate,
    /// Blink.
    Blink,
    /// Flow dashes.
    Flow,
}

impl Encode for AnimKind {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(match self {
            AnimKind::Rotate => 0,
            AnimKind::Blink => 1,
            AnimKind::Flow => 2,
        });
    }
}

impl Decode for AnimKind {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.tag()? {
            0 => AnimKind::Rotate,
            1 => AnimKind::Blink,
            2 => AnimKind::Flow,
            _ => {
                return Err(DecodeError {
                    offset: r.offset() - 1,
                    kind: DecodeErrorKind::BadTag,
                })
            }
        })
    }
}

/// One animation rule of an element definition.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct AnimRule {
    /// Animation kind.
    pub kind: AnimKind,
    /// Target shape index.
    pub target: u16,
}

wire_struct!(AnimRule { kind: AnimKind, target: u16 });

/// Presentation data of an element definition.
#[derive(Clone, Debug, PartialEq)]
pub struct Visuals {
    /// Single-line symbol.
    pub symbol: Id<SymbolDef>,
    /// Map model.
    pub map: Option<MapShape>,
    /// Single-line port layout.
    pub ports: Vec<PortMark>,
    /// Map port anchors, one per fixed port.
    pub map_ports: Vec<MapPortMark>,
    /// Default diagram size.
    pub size: (i16, i16),
    /// Optional audio cue.
    pub audio: Option<AudioKey>,
}

/// The renderer's view of [`Visuals`]: no map port expressions.
#[derive(Clone, Debug, PartialEq)]
pub struct VisualsView {
    /// Single-line symbol.
    pub symbol: Id<SymbolDef>,
    /// Map model.
    pub map: Option<MapShape>,
    /// Single-line port layout.
    pub ports: Vec<PortMark>,
    /// Default diagram size.
    pub size: (i16, i16),
    /// Optional audio cue.
    pub audio: Option<AudioKey>,
}

wire_struct!(VisualsView {
    symbol: Id<SymbolDef>,
    map: Option<MapShape>,
    ports: Vec<PortMark>,
    size: (i16, i16),
    audio: Option<AudioKey>,
});

/// Text key used by the wire format for symbol names.
pub type SymbolKey = L10nKey;
