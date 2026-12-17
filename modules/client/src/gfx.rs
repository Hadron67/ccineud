//! Rendering vocabulary and the `RenderApi` seam.
//!
//! The client draws through an immediate-mode, OpenGL-like subset: the caller
//! sets one transform, optionally enables depth testing, and submits vertices
//! or text. There is no camera object, no texture, no shader and no state
//! machine; a backend may be Canvas2D, WebGL2 or a native GL wrapper.
//!
//! Vertices are four-dimensional projective coordinates; text anchors are
//! points. The backend computes `m * pos` with the current [`Mat4`] and then
//! divides by `w`; a WebGL2 backend leaves both to its vertex shader and to
//! GL. Clip space is x, y in `[-1, 1]` with y up, and z in `[-1, 1]` as in
//! GLSL/WebGL. A vertex with `w <= 0` or a non-finite coordinate is clipped
//! away.

use ccineud_common::math::Vec3;
use ccineud_ui::paint::{Painter, TextMetrics};
use ccineud_util::math::{Rect, Rgba, Vec2};

use crate::resources::Resources;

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
        Mat4 {
            cols: [
                self.transform(rhs.cols[0]),
                self.transform(rhs.cols[1]),
                self.transform(rhs.cols[2]),
                self.transform(rhs.cols[3]),
            ],
        }
    }

    /// Builds a matrix from its four columns.
    pub const fn from_cols(c0: Vec4<f32>, c1: Vec4<f32>, c2: Vec4<f32>, c3: Vec4<f32>) -> Mat4 {
        Mat4 {
            cols: [c0, c1, c2, c3],
        }
    }

    /// Translation by `(x, y, z)` in the current space.
    pub const fn translation(x: f32, y: f32, z: f32) -> Mat4 {
        Mat4::from_cols(
            Vec4::new(1.0, 0.0, 0.0, 0.0),
            Vec4::new(0.0, 1.0, 0.0, 0.0),
            Vec4::new(0.0, 0.0, 1.0, 0.0),
            Vec4::new(x, y, z, 1.0),
        )
    }

    /// Axis scaling by `(x, y, z)` in the current space.
    pub const fn scale(x: f32, y: f32, z: f32) -> Mat4 {
        Mat4::from_cols(
            Vec4::new(x, 0.0, 0.0, 0.0),
            Vec4::new(0.0, y, 0.0, 0.0),
            Vec4::new(0.0, 0.0, z, 0.0),
            Vec4::new(0.0, 0.0, 0.0, 1.0),
        )
    }

    /// World-to-camera-basis matrix with rows `right`, `up` and `forward`.
    ///
    /// The result is `[right; up; forward]` as a pure rotation: the camera-space
    /// coordinates of a world point are its dot products with the three basis
    /// directions. Projective coordinate `w` stays `1`.
    pub const fn basis(right: Vec3<f32>, up: Vec3<f32>, forward: Vec3<f32>) -> Mat4 {
        Mat4::from_cols(
            Vec4::new(right.x, up.x, forward.x, 0.0),
            Vec4::new(right.y, up.y, forward.y, 0.0),
            Vec4::new(right.z, up.z, forward.z, 0.0),
            Vec4::new(0.0, 0.0, 0.0, 1.0),
        )
    }

    /// Matrix-vector product `self * v`.
    pub fn transform(self, v: Vec4<f32>) -> Vec4<f32> {
        let cols = self.cols;
        Vec4::new(
            cols[0].x * v.x + cols[1].x * v.y + cols[2].x * v.z + cols[3].x * v.w,
            cols[0].y * v.x + cols[1].y * v.y + cols[2].y * v.z + cols[3].y * v.w,
            cols[0].z * v.x + cols[1].z * v.y + cols[2].z * v.z + cols[3].z * v.w,
            cols[0].w * v.x + cols[1].w * v.y + cols[2].w * v.z + cols[3].w * v.w,
        )
    }

    /// General 4×4 inverse, or `None` for a singular or non-finite matrix.
    ///
    /// The inverse is the adjugate divided by the determinant, so it works for
    /// any projective matrix, not only for the orthographic camera of this
    /// round. The camera depends on it when converting a screen position back to
    /// the ground plane, and a synthetic perspective matrix exercises the same
    /// path in the tests.
    pub fn inverse(self) -> Option<Mat4> {
        let m = self.cols;
        // Column-major entries: `aCR` is row `R` of column `C`.
        let a00 = m[0].x;
        let a01 = m[0].y;
        let a02 = m[0].z;
        let a03 = m[0].w;
        let a10 = m[1].x;
        let a11 = m[1].y;
        let a12 = m[1].z;
        let a13 = m[1].w;
        let a20 = m[2].x;
        let a21 = m[2].y;
        let a22 = m[2].z;
        let a23 = m[2].w;
        let a30 = m[3].x;
        let a31 = m[3].y;
        let a32 = m[3].z;
        let a33 = m[3].w;

        let b00 = a00 * a11 - a01 * a10;
        let b01 = a00 * a12 - a02 * a10;
        let b02 = a00 * a13 - a03 * a10;
        let b03 = a01 * a12 - a02 * a11;
        let b04 = a01 * a13 - a03 * a11;
        let b05 = a02 * a13 - a03 * a12;
        let b06 = a20 * a31 - a21 * a30;
        let b07 = a20 * a32 - a22 * a30;
        let b08 = a20 * a33 - a23 * a30;
        let b09 = a21 * a32 - a22 * a31;
        let b10 = a21 * a33 - a23 * a31;
        let b11 = a22 * a33 - a23 * a32;

        let determinant = b00 * b11 - b01 * b10 + b02 * b09 + b03 * b08 - b04 * b07 + b05 * b06;
        if !determinant.is_finite() || determinant == 0.0 {
            return None;
        }
        let inv = 1.0 / determinant;
        let cols = [
            Vec4::new(
                (a11 * b11 - a12 * b10 + a13 * b09) * inv,
                (a02 * b10 - a01 * b11 - a03 * b09) * inv,
                (a31 * b05 - a32 * b04 + a33 * b03) * inv,
                (a22 * b04 - a21 * b05 - a23 * b03) * inv,
            ),
            Vec4::new(
                (a12 * b08 - a10 * b11 - a13 * b07) * inv,
                (a00 * b11 - a02 * b08 + a03 * b07) * inv,
                (a32 * b02 - a30 * b05 - a33 * b01) * inv,
                (a20 * b05 - a22 * b02 + a23 * b01) * inv,
            ),
            Vec4::new(
                (a10 * b10 - a11 * b08 + a13 * b06) * inv,
                (a01 * b08 - a00 * b10 - a03 * b06) * inv,
                (a30 * b04 - a31 * b02 + a33 * b00) * inv,
                (a21 * b02 - a20 * b04 - a23 * b00) * inv,
            ),
            Vec4::new(
                (a11 * b07 - a10 * b09 - a12 * b06) * inv,
                (a00 * b09 - a01 * b07 + a02 * b06) * inv,
                (a31 * b01 - a30 * b03 - a32 * b00) * inv,
                (a20 * b03 - a21 * b01 + a22 * b00) * inv,
            ),
        ];
        let inverse = Mat4 { cols };
        if inverse.cols.iter().any(|column| {
            !column.x.is_finite()
                || !column.y.is_finite()
                || !column.z.is_finite()
                || !column.w.is_finite()
        }) {
            return None;
        }
        Some(inverse)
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

/// Horizontal alignment of a text anchor along the current space's x axis.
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
    /// Anchor point; transformed by the current matrix (`w` is ignored).
    pub pos: Vec4<f32>,
    /// Text to rasterize.
    pub text: &'a str,
    /// Text height in the current space; the matrix scales the quad with the
    /// rest of the geometry, so under a view matrix this is metres and under
    /// the screen matrix it is logical pixels.
    pub size: f32,
    /// Text colour.
    pub color: Rgba,
    /// Alignment offset applied to the anchor in the current space.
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

    /// Enables or disables recording fragments in the depth buffer.
    ///
    /// Depth writing is independent of [`RenderApi::set_depth_test`].
    /// Translucent geometry is tested against opaque geometry but must not
    /// write depth, or it hides geometry drawn later.
    fn set_depth_write(&mut self, enabled: bool);

    /// Limits later drawing to `rect` in logical pixels, or to the whole
    /// window when `None`.
    ///
    /// The rectangle uses the window's top-left origin with y pointing down,
    /// like [`screen_transform`]; a backend clips rasterized pixels outside it
    /// without changing the transform.
    fn set_scissor(&mut self, rect: Option<Rect>);

    /// Submits one non-indexed batch of vertices.
    fn draw(&mut self, primitive: Primitive, vertices: &[Vertex]);

    /// Submits one text run.
    fn draw_text(&mut self, text: &TextRun<'_>);
}

/// Maps a logical-pixel rectangle (top-left origin, y down, z = 0) to clip
/// space.
pub fn screen_transform(viewport: Rect) -> Mat4 {
    let width = viewport.max.x - viewport.min.x;
    let height = viewport.max.y - viewport.min.y;
    if width <= 0.0 || height <= 0.0 {
        return Mat4::IDENTITY;
    }
    Mat4 {
        cols: [
            Vec4::new(2.0 / width, 0.0, 0.0, 0.0),
            Vec4::new(0.0, -2.0 / height, 0.0, 0.0),
            Vec4::new(0.0, 0.0, 1.0, 0.0),
            Vec4::new(
                -1.0 - 2.0 * viewport.min.x / width,
                1.0 + 2.0 * viewport.min.y / height,
                0.0,
                1.0,
            ),
        ],
    }
}

/// Adapts [`ccineud_ui::Painter`] to [`RenderApi`].
///
/// The painter sets the screen matrix and disables depth before drawing; the
/// widget tree never touches `RenderApi` directly. It is also a [`RenderApi`]
/// itself, and the view bridge takes the host seam and the frame resources from
/// it: a drawing view switches the matrix and the depth state, and the next UI
/// primitive restores them. Font measurement is the host's, forwarded unchanged.
pub struct HostPainter<'a, H: RenderApi> {
    api: &'a mut H,
    viewport: Rect,
    resources: &'a Resources,
    /// Whether the screen transform and depth state are current.
    ui_valid: bool,
    /// Clip-space correction that maps one view's pane to the window.
    clip: Option<Mat4>,
}

