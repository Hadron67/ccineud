//! The `env` imports the JavaScript platform layer provides.
//!
//! WebGL2 has no Rust binding here: every GL call and the Canvas2D font
//! rasterizer are declared as `extern "C"` imports and wrapped in a safe
//! function. Slices and strings are passed as borrowed pointers and are only
//! read during the call; nothing on the JavaScript side keeps them. There is
//! deliberately no allocator export, so JavaScript never owns Rust memory.

#![allow(unsafe_code)]

#[link(wasm_import_module = "env")]
extern "C" {
    fn gl_create_shader(kind: u32) -> u32;
    fn gl_shader_source(shader: u32, ptr: *const u8, len: u32);
    fn gl_compile_shader(shader: u32);
    fn gl_get_shader_parameter(shader: u32, pname: u32) -> i32;
    fn gl_create_program() -> u32;
    fn gl_attach_shader(program: u32, shader: u32);
    fn gl_link_program(program: u32);
    fn gl_get_program_parameter(program: u32, pname: u32) -> i32;
    fn gl_use_program(program: u32);
    fn gl_get_uniform_location(program: u32, ptr: *const u8, len: u32) -> u32;
    fn gl_uniform_matrix_4fv(location: u32, transpose: u32, ptr: *const f32);
    fn gl_create_buffer() -> u32;
    fn gl_bind_buffer(target: u32, buffer: u32);
    fn gl_buffer_data(target: u32, ptr: *const u8, byte_len: u32, usage: u32);
    fn gl_create_vertex_array() -> u32;
    fn gl_bind_vertex_array(vao: u32);
    fn gl_enable_vertex_attrib_array(index: u32);
    fn gl_vertex_attrib_pointer(
        index: u32,
        size: i32,
        ty: u32,
        normalized: u32,
        stride: i32,
        offset: i32,
    );
    fn gl_draw_arrays(mode: u32, first: i32, count: i32);
    fn gl_enable(cap: u32);
    fn gl_disable(cap: u32);
    fn gl_depth_func(func: u32);
    fn gl_depth_mask(enabled: u32);
    fn gl_clear_color(r: f32, g: f32, b: f32, a: f32);
    fn gl_clear(mask: u32);
    fn gl_viewport(x: i32, y: i32, w: i32, h: i32);
    fn gl_scissor(x: i32, y: i32, w: i32, h: i32);
    fn gl_blend_func(sf: u32, df: u32);
    fn gl_create_texture() -> u32;
    fn gl_bind_texture(target: u32, texture: u32);
    fn gl_tex_parameteri(target: u32, pname: u32, value: i32);
    fn gl_tex_image_2d(
        target: u32,
        level: i32,
        internalformat: i32,
        width: i32,
        height: i32,
        border: i32,
        format: u32,
        ty: u32,
        ptr: *const u8,
    );
    fn gl_delete_texture(texture: u32);
    #[link_name = "set_cursor"]
    fn set_cursor_import(icon: u32);

    #[link_name = "post_stream"]
    fn post_stream_import(ptr: *const u8, len: u32);

    #[link_name = "measure_text"]
    fn measure_text_import(ptr: *const u8, len: u32, size: f32) -> f32;
    #[link_name = "text_raster"]
    fn text_raster_import(ptr: *const u8, len: u32, size: f32, scale: f32) -> u32;
    fn text_raster_width(handle: u32) -> f32;
    fn text_raster_height(handle: u32) -> f32;
    fn text_raster_baseline(handle: u32) -> f32;
    fn text_raster_pixel_width(handle: u32) -> u32;
    fn text_raster_pixel_height(handle: u32) -> u32;
    fn text_raster_pixels_len(handle: u32) -> u32;
    fn text_raster_pixels(handle: u32, out_ptr: *mut u8, out_len: u32);
    fn text_raster_release(handle: u32);
}

/// Creates a shader object; `0` means failure.
pub fn create_shader(kind: u32) -> u32 {
    unsafe { gl_create_shader(kind) }
}

