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

assert.throws(() => broken.play(), { name: "KinetoError", status: "internalError" });

const next = new KinetoWasmPlayer(sample);
next.advance(0.1);
assert.throws(() => next.pointerEvent("sideways", 0, 0), (error) => !stopped.test(String(error)));
next.advance(0.1); // an ordinary error stops nothing
next.free();

// Every failure is an Error that names its kind, as on the other platforms.
const refused = (call, status, message) =>
  assert.throws(call, (error) => {
    assert.ok(error instanceof Error, `${error}`);
    assert.equal(error.name, "KinetoError");
    assert.equal(error.status, status);
    assert.match(error.message, message);
    return true;
  });
const sounds = new KinetoWasmPlayer(
  readFileSync(resolve(root, "engine/kineto_engine/tests/fixtures/sounds_demo.kvk")),
);
refused(() => new KinetoWasmPlayer(new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8])), "loadFailed", /./);
refused(() => new KinetoWasmPlayer(new Uint8Array()), "loadFailed", /./);
const newer = readFileSync(resolve(root, "engine/kineto_engine/tests/fixtures/sounds_demo.kvk"));
const table = newer.readUInt32LE(0);
const version = newer.readUInt16LE(table - newer.readInt32LE(table) + 4); // the first field
assert.notEqual(version, 0);
newer.writeUInt16LE(9, table + version);
refused(() => new KinetoWasmPlayer(newer), "loadFailed", /has version 9, .*reads up to version 2; update/);
refused(() => sounds.setBool("machine-button", "press", true), "invalidArgument", /is a trigger, not a bool/);
refused(() => sounds.setTrigger("machine-button", "nope"), "invalidArgument", /Unknown input name/);
refused(() => sounds.selectAnimation("nope"), "invalidArgument", /Unknown animation id/);
refused(() => sounds.transitionProgress("nope"), "invalidArgument", /Unknown state machine/);
assert.equal(sounds.transitionProgress("machine-button"), 0);
sounds.free();

// The Flutter bridge carries the same guard.
const guard = (path) =>
  readFileSync(resolve(root, path), "utf8").match(/^function containEngineErrors[^]*?^}$/m)?.[0];
assert.ok(guard("runtimes/web/src/index.js"));
assert.equal(
  guard("packages/kineto_runtime/web/kineto_runtime_bridge.js"),
  guard("runtimes/web/src/index.js"),
);
console.log("✓ web engine errors stay inside the player");