impl<'a, H: RenderApi> HostPainter<'a, H> {
    /// Builds a painter for one frame.
    pub fn new(api: &'a mut H, viewport: Rect, resources: &'a Resources) -> HostPainter<'a, H> {
        let mut painter = HostPainter {
            api,
            viewport,
            resources,
            ui_valid: false,
            clip: None,
        };
        painter.ensure_ui();
        painter
    }

    /// The resource pack of this frame.
    ///
    /// The returned reference outlives the borrow of the painter, so a page may
    /// take it before borrowing the painter mutably to draw its view.
    pub fn resources(&self) -> &'a Resources {
        self.resources
    }

    /// The host drawing seam and the frame resources, for drawing a view.
    ///
    /// The resource reference is independent of the borrow of the painter, so
    /// the caller may use both at once.
    pub(crate) fn view_target(&mut self, pane: Rect) -> (&mut dyn RenderApi, &'a Resources) {
        let resources = self.resources;
        self.clip = screen_transform(pane)
            .inverse()
            .map(|inverse| screen_transform(self.viewport).mul(inverse));
        self.ui_valid = false;
        self.api.set_scissor(Some(pane));
        (self, resources)
    }

    /// Restores the screen transform and depth state when a view changed them.
    fn ensure_ui(&mut self) {
        if self.ui_valid {
            return;
        }
        self.clip = None;
        self.api.set_transform(&screen_transform(self.viewport));
        self.api.set_depth_test(false);
        self.api.set_depth_write(true);
        self.api.set_scissor(None);
        self.ui_valid = true;
    }
}

