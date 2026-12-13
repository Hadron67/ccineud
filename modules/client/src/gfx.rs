//! Rendering vocabulary and the `RenderApi` seam.
//!
//! The client draws through an immediate-mode, OpenGL-like subset: the caller
//! sets one transform, optionally enables depth testing, and submits vertices
//! or text. There is no camera object, no texture, no shader and no state
//! machine; a backend may be Canvas2D, WebGL2 or a native GL wrapper.
//!
//! Vertices and text anchors are four-dimensional projective coordinates. The
//! backend computes `m * pos` with the current [`Mat4`] and then divides by
//! `w`. Clip space is x, y in `[-1, 1]` with y up, and z in `[-1, 1]` as in
//! GLSL/WebGL. A vertex with `w <= 0` or a non-finite coordinate is dropped.

use ccineud_util::math::{Rect, Rgba};

/// Four-dimensional projective coordinate.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Vec4<T> {
    /// First component.
    pub x: T,
    /// Second component.
    pub y: T,
    /// Third component.
    pub z: T,
    /// Fourth (projective) component.
    pub w: T,
}

impl<T> Vec4<T> {
    /// Builds a vector from its four components.
    pub const fn new(x: T, y: T, z: T, w: T) -> Vec4<T> {
        Vec4 { x, y, z, w }
    }
}

impl Vec4<f32> {
    /// A point: the same three coordinates with `w = 1`.
    pub const fn point(x: f32, y: f32, z: f32) -> Vec4<f32> {
        Vec4::new(x, y, z, 1.0)
    }
}

/// Column-major 4×4 matrix; `cols[i]` is column `i`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Mat4 {
    /// Columns in order.
    pub cols: [Vec4<f32>; 4],
}

impl Mat4 {
    /// The identity matrix.
    pub const IDENTITY: Mat4 = Mat4 {
        cols: [
            Vec4::new(1.0, 0.0, 0.0, 0.0),
            Vec4::new(0.0, 1.0, 0.0, 0.0),
            Vec4::new(0.0, 0.0, 1.0, 0.0),
            Vec4::new(0.0, 0.0, 0.0, 1.0),
        ],
    };

    /// Matrix product `self * rhs`.
    pub fn mul(self, rhs: Mat4) -> Mat4 {
        todo!()
    }

    /// Matrix-vector product `self * v`.
    pub fn transform(self, v: Vec4<f32>) -> Vec4<f32> {
        todo!()
    }
}

/// One submission batch shape.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Primitive {
    /// Every three vertices form one triangle.
    Triangles,
    /// Every two vertices form one line segment.
    Lines,
}

/// One vertex submitted to [`RenderApi::draw`].
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Vertex {
    /// Position in the current space.
    pub pos: Vec4<f32>,
    /// Straight non-premultiplied colour.
    pub color: Rgba,
}

/// Horizontal alignment of a text anchor in screen space.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum TextAlign {
    /// Left edge at the anchor.
    Left,
    /// Centre at the anchor.
    Center,
    /// Right edge at the anchor.
    Right,
}

/// One text run submitted to [`RenderApi::draw_text`].
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct TextRun<'a> {
    /// Anchor position; transformed by the current matrix.
    pub pos: Vec4<f32>,
    /// Text to rasterize.
    pub text: &'a str,
    /// Font size in logical pixels; not scaled by the matrix.
    pub size: f32,
    /// Text colour.
    pub color: Rgba,
    /// Alignment in screen space.
    pub align: TextAlign,
}

/// Logical-pixel window size and display scale.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Viewport {
    /// Width in logical pixels.
    pub width: f32,
    /// Height in logical pixels.
    pub height: f32,
    /// Display scale; DPI is the host's business.
    pub scale: f32,
}

/// Immediate-mode drawing subset.
pub trait RenderApi {
    /// Clears the frame to `color`.
    fn clear(&mut self, color: Rgba);

    /// Sets the matrix applied to every later `draw` and `draw_text` anchor.
    fn set_transform(&mut self, transform: &Mat4);

    /// Enables or disables depth testing.
    fn set_depth_test(&mut self, enabled: bool);

    /// Submits one non-indexed batch of vertices.
    fn draw(&mut self, primitive: Primitive, vertices: &[Vertex]);

    /// Submits one text run.
    fn draw_text(&mut self, text: &TextRun<'_>);
}

/// Maps a logical-pixel rectangle (top-left origin, y down, z = 0) to clip
/// space.
pub fn screen_transform(viewport: Rect) -> Mat4 {
    todo!()
}

/// Adapts [`ccineud_ui::Painter`] to [`RenderApi`].
///
/// The painter sets the screen matrix and disables depth before drawing; the
/// widget tree never touches `RenderApi` directly. Font measurement is the
/// host's, forwarded unchanged.
pub struct HostPainter<'a, H: RenderApi> {
    api: &'a mut H,
    viewport: Rect,
}

impl<'a, H: RenderApi> HostPainter<'a, H> {
    /// Builds a painter for one frame.
    pub fn new(api: &'a mut H, viewport: Rect) -> HostPainter<'a, H> {
        todo!()
    }
}

impl<H: RenderApi + ccineud_ui::TextMetrics> ccineud_ui::TextMetrics for HostPainter<'_, H> {
    fn measure(&self, _text: &str, _size: f32) -> ccineud_ui::Size {
        todo!()
    }
}

impl<H: RenderApi + ccineud_ui::TextMetrics> ccineud_ui::paint::Painter for HostPainter<'_, H> {
    fn rect(&mut self, _rect: Rect, _color: Rgba) {
        todo!()
    }

    fn line(
        &mut self,
        _from: ccineud_util::math::Vec2<f32>,
        _to: ccineud_util::math::Vec2<f32>,
        _width: f32,
        _color: Rgba,
    ) {
        todo!()
    }

    fn text(&mut self, _pos: ccineud_util::math::Vec2<f32>, _text: &str, _size: f32, _color: Rgba) {
        todo!()
    }
}
