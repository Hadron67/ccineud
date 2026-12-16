//! WebGL2 implementation of the client's drawing seam.
//!
//! The renderer owns two programs (untextured shapes and alpha-masked text),
//! their vertex arrays, the transform uniform and the rasterized text cache.
//! Rust only assembles geometry and text quads in the current space (logical
//! pixels under the screen matrix); each vertex shader multiplies them by
//! `u_transform`, and GL performs clipping and the perspective divide.
//!
//! Text is the one primitive WebGL cannot produce: the glyph bitmaps come from
//! the platform's Canvas2D rasterizer as white RGBA pixels. The renderer uploads
//! them into a linear-filtered, clamp-to-edge texture and samples only the alpha
//! channel, so the vertex colour tints the glyphs.

use ccineud_client::gfx::{Mat4, Primitive, RenderApi, TextAlign, TextRun, Vertex, Viewport};
use ccineud_client::host::CursorIcon;
use ccineud_ui::paint::{Size, TextMetrics};
use ccineud_util::math::{Rect, Rgba};

use crate::frontend::abi;
use crate::frontend::imports;

/// Most rasterized text runs kept before the oldest texture is dropped.
const TEXT_CACHE_LIMIT: usize = 64;

/// Logical font size every glyph texture is rasterized at.
///
/// Glyphs are rasterized once at this size and the quad is scaled to the size
/// the text run asks for. A view-space size in metres therefore cannot ask for
/// a nonsensical pixel size, and the rasterizer stays independent of the
/// camera scale.
const GLYPH_RASTER_SIZE: f32 = 16.0;

/// Uniform name shared by both vertex shaders.
const TRANSFORM_UNIFORM: &str = "u_transform";

const SHAPE_VERTEX: &str = r#"#version 300 es
uniform mat4 u_transform;
layout(location = 0) in vec4 a_pos;
layout(location = 1) in vec4 a_color;
out vec4 v_color;
void main() {
    gl_Position = u_transform * a_pos;
    v_color = a_color;
}
"#;

const SHAPE_FRAGMENT: &str = r#"#version 300 es
precision mediump float;
in vec4 v_color;
out vec4 f_color;
void main() {
    f_color = v_color;
}
"#;

const TEXT_VERTEX: &str = r#"#version 300 es
uniform mat4 u_transform;
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec4 a_color;
out vec2 v_uv;
out vec4 v_color;
void main() {
    gl_Position = u_transform * vec4(a_pos, 0.0, 1.0);
    v_uv = a_uv;
    v_color = a_color;
}
"#;

const TEXT_FRAGMENT: &str = r#"#version 300 es
precision mediump float;
uniform sampler2D u_texture;
in vec2 v_uv;
in vec4 v_color;
out vec4 f_color;
void main() {
    f_color = vec4(v_color.rgb, v_color.a * texture(u_texture, v_uv).a);
}
"#;

/// One rasterized text run kept alive as a texture.
struct TextTexture {
    text: String,
    size: f32,
    scale: f32,
    texture: u32,
    width: f32,
    height: f32,
    baseline: f32,
}

impl TextTexture {
    /// Whether this entry answers a lookup for the same run.
    fn matches(&self, text: &str, size: f32, scale: f32) -> bool {
        self.text == text && self.size == size && self.scale == scale
    }
}

/// WebGL2 drawing backend of the client.
pub struct Renderer {
    transform: [f32; 16],
    depth: bool,
    depth_write: bool,
    scissor: Option<Rect>,
    viewport: Viewport,
    shape_program: u32,
    text_program: u32,
    shape_transform: u32,
    text_transform: u32,
    shape_vao: u32,
    shape_vbo: u32,
    text_vao: u32,
    text_vbo: u32,
    text_cache: Vec<TextTexture>,
    vertex_buf: Vec<f32>,
    pixel_buf: Vec<u8>,
}