impl<H: RenderApi + TextMetrics> TextMetrics for HostPainter<'_, H> {
    fn measure(&self, text: &str, size: f32) -> ccineud_ui::Size {
        self.api.measure(text, size)
    }
}

impl<H: RenderApi + TextMetrics> Painter for HostPainter<'_, H> {
    fn rect(&mut self, rect: Rect, color: Rgba) {
        self.ensure_ui();
        let corners = [
            Vec2::new(rect.min.x, rect.min.y),
            Vec2::new(rect.max.x, rect.min.y),
            Vec2::new(rect.max.x, rect.max.y),
            Vec2::new(rect.min.x, rect.max.y),
        ];
        let vertex = |pos: Vec2<f32>| Vertex {
            pos: Vec4::point(pos.x, pos.y, 0.0),
            color,
        };
        let vertices = [
            vertex(corners[0]),
            vertex(corners[1]),
            vertex(corners[2]),
            vertex(corners[0]),
            vertex(corners[2]),
            vertex(corners[3]),
        ];
        self.api.draw(Primitive::Triangles, &vertices);
    }

    fn round_rect(&mut self, rect: Rect, radius: f32, color: Rgba) {
        let width = rect.max.x - rect.min.x;
        let height = rect.max.y - rect.min.y;
        let radius = radius.min(width * 0.5).min(height * 0.5);
        if !(width > 0.0 && height > 0.0 && radius.is_finite()) {
            return;
        }
        if radius <= 0.0 {
            self.rect(rect, color);
            return;
        }
        self.ensure_ui();
        const ARC_STEPS: usize = 8;
        let centers = [
            Vec2::new(rect.max.x - radius, rect.min.y + radius),
            Vec2::new(rect.max.x - radius, rect.max.y - radius),
            Vec2::new(rect.min.x + radius, rect.max.y - radius),
            Vec2::new(rect.min.x + radius, rect.min.y + radius),
        ];
        let mut boundary = Vec::with_capacity(4 * (ARC_STEPS + 1));
        for (corner, center) in centers.iter().enumerate() {
            let start = corner as f32 * core::f32::consts::FRAC_PI_2 - core::f32::consts::FRAC_PI_2;
            for step in 0..=ARC_STEPS {
                let angle = start + core::f32::consts::FRAC_PI_2 * step as f32 / ARC_STEPS as f32;
                boundary.push(Vec2::new(
                    center.x + radius * angle.cos(),
                    center.y + radius * angle.sin(),
                ));
            }
        }
        let center = rect.center();
        let vertex = |pos: Vec2<f32>| Vertex {
            pos: Vec4::point(pos.x, pos.y, 0.0),
            color,
        };
        let mut vertices = Vec::with_capacity(boundary.len() * 3);
        for index in 0..boundary.len() {
            let next = (index + 1) % boundary.len();
            vertices.push(vertex(center));
            vertices.push(vertex(boundary[index]));
            vertices.push(vertex(boundary[next]));
        }
        self.api.draw(Primitive::Triangles, &vertices);
    }

    fn circle(&mut self, center: Vec2<f32>, radius: f32, color: Rgba) {
        if !(radius > 0.0 && radius.is_finite() && center.x.is_finite() && center.y.is_finite()) {
            return;
        }
        self.ensure_ui();
        const SEGMENTS: usize = 24;
        let vertex = |pos: Vec2<f32>| Vertex {
            pos: Vec4::point(pos.x, pos.y, 0.0),
            color,
        };
        let mut vertices = Vec::with_capacity(SEGMENTS * 3);
        for index in 0..SEGMENTS {
            let angle = core::f32::consts::TAU * index as f32 / SEGMENTS as f32;
            let next = core::f32::consts::TAU * (index + 1) as f32 / SEGMENTS as f32;
            vertices.push(vertex(center));
            vertices.push(vertex(Vec2::new(
                center.x + radius * angle.cos(),
                center.y + radius * angle.sin(),
            )));
            vertices.push(vertex(Vec2::new(
                center.x + radius * next.cos(),
                center.y + radius * next.sin(),
            )));
        }
        self.api.draw(Primitive::Triangles, &vertices);
    }

    fn line(&mut self, from: Vec2<f32>, to: Vec2<f32>, width: f32, color: Rgba) {
        if from == to || width <= 0.0 {
            return;
        }
        self.ensure_ui();
        let direction = (to - from).normalize_or_zero();
        if direction == Vec2::ZERO {
            return;
        }
        // Left-hand normal of the segment, half a line width long.
        let offset = direction.perpendicular() * (width * 0.5);
        let a = from + offset;
        let b = to + offset;
        let c = to - offset;
        let d = from - offset;
        let vertex = |pos: Vec2<f32>| Vertex {
            pos: Vec4::point(pos.x, pos.y, 0.0),
            color,
        };
        let vertices = [
            vertex(a),
            vertex(b),
            vertex(c),
            vertex(a),
            vertex(c),
            vertex(d),
        ];
        self.api.draw(Primitive::Triangles, &vertices);
    }

    fn text(&mut self, pos: Vec2<f32>, text: &str, size: f32, color: Rgba) {
        self.ensure_ui();
        let run = TextRun {
            pos: Vec4::point(pos.x, pos.y, 0.0),
            text,
            size,
            color,
            align: TextAlign::Left,
        };
        self.api.draw_text(&run);
    }
}

