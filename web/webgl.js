// WebGL2 and Canvas2D imports for the front wasm.
//
// The module is a thin platform binding: every `gl_*` import looks a handle up
// in one of the GL object tables and forwards to the real context, and every
// pointer argument is read from the current wasm memory at call time. No view
// of the memory outlives the call, because `memory.grow` detaches old views.
//
// Text is the one exception to "WebGL only": Canvas2D rasterizes a run into a
// white RGBA bitmap, which wasm uploads and samples by alpha. `measure_text`
// and `text_raster` use the same font string so measured and rasterized widths
// agree.

const decoder = new TextDecoder();

/**
 * Builds the `env` import object of the front wasm.
 *
 * @param {WebGL2RenderingContext} gl the page's context
 * @param {{ getMemory: () => WebAssembly.Memory | null, getScale: () => number, canvas?: HTMLCanvasElement }} options
 *   `getMemory` returns the instance memory after instantiation and `getScale`
 *   the current device pixel ratio.
 * @returns {Record<string, Function>} the `env` module
 */
export function createWebGLImports(gl, options) {
  const getMemory = options.getMemory;
  const getScale = typeof options.getScale === "function" ? options.getScale : () => 1;
  const canvas = options.canvas ?? null;

  const shaders = handleTable();
  const programs = handleTable();
  const buffers = handleTable();
  const vaos = handleTable();
  const textures = handleTable();
  const uniforms = handleTable();

  let sharedCanvas = null;
  const rasters = [null];

  function readString(ptr, len) {
    const memory = getMemory();
    if (!memory) {
      return null;
    }
    return decoder.decode(new Uint8Array(memory.buffer, ptr, len));
  }

  function readFloats(ptr, byteLength) {
    const memory = getMemory();
    if (!memory || byteLength === 0) {
      return null;
    }
    return new Float32Array(memory.buffer, ptr, byteLength / 4);
  }

  function readBytes(ptr, byteLength) {
    const memory = getMemory();
    if (!memory || byteLength === 0) {
      return null;
    }
    return new Uint8Array(memory.buffer, ptr, byteLength);
  }

  function scale() {
    const value = getScale();
    return Number.isFinite(value) && value > 0 ? value : 1;
  }

  function getCanvas(width, height, resize) {
    if (!sharedCanvas) {
      if (typeof OffscreenCanvas !== "undefined") {
        sharedCanvas = new OffscreenCanvas(width, height);
      } else if (typeof document !== "undefined") {
        sharedCanvas = document.createElement("canvas");
        sharedCanvas.width = width;
        sharedCanvas.height = height;
      } else {
        return null;
      }
    }
    if (resize && (sharedCanvas.width !== width || sharedCanvas.height !== height)) {
      sharedCanvas.width = width;
      sharedCanvas.height = height;
    }
    return sharedCanvas;
  }

  function measureContext() {
    const target = getCanvas(1, 1, false);
    return target ? target.getContext("2d", { willReadFrequently: true }) : null;
  }

  /** @param {number} size font size in logical pixels */
  function fontFor(size) {
    return `${size * scale()}px sans-serif`;
  }

  return {
    gl_create_shader(kind) {
      return shaders.add(gl.createShader(kind));
    },
    gl_shader_source(shader, ptr, len) {
      const object = shaders.get(shader);
      const source = readString(ptr, len);
      if (!object || source === null) {
        return;
      }
      gl.shaderSource(object, source);
    },
    gl_compile_shader(shader) {
      const object = shaders.get(shader);
      if (!object) {
        return;
      }
      gl.compileShader(object);
      if (!gl.getShaderParameter(object, gl.COMPILE_STATUS)) {
        console.error("ccineud: shader compile failed:", gl.getShaderInfoLog(object));
        gl.deleteShader(object);
        shaders.clear(shader);
      }
    },
    gl_get_shader_parameter(shader, pname) {
      const object = shaders.get(shader);
      if (!object) {
        return 0;
      }
      return gl.getShaderParameter(object, pname) ? 1 : 0;
    },
    gl_create_program() {
      return programs.add(gl.createProgram());
    },
    gl_attach_shader(program, shader) {
      const target = programs.get(program);
      const source = shaders.get(shader);
      if (target && source) {
        gl.attachShader(target, source);
      }
    },
    gl_link_program(program) {
      const object = programs.get(program);
      if (!object) {
        return;
      }
      gl.linkProgram(object);
      if (!gl.getProgramParameter(object, gl.LINK_STATUS)) {
        console.error("ccineud: program link failed:", gl.getProgramInfoLog(object));
        for (const shader of gl.getAttachedShaders(object) ?? []) {
          gl.deleteShader(shader);
        }
        gl.deleteProgram(object);
        programs.clear(program);
      }
    },
    gl_get_program_parameter(program, pname) {
      const object = programs.get(program);
      if (!object) {
        return 0;
      }
      return gl.getProgramParameter(object, pname) ? 1 : 0;
    },
    gl_use_program(program) {
      gl.useProgram(programs.get(program));
    },
    gl_get_uniform_location(program, ptr, len) {
      const object = programs.get(program);
      const name = readString(ptr, len);
      if (!object || name === null) {
        return 0;
      }
      return uniforms.add(gl.getUniformLocation(object, name));
    },
    gl_uniform_matrix_4fv(location, transpose, ptr) {
      const object = uniforms.get(location);
      const values = readFloats(ptr, 16 * 4);
      if (!object || !values) {
        return;
      }
      gl.uniformMatrix4fv(object, transpose !== 0, values);
    },
    gl_create_buffer() {
      return buffers.add(gl.createBuffer());
    },
    gl_bind_buffer(target, buffer) {
      gl.bindBuffer(target, buffers.get(buffer));
    },
    gl_buffer_data(target, ptr, byteLength, usage) {
      const data = readFloats(ptr, byteLength);
      if (!data) {
        return;
      }
      gl.bufferData(target, data, usage);
    },
    gl_create_vertex_array() {
      return vaos.add(gl.createVertexArray());
    },
    gl_bind_vertex_array(vao) {
      gl.bindVertexArray(vaos.get(vao));
    },
    gl_enable_vertex_attrib_array(index) {
      gl.enableVertexAttribArray(index);
    },
    gl_vertex_attrib_pointer(index, size, type, normalized, stride, offset) {
      gl.vertexAttribPointer(index, size, type, normalized !== 0, stride, offset);
    },
    gl_draw_arrays(mode, first, count) {
      gl.drawArrays(mode, first, count);
    },
    gl_enable(cap) {
      gl.enable(cap);
    },
    gl_disable(cap) {
      gl.disable(cap);
    },
    gl_depth_func(func) {
      gl.depthFunc(func);
    },
    gl_depth_mask(enabled) {
      gl.depthMask(enabled !== 0);
    },
    gl_clear_color(r, g, b, a) {
      gl.clearColor(r, g, b, a);
    },
    gl_clear(mask) {
      gl.clear(mask);
    },
    gl_viewport(x, y, w, h) {
      gl.viewport(x, y, w, h);
    },
    gl_scissor(x, y, w, h) {
      gl.scissor(x, y, w, h);
    },
    gl_blend_func(sf, df) {
      gl.blendFunc(sf, df);
    },
    gl_create_texture() {
      return textures.add(gl.createTexture());
    },
    gl_bind_texture(target, texture) {
      gl.bindTexture(target, textures.get(texture));
    },
    gl_tex_parameteri(target, pname, value) {
      gl.texParameteri(target, pname, value);
    },
    gl_tex_image_2d(
      target,
      level,
      internalformat,
      width,
      height,
      border,
      format,
      type,
      ptr,
    ) {
      if (width <= 0 || height <= 0) {
        return;
      }
      const pixels = readBytes(ptr, width * height * 4);
      if (!pixels) {
        return;
      }
      gl.texImage2D(target, level, internalformat, width, height, border, format, type, pixels);
    },
    gl_delete_texture(texture) {
      const object = textures.get(texture);
      if (object) {
        gl.deleteTexture(object);
      }
      textures.clear(texture);
    },
    set_cursor(icon) {
      if (!canvas) {
        return;
      }
      const names = ["default", "pointer", "grab", "grabbing", "crosshair", "text", "not-allowed"];
      canvas.style.cursor = names[icon] ?? "default";
    },
    measure_text(ptr, len, size) {
      const context = measureContext();
      const text = readString(ptr, len);
      if (!context || text === null) {
        return 0;
      }
      context.font = fontFor(size);
      return context.measureText(text).width / scale();
    },
    text_raster(ptr, len, size, rasterScale) {
      const text = readString(ptr, len);
      if (!text) {
        return 0;
      }
      const resolution = Number.isFinite(rasterScale) && rasterScale > 0 ? rasterScale : scale();
      const font = `${size * resolution}px sans-serif`;
      const measuring = measureContext();
      if (!measuring) {
        return 0;
      }
      measuring.font = font;
      const metrics = measuring.measureText(text);
      const ascent = metrics.actualBoundingBoxAscent ?? metrics.fontBoundingBoxAscent ?? size * resolution;
      const descent = metrics.actualBoundingBoxDescent ?? metrics.fontBoundingBoxDescent ?? 0;
      const pixelWidth = Math.max(1, Math.ceil(metrics.width));
      const pixelHeight = Math.max(1, Math.ceil(ascent + descent));
      const target = getCanvas(pixelWidth, pixelHeight, true);
      const context = target
        ? target.getContext("2d", { willReadFrequently: true })
        : null;
      if (!context) {
        return 0;
      }
      context.clearRect(0, 0, pixelWidth, pixelHeight);
      context.font = font;
      context.textAlign = "left";
      context.textBaseline = "alphabetic";
      context.fillStyle = "#ffffff";
      context.fillText(text, 0, ascent);
      const pixels = context.getImageData(0, 0, pixelWidth, pixelHeight).data;
      const handle = rasters.length;
      rasters.push({
        width: metrics.width / resolution,
        height: pixelHeight / resolution,
        baseline: ascent / resolution,
        pixelWidth,
        pixelHeight,
        pixels,
      });
      return handle;
    },
    text_raster_width(handle) {
      return rasters[handle]?.width ?? 0;
    },
    text_raster_height(handle) {
      return rasters[handle]?.height ?? 0;
    },
    text_raster_baseline(handle) {
      return rasters[handle]?.baseline ?? 0;
    },
    text_raster_pixel_width(handle) {
      return rasters[handle]?.pixelWidth ?? 0;
    },
    text_raster_pixel_height(handle) {
      return rasters[handle]?.pixelHeight ?? 0;
    },
    text_raster_pixels_len(handle) {
      return rasters[handle]?.pixels.length ?? 0;
    },
    text_raster_pixels(handle, outPtr, outLen) {
      const raster = rasters[handle];
      const out = readBytes(outPtr, outLen);
      if (!raster || !out) {
        return;
      }
      out.set(raster.pixels.subarray(0, outLen));
    },
    text_raster_release(handle) {
      if (handle < rasters.length) {
        rasters[handle] = null;
      }
    },
  };
}

// One handle table per GL object kind. Handle `0` is the invalid handle, so
// `gl_create_*` can return `0` on failure without a separate sentinel.
function handleTable() {
  const objects = [null];
  return {
    add(object) {
      if (!object) {
        return 0;
      }
      objects.push(object);
      return objects.length - 1;
    },
    get(handle) {
      return objects[handle] ?? null;
    },
    clear(handle) {
      if (handle < objects.length) {
        objects[handle] = null;
      }
    },
  };
}
