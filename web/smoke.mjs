// Node smoke test of the wasm platform layer.
//
// The WebGL imports are mocked: the test records every GL call, feeds fake font
// metrics and pixels, and checks that the first frame actually draws shapes and
// text in clip space. It also boots the worker binary and proves the two
// instances have separate memories. Run `node web/build.mjs` first.

import { strict as assert } from "node:assert";
import { readFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const decoder = new TextDecoder();

const EXPECTED_IMPORTS = [
  "gl_create_shader",
  "gl_shader_source",
  "gl_compile_shader",
  "gl_get_shader_parameter",
  "gl_create_program",
  "gl_attach_shader",
  "gl_link_program",
  "gl_get_program_parameter",
  "gl_use_program",
  "gl_get_uniform_location",
  "gl_uniform_matrix_4fv",
  "gl_create_buffer",
  "gl_bind_buffer",
  "gl_buffer_data",
  "gl_create_vertex_array",
  "gl_bind_vertex_array",
  "gl_enable_vertex_attrib_array",
  "gl_vertex_attrib_pointer",
  "gl_draw_arrays",
  "gl_enable",
  "gl_disable",
  "gl_depth_func",
  "gl_clear_color",
  "gl_clear",
  "gl_viewport",
  "gl_blend_func",
  "gl_create_texture",
  "gl_bind_texture",
  "gl_tex_parameteri",
  "gl_tex_image_2d",
  "gl_delete_texture",
  "set_cursor",
  "measure_text",
  "text_raster",
  "text_raster_width",
  "text_raster_height",
  "text_raster_baseline",
  "text_raster_pixel_width",
  "text_raster_pixel_height",
  "text_raster_pixels_len",
  "text_raster_pixels",
  "text_raster_release",
];

const EXPECTED_EXPORTS = [
  "ccineud_init",
  "ccineud_resize",
  "ccineud_frame",
  "ccineud_pointer_move",
  "ccineud_pointer_button",
  "ccineud_pointer_leave",
  "ccineud_wheel",
];

const PIXEL_WIDTH = 8;
const PIXEL_HEIGHT = 8;
const LOGICAL_WIDTH = 32;
const LOGICAL_HEIGHT = 16;
const BASELINE = 13;

let memory = null;

function text(ptr, length) {
  return decoder.decode(new Uint8Array(memory.buffer, ptr, length));
}

function mockEnvironment() {
  const calls = {
    shaderSources: new Map(),
    attachments: [],
    bindBuffer: [],
    bufferData: [],
    drawArrays: [],
    texImage2D: [],
    useProgram: [],
    uniforms: [],
    clear: [],
    viewport: [],
  };
  let nextHandle = 1;
  let currentProgram = 0;
  let lastUpload = null;

  const env = {
    gl_create_shader(kind) {
      return nextHandle++;
    },
    gl_shader_source(shader, ptr, length) {
      calls.shaderSources.set(shader, text(ptr, length));
    },
    gl_compile_shader(shader) {},
    gl_get_shader_parameter(shader, pname) {
      return 1;
    },
    gl_create_program() {
      return nextHandle++;
    },
    gl_attach_shader(program, shader) {
      calls.attachments.push([program, shader]);
    },
    gl_link_program(program) {},
    gl_get_program_parameter(program, pname) {
      return 1;
    },
    gl_use_program(program) {
      currentProgram = program;
      calls.useProgram.push(program);
    },
    gl_get_uniform_location(program, ptr, length) {
      assert(program > 0, "a uniform needs a linked program");
      assert.equal(text(ptr, length), "u_transform");
      return nextHandle++;
    },
    gl_uniform_matrix_4fv(location, transpose, ptr) {
      const values = [...new Float32Array(memory.buffer, ptr, 16)];
      calls.uniforms.push({ program: currentProgram, location, transpose, values });
    },
    gl_create_buffer() {
      return nextHandle++;
    },
    gl_bind_buffer(target, buffer) {
      calls.bindBuffer.push([target, buffer]);
    },
    gl_buffer_data(target, ptr, byteLength, usage) {
      const data = new Float32Array(byteLength / 4);
      data.set(new Float32Array(memory.buffer, ptr, byteLength / 4));
      lastUpload = { target, usage, data };
      calls.bufferData.push(lastUpload);
    },
    gl_create_vertex_array() {
      return nextHandle++;
    },
    gl_bind_vertex_array(vao) {},
    gl_enable_vertex_attrib_array(index) {},
    gl_vertex_attrib_pointer(index, size, type, normalized, stride, offset) {},
    gl_draw_arrays(mode, first, count) {
      calls.drawArrays.push({ mode, first, count, program: currentProgram, upload: lastUpload });
      lastUpload = null;
    },
    gl_enable(cap) {},
    gl_disable(cap) {},
    gl_depth_func(func) {},
    gl_clear_color(r, g, b, a) {},
    gl_clear(mask) {
      calls.clear.push(mask);
    },
    gl_viewport(x, y, width, height) {
      calls.viewport.push([x, y, width, height]);
    },
    gl_blend_func(sf, df) {},
    gl_create_texture() {
      return nextHandle++;
    },
    gl_bind_texture(target, texture) {},
    gl_tex_parameteri(target, pname, value) {},
    gl_tex_image_2d(target, level, internalformat, width, height, border, format, type, ptr) {
      calls.texImage2D.push({ width, height });
      new Uint8Array(memory.buffer, ptr, width * height * 4);
    },
    gl_delete_texture(texture) {},
    set_cursor(icon) {},
    measure_text(ptr, length, size) {
      return length * size * 0.6;
    },
    text_raster(ptr, length, size, scale) {
      return nextHandle++;
    },
    text_raster_width(handle) {
      return LOGICAL_WIDTH;
    },
    text_raster_height(handle) {
      return LOGICAL_HEIGHT;
    },
    text_raster_baseline(handle) {
      return BASELINE;
    },
    text_raster_pixel_width(handle) {
      return PIXEL_WIDTH;
    },
    text_raster_pixel_height(handle) {
      return PIXEL_HEIGHT;
    },
    text_raster_pixels_len(handle) {
      return PIXEL_WIDTH * PIXEL_HEIGHT * 4;
    },
    text_raster_pixels(handle, outPtr, outLength) {
      new Uint8Array(memory.buffer, outPtr, outLength).fill(255);
    },
    text_raster_release(handle) {},
  };

  return { env, calls };
}

function programWithSource(calls, needle) {
  for (const [program, shader] of calls.attachments) {
    if ((calls.shaderSources.get(shader) ?? "").includes(needle)) {
      return program;
    }
  }
  return 0;
}

async function run() {
  const frontBytes = await readFile(join(here, "pkg", "ccineud-front.wasm"));
  const frontModule = await WebAssembly.compile(frontBytes);
  const imports = WebAssembly.Module.imports(frontModule);
  assert(
    imports.every((entry) => entry.module === "env"),
    "the front wasm must import only from env",
  );
  assert.deepEqual(
    imports.map((entry) => entry.name).sort(),
    [...EXPECTED_IMPORTS].sort(),
    "the front wasm imports must match the documented env ABI",
  );
  const exported = WebAssembly.Module.exports(frontModule).map((entry) => entry.name);
  for (const name of [...EXPECTED_EXPORTS, "memory"]) {
    assert(exported.includes(name), `the front wasm must export ${name}`);
  }

  const { env, calls } = mockEnvironment();
  const unprepared = await WebAssembly.instantiate(frontModule, { env });
  assert.equal(unprepared.exports.ccineud_frame(0), 1, "a frame before init reports 1");
  assert.equal(unprepared.exports.ccineud_pointer_leave(), 1, "input before init reports 1");
  assert.equal(unprepared.exports.ccineud_init(Number.NaN, 600, 1), 2, "bad size reports 2");

  const front = await WebAssembly.instantiate(frontModule, { env });
  memory = front.exports.memory;
  const frontMemory = memory;

  assert.equal(front.exports.ccineud_init(800, 600, 1), 0, "ccineud_init must succeed");
  assert.equal(front.exports.ccineud_frame(0), 0, "the first frame must succeed");
  assert.equal(front.exports.ccineud_resize(800, 600, 1), 0, "ccineud_resize must succeed");
  assert.equal(front.exports.ccineud_pointer_move(10, 20), 0, "pointer move must succeed");
  assert.equal(front.exports.ccineud_pointer_button(10, 20, 0, 1, 0), 0, "pointer press must succeed");
  assert.equal(front.exports.ccineud_pointer_button(10, 20, 0, 0, 0), 0, "pointer release must succeed");
  assert.equal(front.exports.ccineud_pointer_leave(), 0, "pointer leave must succeed");
  assert.equal(front.exports.ccineud_wheel(10, 20, 0, -40, 0), 0, "wheel must succeed");
  assert.equal(front.exports.ccineud_frame(16), 0, "a second frame must succeed");
  assert.equal(front.exports.ccineud_pointer_button(10, 20, 3, 1, 0), 2, "a bad button reports 2");
  assert.equal(front.exports.ccineud_pointer_move(Number.NaN, 0), 2, "a bad position reports 2");
  assert.equal(front.exports.ccineud_wheel(10, 20, 0, Number.NaN, 0), 2, "a bad wheel delta reports 2");
  assert.equal(front.exports.ccineud_resize(0, 0, 0), 2, "a bad scale reports 2");

  assert.equal(calls.shaderSources.size, 4, "two programs need four shader sources");
  for (const source of calls.shaderSources.values()) {
    assert(source.startsWith("#version 300 es"), "shaders must be GLSL 300 es");
  }
  const transformed = [...calls.shaderSources.values()].filter((source) =>
    source.includes("uniform mat4 u_transform"),
  );
  assert.equal(transformed.length, 2, "both vertex shaders take the transform uniform");
  assert(calls.attachments.length === 4, "each program attaches two shaders");
  for (const [program, shader] of calls.attachments) {
    assert(program > 0 && shader > 0, "gl_attach_shader must get stable non-zero handles");
  }
  assert(calls.bindBuffer.length > 0, "vertex buffers must be bound");
  for (const [target, buffer] of calls.bindBuffer) {
    assert.equal(target, 0x8892, "vertex data binds ARRAY_BUFFER");
    assert(buffer > 0, "gl_bind_buffer must get a stable non-zero handle");
  }

  const textProgram = programWithSource(calls, "uniform sampler2D");
  const shapeProgram = programWithSource(calls, "f_color = v_color;");
  assert(textProgram > 0, "the text program must be created");
  assert(shapeProgram > 0 && shapeProgram !== textProgram, "the shape program must be separate");

  assert(calls.clear.includes(0x4100), "clear must cover colour and depth");
  assert.deepEqual(calls.viewport.at(-1), [0, 0, 800, 600], "the viewport is the backing store size");

  const shapeDraws = calls.drawArrays.filter((entry) => entry.program === shapeProgram);
  const textDraws = calls.drawArrays.filter((entry) => entry.program === textProgram);
  assert(shapeDraws.length > 0, "shapes are drawn");
  assert(textDraws.length > 0, "text is drawn");
  assert(shapeDraws.every((entry) => entry.upload), "each shape draw follows a vertex upload");
  assert(textDraws.every((entry) => entry.upload), "each text draw follows a vertex upload");
  const shapeBatches = shapeDraws.map((entry) => entry.upload);
  const textBatches = textDraws.map((entry) => entry.upload);
  assert(shapeBatches.every((entry) => entry.data.length % 8 === 0), "shape vertices are 8 floats");
  assert(
    textBatches.some((entry) => entry.data.length === 6 * 8),
    "one text run is one six-vertex quad",
  );
  for (const batch of shapeBatches) {
    for (let index = 0; index < batch.data.length; index += 8) {
      assert(Number.isFinite(batch.data[index + 3]), "shape vertices carry a projective w");
    }
  }
  for (const batch of textBatches) {
    let minX = Infinity;
    let maxX = -Infinity;
    let minY = Infinity;
    let maxY = -Infinity;
    for (let index = 0; index < batch.data.length; index += 8) {
      assert(Number.isFinite(batch.data[index]), "text x is finite");
      assert(Number.isFinite(batch.data[index + 1]), "text y is finite");
      minX = Math.min(minX, batch.data[index]);
      maxX = Math.max(maxX, batch.data[index]);
      minY = Math.min(minY, batch.data[index + 1]);
      maxY = Math.max(maxY, batch.data[index + 1]);
    }
    assert(maxX - minX > 0 && minX >= 0, "text quads have a positive width");
    assert(maxY - minY > 0 && minY >= 0, "text quads have a positive height");
    assert(
      maxX - minX <= LOGICAL_WIDTH + 1e-4,
      "a text quad is never larger than its rasterized glyph run",
    );
  }
  assert.equal(calls.uniforms.length, calls.drawArrays.length, "every draw uploads the transform");
  assert(
    calls.uniforms.every((entry) => entry.location > 0 && entry.transpose === 0),
    "the matrix uploads are column-major and use real locations",
  );
  assert(
    calls.uniforms.some((entry) => entry.program === shapeProgram),
    "the shape program gets the transform",
  );
  assert(
    calls.uniforms.some((entry) => entry.program === textProgram),
    "the text program gets the transform",
  );
  const screen = [2 / 800, 0, 0, 0, 0, -2 / 600, 0, 0, 0, 0, 1, 0, -1, 1, 0, 1];
  assert(
    calls.uniforms.some((entry) =>
      entry.values.every((value, index) => Math.abs(value - screen[index]) < 1e-6),
    ),
    "the screen matrix is uploaded unmodified",
  );
  for (const entry of calls.uniforms) {
    assert.equal(entry.values.length, 16, "a transform is 16 floats");
  }
  assert(calls.texImage2D.length > 0, "text raster pixels are uploaded as a texture");
  for (const upload of calls.texImage2D) {
    assert(upload.width > 0 && upload.height > 0, "text textures have a pixel size");
  }

  const serverModule = await WebAssembly.compile(
    await readFile(join(here, "pkg", "ccineud-server.wasm")),
  );
  const server = await WebAssembly.instantiate(serverModule, { env: {} });
  assert.equal(server.exports.ccineud_server_boot(), 1, "the placeholder worker boots");
  assert.notEqual(frontMemory, server.exports.memory, "each instance owns its memory");

  console.log("smoke ok");
}

run().catch((error) => {
  console.error(error);
  process.exit(1);
});