impl<H: RenderApi> RenderApi for HostPainter<'_, H> {
    /// Forwards to the host renderer.
    fn clear(&mut self, color: Rgba) {
        self.api.clear(color);
    }

    /// Sets the view matrix and marks the UI state stale.
    fn set_transform(&mut self, transform: &Mat4) {
        let transform = match self.clip {
            Some(clip) => clip.mul(*transform),
            None => *transform,
        };
        self.api.set_transform(&transform);
        self.ui_valid = false;
    }

    /// Sets the view depth state and marks the UI state stale.
    fn set_depth_test(&mut self, enabled: bool) {
        self.api.set_depth_test(enabled);
        self.ui_valid = false;
    }

    /// Sets the view depth write state and marks the UI state stale.
    fn set_depth_write(&mut self, enabled: bool) {
        self.api.set_depth_write(enabled);
        self.ui_valid = false;
    }

    /// Forwards the scissor rectangle to the host renderer.
    fn set_scissor(&mut self, rect: Option<Rect>) {
        self.api.set_scissor(rect);
    }

    /// Forwards to the host renderer.
    fn draw(&mut self, primitive: Primitive, vertices: &[Vertex]) {
        self.api.draw(primitive, vertices);
    }

    /// Forwards to the host renderer.
    fn draw_text(&mut self, text: &TextRun<'_>) {
        self.api.draw_text(text);
    }
}

