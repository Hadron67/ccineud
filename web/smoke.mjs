// Node smoke test of the wasm platform layer.
//
// The WebGL imports are mocked: the test records every GL call, feeds fake font
// metrics and pixels, and checks that the first frame actually draws shapes and
// text in clip space. It also boots the worker binary and proves the two
// instances have separate memories. Run `cargo xtask build` first.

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
  "gl_depth_mask",
  "gl_clear_color",
  "gl_clear",
  "gl_viewport",
  "gl_scissor",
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
  "post_stream",
];

const EXPECTED_EXPORTS = [
  "ccineud_init",
  "ccineud_resize",
  "ccineud_frame",
  "ccineud_pointer_move",
  "ccineud_pointer_button",
  "ccineud_pointer_leave",
  "ccineud_wheel",
  "ccineud_worker_connected",
  "ccineud_worker_disconnected",
  "ccineud_input_reserve",
  "ccineud_input_message",
  "ccineud_resource_reserve",
  "ccineud_resource_replace",
];

const EXPECTED_SERVER_IMPORTS = [
  "post_stream",
  "close_connection",
  "read_file",
  "write_file",
  "list_files",
  "file_exists",
];

const EXPECTED_SERVER_EXPORTS = [
  "ccineud_server_start",
  "ccineud_server_tick",
  "ccineud_server_connect",
  "ccineud_server_disconnect",
  "ccineud_server_input_reserve",
  "ccineud_server_input_message",
  "ccineud_server_file_read",
  "ccineud_server_file_written",
  "ccineud_server_files_listed",
  "ccineud_server_file_exists",
  "ccineud_server_content_reserve",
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
    streams: [],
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
    gl_depth_mask(enabled) {},
    gl_clear_color(r, g, b, a) {},
    gl_clear(mask) {
      calls.clear.push(mask);
    },
    gl_viewport(x, y, width, height) {
      calls.viewport.push([x, y, width, height]);
    },
    gl_scissor(x, y, width, height) {},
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
    post_stream(ptr, length) {
      calls.streams.push(new Uint8Array(memory.buffer, ptr, length).slice());
    },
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


const encoder = new TextEncoder();

function concatBytes(...parts) {
  const total = parts.reduce((sum, part) => sum + part.length, 0);
  const out = new Uint8Array(total);
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.length;
  }
  return out;
}

function wireU32(value) {
  const out = new Uint8Array(4);
  new DataView(out.buffer).setUint32(0, value, true);
  return out;
}

function wireU64(value) {
  const out = new Uint8Array(8);
  new DataView(out.buffer).setBigUint64(0, BigInt(value), true);
  return out;
}

function wireString(text) {
  const bytes = encoder.encode(text);
  return concatBytes(wireU32(bytes.length), bytes);
}

function wireOptString(text) {
  return text === null || text === undefined
    ? new Uint8Array([0])
    : concatBytes(new Uint8Array([1]), wireString(text));
}

function wirePacket(payload) {
  return concatBytes(wireU32(payload.length), payload);
}

function wireNewDocument(request, pack, preset) {
  const payload = concatBytes(
    new Uint8Array([3]),
    wireU64(request),
    new Uint8Array([0]),
    new Uint8Array([0]),
    wireString(pack),
    wireOptString(preset),
  );
  return wirePacket(payload);
}

function wireSave(request, doc, path) {
  const payload = concatBytes(
    new Uint8Array([4]),
    wireU64(request),
    wireU64(doc),
    wireOptString(path),
  );
  return wirePacket(payload);
}

function splitPackets(bytes) {
  const packets = [];
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let offset = 0;
  while (offset + 4 <= bytes.length) {
    const length = view.getUint32(offset, true);
    offset += 4;
    if (offset + length > bytes.length) {
      break;
    }
    packets.push(bytes.slice(offset, offset + length));
    offset += length;
  }
  return packets;
}

function decodeSaveLists(stream) {
  const lists = [];
  for (const packet of splitPackets(stream)) {
    if (packet[0] !== 13) {
      continue;
    }
    const view = new DataView(packet.buffer, packet.byteOffset, packet.byteLength);
    let offset = 1;
    const request = view.getBigUint64(offset, true);
    offset += 8;
    const count = view.getUint32(offset, true);
    offset += 4;
    const paths = [];
    for (let index = 0; index < count; index += 1) {
      const length = view.getUint32(offset, true);
      offset += 4;
      paths.push(decoder.decode(packet.subarray(offset, offset + length)));
      offset += length;
    }
    let error = null;
    if (packet[offset] === 1) {
      offset += 1;
      const length = view.getUint32(offset, true);
      offset += 4;
      error = decoder.decode(packet.subarray(offset, offset + length));
    }
    lists.push({ request, paths, error });
  }
  return lists;
}

