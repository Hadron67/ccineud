//! Resource-layer single-line drawing data parsed from SVG files.
//!
//! These types describe geometry, paints, text positions and default text
//! literals only. Expressions and localized text parts belong to the content
//! layer and are attached to variants by their text element identities.

use ccineud_util::io::{Decode, Encode, Error as CodecError};
use ccineud_util::math::{Rgba, Vec2};

/// Horizontal alignment of a text element.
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
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct StrokeStyle {
    /// Stroke colour.
    pub color: Rgba,
    /// Stroke width in metres.
    pub width: f32,
}

/// One drawing instruction replayed by the client renderer.
#[derive(Clone, Debug, PartialEq)]
pub enum DrawInst {
    /// Skips a block of instructions while a port group is merged.
    ///
    /// `cond` is a port group index of the model using this drawing; the jump
    /// is taken when that group is currently in an effective merged state.
    /// `target` is an absolute instruction index; `draw_insts.len()` ends the
    /// replay. Targets are forward only and both the branch and its target
    /// must lie outside an open path, so a branch never cuts through a
    /// `BeginPath`..`EndPath` sequence or forms a loop. The jump leaves path,
    /// stroke and fill accumulation untouched.
    BrIfMerged {
        /// Port group whose merged state selects the jump.
        cond: u16,
        /// Absolute instruction index to continue at.
        target: u32,
    },
    /// Opens a path and sets its paints.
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
        /// Centre in shape-local metres.
        centre: Vec2<f32>,
        /// Radius in metres; must be positive.
        radius: f32,
        /// Stroke paint, when the outline is drawn.
        stroke: Option<StrokeStyle>,
        /// Fill paint, when the interior is filled.
        fill: Option<Rgba>,
    },
    /// One text element: position, style, optional identity and default
    /// literal. Variant metadata may override the text parts by identity.
    Text {
        /// Anchor position.
        pos: Vec2<f32>,
        /// Font size in metres.
        size: f32,
        /// Horizontal alignment.
        align: TextAlign,
        /// SVG text element `id`, when present.
        id: Option<Box<str>>,
        /// Default literal text.
        text: Box<str>,
        /// Fill colour.
        color: Rgba,
    },
}

/// The drawing content of one SVG file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SymbolShape {
    /// Instructions in replay order.
    pub draw_insts: Vec<DrawInst>,
}

impl Encode for TextAlign {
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

impl Decode for TextAlign {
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

impl Encode for StrokeStyle {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.color.encode(sink)?;
        self.width.encode(sink)
    }
}

impl Decode for StrokeStyle {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        Ok(StrokeStyle {
            color: Rgba::decode(source)?,
            width: f32::decode(source)?,
        })
    }
}

impl Encode for DrawInst {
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
                id,
                text,
                color,
            } => {
                5u8.encode(sink)?;
                pos.encode(sink)?;
                size.encode(sink)?;
                align.encode(sink)?;
                match id {
                    None => 0u8.encode(sink)?,
                    Some(id) => {
                        1u8.encode(sink)?;
                        id.as_ref().encode(sink)?;
                    }
                }
                text.as_ref().encode(sink)?;
                color.encode(sink)
            }
            DrawInst::BrIfMerged { cond, target } => {
                6u8.encode(sink)?;
                cond.encode(sink)?;
                target.encode(sink)
            }
        }
    }
}

impl Decode for DrawInst {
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
            5 => {
                let pos = Vec2::decode(source)?;
                let size = f32::decode(source)?;
                let align = TextAlign::decode(source)?;
                let id = match u8::decode(source)? {
                    0 => None,
                    1 => Some(String::decode(source)?.into_boxed_str()),
                    _ => return Err(CodecError::Malformed),
                };
                let text = String::decode(source)?.into_boxed_str();
                let color = Rgba::decode(source)?;
                Ok(DrawInst::Text {
                    pos,
                    size,
                    align,
                    id,
                    text,
                    color,
                })
            }
            6 => Ok(DrawInst::BrIfMerged {
                cond: u16::decode(source)?,
                target: u32::decode(source)?,
            }),
            _ => Err(CodecError::Malformed),
        }
    }
}