#[cfg(test)]
mod tests {
    use super::{screen_transform, HostPainter, Mat4, Primitive, RenderApi, TextRun, Vec4, Vertex};
    use ccineud_common::math::Vec3;
    use ccineud_common::registry::element::ElementMeta;
    use ccineud_common::registry::model::Model3DDef;
    use ccineud_common::registry::symbol::OneLineModelDef;
    use ccineud_common::registry::{L10nKey, ResourcePack};
    use ccineud_resources::registry::Registry;
    use ccineud_ui::paint::{Painter, Size};
    use ccineud_ui::TextMetrics;
    use ccineud_util::math::{Rect, Rgba, Vec2};

    use crate::resources::Resources;

    #[derive(Default)]
    struct RecordingApi {
        transforms: usize,
        matrices: Vec<Mat4>,
        depth_calls: Vec<bool>,
        depth_write_calls: Vec<bool>,
        scissors: Vec<Option<Rect>>,
        clears: usize,
        draws: usize,
    }

    impl TextMetrics for RecordingApi {
        fn measure(&self, text: &str, size: f32) -> Size {
            Size {
                w: text.chars().count() as f32 * size,
                h: size,
            }
        }
    }

    impl RenderApi for RecordingApi {
        fn clear(&mut self, _color: Rgba) {
            self.clears += 1;
        }

        fn set_transform(&mut self, transform: &Mat4) {
            self.transforms += 1;
            self.matrices.push(*transform);
        }

        fn set_depth_test(&mut self, enabled: bool) {
            self.depth_calls.push(enabled);
        }

        fn set_depth_write(&mut self, enabled: bool) {
            self.depth_write_calls.push(enabled);
        }

        fn set_scissor(&mut self, rect: Option<Rect>) {
            self.scissors.push(rect);
        }

        fn draw(&mut self, _primitive: Primitive, _vertices: &[Vertex]) {
            self.draws += 1;
        }

        fn draw_text(&mut self, _text: &TextRun<'_>) {}
    }

    fn empty_resources() -> Resources {
        Resources::new(ResourcePack {
            l10n: Registry::<L10nKey>::default(),
            element_meta: Registry::<ElementMeta>::default(),
            one_line_model: Registry::<OneLineModelDef>::default(),
            model: Registry::<Model3DDef>::default(),
            symbol_shape: Registry::default(),
            model_geometry: Registry::default(),
        })
    }

    fn viewport(width: f32, height: f32) -> Rect {
        Rect {
            min: Vec2::new(0.0, 0.0),
            max: Vec2::new(width, height),
        }
    }