function createServerEnvironment(getMemory) {
  const calls = {
    streams: [],
    reads: [],
    writes: [],
    lists: [],
    exists: [],
    closed: [],
  };
  const env = {
    post_stream(connection, ptr, length) {
      if (length === 0) {
        return;
      }
      const memory = getMemory();
      calls.streams.push(new Uint8Array(memory.buffer, ptr, length).slice());
    },
    close_connection(connection) {
      calls.closed.push(connection);
    },
    read_file(request, ptr, length) {
      const memory = getMemory();
      calls.reads.push({
        request,
        path: decoder.decode(new Uint8Array(memory.buffer, ptr, length)),
      });
    },
    write_file(request, ptr, pathLength, dataPtr, dataLength) {
      const memory = getMemory();
      calls.writes.push({
        request,
        path: decoder.decode(new Uint8Array(memory.buffer, ptr, pathLength)),
        data: new Uint8Array(memory.buffer, dataPtr, dataLength).slice(),
      });
    },
    list_files(request, ptr, length) {
      const memory = getMemory();
      calls.lists.push({
        request,
        path: decoder.decode(new Uint8Array(memory.buffer, ptr, length)),
      });
    },
    file_exists(request, ptr, length) {
      const memory = getMemory();
      calls.exists.push({
        request,
        path: decoder.decode(new Uint8Array(memory.buffer, ptr, length)),
      });
    },
  };
  return { env, calls };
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
  const resourceBytes = await readFile(join(here, "pkg/ccineud-resource.zip"));
  const resourcePtr = front.exports.ccineud_resource_reserve(resourceBytes.byteLength);
  assert(resourcePtr !== 0, "the resource staging buffer is reserved");
  new Uint8Array(frontMemory.buffer, resourcePtr, resourceBytes.byteLength).set(resourceBytes);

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

  assert.equal(front.exports.ccineud_input_message(0), 0, "a zero-length input message is valid");
  assert.equal(front.exports.ccineud_worker_connected(), 0, "the worker connection opens");
  assert.equal(front.exports.ccineud_frame(32), 0, "the connected frame sends the hello");
  const helloStream = concatBytes(...calls.streams.splice(0));
  assert(helloStream.length > 0, "the front sends its Hello stream through post_stream");

  const serverModule = await WebAssembly.compile(
    await readFile(join(here, "pkg", "ccineud-server.wasm")),
  );
  const serverImports = WebAssembly.Module.imports(serverModule);
  assert(
    serverImports.every((entry) => entry.module === "env"),
    "the server wasm must import only from env",
  );
  assert.deepEqual(
    serverImports.map((entry) => entry.name).sort(),
    [...EXPECTED_SERVER_IMPORTS].sort(),
    "the server wasm imports must match the documented env ABI",
  );
  const serverExports = WebAssembly.Module.exports(serverModule).map((entry) => entry.name);
  for (const name of [...EXPECTED_SERVER_EXPORTS, "memory"]) {
    assert(serverExports.includes(name), `the server wasm must export ${name}`);
  }

  let serverMemory = null;
  const { env: serverEnv, calls: serverCalls } = createServerEnvironment(() => serverMemory);
  const serverInstance = await WebAssembly.instantiate(serverModule, { env: serverEnv });
  serverMemory = serverInstance.exports.memory;
  const server = serverInstance.exports;
  assert.notEqual(frontMemory, serverMemory, "each instance owns its memory");
  const contentBytes = await readFile(join(here, "pkg/ccineud-behavior.zip"));
  const contentPtr = server.ccineud_server_content_reserve(contentBytes.byteLength);
  assert(contentPtr !== 0, "the content staging buffer is reserved");
  new Uint8Array(serverMemory.buffer, contentPtr, contentBytes.byteLength).set(contentBytes);
  assert.equal(server.ccineud_server_start(), 0, "ccineud_server_start must succeed");
  assert.equal(server.ccineud_server_connect(0), 0, "the server connection opens");
  let serverClock = 1000;
  function tickServer() {
    serverClock += 200;
    assert.equal(
      server.ccineud_server_tick(serverClock),
      0,
      "ccineud_server_tick must succeed",
    );
  }
  function feedServer(bytes) {
    const length = bytes.length;
    if (length > 0) {
      const ptr = server.ccineud_server_input_reserve(length);
      assert(ptr !== 0, "the server input buffer is reserved");
      new Uint8Array(serverMemory.buffer, ptr, length).set(bytes);
    }
    assert.equal(
      server.ccineud_server_input_message(0, length),
      0,
      "the server input message is accepted",
    );
  }
  function feedFront(bytes) {
    const length = bytes.length;
    if (length > 0) {
      const ptr = front.exports.ccineud_input_reserve(length);
      assert(ptr !== 0, "the front input buffer is reserved");
      new Uint8Array(frontMemory.buffer, ptr, length).set(bytes);
    }
    assert.equal(
      front.exports.ccineud_input_message(length),
      0,
      "the front input message is accepted",
    );
  }
  function takeServerStream() {
    return concatBytes(...serverCalls.streams.splice(0));
  }
  function feedServerList(request, names) {
    if (names.length === 0) {
      assert.equal(
        server.ccineud_server_files_listed(request, 0, 0),
        0,
        "an empty listing completes without reserving a buffer",
      );
      return;
    }
    const bytes = encoder.encode(names.join("\0"));
    const ptr = server.ccineud_server_input_reserve(bytes.length);
    assert(ptr !== 0, "the server list buffer is reserved");
    new Uint8Array(serverMemory.buffer, ptr, bytes.length).set(bytes);
    assert.equal(
      server.ccineud_server_files_listed(request, 0, bytes.length),
      0,
      "the file list completes",
    );
  }
  function feedServerExists(request, exists) {
    assert.equal(
      server.ccineud_server_file_exists(request, 0, exists ? 1 : 0),
      0,
      "the existence query completes",
    );
  }

  tickServer();
  feedServer(helloStream);
  tickServer();
  const handshake = takeServerStream();
  assert(handshake.length > 0, "the server answers the front Hello through post_stream");

  feedFront(handshake);
  assert.equal(front.exports.ccineud_frame(48), 0, "the front handles the handshake");
  const listSavesStream = concatBytes(...calls.streams.splice(0));
  assert(listSavesStream.length > 0, "the front sends ListSaves after Welcome");

  feedServer(listSavesStream);
  tickServer();
  tickServer();
  assert.equal(serverCalls.lists.length, 1, "the server lists saves for the front");
  assert.equal(serverCalls.lists[0].path, "saves");
  feedServerList(serverCalls.lists[0].request, ["b.ce", "a.ce", "note.txt"]);
  tickServer();
  let lists = decodeSaveLists(takeServerStream());
  assert.equal(lists.length, 1, "the server answers the list with SaveList");
  assert.equal(lists[0].error, null);
  assert.deepEqual(lists[0].paths, ["saves/a.ce", "saves/b.ce"]);

  feedServer(listSavesStream);
  tickServer();
  tickServer();
  assert.equal(serverCalls.lists.length, 2, "the second list is requested again");
  feedServerList(serverCalls.lists[1].request, []);
  tickServer();
  lists = decodeSaveLists(takeServerStream());
  assert.equal(lists.length, 1, "an empty directory is a successful SaveList");
  assert.equal(lists[0].error, null);
  assert.deepEqual(lists[0].paths, []);

  feedServer(wireNewDocument(100, "builtin", "preset.flat"));
  tickServer();
  tickServer();
  takeServerStream();
  feedServer(wireSave(101, 0, null));
  tickServer();
  tickServer();
  assert.equal(serverCalls.lists.length, 3, "a pathless save lists saves to name itself");
  assert.equal(serverCalls.lists[2].path, "saves");
  feedServerList(serverCalls.lists[2].request, ["untitled 1.ce"]);
  tickServer();
  assert.equal(serverCalls.exists.length, 1, "the server confirms the candidate name");
  assert.equal(serverCalls.exists[0].path, "saves/untitled 1-2.ce");
  feedServerExists(serverCalls.exists[0].request, false);
  tickServer();
  assert.equal(serverCalls.writes.length, 1, "the server writes the assigned name");
  assert.equal(serverCalls.writes[0].path, "saves/untitled 1-2.ce");
  assert.equal(
    server.ccineud_server_file_written(serverCalls.writes[0].request, 0),
    0,
    "the write completes",
  );
  tickServer();
  assert(takeServerStream().length > 0, "the save is answered after the write");

  console.log("smoke ok");
}

run().catch((error) => {
  console.error(error);
  process.exit(1);
});
