// Worker side of the ccineud client/server bridge.
//
// The worker owns the second wasm instance (`ccineud-server.wasm`) and adapts
// the browser's application-private storage (OPFS) to the server's file-system
// imports. Protocol bytes are never parsed here: they are copied between wasm
// memory and the page unchanged. A single connection (id 0) is used for the
// lifetime of the worker.

const decoder = new TextDecoder();
const encoder = new TextEncoder();

let memory = null;
let exports = null;
let started = false;
let closed = false;
let tickTimer = 0;
const pendingStreams = [];

function reportError(error) {
  console.error("ccineud worker:", error);
  postMessage({ type: "error", message: String(error) });
}

function readString(ptr, len) {
  if (len === 0) {
    return "";
  }
  return decoder.decode(new Uint8Array(memory.buffer, ptr, len));
}

function copyBytes(ptr, len) {
  if (len === 0) {
    return new Uint8Array(0);
  }
  return new Uint8Array(memory.buffer, ptr, len).slice();
}

// Paths are protocol paths relative to the application root. The worker maps
// them below `ccineud/` and rejects anything that could escape it.
function pathSegments(path) {
  if (typeof path !== "string" || path.length === 0) {
    return null;
  }
  if (path.startsWith("/") || path.includes("\\") || path.includes("\0")) {
    return null;
  }
  const segments = path.split("/");
  if (
    segments.some(
      (segment) => segment.length === 0 || segment === "." || segment === "..",
    )
  ) {
    return null;
  }
  return segments;
}

function statusOf(error) {
  return error && error.name === "NotFoundError" ? 1 : 2;
}

async function appRoot(create) {
  const root = await navigator.storage.getDirectory();
  return root.getDirectoryHandle("ccineud", { create });
}

async function getDirectory(segments, create) {
  let dir = await appRoot(create);
  for (const segment of segments) {
    dir = await dir.getDirectoryHandle(segment, { create });
  }
  return dir;
}

async function readFile(segments) {
  const dir = await getDirectory(segments.slice(0, -1), false);
  const handle = await dir.getFileHandle(segments[segments.length - 1]);
  const file = await handle.getFile();
  return new Uint8Array(await file.arrayBuffer());
}

async function writeFile(segments, bytes) {
  const dir = await getDirectory(segments.slice(0, -1), true);
  const handle = await dir.getFileHandle(segments[segments.length - 1], {
    create: true,
  });
  const writable = await handle.createWritable();
  await writable.write(bytes);
  await writable.close();
}

async function listFiles(segments) {
  const dir = await getDirectory(segments, false);
  const names = [];
  for await (const [name, handle] of dir.entries()) {
    if (handle.kind === "file") {
      names.push(name);
    }
  }
  return names;
}

async function fileExists(segments) {
  const dir = await getDirectory(segments.slice(0, -1), false);
  await dir.getFileHandle(segments[segments.length - 1]);
}

function allocateScratch(len) {
  const ptr = exports.ccineud_server_input_reserve(len);
  if (ptr === 0) {
    throw new Error("could not allocate the server input buffer");
  }
  return ptr;
}

function deliverInput(bytes) {
  const len = bytes.byteLength;
  if (len > 0) {
    const ptr = allocateScratch(len);
    new Uint8Array(memory.buffer, ptr, len).set(bytes);
  }
  const status = exports.ccineud_server_input_message(0, len);
  if (status !== 0) {
    throw new Error(`ccineud_server_input_message failed (${status})`);
  }
}

function completeRead(request, status, bytes) {
  const len = bytes ? bytes.byteLength : 0;
  if (status === 0 && len > 0) {
    const ptr = allocateScratch(len);
    new Uint8Array(memory.buffer, ptr, len).set(bytes);
  }
  const result = exports.ccineud_server_file_read(
    BigInt(request),
    status,
    status === 0 ? len : 0,
  );
  if (result !== 0) {
    throw new Error(`ccineud_server_file_read failed (${result})`);
  }
}

function completeWrite(request, status) {
  const result = exports.ccineud_server_file_written(BigInt(request), status);
  if (result !== 0) {
    throw new Error(`ccineud_server_file_written failed (${result})`);
  }
}

function completeList(request, status, names) {
  const bytes = names && names.length > 0 ? encoder.encode(names.join("\0")) : null;
  const len = bytes ? bytes.byteLength : 0;
  if (status === 0 && len > 0) {
    const ptr = allocateScratch(len);
    new Uint8Array(memory.buffer, ptr, len).set(bytes);
  }
  const result = exports.ccineud_server_files_listed(
    BigInt(request),
    status,
    status === 0 ? len : 0,
  );
  if (result !== 0) {
    throw new Error(`ccineud_server_files_listed failed (${result})`);
  }
}

