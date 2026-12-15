//! Constants and safe conversions of the JavaScript/wasm boundary.
//!
//! Numeric tags cross the boundary as plain integers. GL enums are the WebGL2
//! values the JavaScript side forwards verbatim; the ABI status codes are
//! stable because the page checks them before running a frame.

use ccineud_client::input::{Modifiers, PointerButton};
use ccineud_util::math::Rgba;

/// The call succeeded.
pub const OK: u32 = 0;
/// The front end is not initialized yet.
pub const NOT_INITIALIZED: u32 = 1;
/// At least one argument is invalid.
pub const INVALID: u32 = 2;
/// The renderer could not create its shaders or programs.
pub const RENDERER_FAILED: u32 = 3;
/// The resource pack archive failed to load.
pub const RESOURCE_FAILED: u32 = 4;

/// Left pointer button tag.
pub const POINTER_PRIMARY: u32 = 0;
/// Right pointer button tag.
pub const POINTER_SECONDARY: u32 = 1;
/// Middle pointer button tag.
pub const POINTER_MIDDLE: u32 = 2;

/// Shift modifier bit.
pub const MODIFIER_SHIFT: u32 = 1;
/// Control modifier bit.
pub const MODIFIER_CTRL: u32 = 2;
/// Alt modifier bit.
pub const MODIFIER_ALT: u32 = 4;
/// Meta/command modifier bit.
pub const MODIFIER_META: u32 = 8;

/// `gl.ARRAY_BUFFER`.
pub const ARRAY_BUFFER: u32 = 0x8892;
/// `gl.DYNAMIC_DRAW`.
pub const DYNAMIC_DRAW: u32 = 0x88E8;
/// `gl.TRIANGLES`.
pub const TRIANGLES: u32 = 0x0004;
/// `gl.LINES`.
pub const LINES: u32 = 0x0001;
/// `gl.VERTEX_SHADER`.
pub const VERTEX_SHADER: u32 = 0x8B31;
/// `gl.FRAGMENT_SHADER`.
pub const FRAGMENT_SHADER: u32 = 0x8B30;
/// `gl.COMPILE_STATUS`.
pub const COMPILE_STATUS: u32 = 0x8B81;
/// `gl.LINK_STATUS`.
pub const LINK_STATUS: u32 = 0x8B82;
/// `gl.BLEND`.
pub const BLEND: u32 = 0x0BE2;
/// `gl.DEPTH_TEST`.
pub const DEPTH_TEST: u32 = 0x0B71;
/// `gl.SCISSOR_TEST`.
pub const SCISSOR_TEST: u32 = 0x0C11;
/// `gl.SRC_ALPHA`.
pub const SRC_ALPHA: u32 = 0x0302;
/// `gl.ONE_MINUS_SRC_ALPHA`.
pub const ONE_MINUS_SRC_ALPHA: u32 = 0x0303;
/// `gl.LEQUAL`.
pub const LEQUAL: u32 = 0x0203;
/// `gl.COLOR_BUFFER_BIT`.
pub const COLOR_BUFFER_BIT: u32 = 0x4000;
/// `gl.DEPTH_BUFFER_BIT`.
pub const DEPTH_BUFFER_BIT: u32 = 0x0100;
/// `gl.TEXTURE_2D`.
pub const TEXTURE_2D: u32 = 0x0DE1;
/// `gl.RGBA`.
pub const RGBA: u32 = 0x1908;
/// `gl.UNSIGNED_BYTE`.
pub const UNSIGNED_BYTE: u32 = 0x1401;
/// `gl.LINEAR`.
pub const LINEAR: u32 = 0x2601;
/// `gl.CLAMP_TO_EDGE`.
pub const CLAMP_TO_EDGE: u32 = 0x812F;
/// `gl.TEXTURE_MIN_FILTER`.
pub const TEXTURE_MIN_FILTER: u32 = 0x2801;
/// `gl.TEXTURE_MAG_FILTER`.
pub const TEXTURE_MAG_FILTER: u32 = 0x2800;
/// `gl.TEXTURE_WRAP_S`.
pub const TEXTURE_WRAP_S: u32 = 0x2802;
/// `gl.TEXTURE_WRAP_T`.
pub const TEXTURE_WRAP_T: u32 = 0x2803;
/// `gl.FLOAT`.
pub const FLOAT: u32 = 0x1406;

/// Maps a pointer button tag to the client vocabulary.
pub fn pointer_button(tag: u32) -> Option<PointerButton> {
    match tag {
        POINTER_PRIMARY => Some(PointerButton::Primary),
        POINTER_SECONDARY => Some(PointerButton::Secondary),
        POINTER_MIDDLE => Some(PointerButton::Middle),
        _ => None,
    }
}

/// Maps a modifier bit set to the client vocabulary.
pub fn modifiers(bits: u32) -> Modifiers {
    Modifiers {
        shift: bits & MODIFIER_SHIFT != 0,
        ctrl: bits & MODIFIER_CTRL != 0,
        alt: bits & MODIFIER_ALT != 0,
        meta: bits & MODIFIER_META != 0,
    }
}

/// Straight RGBA in `0..=1` components.
pub fn color(color: Rgba) -> [f32; 4] {
    [
        f32::from(color.r) / 255.0,
        f32::from(color.g) / 255.0,
        f32::from(color.b) / 255.0,
        f32::from(color.a) / 255.0,
    ]
}
