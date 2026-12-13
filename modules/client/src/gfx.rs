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

use ccineud_ui::paint::{Painter, SurfaceId, TextMetrics};
use ccineud_util::math::{Rect, Rgba, Vec2};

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
    /// Font size in logical pixels; not scaled by the matrix.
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

/// Draws the surfaces the widget tree publishes during one render pass.
///
/// The ui painter hides the renderer from the widgets; a widget whose content
/// the painter cannot express publishes its identity and rectangle through
/// [`ccineud_ui::Painter::surface`], and the painter hands them here, so one
/// frame may publish several surfaces. The implementation draws with the
/// renderer and must not clear the frame; the painter restores the screen
/// transform and depth testing after every call.
pub trait SurfaceDrawer {
    /// Draws the host content of the surface `id` published for `rect`.
    fn draw(&mut self, api: &mut dyn RenderApi, rect: Rect, id: SurfaceId);
}

/// Adapts [`ccineud_ui::Painter`] to [`RenderApi`].
///
/// The painter sets the screen matrix and disables depth before drawing; the
/// widget tree never touches `RenderApi` directly. Font measurement is the
/// host's, forwarded unchanged.
pub struct HostPainter<'a, H: RenderApi> {
    api: &'a mut H,
    viewport: Rect,
    surfaces: &'a mut dyn SurfaceDrawer,
}

impl<'a, H: RenderApi> HostPainter<'a, H> {
    /// Builds a painter for one frame.
    pub fn new(
        api: &'a mut H,
        viewport: Rect,
        surfaces: &'a mut dyn SurfaceDrawer,
    ) -> HostPainter<'a, H> {
        api.set_transform(&screen_transform(viewport));
        api.set_depth_test(false);
        HostPainter {
            api,
            viewport,
            surfaces,
        }
    }
}

impl<H: RenderApi + TextMetrics> TextMetrics for HostPainter<'_, H> {
    fn measure(&self, text: &str, size: f32) -> ccineud_ui::Size {
        self.api.measure(text, size)
    }
}

impl<H: RenderApi + TextMetrics> Painter for HostPainter<'_, H> {
    fn rect(&mut self, rect: Rect, color: Rgba) {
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

    fn line(&mut self, from: Vec2<f32>, to: Vec2<f32>, width: f32, color: Rgba) {
        if from == to || width <= 0.0 {
            return;
        }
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
        let run = TextRun {
            pos: Vec4::point(pos.x, pos.y, 0.0),
            text,
            size,
            color,
            align: TextAlign::Left,
        };
        self.api.draw_text(&run);
    }

    fn surface(&mut self, rect: Rect, id: SurfaceId) {
        self.surfaces.draw(&mut *self.api, rect, id);
        self.api.set_transform(&screen_transform(self.viewport));
        self.api.set_depth_test(false);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        screen_transform, HostPainter, Mat4, Primitive, RenderApi, SurfaceDrawer, TextRun, Vec4,
        Vertex,
    };
    use ccineud_ui::paint::{Painter, Size, SurfaceId};
    use ccineud_ui::TextMetrics;
    use ccineud_util::math::{Rect, Rgba, Vec2};

    #[derive(Default)]
    struct RecordingApi {
        transforms: usize,
        depth_calls: Vec<bool>,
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
        fn clear(&mut self, _color: Rgba) {}

        fn set_transform(&mut self, _transform: &Mat4) {
            self.transforms += 1;
        }

        fn set_depth_test(&mut self, enabled: bool) {
            self.depth_calls.push(enabled);
        }

        fn draw(&mut self, _primitive: Primitive, _vertices: &[Vertex]) {}

        fn draw_text(&mut self, _text: &TextRun<'_>) {}
    }

    #[derive(Default)]
    struct RecordingSurfaces {
        surfaces: Vec<(Rect, SurfaceId)>,
    }

    impl SurfaceDrawer for RecordingSurfaces {
        fn draw(&mut self, api: &mut dyn RenderApi, rect: Rect, id: SurfaceId) {
            api.set_depth_test(true);
            self.surfaces.push((rect, id));
        }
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
    fn a_published_surface_is_drawn_and_the_painter_restores_its_state() {
        let mut api = RecordingApi::default();
        let mut surfaces = RecordingSurfaces::default();
        let published = Rect {
            min: Vec2::new(1.0, 2.0),
            max: Vec2::new(3.0, 4.0),
        };

        {
            let mut painter = HostPainter::new(&mut api, viewport(100.0, 100.0), &mut surfaces);
            painter.surface(published, SurfaceId(7));
        }

        assert_eq!(surfaces.surfaces, vec![(published, SurfaceId(7))]);
        assert_eq!(api.transforms, 2, "the screen matrix is set again");
        assert_eq!(
            api.depth_calls,
            vec![false, true, false],
            "the drawer may enable depth; the painter disables it again"
        );
    }
}