    #[test]
    fn identity_multiplies_and_transforms_without_change() {
        let point = Vec4::point(3.0, -4.0, 5.0);
        assert_eq!(Mat4::IDENTITY.transform(point), point);
        assert_eq!(Mat4::IDENTITY.mul(Mat4::IDENTITY), Mat4::IDENTITY);
    }

    #[test]
    fn multiplication_matches_column_transforms() {
        let scale = Mat4 {
            cols: [
                Vec4::new(2.0, 0.0, 0.0, 0.0),
                Vec4::new(0.0, 3.0, 0.0, 0.0),
                Vec4::new(0.0, 0.0, 1.0, 0.0),
                Vec4::new(1.0, -2.0, 0.0, 1.0),
            ],
        };
        let product = scale.mul(Mat4::IDENTITY);
        for index in 0..4 {
            assert_eq!(product.cols[index], scale.cols[index]);
        }
        assert_eq!(
            scale.transform(Vec4::point(2.0, 1.0, 0.0)),
            Vec4::new(5.0, 1.0, 0.0, 1.0)
        );
    }

    #[test]
    fn the_window_rectangle_maps_its_corners_to_the_clip_square() {
        let transform = screen_transform(viewport(800.0, 600.0));
        assert_eq!(
            transform.transform(Vec4::point(0.0, 0.0, 0.0)),
            Vec4::new(-1.0, 1.0, 0.0, 1.0)
        );
        assert_eq!(
            transform.transform(Vec4::point(800.0, 0.0, 0.0)),
            Vec4::new(1.0, 1.0, 0.0, 1.0)
        );
        assert_eq!(
            transform.transform(Vec4::point(0.0, 600.0, 0.0)),
            Vec4::new(-1.0, -1.0, 0.0, 1.0)
        );
        assert_eq!(
            transform.transform(Vec4::point(800.0, 600.0, 0.0)),
            Vec4::new(1.0, -1.0, 0.0, 1.0)
        );
    }

    #[test]
    fn the_window_rectangle_is_respected_as_an_offset() {
        let transform = screen_transform(Rect {
            min: Vec2::new(100.0, 50.0),
            max: Vec2::new(300.0, 250.0),
        });
        assert_eq!(
            transform.transform(Vec4::point(100.0, 50.0, 0.0)),
            Vec4::new(-1.0, 1.0, 0.0, 1.0)
        );
        assert_eq!(
            transform.transform(Vec4::point(300.0, 250.0, 0.0)),
            Vec4::new(1.0, -1.0, 0.0, 1.0)
        );
    }

    #[test]
    fn a_degenerate_viewport_falls_back_to_identity() {
        assert_eq!(screen_transform(Rect::default()), Mat4::IDENTITY);
        assert_eq!(
            screen_transform(viewport(-1.0, 10.0)),
            Mat4::IDENTITY,
            "a negative width must not divide by zero"
        );
    }

    #[test]
    fn a_view_drawn_through_the_painter_restores_the_ui_state() {
        let mut api = RecordingApi::default();
        let resources = empty_resources();

        {
            let mut painter = HostPainter::new(&mut api, viewport(100.0, 100.0), &resources);
            {
                let view: &mut dyn RenderApi = &mut painter;
                view.set_transform(&Mat4::IDENTITY);
                view.set_depth_test(true);
                view.draw(
                    Primitive::Lines,
                    &[Vertex {
                        pos: Vec4::point(0.0, 0.0, 0.0),
                        color: Rgba::WHITE,
                    }],
                );
            }
            painter.rect(
                Rect {
                    min: Vec2::new(1.0, 2.0),
                    max: Vec2::new(3.0, 4.0),
                },
                Rgba::WHITE,
            );
        }

        assert_eq!(api.transforms, 3, "the screen matrix is set again");
        assert_eq!(
            api.depth_calls,
            vec![false, true, false],
            "the view may enable depth; the painter disables it again"
        );
        assert_eq!(
            api.depth_write_calls,
            vec![true, true],
            "the painter starts with and restores depth writing for the next scene"
        );
        assert_eq!(api.scissors, vec![None, None]);
    }

