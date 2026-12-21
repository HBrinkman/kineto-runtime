// Run with Node, Playwright Chromium and a populated offline Flutter cache.
// The generated host is outside the SDK. Only the control calls pointerEvent.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { extname, join } from "node:path";
import { fileURLToPath } from "node:url";

const { chromium } = createRequire(import.meta.url)("playwright");
const sdk = fileURLToPath(new URL("../../packages/kineto_runtime/", import.meta.url));
const fixture = readFileSync(join(sdk, "example/assets/parity/sounds_demo.kvk"));
assert.equal(createHash("sha256").update(fixture).digest("hex"),
  "83a55f1daf2fcc7a9926bd74dc3db18d3946e25692117a5a673c47dd4c9092e8");
const selector = 'canvas[id^="kineto-runtime-canvas-"]';
const app = mkdtempSync(join(tmpdir(), "kineto-pointer-"));
const host = `
import 'dart:convert';
import 'dart:js_interop';
import 'dart:js_interop_unsafe';
import 'dart:typed_data';
import 'package:flutter/widgets.dart';
import 'package:kineto_runtime/kineto_runtime.dart';

void expose(String key, Object value) =>
    globalContext.setProperty(key.toJS, jsonEncode(value).toJS);

Object point(KinetoPlayer player) {
  try {
    final p = player.documentPoint(const Offset(374, 180), const Size(640, 360));
    return [p.dx, p.dy];
  } on KinetoRuntimeException catch (error) {
    return error.status.name;
  }
}

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  const asset = 'sounds_demo.kvk';
  final control = await KinetoPlayer.loadAsset(asset);
  final direct = [
    for (final p in [const Offset(400, 300), const Offset(100, 100)])
      for (final kind in [KinetoPointerEvent.down, KinetoPointerEvent.up])
        control.pointerEvent(kind, p.dx, p.dy),
  ];
  final mapped = point(control);
  control.dispose();
  expose('control', [direct, mapped, point(control), point(KinetoPlayer.loadBytes(Uint8List(0)))]);
  final first = await KinetoPlayer.loadAsset(asset);
  final second = await KinetoPlayer.loadAsset(asset);
  final events = <List<Object>>[];
  expose('events', events);
  final mode = ValueNotifier<int>(0);
  globalContext.setProperty('setMode'.toJS, ((int n) {
    mode.value = n;
    WidgetsBinding.instance.addPostFrameCallback((_) => expose('renderedMode', n));
  }).toJS);
  runApp(WidgetsApp(
    color: const Color(0xffffffff),
    builder: (_, __) => ValueListenableBuilder<int>(
      valueListenable: mode,
      builder: (_, n, __) => n == 3 ? const SizedBox.shrink() : KinetoPlayerView(
        player: n < 2 ? first : second,
        onPointerEvent: (kind, fired) {
          events.add([n, kind.name, fired]);
          expose('events', events);
        },
      ),
    ),
  ));
}
`;

function build() {
  mkdirSync(join(app, "lib"));
  mkdirSync(join(app, "web"));
  writeFileSync(join(app, "lib/main.dart"), host);
  writeFileSync(join(app, "sounds_demo.kvk"), fixture);
  writeFileSync(join(app, "web/index.html"),
    '<!doctype html><base href="/"><body><script src="flutter_bootstrap.js" async></script>');
  writeFileSync(join(app, "pubspec.yaml"), `name: pointer_test
publish_to: none
environment:
  sdk: '>=3.3.0 <4.0.0'
dependencies:
  flutter:
    sdk: flutter
  kineto_runtime:
    path: ${JSON.stringify(sdk)}
flutter:
  assets: [sounds_demo.kvk]
`);
  for (const args of [["pub", "get", "--offline"], ["build", "web", "--release", "--no-pub", "--no-wasm-dry-run"]]) {
    execFileSync("flutter", ["--no-version-check", ...args], { cwd: app, stdio: "inherit" });
  }
  const web = join(app, "build/web");
  const files = new Map();
  for (const entry of readdirSync(web, { recursive: true, withFileTypes: true })) {
    if (!entry.isFile()) continue;
    const path = join(entry.parentPath, entry.name);
    files.set(path.slice(web.length).replaceAll("\\", "/"), readFileSync(path));
  }
  return files;
}