/// Replaces the source of `shader`.
pub fn shader_source(shader: u32, source: &str) {
    unsafe { gl_shader_source(shader, source.as_ptr(), source.len() as u32) }
}

/// Compiles `shader`; JavaScript logs and deletes a failed object.
pub fn compile_shader(shader: u32) {
    unsafe { gl_compile_shader(shader) }
}

/// Reads one shader parameter; `0` means false or missing.
pub fn shader_parameter(shader: u32, pname: u32) -> i32 {
    unsafe { gl_get_shader_parameter(shader, pname) }
}

/// Creates a program object; `0` means failure.
pub fn create_program() -> u32 {
    unsafe { gl_create_program() }
}

/// Attaches `shader` to `program`.
pub fn attach_shader(program: u32, shader: u32) {
    unsafe { gl_attach_shader(program, shader) }
}

/// Links `program`.
pub fn link_program(program: u32) {
    unsafe { gl_link_program(program) }
}

/// Reads one program parameter; `0` means false or missing.
pub fn program_parameter(program: u32, pname: u32) -> i32 {
    unsafe { gl_get_program_parameter(program, pname) }
}

/// Makes `program` current.
pub fn use_program(program: u32) {
    unsafe { gl_use_program(program) }
}

/// Looks up a uniform of a linked program; `0` means the location is missing.
pub fn uniform_location(program: u32, name: &str) -> u32 {
    unsafe { gl_get_uniform_location(program, name.as_ptr(), name.len() as u32) }
}

/// Uploads one column-major 4×4 matrix to `location`.
pub fn uniform_matrix_4fv(location: u32, values: &[f32; 16]) {
    unsafe { gl_uniform_matrix_4fv(location, 0, values.as_ptr()) }
}

/// Creates a buffer object; `0` means failure.
pub fn create_buffer() -> u32 {
    unsafe { gl_create_buffer() }
}

/// Binds `buffer` to `target`.
pub fn bind_buffer(target: u32, buffer: u32) {
    unsafe { gl_bind_buffer(target, buffer) }
}

/// Uploads `data` to the buffer bound to `target`.
pub fn buffer_data(target: u32, data: &[f32], usage: u32) {
    let bytes = core::mem::size_of_val(data);
    unsafe { gl_buffer_data(target, data.as_ptr().cast::<u8>(), bytes as u32, usage) }
}

/// Creates a vertex array object; `0` means failure.
pub fn create_vertex_array() -> u32 {
    unsafe { gl_create_vertex_array() }
}

/// Binds a vertex array object; `0` unbinds.
pub fn bind_vertex_array(vao: u32) {
    unsafe { gl_bind_vertex_array(vao) }
}

/// Enables one vertex attribute array.
pub fn enable_vertex_attrib_array(index: u32) {
    unsafe { gl_enable_vertex_attrib_array(index) }
}

/// Configures one vertex attribute of the bound array buffer.
pub fn vertex_attrib_pointer(
    index: u32,
    size: i32,
    ty: u32,
    normalized: u32,
    stride: i32,
    offset: i32,
) {
    unsafe { gl_vertex_attrib_pointer(index, size, ty, normalized, stride, offset) }
}

/// Draws non-indexed primitives from the bound vertex array.
pub fn draw_arrays(mode: u32, first: i32, count: i32) {
    unsafe { gl_draw_arrays(mode, first, count) }
}

/// Enables one GL capability.
pub fn enable(cap: u32) {
    unsafe { gl_enable(cap) }
}

/// Disables one GL capability.
pub fn disable(cap: u32) {
    unsafe { gl_disable(cap) }
}

/// Sets the depth comparison function.
pub fn depth_func(func: u32) {
    unsafe { gl_depth_func(func) }
}

/// Enables or disables recording fragments in the depth buffer.
pub fn depth_mask(enabled: bool) {
    unsafe { gl_depth_mask(u32::from(enabled)) }
}

/// Sets the frame clear colour.
pub fn clear_color(r: f32, g: f32, b: f32, a: f32) {
    unsafe { gl_clear_color(r, g, b, a) }
}