impl Renderer {
    /// Builds the GL objects; an error means the shaders or buffers failed and
    /// the page must show its error overlay.
    pub fn new() -> Result<Renderer, ()> {
        let shape_program = build_program(SHAPE_VERTEX, SHAPE_FRAGMENT).ok_or(())?;
        let text_program = build_program(TEXT_VERTEX, TEXT_FRAGMENT).ok_or(())?;
        let shape_transform = imports::uniform_location(shape_program, TRANSFORM_UNIFORM);
        let text_transform = imports::uniform_location(text_program, TRANSFORM_UNIFORM);
        if shape_transform == 0 || text_transform == 0 {
            return Err(());
        }
        let (shape_vao, shape_vbo) = create_mesh(&[(0, 4, 0), (1, 4, 4 * 4)], 8 * 4).ok_or(())?;
        let (text_vao, text_vbo) =
            create_mesh(&[(0, 2, 0), (1, 2, 2 * 4), (2, 4, 4 * 4)], 8 * 4).ok_or(())?;
        imports::enable(abi::BLEND);
        imports::blend_func(abi::SRC_ALPHA, abi::ONE_MINUS_SRC_ALPHA);
        imports::depth_func(abi::LEQUAL);
        Ok(Renderer {
            transform: matrix_values(&Mat4::IDENTITY),
            depth: false,
            depth_write: true,
            scissor: None,
            viewport: Viewport::default(),
            shape_program,
            text_program,
            shape_transform,
            text_transform,
            shape_vao,
            shape_vbo,
            text_vao,
            text_vbo,
            text_cache: Vec::new(),
            vertex_buf: Vec::new(),
            pixel_buf: Vec::new(),
        })
    }

    /// Applies the recorded depth state to the GL context.
    fn apply_depth(&self) {
        if self.depth {
            imports::enable(abi::DEPTH_TEST);
        } else {
            imports::disable(abi::DEPTH_TEST);
        }
        imports::depth_mask(self.depth_write);
    }

    /// Applies the recorded scissor rectangle to the GL context.
    ///
    /// The logical window rectangle has its origin at the top left; GL scissor
    /// boxes are in framebuffer pixels with the origin at the bottom left.
    fn apply_scissor(&self) {
        let Some(rect) = self.scissor else {
            imports::disable(abi::SCISSOR_TEST);
            return;
        };
        let scale = self.viewport.scale;
        let width = self.viewport.width * scale;
        let height = self.viewport.height * scale;
        let finite = rect.min.x.is_finite()
            && rect.min.y.is_finite()
            && rect.max.x.is_finite()
            && rect.max.y.is_finite()
            && scale.is_finite()
            && width.is_finite()
            && height.is_finite();
        if !finite {
            imports::disable(abi::SCISSOR_TEST);
            return;
        }
        let clamp = |value: f32, max: f32| value.max(0.0).min(max);
        let left = clamp((rect.min.x * scale).floor(), width);
        let right = clamp((rect.max.x * scale).ceil(), width);
        let bottom = clamp(
            ((self.viewport.height - rect.max.y) * scale).floor(),
            height,
        );
        let top = clamp(((self.viewport.height - rect.min.y) * scale).ceil(), height);
        let scissor_width = (right - left).max(0.0);
        let scissor_height = (top - bottom).max(0.0);
        imports::scissor(
            left as i32,
            bottom as i32,
            scissor_width as i32,
            scissor_height as i32,
        );
        imports::enable(abi::SCISSOR_TEST);
    }