async function checkInput(page) {
  const canvas = page.locator(selector);
  await canvas.waitFor({ state: "visible" });
  await page.waitForFunction(() => window.__kinetoRuntimeAutoplayTicks > 1);
  const control = await page.evaluate(() => JSON.parse(window.control));
  assert.deepEqual(control[0], [1, 0, 0, 0]);
  const box = await canvas.boundingBox();
  assert(box.x > 0 && box.y > 0 && box.width < 640);
  const initial = await canvas.evaluate(c => {
    const pixel = c.getContext("2d").getImageData(320, 180, 1, 1).data;
    return { pixel: [...pixel], ticks: window.__kinetoRuntimeAutoplayTicks, dpr: devicePixelRatio };
  });
  assert.deepEqual(initial.pixel, [108, 99, 255, 255]);
  const events = () => page.evaluate(() => JSON.parse(window.events));
  const moveTo = (x, y) => page.mouse.move(box.x + x * box.width / 640, box.y + y * box.height / 360);
  const expected = [];
  const check = async () => assert.deepEqual(await events(), expected);
  async function click(x, y, fired, mode = 0) {
    await moveTo(x, y);
    await page.mouse.down();
    expected.push([mode, "down", fired]);
    const down = await events();
    await page.mouse.up();
    assert.deepEqual(down, expected);
    expected.push([mode, "up", 0]);
    await check();
  }

  // Record both original clicks even on a build that delivers no callbacks.
  const prefixes = [];
  for (const [x, y] of [[320, 180], [140, 60]]) {
    await moveTo(x, y);
    await page.mouse.down();
    prefixes.push(await events());
    await page.mouse.up();
    prefixes.push(await events());
  }
  await page.waitForTimeout(100);
  console.log({ box, initial, control, prefixes: JSON.stringify(prefixes), settled: await events() });
  expected.push([0, "down", 1], [0, "up", 0], [0, "down", 0], [0, "up", 0]);
  await check();
  prefixes.forEach((value, i) => assert.deepEqual(value, expected.slice(0, i + 1)));
  assert.equal(control[2], "nullPointer");
  assert.equal(control[3], "unsupported");
  assert(Array.isArray(control[1]) && Math.abs(control[1][0] - 490) < 0.001 && Math.abs(control[1][1] - 300) < 0.001);

  // The fixture occupies backing pixels [260,380) x [144,216).
  await click(374, 180, 1);
  await click(386, 180, 0);
  const change = async n => {
    await page.evaluate(n => window.setMode(n), n);
    await page.waitForFunction(n => window.renderedMode === String(n), n);
  };
  await change(1);
  await click(320, 180, 1, 1);

  // Trusted press, synthetic competing pointer and cancellation, real release.
  await canvas.evaluate(c => c.addEventListener("pointerdown", e => {
    window.pressed = { id: e.pointerId, x: e.clientX, y: e.clientY, trusted: e.isTrusted };
  }, { once: true }));
  await page.mouse.down();
  expected.push([1, "down", 1]);
  await check();
  const trusted = await canvas.evaluate(c => {
    const { id, x, y, trusted } = window.pressed;
    const send = (type, pointerId) => c.dispatchEvent(new PointerEvent(type,
      { pointerId, clientX: x, clientY: y, bubbles: true }));
    send("pointerdown", id + 1);
    send("pointerup", id + 1);
    return trusted;
  });
  assert(trusted);
  await check();
  await canvas.evaluate(c => {
    const { id, x, y } = window.pressed;
    c.dispatchEvent(new PointerEvent("pointercancel",
      { pointerId: id, clientX: x, clientY: y, bubbles: true }));
  });
  expected.push([1, "up", 0]);
  await check();
  await page.mouse.up();
  await check();
  await click(320, 180, 1, 1);

  // A release outside the canvas must still terminate the press.
  await page.mouse.down();
  expected.push([1, "down", 1]);
  await check();
  await page.mouse.move(2, 2);
  await page.mouse.up();
  expected.push([1, "up", 0]);
  await check();

  for (const mode of [2, 3]) {
    const old = await canvas.elementHandle();
    const ticks = await page.evaluate(() => window.__kinetoRuntimeAutoplayTicks);
    await change(mode);
    await old.waitForElementState("hidden");
    await old.evaluate(c => {
      for (const type of ["pointerdown", "pointerup"]) {
        c.dispatchEvent(new PointerEvent(type, { pointerId: 42, bubbles: true }));
      }
    });
    await old.dispose();
    await check();
    if (mode === 2) {
      await page.waitForFunction(t => window.__kinetoRuntimeAutoplayTicks > t + 2, ticks);
      await click(320, 180, 1, 2);
    }
  }
  assert.equal(await canvas.count(), 0);
  await page.waitForTimeout(100);
  await check();
  console.log("Pointer lifecycle passed", JSON.stringify(expected));
}

