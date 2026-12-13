// Worker placeholder: loads the second wasm instance and reports readiness.
//
// The server binary has no env imports today; the empty object is still passed
// so a future protocol layer can add platform hooks without touching the page.

(async () => {
  try {
    const response = await fetch("./pkg/ccineud-server.wasm");
    if (!response.ok) {
      throw new Error(`HTTP ${response.status}`);
    }
    const bytes = await response.arrayBuffer();
    const { instance } = await WebAssembly.instantiate(bytes, { env: {} });
    const boot = instance.exports.ccineud_server_boot;
    if (typeof boot !== "function" || boot() !== 1) {
      throw new Error("ccineud_server_boot returned an unexpected value");
    }
    postMessage({ type: "ready" });
  } catch (error) {
    console.error("ccineud worker:", error);
    postMessage({ type: "error", message: String(error) });
  }
})();
