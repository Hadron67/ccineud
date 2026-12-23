//! Resource-layer single-line drawing data parsed from SVG files.
//!
//! These types describe geometry, paints, text positions and default text
//! literals only. Expressions and localized text parts belong to the content
//! layer and are attached to variants by their text element identities.

use ccineud_codec_macros::{Decode as DeriveDecode, Encode as DeriveEncode};
use ccineud_util::math::{Rgba, Vec2};

/// Horizontal alignment of a text element.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, DeriveEncode, DeriveDecode)]
pub enum TextAlign {
    /// Left edge at the anchor.
    Left,
    /// Centred on the anchor.
    Center,
    /// Right edge at the anchor.
    Right,
}

/// Stroke paint of one path or circle.
#[derive(Copy, Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub struct StrokeStyle {
    /// Stroke colour.
    pub color: Rgba,
    /// Stroke width in metres.
    pub width: f32,
}

/// One drawing instruction replayed by the client renderer.
#[derive(Clone, Debug, PartialEq, DeriveEncode, DeriveDecode)]
pub enum DrawInst {
    /// Skips a block of instructions while `condition` is true.
    ///
    /// The meaning of `condition` belongs to the content layer; the resource
    /// layer only requires it to fit in a `u16`. `target` is an absolute
    /// instruction index; `draw_insts.len()` ends the replay. Targets are
    /// forward only and both the branch and its target must lie outside an
    /// open path, so a branch never cuts through a `BeginPath`..`EndPath`
    /// sequence or forms a loop. The jump leaves path, stroke and fill
    /// accumulation untouched.
    BrIf {
        /// Content-defined condition selecting the jump.
        condition: u16,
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
#[derive(Clone, Debug, Default, PartialEq, DeriveEncode, DeriveDecode)]
#[codec(check = self.check_branches())]
pub struct SymbolShape {
    /// Instructions in replay order.
    pub draw_insts: Vec<DrawInst>,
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
        let DrawInst::BrIf { target, .. } = inst else {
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

impl SymbolShape {
    /// Builds a shape from its instruction list and validates the conditional
    /// branch contract; handwritten loaders call this shared finish method.
    pub fn finish(draw_insts: Vec<DrawInst>) -> Result<SymbolShape, Box<str>> {
        let shape = SymbolShape { draw_insts };
        shape.check_branches().map_err(Box::from)?;
        Ok(shape)
    }

    fn check_branches(&self) -> Result<(), &'static str> {
        if branches_are_forward_at_boundaries(&self.draw_insts) {
            Ok(())
        } else {
            Err("conditional branch jumps outside a forward instruction boundary")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DrawInst;
    use super::SymbolShape;
    use ccineud_codec::binary::{BinaryDecode, BinaryEncode};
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
    fn conditional_branch_round_trips_and_skips_complete_paths() {
        let insts = vec![
            DrawInst::BrIf {
                condition: 2,
                target: 3,
            },
            begin(),
            DrawInst::EndPath,
            circle(),
        ];
        let decoded = shape(insts.clone()).expect("valid branch decodes");
        assert_eq!(decoded.draw_insts, insts);
    }

    #[test]
    fn conditional_branch_may_jump_to_the_end() {
        let insts = vec![
            DrawInst::BrIf {
                condition: 0,
                target: 3,
            },
            begin(),
            DrawInst::EndPath,
        ];
        assert!(shape(insts).is_ok());
    }

    #[test]
    fn conditional_branch_rejects_invalid_targets_and_path_boundaries() {
        let out_of_range = vec![
            DrawInst::BrIf {
                condition: 0,
                target: 4,
            },
            circle(),
        ];
        assert!(shape(out_of_range).is_err());
        let backwards = vec![
            DrawInst::BrIf {
                condition: 0,
                target: 0,
            },
            circle(),
        ];
        assert!(shape(backwards).is_err());
        let branch_inside_path = vec![
            begin(),
            DrawInst::BrIf {
                condition: 0,
                target: 3,
            },
            DrawInst::EndPath,
            circle(),
        ];
        assert!(shape(branch_inside_path).is_err());
        let target_inside_path = vec![
            DrawInst::BrIf {
                condition: 0,
                target: 2,
            },
            begin(),
            DrawInst::EndPath,
        ];
        assert!(shape(target_inside_path).is_err());
    }
}
