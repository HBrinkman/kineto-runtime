// An internal engine error must stop one player, with a clear message, and
// nothing else: not the page, not `free()`, not the next player.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { initSync, KinetoWasmPlayer } from "../web/src/index.js";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
initSync({ module: readFileSync(resolve(root, "runtimes/web/pkg/kineto_engine_bg.wasm")) });
const sample = readFileSync(resolve(root, "engine/kineto_engine/tests/fixtures/sample.kvk"));

const broken = new KinetoWasmPlayer(sample);
const pointer = broken.__wbg_ptr;
broken.__wbg_ptr = 0x7ffffff0; // outside the memory, so the engine traps
const stopped = /player stopped after an internal error/;
assert.throws(() => broken.advance(0.1), stopped);
assert.throws(() => broken.play(), stopped, "later calls repeat the reason");
assert.match(broken.lastError(), stopped);
assert.notEqual(pointer, 0);
broken.free();
broken.free();

const next = new KinetoWasmPlayer(sample);
next.advance(0.1);
assert.throws(() => next.pointerEvent("sideways", 0, 0), (error) => !stopped.test(String(error)));
next.advance(0.1); // an ordinary error stops nothing
next.free();

assert.throws(() => new KinetoWasmPlayer(new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8])));

// The Flutter bridge carries the same guard.
const guard = (path) =>
  readFileSync(resolve(root, path), "utf8").match(/^function containEngineErrors[^]*?^}$/m)?.[0];
assert.ok(guard("runtimes/web/src/index.js"));
assert.equal(
  guard("packages/kineto_runtime/web/kineto_runtime_bridge.js"),
  guard("runtimes/web/src/index.js"),
);
console.log("✓ web engine errors stay inside the player");