    #[test]
    fn the_painter_is_a_render_api_for_the_host() {
        fn clear_through(api: &mut dyn RenderApi) {
            api.clear(Rgba::rgb(1, 2, 3));
        }

        let mut api = RecordingApi::default();
        let resources = empty_resources();
        let mut painter = HostPainter::new(&mut api, viewport(10.0, 10.0), &resources);
        clear_through(&mut painter);

        assert_eq!(api.clears, 1);
        assert_eq!(api.transforms, 1, "clearing does not touch the UI state");
    }

    #[test]
    fn the_painter_exposes_the_resources_of_the_frame() {
        let mut api = RecordingApi::default();
        let resources = empty_resources();
        let painter = HostPainter::new(&mut api, viewport(10.0, 10.0), &resources);

        assert!(painter.resources().element_meta("missing").is_none());
    }

    #[test]
    fn a_view_transform_is_clipped_to_its_pane_and_the_ui_is_restored() {
        let mut api = RecordingApi::default();
        let resources = empty_resources();
        let window = viewport(200.0, 100.0);
        let pane = Rect {
            min: Vec2::new(50.0, 25.0),
            max: Vec2::new(150.0, 75.0),
        };
        {
            let mut painter = HostPainter::new(&mut api, window, &resources);
            {
                let (view, _) = painter.view_target(pane);
                view.set_transform(&Mat4::IDENTITY);
            }
            painter.rect(
                Rect {
                    min: Vec2::ZERO,
                    max: Vec2::new(10.0, 10.0),
                },
                Rgba::WHITE,
            );
        }
        assert_eq!(api.matrices.len(), 3);
        assert_matrix_close(api.matrices[1], Mat4::scale(0.5, 0.5, 1.0));
        assert_matrix_close(api.matrices[2], screen_transform(window));
        assert_eq!(
            api.scissors,
            vec![None, Some(pane), None],
            "the view is scissored to its pane and the UI restores the window"
        );
    }

    fn assert_matrix_close(left: Mat4, right: Mat4) {
        for (left, right) in left.cols.iter().zip(right.cols.iter()) {
            let components = [
                (left.x, right.x),
                (left.y, right.y),
                (left.z, right.z),
                (left.w, right.w),
            ];
            for (left, right) in components {
                assert!(
                    (left - right).abs() < 1e-5,
                    "matrices differ: {left} != {right}"
                );
            }
        }
    }

    #[test]
    fn the_inverse_round_trips_a_rigid_transform() {
        let transform = Mat4::translation(3.0, -2.0, 1.0)
            .mul(Mat4::scale(2.0, 3.0, 0.5))
            .mul(Mat4::basis(
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(0.0, 0.0, 1.0),
                Vec3::new(0.0, -1.0, 0.0),
            ));
        let inverse = transform
            .inverse()
            .expect("a rigid transform is invertible");

        assert_matrix_close(inverse.mul(transform), Mat4::IDENTITY);
        let point = Vec4::point(1.5, -4.0, 2.0);
        let round = inverse.transform(transform.transform(point));
        for (left, right) in [
            (round.x, point.x),
            (round.y, point.y),
            (round.z, point.z),
            (round.w, point.w),
        ] {
            assert!((left - right).abs() < 1e-5, "{left} != {right}");
        }
    }

    #[test]
    fn a_singular_matrix_has_no_inverse() {
        assert!(Mat4::scale(1.0, 0.0, 1.0).inverse().is_none());
        assert!(Mat4::scale(0.0, 0.0, 0.0).inverse().is_none());
        let collapsed = Mat4::from_cols(
            Vec4::new(1.0, 2.0, 3.0, 4.0),
            Vec4::new(2.0, 4.0, 6.0, 8.0),
            Vec4::new(0.0, 0.0, 1.0, 0.0),
            Vec4::new(0.0, 0.0, 0.0, 1.0),
        );
        assert!(collapsed.inverse().is_none());
    }

    #[test]
    fn a_basis_maps_world_vectors_to_dot_products() {
        let right = Vec3::new(1.0, 0.0, 0.0);
        let up = Vec3::new(0.0, 0.0, 1.0);
        let forward = Vec3::new(0.0, -1.0, 0.0);
        let basis = Mat4::basis(right, up, forward);
        let point = Vec3::new(2.0, 3.0, 4.0);

        let camera = basis.transform(Vec4::point(point.x, point.y, point.z));
        assert_eq!(camera, Vec4::new(2.0, 4.0, -3.0, 1.0));
    }
}
