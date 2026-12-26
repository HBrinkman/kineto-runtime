#!/usr/bin/env bash
# Stage the committed Web runtime for local npm packing.
# Usage: scripts/package_web.sh --out DIR

set -euo pipefail

if [[ $# -ne 2 || "$1" != --out || -z "$2" ]]; then
  echo "Usage: scripts/package_web.sh --out DIR" >&2
  exit 2
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

node --input-type=module - "$ROOT" "$2" <<'JS'
import { createHash } from "node:crypto";
import { chmodSync, lstatSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve, sep } from "node:path";

const [root, out] = process.argv.slice(2);
const web = "runtimes/web";
const source = JSON.parse(readFileSync(join(root, web, "package.json"), "utf8"));
const name = "@kineto/runtime";
const entryFile = "src/index.js";
const typesFile = "src/index.d.ts";
const main = `./${entryFile}`;
const types = `./${typesFile}`;
for (const [field, expected] of Object.entries({ name, main, types })) {
  if (source?.[field] !== expected) throw new Error(`Expected source ${field} to be ${expected}`);
}
const version = source.version;
const semver = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/;
const match = typeof version === "string" && semver.exec(version);
if (!match || match[0] !== version || version.length > 256 ||
    match.slice(1, 4).some((part) => !Number.isSafeInteger(Number(part))) ||
    match[4]?.split(".").some((part) => /^0\d+$/.test(part))) {
  throw new Error("Expected source version to be a valid SemVer version");
}

const wasm = "pkg/kineto_engine_bg.wasm";
const wasmPath = `${web}/${wasm}`;
const wasmBytes = readFileSync(join(root, wasmPath));
const wasmDigest = createHash("sha256").update(wasmBytes).digest("hex");
const verified = readFileSync(join(root, "licenses/media-manifest.tsv"), "utf8")
  .split("\n").map((line) => line.split("\t")).find(([path]) => path === wasmPath);
if (verified?.[1] !== wasmDigest) {
  throw new Error(`WASM does not match the reviewed SHA-256 for ${wasmPath}`);
}

const declaration = readFileSync(join(root, web, typesFile), "utf8");
const runtimeFiles = [
  entryFile,
  "pkg/kineto_engine.js",
  "pkg/kineto_engine.d.ts",
  "pkg/kineto_engine_bg.wasm.d.ts",
];
const notices = [
  "LICENSE",
  "THIRD_PARTY_NOTICES.md",
  "licenses/Flutter-BSD-3-Clause.txt",
  "licenses/Gradle-LICENSE.txt",
  "licenses/Gradle-NOTICE.txt",
  "licenses/RUST_LICENSE_TEXTS.txt",
  "licenses/rust-crates.tsv",
  "licenses/upstream-notice-sources.json",
];
const staged = {
  name,
  version,
  description: "Kineto document playback runtime for browsers",
  license: "MIT",
  repository: {
    type: "git",
    url: "git+https://github.com/HBrinkman/kineto-runtime.git",
    directory: web,
  },
  homepage: "https://github.com/HBrinkman/kineto-runtime#readme",
  bugs: "https://github.com/HBrinkman/kineto-runtime/issues",
  type: "module",
  main,
  types,
  exports: {
    ".": { types, import: main },
    "./kineto_engine_bg.wasm": `./${wasm}`,
  },
  files: [...runtimeFiles, wasm, typesFile, ...notices, "README.md"],
};

const contents = new Map();
for (const [prefix, files] of [[web, runtimeFiles], ["", notices]]) {
  for (const file of files) {
    contents.set(file, readFileSync(join(root, prefix, file)));
  }
}
contents.set(wasm, wasmBytes);
contents.set(typesFile, declaration);
contents.set("package.json", JSON.stringify(staged, null, 2) + "\n");
contents.set("README.md", `# @kineto/runtime

Kineto document playback for browsers using Canvas 2D and WebAssembly.
Install the local npm tarball into an ESM project and import
\`loadKinetoRuntime\` from \`@kineto/runtime\`.

\`loadKinetoRuntime()\` fetches the bundled WASM next to the generated module.
Serve it as \`application/wasm\`, or pass \`{ module_or_path: url }\` to use a
hosted copy of this package's \`@kineto/runtime/kineto_engine_bg.wasm\` asset.
Construct a \`KinetoWasmPlayer\` with the document bytes, call
\`renderToCanvas(canvasId)\`, and free the player when finished.

See \`LICENSE\` and \`THIRD_PARTY_NOTICES.md\` for license information.
`);

const parent = resolve(out);
const outputInfo = lstatSync(parent, { throwIfNoEntry: false });
if (outputInfo && !outputInfo.isDirectory()) throw new Error("Output path must be a directory");
const packageDir = join(parent, "kineto-runtime");
if (lstatSync(packageDir, { throwIfNoEntry: false })) throw new Error("Package directory already exists");
const targets = Array.from(contents, ([file, content]) => {
  const target = resolve(packageDir, file);
  if (!target.startsWith(packageDir + sep)) throw new Error("Package file escapes the staging directory");
  return [target, content];
});

process.umask(0o022);
mkdirSync(parent, { recursive: true, mode: 0o755 });
mkdirSync(packageDir, { mode: 0o755 });
try {
  chmodSync(packageDir, 0o755);
  for (const directory of new Set(targets.map(([target]) => dirname(target)))) {
    if (directory === packageDir) continue;
    mkdirSync(directory, { mode: 0o755 });
    chmodSync(directory, 0o755);
  }
  for (const [target, content] of targets) {
    writeFileSync(target, content, { mode: 0o644, flag: "wx" });
  }
} catch (error) {
  rmSync(packageDir, { recursive: true, force: true });
  throw error;
}

console.log(`Staged ${staged.name}@${staged.version} at ${packageDir}`);
console.log(`WASM SHA-256 ${wasmDigest}`);
JS