    /// Returns the texture of one text run and its logical metrics, creating
    /// the texture on the first use.
    fn text_texture(&mut self, text: &str) -> Option<(u32, f32, f32, f32)> {
        let scale = self.viewport.scale;
        let size = GLYPH_RASTER_SIZE;
        if let Some(cached) = self
            .text_cache
            .iter()
            .find(|cached| cached.matches(text, size, scale))
        {
            return Some((cached.texture, cached.width, cached.height, cached.baseline));
        }

        let handle = imports::raster_text(text, size, scale);
        if handle == 0 {
            return None;
        }
        let width = imports::raster_width(handle);
        let height = imports::raster_height(handle);
        let baseline = imports::raster_baseline(handle);
        let pixel_width = imports::raster_pixel_width(handle) as usize;
        let pixel_height = imports::raster_pixel_height(handle) as usize;
        let pixels_len = imports::raster_pixels_len(handle) as usize;
        let valid = width.is_finite()
            && height.is_finite()
            && baseline.is_finite()
            && width > 0.0
            && height > 0.0
            && pixel_width > 0
            && pixel_height > 0
            && pixels_len == pixel_width * pixel_height * 4;
        if !valid {
            imports::raster_release(handle);
            return None;
        }

        self.pixel_buf.clear();
        self.pixel_buf.resize(pixels_len, 0);
        imports::raster_pixels(handle, &mut self.pixel_buf);
        let texture = imports::create_texture();
        if texture == 0 {
            imports::raster_release(handle);
            return None;
        }
        imports::bind_texture(abi::TEXTURE_2D, texture);
        imports::tex_parameteri(abi::TEXTURE_2D, abi::TEXTURE_MIN_FILTER, abi::LINEAR);
        imports::tex_parameteri(abi::TEXTURE_2D, abi::TEXTURE_MAG_FILTER, abi::LINEAR);
        imports::tex_parameteri(abi::TEXTURE_2D, abi::TEXTURE_WRAP_S, abi::CLAMP_TO_EDGE);
        imports::tex_parameteri(abi::TEXTURE_2D, abi::TEXTURE_WRAP_T, abi::CLAMP_TO_EDGE);
        imports::tex_image_2d(
            abi::TEXTURE_2D,
            0,
            abi::RGBA as i32,
            pixel_width as i32,
            pixel_height as i32,
            0,
            abi::RGBA,
            abi::UNSIGNED_BYTE,
            &self.pixel_buf,
        );
        imports::raster_release(handle);

        if self.text_cache.len() >= TEXT_CACHE_LIMIT {
            let evicted = self.text_cache.remove(0);
            imports::delete_texture(evicted.texture);
        }
        self.text_cache.push(TextTexture {
            text: text.to_owned(),
            size,
            scale,
            texture,
            width,
            height,
            baseline,
        });
        Some((texture, width, height, baseline))
    }
}

/// Flattens a column-major matrix into the order `uniformMatrix4fv` expects.
fn matrix_values(transform: &Mat4) -> [f32; 16] {
    let mut values = [0.0; 16];
    for (index, column) in transform.cols.iter().enumerate() {
        values[index * 4] = column.x;
        values[index * 4 + 1] = column.y;
        values[index * 4 + 2] = column.z;
        values[index * 4 + 3] = column.w;
    }
    values
}

/// Compiles and links one program; `None` means the platform reported failure.
fn build_program(vertex_source: &str, fragment_source: &str) -> Option<u32> {
    let vertex = imports::create_shader(abi::VERTEX_SHADER);
    if vertex == 0 {
        return None;
    }
    imports::shader_source(vertex, vertex_source);
    imports::compile_shader(vertex);
    if imports::shader_parameter(vertex, abi::COMPILE_STATUS) == 0 {
        return None;
    }
    let fragment = imports::create_shader(abi::FRAGMENT_SHADER);
    if fragment == 0 {
        return None;
    }
    imports::shader_source(fragment, fragment_source);
    imports::compile_shader(fragment);
    if imports::shader_parameter(fragment, abi::COMPILE_STATUS) == 0 {
        return None;
    }
    let program = imports::create_program();
    if program == 0 {
        return None;
    }
    imports::attach_shader(program, vertex);
    imports::attach_shader(program, fragment);
    imports::link_program(program);
    if imports::program_parameter(program, abi::LINK_STATUS) == 0 {
        return None;
    }
    Some(program)
}

/// Creates a vertex array and its buffer; `attributes` holds
/// `(location, component count, byte offset)` triples.
fn create_mesh(attributes: &[(u32, i32, i32)], stride: i32) -> Option<(u32, u32)> {
    let vao = imports::create_vertex_array();
    let vbo = imports::create_buffer();
    if vao == 0 || vbo == 0 {
        return None;
    }
    imports::bind_vertex_array(vao);
    imports::bind_buffer(abi::ARRAY_BUFFER, vbo);
    for &(location, size, offset) in attributes {
        imports::enable_vertex_attrib_array(location);
        imports::vertex_attrib_pointer(location, size, abi::FLOAT, 0, stride, offset);
    }
    Some((vao, vbo))
}

impl RenderApi for Renderer {
    fn clear(&mut self, color: Rgba) {
        imports::disable(abi::SCISSOR_TEST);
        let components = abi::color(color);
        imports::clear_color(components[0], components[1], components[2], components[3]);
        imports::clear(abi::COLOR_BUFFER_BIT | abi::DEPTH_BUFFER_BIT);
    }

    fn set_transform(&mut self, transform: &Mat4) {
        self.transform = matrix_values(transform);
    }

    fn set_depth_test(&mut self, enabled: bool) {
        self.depth = enabled;
    }

