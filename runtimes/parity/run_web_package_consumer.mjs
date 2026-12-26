import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { once } from "node:events";
import { copyFileSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { basename, dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const [tarball, tsc, consumer] = process.argv.slice(2).map((arg) => resolve(arg));
if (process.argv.length !== 5) {
  throw new Error("Usage: node runtimes/parity/run_web_package_consumer.mjs TARBALL TSC_JS NEW_CONSUMER_DIR");
}

const repo = realpathSync(fileURLToPath(new URL("../..", import.meta.url)));
const parent = realpathSync(dirname(consumer));
assert(parent !== repo && !parent.startsWith(repo + sep), "consumer must be outside the checkout");
const cwd = join(parent, basename(consumer));
mkdirSync(cwd);

const fixture = new URL("../../engine/kineto_engine/tests/fixtures/sounds_demo.kvk", import.meta.url);
copyFileSync(fixture, join(cwd, "fixture.kvk"));
copyFileSync(tarball, join(cwd, "runtime.tgz"));
writeFileSync(join(cwd, "package.json"), '{"name":"kineto-web-consumer","private":true,"type":"module"}\n');

const env = { ...process.env };
delete env.NODE_PATH;
delete env.NODE_OPTIONS;
function run(command, args) {
  console.log(`$ ${[command, ...args].join(" ")}`);
  execFileSync(command, args, { cwd, env, stdio: "inherit", timeout: 60000 });
}
run("npm", ["install", "--offline", "--ignore-scripts", "--no-audit", "--no-fund", "./runtime.tgz"]);
const lock = JSON.parse(readFileSync(join(cwd, "package-lock.json"), "utf8"));
const installed = "node_modules/@kineto/runtime";
assert.deepEqual(Object.keys(lock.packages).sort(), ["", installed]);
assert.equal(lock.packages[installed].resolved, "file:runtime.tgz");
const pkg = join(cwd, installed);
assert.equal(realpathSync(pkg), pkg, "runtime must be installed as files");

writeFileSync(join(cwd, "types.ts"), `
import { diagnostics, initKinetoRuntime, initSync, KinetoWasmPlayer, loadKinetoRuntime } from "@kineto/runtime";
import type { KinetoRuntimeDiagnostics } from "@kineto/runtime";

export async function check(url: URL, bytes: Uint8Array<ArrayBuffer>) {
  const info: KinetoRuntimeDiagnostics = diagnostics();
  const platform: "web" = info.platform;
  const result = await loadKinetoRuntime({ module_or_path: url });
  const player: KinetoWasmPlayer = new result.KinetoWasmPlayer(bytes);
  const fired: number = player.pointerEvent("down", 400, 300);
  // @ts-expect-error Pointer coordinates must be numbers.
  player.pointerEvent("down", "400", 300);
  player.free();
  const memory: WebAssembly.Memory = (await initKinetoRuntime({ module_or_path: url })).memory;
  const syncMemory: WebAssembly.Memory = initSync({ module: bytes }).memory;
  return { platform, fired, memory, syncMemory };
}
`);
run(process.execPath, [tsc, "--version"]);
for (const [module, moduleResolution] of [["NodeNext", "NodeNext"], ["ESNext", "Bundler"]]) {
  run(process.execPath, [tsc, "--noEmit", "--strict", "--target", "ES2022", "--lib", "ES2022,DOM,ESNext.Disposable",
    "--module", module, "--moduleResolution", moduleResolution, "types.ts"]);
  console.log(`PASS TypeScript ${moduleResolution} resolution`);
}

writeFileSync(join(cwd, "import.mjs"), `
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { diagnostics, initKinetoRuntime, KinetoWasmPlayer, loadKinetoRuntime } from "@kineto/runtime";

const entry = import.meta.resolve("@kineto/runtime");
const wasm = import.meta.resolve("@kineto/runtime/kineto_engine_bg.wasm");
const bytes = readFileSync(new URL(wasm));
const module = await initKinetoRuntime({ module_or_path: bytes });
assert(module.memory instanceof WebAssembly.Memory);
assert.equal((await loadKinetoRuntime()).KinetoWasmPlayer, KinetoWasmPlayer);
assert.equal(diagnostics().platform, "web");
writeFileSync("exports.json", JSON.stringify({ entry, wasm }));
console.log("PASS Node ESM import, exported WASM asset and byte initialization");
`);
run(process.execPath, ["import.mjs"]);

const declared = JSON.parse(readFileSync(new URL("../web/package.json", import.meta.url), "utf8"));
const require = createRequire(new URL("../web/package.json", import.meta.url));
const playwrightVersion = require("playwright/package.json").version;
assert.equal(playwrightVersion, declared.devDependencies.playwright);
const { chromium } = require("playwright");
console.log(`Playwright ${playwrightVersion}`);

const resolved = JSON.parse(readFileSync(join(cwd, "exports.json"), "utf8"));
const entryURL = `/runtime/${relative(pkg, fileURLToPath(resolved.entry)).split(sep).join("/")}`;
const defaultWasm = "/runtime/pkg/kineto_engine_bg.wasm";
const customWasm = "/assets/custom.wasm";
assert.equal(fileURLToPath(resolved.wasm), join(pkg, "pkg/kineto_engine_bg.wasm"));
assert.equal(entryURL, "/runtime/src/index.js");
const wasm = readFileSync(new URL(resolved.wasm));
const routes = new Map([
  ["/", ["text/html; charset=utf-8", html(entryURL, customWasm)]],
  [entryURL, ["text/javascript", readFileSync(new URL(resolved.entry))]],
  ["/runtime/pkg/kineto_engine.js", ["text/javascript", readFileSync(join(pkg, "pkg/kineto_engine.js"))]],
  [defaultWasm, ["application/wasm", wasm]],
  [customWasm, ["application/wasm", wasm]],
  ["/fixture.kvk", ["application/octet-stream", readFileSync(join(cwd, "fixture.kvk"))]],
]);
const server = createServer((request, response) => {
  const path = new URL(request.url, "http://127.0.0.1").pathname;
  const route = request.method === "GET" && routes.get(path);
  if (!route) {
    response.writeHead(404).end();
    return;
  }
  const [type, body] = route;
  response.writeHead(200, { "content-type": type }).end(body);
});

let browser;
try {
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  browser = await chromium.launch({ headless: true, timeout: 15000 });
  console.log(`Chromium ${browser.version()}`);
  for (const [mode, expected] of [["default", defaultWasm], ["custom", customWasm]]) {
    // Each page gets a new context and a fresh WASM module instance.
    const page = await browser.newPage({ viewport: { width: 900, height: 680 } });
    page.setDefaultTimeout(15000);
    try {
      const responses = [];
      const errors = [];
      page.on("pageerror", (error) => errors.push(error.message));
      page.on("response", (response) => {
        const path = new URL(response.url()).pathname;
        if (path.endsWith(".wasm")) responses.push([path, response.status()]);
      });
      const response = await page.goto(`http://127.0.0.1:${server.address().port}/?mode=${mode}`);
      assert(response?.ok(), `consumer page failed to load (${mode})`);
      await page.waitForFunction(() => globalThis.rendered !== undefined);
      const { error, center, outside } = await page.evaluate(() => globalThis.rendered);
      assert.equal(error, undefined);
      assert(center[3] > 0);
      assert.notDeepEqual(center, outside);
      await page.locator("canvas").click({ position: { x: 400, y: 300 } });
      await page.waitForFunction(() => globalThis.interaction !== undefined);
      const interaction = await page.evaluate(() => globalThis.interaction);
      assert.deepEqual(interaction, { fired: 1, events: ["event-click"], drained: [] });
      assert.deepEqual(responses, [[expected, 200]]);
      assert.deepEqual(errors, []);
      console.log(`PASS browser ${mode} WASM ${expected}, canvas center [${center}], pointer listener fired event-click`);
    } finally {
      await page.close();
    }
  }
} finally {
  try {
    await browser?.close();
  } finally {
    if (server.listening) await new Promise((resolve) => server.close(resolve));
  }
}

function html(entryURL, customWasm) {
  return `<!doctype html>
<meta charset="utf-8">
<link rel="icon" href="data:,">
<script type="importmap">${JSON.stringify({ imports: { "@kineto/runtime": entryURL } })}</script>
<canvas id="scene" width="800" height="600"></canvas>
<script type="module">
  try {
    const { loadKinetoRuntime } = await import("@kineto/runtime");
    const custom = new URL(location.href).searchParams.get("mode") === "custom";
    const input = custom ? { module_or_path: new URL(${JSON.stringify(customWasm)}, location.href) } : undefined;
    const { KinetoWasmPlayer } = await loadKinetoRuntime(input);
    const response = await fetch("/fixture.kvk");
    if (!response.ok) throw new Error("Fixture fetch failed");
    const player = new KinetoWasmPlayer(new Uint8Array(await response.arrayBuffer()));
    try {
      const canvas = document.querySelector("canvas");
      player.renderToCanvas(canvas.id);
      if (player.lastError()) throw new Error(player.lastError());
      const context = canvas.getContext("2d");
      const pixel = (x, y) => Array.from(context.getImageData(x, y, 1, 1).data);
      canvas.addEventListener("pointerdown", (event) => {
        try {
          const [x, y] = player.documentPoint(canvas.width, canvas.height, event.offsetX, event.offsetY);
          const fired = player.pointerEvent("down", x, y);
          const events = player.takeFiredAudioEvents();
          globalThis.interaction = { fired, events, drained: player.takeFiredAudioEvents() };
        } finally {
          player.free();
        }
      }, { once: true });
      globalThis.rendered = { center: pixel(400, 300), outside: pixel(10, 10) };
    } catch (error) {
      player.free();
      throw error;
    }
  } catch (error) {
    globalThis.rendered = { error: String(error) };
  }
</script>`;
}
