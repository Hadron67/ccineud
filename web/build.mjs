// Builds both wasm binaries and copies them next to the page.

import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const webDirectory = dirname(fileURLToPath(import.meta.url));
const repositoryRoot = resolve(webDirectory, "..");
const targetDirectory = join(repositoryRoot, "target", "wasm32-unknown-unknown", "release");
const packageDirectory = join(webDirectory, "pkg");

const build = spawnSync(
  "cargo",
  ["build", "-p", "ccineud-wasm", "--target", "wasm32-unknown-unknown", "--release", "--bins"],
  { stdio: "inherit", cwd: repositoryRoot },
);
if (build.error) {
  console.error("cargo build failed to start:", build.error);
  process.exit(1);
}
if (build.status !== 0) {
  process.exit(build.status ?? 1);
}

mkdirSync(packageDirectory, { recursive: true });
for (const name of ["ccineud-front.wasm", "ccineud-server.wasm"]) {
  copyFileSync(join(targetDirectory, name), join(packageDirectory, name));
}
console.log(`copied wasm binaries to ${packageDirectory}`);
