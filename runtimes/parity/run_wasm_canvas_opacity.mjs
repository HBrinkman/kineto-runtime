// Web runtime node-opacity pixel check (issue #386).
//
// Draws engine/kineto_engine/tests/fixtures/opacity_parity.kvk with the wasm
// player's `renderToCanvas` in headless Chromium and compares the pixel at
// each square's centre with the editor's FrameRenderer pixels in
// test/fixtures/opacity/opacity_parity.txt (both written by
// test/tool/opacity_parity_fixture_test.dart).
//
// The Canvas2D preview used to apply a node's opacity twice: once baked into
// the paint colour's alpha and again as `globalAlpha`, so 0.5 drew as 0.25.
//
//   node runtimes/parity/run_wasm_canvas_opacity.mjs
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { readFileSync, statSync } from "node:fs";
import { extname, join, resolve } from "node:path";

const root = resolve(new URL("../..", import.meta.url).pathname);
const port = Number(process.env.KINETO_WASM_OPACITY_PORT || 9089);
const tolerance = 3;

const expected = readFileSync(resolve(root, "test/fixtures/opacity/opacity_parity.txt"), "utf8")
  .split("\n")
  .filter((line) => line && !line.startsWith("#"))
  .map((line) => {
    const [name, x, y, r, g, b] = line.split(" ");
    return { name, x: +x, y: +y, rgb: [+r, +g, +b] };
  });

const page = `<!doctype html><canvas id="c" width="40" height="40"></canvas>
<script type="module">
import { loadKinetoRuntime } from "/runtimes/web/src/index.js";
const { KinetoWasmPlayer } = await loadKinetoRuntime("/runtimes/web/pkg/kineto_engine_bg.wasm");
const bytes = new Uint8Array(await (await fetch("/engine/kineto_engine/tests/fixtures/opacity_parity.kvk")).arrayBuffer());
const player = new KinetoWasmPlayer(bytes);
player.renderToCanvas("c");
globalThis.pixels = (points) => {
  const data = document.getElementById("c").getContext("2d").getImageData(0, 0, 40, 40).data;
  return points.map(([x, y]) => { const i = (y * 40 + x) * 4; return [data[i], data[i + 1], data[i + 2], data[i + 3]]; });
};
globalThis.error = player.lastError();
</script>`;

const types = { ".js": "text/javascript", ".wasm": "application/wasm", ".kvk": "application/octet-stream" };
const server = createServer((request, response) => {
  const path = decodeURIComponent(new URL(request.url, "http://x").pathname);
  if (path === "/") {
    response.writeHead(200, { "content-type": "text/html" });
    response.end(page);
    return;
  }
  const file = join(root, path);
  if (!file.startsWith(root) || !statSync(file, { throwIfNoEntry: false })?.isFile()) {
    response.writeHead(404);
    response.end();
    return;
  }
  response.writeHead(200, { "content-type": types[extname(file)] || "application/octet-stream" });
  response.end(readFileSync(file));
});
await new Promise((done) => server.listen(port, "127.0.0.1", done));

try {
  const { chromium } = await importPlaywright();
  // KINETO_CHROMIUM: an installed Chromium to use instead of the one this
  // Playwright version would download.
  const browser = await chromium.launch({
    headless: true,
    executablePath: process.env.KINETO_CHROMIUM || undefined,
  });
  const tab = await browser.newPage();
  await tab.goto(`http://127.0.0.1:${port}/`);
  await tab.waitForFunction(() => typeof globalThis.pixels === "function", null, { timeout: 30000 });
  const error = await tab.evaluate(() => globalThis.error);
  const actual = await tab.evaluate((points) => globalThis.pixels(points), expected.map((e) => [e.x, e.y]));
  await browser.close();

  if (error) throw new Error(`renderToCanvas: ${error}`);
  const failures = [];
  expected.forEach((e, i) => {
    const got = actual[i];
    const off = e.rgb.some((c, k) => Math.abs(c - got[k]) > tolerance) || got[3] !== 255;
    console.log(`${off ? "✗" : "✓"} ${e.name}: editor ${e.rgb.join(",")} web ${got.slice(0, 3).join(",")}`);
    if (off) failures.push(e.name);
  });
  if (failures.length) throw new Error(`opacity differs from the editor: ${failures.join(", ")}`);
  console.log("✓ wasm canvas opacity matches the editor");
} finally {
  await new Promise((done) => server.close(done));
}

async function importPlaywright() {
  try {
    return await import("playwright");
  } catch {
    // Installed next to runtimes/web/package.json, not next to this file.
    const require = createRequire(new URL("../web/package.json", import.meta.url));
    return require("playwright");
  }
}
