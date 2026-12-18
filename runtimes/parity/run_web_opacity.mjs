import { execFileSync } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";

const width = 64;
const height = 32;
const samples = [
  { label: "white background", x: 32, y: 16, expected: [255, 255, 255, 255], tolerance: 0 },
  { label: "opaque black control", x: 16, y: 16, expected: [0, 0, 0, 255], tolerance: 0 },
  // Source-over at 50% puts the green and blue channels halfway to white.
  { label: "half-opacity red", x: 48, y: 16, expected: [255, 128, 128, 255], tolerance: 3 },
];

const require = createRequire(new URL("../web/package.json", import.meta.url));
let chromium;
try {
  ({ chromium } = require("playwright"));
} catch (error) {
  throw new Error("Playwright is required for the Web opacity test", { cause: error });
}
console.log(`Playwright ${require("playwright/package.json").version}`);

const fixture = generateFixture();
const routes = new Map([
  ["/", ["text/html; charset=utf-8", `<!doctype html><link rel="icon" href="data:,"><canvas id="scene" width="${width}" height="${height}"></canvas>`]],
  ["/web/src/index.js", ["text/javascript", readRuntimeFile("src/index.js")]],
  ["/web/pkg/kineto_engine.js", ["text/javascript", readRuntimeFile("pkg/kineto_engine.js")]],
  ["/web/pkg/kineto_engine_bg.wasm", ["application/wasm", readRuntimeFile("pkg/kineto_engine_bg.wasm")]],
]);
const server = createServer((request, response) => {
  const route = request.method === "GET" && routes.get(request.url);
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

  browser = await chromium.launch({
    headless: true,
    executablePath: process.env.KINETO_CHROMIUM_EXECUTABLE,
    timeout: 15000,
  });
  console.log(`Chromium ${browser.version()}`);
  const page = await browser.newPage({ viewport: { width: 320, height: 240 }, deviceScaleFactor: 1 });
  const response = await page.goto(`http://127.0.0.1:${server.address().port}/`, {
    waitUntil: "load",
    timeout: 15000,
  });
  if (!response?.ok()) throw new Error("Web opacity test page did not load");

  const pixels = await renderPixels(page, fixture);
  if (pixels.length !== samples.length || pixels.some((pixel) => pixel.length !== 4)) {
    throw new Error("Incomplete canvas readback for pixel assertions");
  }
  let failures = 0;
  for (const [index, { label, x, y, expected, tolerance }] of samples.entries()) {
    const actual = pixels[index];
    const matches = actual[3] === expected[3] &&
      expected.slice(0, 3).every((value, channel) => Math.abs(actual[channel] - value) <= tolerance);
    console.log(`${matches ? "PASS" : "FAIL"} ${label} (${x}, ${y}): ` +
      `actual [${actual}], expected [${expected}] (RGB ±${tolerance}, alpha exact)`);
    if (!matches) failures += 1;
  }
  if (failures) throw new Error(`${failures} of ${samples.length} pixel assertions failed`);
} finally {
  try {
    await browser?.close();
  } finally {
    if (server.listening) await new Promise((resolve) => server.close(resolve));
  }
}

function readRuntimeFile(path) {
  try {
    return readFileSync(new URL(`../web/${path}`, import.meta.url));
  } catch (error) {
    throw new Error(`Missing Web runtime loader asset: ${path}`, { cause: error });
  }
}

function generateFixture() {
  const version = execFileSync("flatc", ["--version"], { encoding: "utf8", timeout: 10000 }).trim();
  if (version !== "flatc version 25.12.19") {
    throw new Error(`Expected flatc 25.12.19; got ${version}`);
  }
  console.log(version);

  const schema = readFileSync(new URL("../../schema/kineto_runtime.fbs", import.meta.url), "utf8");
  const identifier = 'file_identifier "KRTM";';
  if (!schema.includes(identifier)) throw new Error("Unexpected public schema file identifier");

  const doc = {
    name: "Web opacity regression",
    canvas_width: width,
    canvas_height: height,
    background: { r: 255, g: 255, b: 255, a: 255 },
    nodes: [rectangle("control", 8, 0, 1), rectangle("half-red", 40, 255, 0.5)],
  };
  const scratch = mkdtempSync(join(tmpdir(), "kineto-web-opacity-"));
  try {
    const schemaPath = join(scratch, "kineto_runtime.fbs");
    const jsonPath = join(scratch, "opacity.json");
    // Public sample exports use KVKD. Keep the public schema's wire layout.
    writeFileSync(schemaPath, schema.replace(identifier, 'file_identifier "KVKD";'));
    writeFileSync(jsonPath, JSON.stringify(doc));
    execFileSync("flatc", ["--binary", "--strict-json", "-o", scratch, schemaPath, jsonPath], { timeout: 10000 });
    const bytes = readFileSync(join(scratch, "opacity.kvk"));
    if (bytes.toString("ascii", 4, 8) !== "KVKD") throw new Error("flatc did not generate a KVKD document");
    return Array.from(bytes);
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

function rectangle(id, x, red, opacity) {
  return {
    id,
    name: id,
    component_type: "Shape",
    component: {
      geometry_type: "Rectangle",
      geometry: { width: 16, height: 16 },
      fill: { color: { r: red, g: 0, b: 0, a: 255 } },
    },
    transform: { x, y: 8 },
    opacity,
  };
}

async function renderPixels(page, fixture) {
  let timeout;
  try {
    return await Promise.race([
      page.evaluate(async ({ bytes, points }) => {
        let stage = "Web runtime loader failed";
        let player;
        try {
          const { loadKinetoRuntime } = await import("/web/src/index.js");
          const { KinetoWasmPlayer } = await loadKinetoRuntime();
          stage = "Synthetic KVKD document failed to load";
          player = new KinetoWasmPlayer(Uint8Array.from(bytes));
          stage = "Canvas render failed";
          player.renderToCanvas("scene");
          const error = player.lastError();
          if (error) throw new Error(error);

          stage = "Canvas readback failed";
          const canvas = document.getElementById("scene");
          const context = canvas.getContext("2d");
          const { data } = context.getImageData(0, 0, canvas.width, canvas.height);
          if (!data.some((value, index) => value !== data[index % 4])) {
            throw new Error("canvas is blank or a single colour");
          }
          return points.map(({ x, y }) => {
            const offset = (y * canvas.width + x) * 4;
            return Array.from(data.slice(offset, offset + 4));
          });
        } catch (error) {
          throw new Error(`${stage}: ${error.message ?? error}`);
        } finally {
          player?.free();
        }
      }, { bytes: fixture, points: samples.map(({ x, y }) => ({ x, y })) }),
      new Promise((_, reject) => {
        timeout = setTimeout(() => reject(new Error("Timed out waiting for Web opacity pixel readback")), 15000);
      }),
    ]);
  } finally {
    clearTimeout(timeout);
  }
}