async function run(browser, origin, files, width, height, deviceScaleFactor) {
  const context = await browser.newContext({ viewport: { width, height }, deviceScaleFactor, serviceWorkers: "block" });
  try {
    const errors = [];
    const fonts = new Set();
    const bootstrap = files.get("/flutter_bootstrap.js").toString();
    const revision = JSON.parse(bootstrap.match(/_flutter.buildConfig = (.*);/)[1]).engineRevision;
    const cdn = "https://www.gstatic.com/flutter-canvaskit/" + revision + "/";
    await context.route("**/*", route => {
      const url = route.request().url();
      if (new URL(url).origin === origin) return route.continue();
      if (url.startsWith(cdn)) {
        const path = "/canvaskit/" + url.slice(cdn.length);
        if (files.has(path)) return route.fulfill({ body: files.get(path), contentType: mime(path),
          headers: { "access-control-allow-origin": "*" } });
      }
      if (url.startsWith("https://fonts.gstatic.com/")) fonts.add(url);
      else errors.push("Unexpected external request " + url);
      return route.abort("blockedbyclient");
    });
    const page = await context.newPage();
    page.on("pageerror", e => { console.error(e); errors.push(String(e)); });
    page.on("console", m => {
      const url = m.location().url;
      console.log(m.type(), url, m.text());
      if (m.type() === "error" && !fonts.has(url)) errors.push(m.text());
    });
    page.on("requestfailed", r => {
      if (!fonts.has(r.url())) errors.push(r.url() + " " + r.failure()?.errorText);
    });
    await page.goto(origin);
    await checkInput(page);
    assert.deepEqual(errors, []);
  } finally {
    await context.close();
  }
}

function mime(path) {
  return ({ ".js": "text/javascript", ".html": "text/html", ".wasm": "application/wasm",
    ".json": "application/json" })[extname(path)] ?? "application/octet-stream";
}

let browser, server;
try {
  const files = build();
  server = createServer((req, res) => {
    const path = new URL(req.url, "http://127.0.0.1").pathname;
    const file = path === "/" ? "/index.html" : path;
    res.writeHead(files.has(file) ? 200 : 404, { "content-type": mime(file), "cache-control": "no-store" });
    res.end(files.get(file));
  });
  await new Promise((ok, fail) => server.once("error", fail).listen(0, "127.0.0.1", ok));
  const origin = "http://127.0.0.1:" + server.address().port;
  browser = await chromium.launch({ headless: true, chromiumSandbox: true, args: [
    "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1", "--no-proxy-server",
    "--disable-background-networking", "--disable-component-update", "--disable-sync",
  ] });
  for (const layout of [[960, 720, 1], [384, 640, 2]]) {
    try {
      await run(browser, origin, files, ...layout);
    } catch (error) {
      console.error("Failed layout", layout, error);
      process.exitCode = 1;
    }
  }
} finally {
  await browser?.close();
  if (server?.listening) await new Promise(ok => server.close(ok));
  console.log("Browser and server closed");
  rmSync(app, { recursive: true, force: true });
}
