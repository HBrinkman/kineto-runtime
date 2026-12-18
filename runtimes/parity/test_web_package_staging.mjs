import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  chmodSync, copyFileSync, lstatSync, mkdirSync, mkdtempSync, readFileSync,
  readdirSync, rmSync, symlinkSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, test } from "node:test";

const work = mkdtempSync(join(tmpdir(), "kineto-web-staging-"));
after(() => rmSync(work, { recursive: true, force: true }));

const fixture = join(work, "checkout");
const repo = new URL("../../", import.meta.url);
const publicInputs = [
  "scripts/package_web.sh",
  "runtimes/web/package.json",
  "runtimes/web/src/index.js",
  "runtimes/web/src/index.d.ts",
  "runtimes/web/pkg/kineto_engine.js",
  "runtimes/web/pkg/kineto_engine.d.ts",
  "runtimes/web/pkg/kineto_engine_bg.wasm",
  "runtimes/web/pkg/kineto_engine_bg.wasm.d.ts",
  "LICENSE",
  "THIRD_PARTY_NOTICES.md",
  "licenses/Flutter-BSD-3-Clause.txt",
  "licenses/Gradle-LICENSE.txt",
  "licenses/Gradle-NOTICE.txt",
  "licenses/RUST_LICENSE_TEXTS.txt",
  "licenses/rust-crates.tsv",
  "licenses/upstream-notice-sources.json",
  "licenses/media-manifest.tsv",
];
for (const path of publicInputs) {
  const copy = join(fixture, path);
  mkdirSync(dirname(copy), { recursive: true });
  copyFileSync(new URL(path, repo), copy);
  chmodSync(copy, 0o600);
}
const manifestPath = join(fixture, "runtimes/web/package.json");
const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
const script = join(fixture, "scripts/package_web.sh");

function stage(output, overrides = {}, mask = "022") {
  writeFileSync(manifestPath, JSON.stringify({ ...manifest, ...overrides }));
  const result = spawnSync("bash", ["-c", 'umask "$1"; exec bash "$2" --out "$3"',
    "stage", mask, script, output], { encoding: "utf8", timeout: 15000 });
  assert.ifError(result.error);
  return result;
}

test("stages regular files and directories with fixed modes under umask 022 and 077", () => {
  const snapshots = [];
  for (const mask of ["022", "077"]) {
    const output = join(work, `modes-${mask}`);
    const result = stage(output, { version: "1.2.3-rc.1" }, mask);
    assert.equal(result.status, 0, result.stderr);
    const staged = join(output, "kineto-runtime");
    assert.equal(lstatSync(output).mode & 0o7777, 0o755);
    assert.equal(lstatSync(staged).mode & 0o7777, 0o755);
    const entries = readdirSync(staged, { recursive: true, withFileTypes: true });
    assert.equal(entries.filter((entry) => entry.isDirectory()).length, 3);
    assert.equal(entries.filter((entry) => entry.isFile()).length, 16);
    const files = new Map();
    for (const entry of entries) {
      const path = join(entry.parentPath, entry.name);
      if (entry.isDirectory()) {
        assert.equal(lstatSync(path).mode & 0o7777, 0o755, path);
      } else {
        assert(entry.isFile(), path);
        assert.equal(lstatSync(path).mode & 0o7777, 0o644, path);
        files.set(path.slice(staged.length + 1), readFileSync(path));
      }
    }
    const packaged = JSON.parse(files.get("package.json"));
    assert.equal(packaged.name, "@kineto/runtime");
    assert.equal(packaged.version, "1.2.3-rc.1");
    assert.deepEqual(packaged.exports["."], { types: "./src/index.d.ts", import: "./src/index.js" });
    snapshots.push(files);
  }
  assert.deepEqual(snapshots[0], snapshots[1]);
});

test("rejects relative traversal and absolute main and types before staging or escaping", () => {
  const sentinel = "outside stage\n";
  const absolute = join(work, "absolute.d.ts");
  writeFileSync(absolute, sentinel);
  // The relative source exists in the copied checkout so an unchecked types path can read it.
  writeFileSync(join(fixture, "runtimes/escape.d.ts"), "export {};\n");
  for (const field of ["main", "types"]) {
    for (const [kind, value] of [["traversal", "../escape.d.ts"], ["absolute", absolute]]) {
      const output = join(work, `${field}-${kind}`);
      mkdirSync(output);
      const escaped = join(output, "escape.d.ts");
      writeFileSync(escaped, sentinel);
      const result = stage(output, { [field]: value });
      assert.equal(result.status, 1, result.stderr);
      assert.match(result.stderr, new RegExp(`Expected source ${field} to be`));
      assert.deepEqual(readdirSync(output), ["escape.d.ts"]);
      assert.equal(readFileSync(escaped, "utf8"), sentinel);
      assert.equal(readFileSync(absolute, "utf8"), sentinel);
    }
  }
});

test("rejects a wrong package name or invalid version before creating output", () => {
  const output = join(work, "invalid-manifest");
  for (const [field, value] of [["name", "@other/runtime"], ["version", "../0.1.0"],
    ["version", "0.01.0"], ["version", "1.2.3-01"], ["version", "1.2.3\n"], ["version", 1]]) {
    const result = stage(output, { [field]: value });
    assert.equal(result.status, 1, result.stderr);
    assert.match(result.stderr, new RegExp(`Expected source ${field} to be`));
    assert.equal(lstatSync(output, { throwIfNoEntry: false }), undefined);
  }
});

test("preserves existing output and rejects links at both output levels", () => {
  const output = join(work, "existing");
  const outside = join(work, "outside");
  mkdirSync(join(output, "kineto-runtime"), { recursive: true });
  mkdirSync(outside);
  writeFileSync(join(output, "kineto-runtime", "sentinel"), "existing\n");
  writeFileSync(join(outside, "sentinel"), "outside\n");

  const linkedPackage = join(work, "linked-package");
  mkdirSync(linkedPackage);
  symlinkSync(outside, join(linkedPackage, "kineto-runtime"));
  const linkedOutput = join(work, "linked-output");
  symlinkSync(outside, linkedOutput);

  for (const [path, message] of [[output, "Package directory already exists"],
    [linkedPackage, "Package directory already exists"], [linkedOutput, "Output path must be a directory"]]) {
    const result = stage(path);
    assert.equal(result.status, 1, result.stderr);
    assert.match(result.stderr, new RegExp(message));
  }
  assert.deepEqual(readdirSync(join(output, "kineto-runtime")), ["sentinel"]);
  assert.equal(readFileSync(join(output, "kineto-runtime", "sentinel"), "utf8"), "existing\n");
  assert.deepEqual(readdirSync(outside), ["sentinel"]);
  assert.equal(readFileSync(join(outside, "sentinel"), "utf8"), "outside\n");
  assert(lstatSync(linkedOutput).isSymbolicLink());
  assert(lstatSync(join(linkedPackage, "kineto-runtime")).isSymbolicLink());
});
