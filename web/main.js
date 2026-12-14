// Page bootstrap of the ccineud client.
//
// The page only adapts the browser to the wasm ABI: it creates the WebGL2
// context, instantiates `ccineud-front.wasm` with the imports from `webgl.js`,
// forwards resize and pointer events in logical CSS pixels, and runs one
// `ccineud_frame` per animation frame. All drawing state lives in wasm.

import { createWebGLImports } from "./webgl.js";

const canvas = document.getElementById("view");
const errorBox = document.getElementById("error");

let exports = null;
let memory = null;
let scale = 1;
let running = false;
let frameHandle = 0;

function fail(message) {
  running = false;
  if (frameHandle) {
    cancelAnimationFrame(frameHandle);
    frameHandle = 0;
  }
  errorBox.textContent = message;
  errorBox.hidden = false;
}

// Every export call is guarded: a wasm trap must show the overlay and stop the
// frame loop instead of leaving the page in a half-started state.
function call(name, ...args) {
  if (!exports) {
    return -1;
  }
  try {
    return exports[name](...args);
  } catch (error) {
    fail(`调用 ${name} 失败：${error}`);
    return -1;
  }
}

function applySize() {
  const width = canvas.clientWidth || window.innerWidth;
  const height = canvas.clientHeight || window.innerHeight;
  const ratio = window.devicePixelRatio || 1;
  canvas.width = Math.max(1, Math.round(width * ratio));
  canvas.height = Math.max(1, Math.round(height * ratio));
  scale = ratio;
  return { width, height };
}

function localPoint(event) {
  const bounds = canvas.getBoundingClientRect();
  return { x: event.clientX - bounds.left, y: event.clientY - bounds.top };
}

function modifierBits(event) {
  return (
    (event.shiftKey ? 1 : 0) |
    (event.ctrlKey ? 2 : 0) |
    (event.altKey ? 4 : 0) |
    (event.metaKey ? 8 : 0)
  );
}

// DOM order is left, middle, right; the ABI order is primary, secondary, middle.
function pointerButton(event) {
  switch (event.button) {
    case 0:
      return 0;
    case 2:
      return 1;
    case 1:
      return 2;
    default:
      return null;
  }
}

function startWorker() {
  try {
    const worker = new Worker("./worker.js");
    worker.onmessage = (event) => {
      const data = event.data;
      if (data && data.type === "ready") {
        window.__ccineudWorkerReady = true;
      } else if (data && data.type === "error") {
        console.warn("ccineud worker:", data.message);
      }
    };
    worker.onerror = (event) => {
      console.warn("ccineud worker failed:", event.message || event);
    };
  } catch (error) {
    console.warn("ccineud worker failed:", error);
  }
}

function startFrames() {
  running = true;
  const tick = (now) => {
    if (!running) {
      return;
    }
    frameHandle = requestAnimationFrame(tick);
    if (call("ccineud_frame", now) === 0) {
      window.__ccineud.frameCount += 1;
    }
  };
  frameHandle = requestAnimationFrame(tick);
}

function bindInput() {
  window.addEventListener("resize", () => {
    const size = applySize();
    call("ccineud_resize", size.width, size.height, scale);
  });
  canvas.addEventListener("contextmenu", (event) => event.preventDefault());
  canvas.addEventListener("pointermove", (event) => {
    const point = localPoint(event);
    call("ccineud_pointer_move", point.x, point.y);
  });
  canvas.addEventListener("pointerdown", (event) => {
    event.preventDefault();
    const button = pointerButton(event);
    if (button === null) {
      return;
    }
    const point = localPoint(event);
    call("ccineud_pointer_button", point.x, point.y, button, 1, modifierBits(event));
  });
  // Listen on the window so a release outside the canvas still resets the
  // pressed visual.
  window.addEventListener("pointerup", (event) => {
    const button = pointerButton(event);
    if (button === null) {
      return;
    }
    const point = localPoint(event);
    call("ccineud_pointer_button", point.x, point.y, button, 0, modifierBits(event));
  });
  canvas.addEventListener("pointerleave", () => {
    call("ccineud_pointer_leave");
  });
  // The client zooms around the pointer; scrolling must not move the page.
  canvas.addEventListener(
    "wheel",
    (event) => {
      event.preventDefault();
      const point = localPoint(event);
      call(
        "ccineud_wheel",
        point.x,
        point.y,
        event.deltaX,
        event.deltaY,
        modifierBits(event),
      );
    },
    { passive: false },
  );
}

async function main() {
  const gl = canvas.getContext("webgl2", {
    alpha: false,
    antialias: true,
    depth: true,
    premultipliedAlpha: false,
  });
  if (!gl) {
    fail("WebGL2 不可用：请使用支持 WebGL2 的浏览器。");
    return;
  }

  let bytes;
  try {
    const response = await fetch("./pkg/ccineud-front.wasm");
    if (!response.ok) {
      throw new Error(`HTTP ${response.status}`);
    }
    bytes = await response.arrayBuffer();
  } catch (error) {
    fail(`加载 ccineud-front.wasm 失败：${error}`);
    return;
  }

  const imports = createWebGLImports(gl, {
    getMemory: () => memory,
    getScale: () => scale,
    canvas,
  });
  try {
    const { instance } = await WebAssembly.instantiate(bytes, { env: imports });
    memory = instance.exports.memory;
    exports = instance.exports;
  } catch (error) {
    fail(`实例化 ccineud-front.wasm 失败：${error}`);
    return;
  }

  const size = applySize();
  const status = call("ccineud_init", size.width, size.height, scale);
  if (status !== 0) {
    fail(`ccineud_init 失败（状态 ${status}）。`);
    return;
  }
  // The init event already carries the size; resize again so a layout change
  // between `applySize` and `init` cannot leave a stale viewport behind.
  call("ccineud_resize", size.width, size.height, scale);

  window.__ccineud = { exports, frameCount: 0 };
  document.body.dataset.status = "ready";
  bindInput();
  startWorker();
  startFrames();
}

main().catch((error) => {
  fail(`ccineud 启动失败：${error}`);
});