    fn set_depth_write(&mut self, enabled: bool) {
        self.depth_write = enabled;
    }

    fn set_scissor(&mut self, rect: Option<Rect>) {
        self.scissor = rect;
    }

    fn draw(&mut self, primitive: Primitive, vertices: &[Vertex]) {
        let (group, mode) = match primitive {
            Primitive::Triangles => (3, abi::TRIANGLES),
            Primitive::Lines => (2, abi::LINES),
        };
        self.vertex_buf.clear();
        for chunk in vertices.chunks_exact(group) {
            for vertex in chunk {
                let color = abi::color(vertex.color);
                self.vertex_buf.extend_from_slice(&[
                    vertex.pos.x,
                    vertex.pos.y,
                    vertex.pos.z,
                    vertex.pos.w,
                    color[0],
                    color[1],
                    color[2],
                    color[3],
                ]);
            }
        }
        if self.vertex_buf.is_empty() {
            return;
        }
        imports::bind_vertex_array(self.shape_vao);
        imports::bind_buffer(abi::ARRAY_BUFFER, self.shape_vbo);
        imports::buffer_data(abi::ARRAY_BUFFER, &self.vertex_buf, abi::DYNAMIC_DRAW);
        imports::use_program(self.shape_program);
        imports::uniform_matrix_4fv(self.shape_transform, &self.transform);
        self.apply_depth();
        self.apply_scissor();
        imports::draw_arrays(mode, 0, (self.vertex_buf.len() / 8) as i32);
    }

    fn draw_text(&mut self, text: &TextRun<'_>) {
        if text.text.is_empty() {
            return;
        }
        let factor = text.size / GLYPH_RASTER_SIZE;
        if !(factor > 0.0 && factor.is_finite()) {
            return;
        }
        let Some((texture, width, height, baseline)) = self.text_texture(text.text) else {
            return;
        };
        let width = width * factor;
        let height = height * factor;
        let baseline = baseline * factor;

        let left = match text.align {
            TextAlign::Left => text.pos.x,
            TextAlign::Center => text.pos.x - width * 0.5,
            TextAlign::Right => text.pos.x - width,
        };
        let top = text.pos.y - baseline;
        let right = left + width;
        let bottom = top + height;
        let color = abi::color(text.color);
        let corners = [
            (left, top, 0.0, 0.0),
            (right, top, 1.0, 0.0),
            (left, bottom, 0.0, 1.0),
            (right, top, 1.0, 0.0),
            (right, bottom, 1.0, 1.0),
            (left, bottom, 0.0, 1.0),
        ];
        self.vertex_buf.clear();
        for (px, py, u, v) in corners {
            self.vertex_buf
                .extend_from_slice(&[px, py, u, v, color[0], color[1], color[2], color[3]]);
        }

        imports::bind_vertex_array(self.text_vao);
        imports::bind_buffer(abi::ARRAY_BUFFER, self.text_vbo);
        imports::buffer_data(abi::ARRAY_BUFFER, &self.vertex_buf, abi::DYNAMIC_DRAW);
        imports::bind_texture(abi::TEXTURE_2D, texture);
        imports::use_program(self.text_program);
        imports::uniform_matrix_4fv(self.text_transform, &self.transform);
        self.apply_depth();
        self.apply_scissor();
        imports::draw_arrays(abi::TRIANGLES, 0, (self.vertex_buf.len() / 8) as i32);
    }
}

impl TextMetrics for Renderer {
    fn measure(&self, text: &str, size: f32) -> Size {
        Size {
            w: imports::measure_text(text, size),
            h: size,
        }
    }
}

impl Renderer {
    /// Applies the viewport of one display frame to the GL context.
    pub fn begin_frame(&mut self, viewport: Viewport) {
        self.viewport = viewport;
        self.scissor = None;
        let width = viewport.width * viewport.scale;
        let height = viewport.height * viewport.scale;
        if width > 0.0 && height > 0.0 && width.is_finite() && height.is_finite() {
            imports::viewport(0, 0, width as i32, height as i32);
        }
    }

    /// Ends the display frame.
    pub fn end_frame(&mut self) {}

    /// Asks the platform to show `cursor`.
    pub fn set_cursor(&mut self, cursor: CursorIcon) {
        imports::set_cursor(cursor as u32);
    }
}