/// Clears the given buffer bits.
pub fn clear(mask: u32) {
    unsafe { gl_clear(mask) }
}

/// Sets the pixel viewport.
pub fn viewport(x: i32, y: i32, w: i32, h: i32) {
    unsafe { gl_viewport(x, y, w, h) }
}

/// Sets the scissor rectangle in framebuffer pixels.
pub fn scissor(x: i32, y: i32, w: i32, h: i32) {
    unsafe { gl_scissor(x, y, w, h) }
}

/// Sets the blend factors.
pub fn blend_func(sf: u32, df: u32) {
    unsafe { gl_blend_func(sf, df) }
}

/// Creates a texture object; `0` means failure.
pub fn create_texture() -> u32 {
    unsafe { gl_create_texture() }
}

/// Binds a texture to `target`; `0` unbinds.
pub fn bind_texture(target: u32, texture: u32) {
    unsafe { gl_bind_texture(target, texture) }
}

/// Sets one integer texture parameter of the bound texture.
pub fn tex_parameteri(target: u32, pname: u32, value: u32) {
    unsafe { gl_tex_parameteri(target, pname, value as i32) }
}

/// Uploads RGBA pixels to the bound texture.
pub fn tex_image_2d(
    target: u32,
    level: i32,
    internalformat: i32,
    width: i32,
    height: i32,
    border: i32,
    format: u32,
    ty: u32,
    pixels: &[u8],
) {
    unsafe {
        gl_tex_image_2d(
            target,
            level,
            internalformat,
            width,
            height,
            border,
            format,
            ty,
            pixels.as_ptr(),
        )
    }
}

/// Deletes a texture object.
pub fn delete_texture(texture: u32) {
    unsafe { gl_delete_texture(texture) }
}

/// Hands one contiguous stream of encoded protocol frames to the page.
pub fn post_stream(bytes: &[u8]) {
    unsafe { post_stream_import(bytes.as_ptr(), bytes.len() as u32) }
}

/// Asks the platform to show `icon` (a `CursorIcon` tag).
pub fn set_cursor(icon: u32) {
    unsafe { set_cursor_import(icon) }
}

/// Measures the advance width of `text` in logical pixels.
pub fn measure_text(text: &str, size: f32) -> f32 {
    unsafe { measure_text_import(text.as_ptr(), text.len() as u32, size) }
}

/// Rasterizes `text` at `scale`; `0` means failure.
pub fn raster_text(text: &str, size: f32, scale: f32) -> u32 {
    unsafe { text_raster_import(text.as_ptr(), text.len() as u32, size, scale) }
}

/// Logical width of a rasterized run.
pub fn raster_width(handle: u32) -> f32 {
    unsafe { text_raster_width(handle) }
}

/// Logical height of a rasterized run.
pub fn raster_height(handle: u32) -> f32 {
    unsafe { text_raster_height(handle) }
}

/// Baseline offset from the top of a rasterized run.
pub fn raster_baseline(handle: u32) -> f32 {
    unsafe { text_raster_baseline(handle) }
}

/// Pixel width of a rasterized run.
pub fn raster_pixel_width(handle: u32) -> u32 {
    unsafe { text_raster_pixel_width(handle) }
}

/// Pixel height of a rasterized run.
pub fn raster_pixel_height(handle: u32) -> u32 {
    unsafe { text_raster_pixel_height(handle) }
}

/// RGBA byte length of a rasterized run.
pub fn raster_pixels_len(handle: u32) -> u32 {
    unsafe { text_raster_pixels_len(handle) }
}

/// Copies the RGBA pixels of a rasterized run into `out`.
pub fn raster_pixels(handle: u32, out: &mut [u8]) {
    unsafe { text_raster_pixels(handle, out.as_mut_ptr(), out.len() as u32) }
}

/// Releases one rasterized run.
pub fn raster_release(handle: u32) {
    unsafe { text_raster_release(handle) }
}