/// Whether every conditional branch jumps forward to an instruction boundary.
///
/// A boundary is a position outside any `BeginPath`..`EndPath` sequence, or
/// the end of the instruction list.
fn branches_are_forward_at_boundaries(draw_insts: &[DrawInst]) -> bool {
    let mut boundary = vec![false; draw_insts.len() + 1];
    let mut open = false;
    for (index, inst) in draw_insts.iter().enumerate() {
        boundary[index] = !open;
        match inst {
            DrawInst::BeginPath { .. } => open = true,
            DrawInst::EndPath => open = false,
            _ => {}
        }
    }
    boundary[draw_insts.len()] = !open;
    for (index, inst) in draw_insts.iter().enumerate() {
        let DrawInst::BrIfMerged { target, .. } = inst else {
            continue;
        };
        let Ok(target) = usize::try_from(*target) else {
            return false;
        };
        if !boundary[index] || target <= index || target > draw_insts.len() {
            return false;
        }
        if !boundary[target] {
            return false;
        }
    }
    true
}

impl Encode for SymbolShape {
    fn encode<W: ccineud_util::io::Write + ?Sized>(
        &self,
        sink: &mut W,
    ) -> Result<(), ccineud_util::io::Error<W::Err>> {
        self.draw_insts.encode(sink)
    }
}

impl Decode for SymbolShape {
    fn decode<R: ccineud_util::io::Read + ?Sized>(
        source: &mut R,
    ) -> Result<Self, ccineud_util::io::Error<R::Err>> {
        let draw_insts = Vec::decode(source)?;
        if !branches_are_forward_at_boundaries(&draw_insts) {
            return Err(CodecError::Malformed);
        }
        Ok(SymbolShape { draw_insts })
    }
}

#[cfg(test)]
mod tests {
    use super::DrawInst;
    use super::SymbolShape;
    use ccineud_util::io::{Decode, Encode};
    use ccineud_util::math::Vec2;

    fn shape(insts: Vec<DrawInst>) -> Result<SymbolShape, ()> {
        let bytes = SymbolShape { draw_insts: insts }
            .to_bytes()
            .expect("encoding succeeds");
        SymbolShape::from_bytes(&bytes).map_err(|_| ())
    }

    fn begin() -> DrawInst {
        DrawInst::BeginPath {
            stroke: None,
            fill: None,
        }
    }

    fn circle() -> DrawInst {
        DrawInst::Circle {
            centre: Vec2::ZERO,
            radius: 1.0,
            stroke: None,
            fill: None,
        }
    }

    #[test]
    fn merged_branch_round_trips_and_skips_complete_paths() {
        let insts = vec![
            DrawInst::BrIfMerged { cond: 2, target: 3 },
            begin(),
            DrawInst::EndPath,
            circle(),
        ];
        let decoded = shape(insts.clone()).expect("valid branch decodes");
        assert_eq!(decoded.draw_insts, insts);
    }

    #[test]
    fn merged_branch_may_jump_to_the_end() {
        let insts = vec![
            DrawInst::BrIfMerged { cond: 0, target: 3 },
            begin(),
            DrawInst::EndPath,
        ];
        assert!(shape(insts).is_ok());
    }

    #[test]
    fn merged_branch_rejects_invalid_targets_and_path_boundaries() {
        let out_of_range = vec![DrawInst::BrIfMerged { cond: 0, target: 4 }, circle()];
        assert!(shape(out_of_range).is_err());
        let backwards = vec![DrawInst::BrIfMerged { cond: 0, target: 0 }, circle()];
        assert!(shape(backwards).is_err());
        let branch_inside_path = vec![
            begin(),
            DrawInst::BrIfMerged { cond: 0, target: 3 },
            DrawInst::EndPath,
            circle(),
        ];
        assert!(shape(branch_inside_path).is_err());
        let target_inside_path = vec![
            DrawInst::BrIfMerged { cond: 0, target: 2 },
            begin(),
            DrawInst::EndPath,
        ];
        assert!(shape(target_inside_path).is_err());
    }
}
