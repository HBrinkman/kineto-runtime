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
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";

const [root, out] = process.argv.slice(2);
const web = "runtimes/web";
const source = JSON.parse(readFileSync(join(root, web, "package.json"), "utf8"));
const wasm = "pkg/kineto_engine_bg.wasm";
const wasmPath = `${web}/${wasm}`;
const wasmBytes = readFileSync(join(root, wasmPath));
const wasmDigest = createHash("sha256").update(wasmBytes).digest("hex");
const verified = readFileSync(join(root, "licenses/media-manifest.tsv"), "utf8")
  .split("\n").map((line) => line.split("\t")).find(([path]) => path === wasmPath);
if (verified?.[1] !== wasmDigest) {
  throw new Error(`WASM does not match the reviewed SHA-256 for ${wasmPath}`);
}

const declaration = readFileSync(join(root, web, source.types), "utf8");
// NodeNext resolves .js specifiers to the adjacent .d.ts in an ESM package.
const esmDeclaration = declaration.replaceAll('"../pkg/kineto_engine"', '"../pkg/kineto_engine.js"');
const runtimeFiles = [
  "src/index.js",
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
  name: source.name,
  version: source.version,
  description: "Kineto document playback runtime for browsers",
  license: "MIT",
  type: "module",
  main: source.main,
  types: source.types,
  exports: {
    ".": { types: source.types, import: source.main },
    "./kineto_engine_bg.wasm": `./${wasm}`,
  },
  files: [...runtimeFiles, wasm, "src/index.d.ts", ...notices, "README.md"],
};

const parent = resolve(out);
const packageDir = join(parent, "kineto-runtime");
mkdirSync(parent, { recursive: true });
mkdirSync(packageDir);
for (const [prefix, files] of [[web, runtimeFiles], ["", notices]]) {
  for (const file of files) {
    const target = join(packageDir, file);
    mkdirSync(dirname(target), { recursive: true });
    copyFileSync(join(root, prefix, file), target);
  }
}
writeFileSync(join(packageDir, wasm), wasmBytes);
writeFileSync(join(packageDir, source.types), esmDeclaration);
writeFileSync(join(packageDir, "package.json"), JSON.stringify(staged, null, 2) + "\n");
writeFileSync(join(packageDir, "README.md"), `# @kineto/runtime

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

console.log(`Staged ${staged.name}@${staged.version} at ${packageDir}`);
console.log(`WASM SHA-256 ${wasmDigest}`);
JS