function completeExists(request, status, exists) {
  const result = exports.ccineud_server_file_exists(
    BigInt(request),
    status,
    exists ? 1 : 0,
  );
  if (result !== 0) {
    throw new Error(`ccineud_server_file_exists failed (${result})`);
  }
}

function runFileTask(task) {
  task().catch((error) => {
    reportError(error);
  });
}

const env = {
  post_stream(connection, ptr, len) {
    if (len === 0) {
      return;
    }
    const bytes = new Uint8Array(memory.buffer, ptr, len).slice();
    postMessage({ type: "stream", data: bytes.buffer }, [bytes.buffer]);
  },

  close_connection(connection) {
    if (closed) {
      return;
    }
    closed = true;
    if (tickTimer) {
      clearInterval(tickTimer);
      tickTimer = 0;
    }
    postMessage({ type: "closed", connection });
  },

  read_file(request, pathPtr, pathLen) {
    const path = readString(pathPtr, pathLen);
    runFileTask(async () => {
      const segments = pathSegments(path);
      if (!segments) {
        completeRead(request, 2, null);
        return;
      }
      try {
        const bytes = await readFile(segments);
        completeRead(request, 0, bytes);
      } catch (error) {
        completeRead(request, statusOf(error), null);
      }
    });
  },

  write_file(request, pathPtr, pathLen, dataPtr, dataLen) {
    const path = readString(pathPtr, pathLen);
    const bytes = copyBytes(dataPtr, dataLen);
    runFileTask(async () => {
      const segments = pathSegments(path);
      if (!segments) {
        completeWrite(request, 2);
        return;
      }
      try {
        await writeFile(segments, bytes);
        completeWrite(request, 0);
      } catch (error) {
        completeWrite(request, statusOf(error));
      }
    });
  },

  list_files(request, pathPtr, pathLen) {
    const path = readString(pathPtr, pathLen);
    runFileTask(async () => {
      const segments = pathSegments(path);
      if (!segments) {
        completeList(request, 2, null);
        return;
      }
      try {
        const names = await listFiles(segments);
        completeList(request, 0, names);
      } catch (error) {
        if (error && error.name === "NotFoundError") {
          completeList(request, 0, []);
        } else {
          completeList(request, statusOf(error), null);
        }
      }
    });
  },

  file_exists(request, pathPtr, pathLen) {
    const path = readString(pathPtr, pathLen);
    runFileTask(async () => {
      const segments = pathSegments(path);
      if (!segments) {
        completeExists(request, 2, false);
        return;
      }
      try {
        await fileExists(segments);
        completeExists(request, 0, true);
      } catch (error) {
        if (error && error.name === "NotFoundError") {
          completeExists(request, 0, false);
        } else {
          completeExists(request, statusOf(error), false);
        }
      }
    });
  },
};

self.onmessage = (event) => {
  const data = event.data;
  if (!data || data.type !== "stream") {
    return;
  }
  if (!started) {
    pendingStreams.push(data.data);
    return;
  }
  try {
    deliverInput(new Uint8Array(data.data));
  } catch (error) {
    reportError(error);
  }
};

async function main() {
  const response = await fetch("./pkg/ccineud-server.wasm");
  if (!response.ok) {
    throw new Error(`HTTP ${response.status}`);
  }
  const bytes = await response.arrayBuffer();
  const { instance } = await WebAssembly.instantiate(bytes, { env });
  exports = instance.exports;
  memory = exports.memory;

  const contentResponse = await fetch("./pkg/ccineud-behavior.zip");
  if (!contentResponse.ok) {
    throw new Error(`HTTP ${contentResponse.status}`);
  }
  const contentBytes = new Uint8Array(await contentResponse.arrayBuffer());
  if (contentBytes.byteLength > 0) {
    const ptr = exports.ccineud_server_content_reserve(contentBytes.byteLength);
    if (ptr === 0) {
      throw new Error("could not allocate the content staging buffer");
    }
    new Uint8Array(memory.buffer, ptr, contentBytes.byteLength).set(contentBytes);
  }

  const status = exports.ccineud_server_start();
  if (status !== 0) {
    throw new Error(`ccineud_server_start failed (${status})`);
  }
  const connected = exports.ccineud_server_connect(0);
  if (connected !== 0) {
    throw new Error(`ccineud_server_connect failed (${connected})`);
  }
  started = true;
  postMessage({ type: "ready" });

  for (const stream of pendingStreams.splice(0)) {
    deliverInput(new Uint8Array(stream));
  }

  tickTimer = setInterval(() => {
    if (closed) {
      return;
    }
    try {
      const tickStatus = exports.ccineud_server_tick(performance.now());
      if (tickStatus !== 0) {
        reportError(new Error(`ccineud_server_tick failed (${tickStatus})`));
      }
    } catch (error) {
      reportError(error);
    }
  }, 10);
}

main().catch((error) => {
  reportError(error);
});
