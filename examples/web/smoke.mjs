// Headless-browser smoke test for the web gallery: serves the repository root,
// opens every document in Chromium and fails unless each one plays, draws and
// answers to its controls with a console free of errors.
//
//   node examples/web/smoke.mjs     (needs the `playwright` package + Chromium)
//
// KINETO_SMOKE_SHOTS=<dir> also writes a screenshot of every document there.
import { spawn } from "node:child_process";
import { createRequire } from "node:module";

const port = Number(process.env.KINETO_WEB_EXAMPLE_PORT ?? 8788);
const shots = process.env.KINETO_SMOKE_SHOTS;
const { chromium } = await importPlaywright();

const server = spawn(process.execPath, [new URL("./serve.mjs", import.meta.url).pathname, String(port)], {
  stdio: ["ignore", "pipe", "inherit"],
});
await new Promise((resolveReady, rejectReady) => {
  server.stdout.on("data", (chunk) => chunk.toString().includes("http://") && resolveReady());
  server.on("exit", (code) => rejectReady(new Error(`server exited ${code}`)));
});

let browser;
try {
  browser = await chromium.launch({ headless: true });
  const page = await browser.newPage({ viewport: { width: 900, height: 900 } });
  const errors = [];
  page.on("console", (message) => message.type() === "error" && errors.push(message.text()));
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto(`http://127.0.0.1:${port}/examples/web/`, { waitUntil: "networkidle", timeout: 30000 });
  const state = () => page.evaluate(() => globalThis.__kinetoExample);
  const settle = () => page.evaluate(() => { globalThis.__settleFrom = globalThis.__kinetoExample.frames; })
    .then(() => page.waitForFunction(() => globalThis.__kinetoExample.frames > globalThis.__settleFrom + 40, null, { timeout: 15000 }));
  const shoot = async (name) => {
    if (shots) await page.screenshot({ path: `${shots}/web-${name}.png`, fullPage: true });
  };
  const expect = (ok, message) => {
    if (!ok) throw new Error(message);
  };
  const waitForLog = (text) =>
    page.waitForFunction((wanted) => globalThis.__kinetoExample.log.includes(wanted), text, { timeout: 5000 });
  /** Clicks a point of the 800x600 document. */
  const tap = async (x, y) => {
    const box = await page.locator("#kineto-canvas").boundingBox();
    await page.mouse.click(box.x + (x * box.width) / 800, box.y + (y * box.height) / 600);
  };

  await page.waitForFunction(() => globalThis.__kinetoExample?.frames > 0, null, { timeout: 15000 });
  const files = await page.locator("#documents button").evaluateAll((all) => all.map((button) => button.dataset.file));
  expect(files.length === 7, `expected 7 documents, found ${files.length}`);
  for (const file of files) {
    await page.click(`#documents button[data-file="${file}"]`);
    await page.waitForFunction((name) => globalThis.__kinetoExample.document === name, file, { timeout: 5000 });
    await settle();
    expect((await state()).status === "playing", `${file}: ${(await state()).status}`);
    const colors = await page.evaluate(() => {
      const canvas = document.getElementById("kineto-canvas");
      const pixels = new Uint32Array(canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height).data.buffer);
      return new Set(pixels).size;
    });
    expect(colors > 3, `${file}: drew ${colors} colours`);
    await shoot(file.replace(".kvk", ""));

    if (file === "button.kvk") {
      await tap(270, 290);
      await waitForLog("heart-liked");
      await waitForLog("sound pop.wav");
      await tap(580, 290);
      await settle();
      const knob = await page.evaluate(() => {
        const canvas = document.getElementById("kineto-canvas");
        return [...canvas.getContext("2d").getImageData(500, 290, 1, 1).data];
      });
      expect(knob[1] > knob[0] + 60, `the switch did not turn on: ${knob}`);
      await shoot("button-tapped");
    }
    if (file === "blend.kvk") {
      await page.locator('#controls input[type="range"]').first().fill("1");
      await page.click("#controls button");
      await waitForLog("state jumping");
      await waitForLog("state moving");
    }
  }
  await page.click("#play");
  expect((await state()).status === "paused", "Pause did not pause");
  if (errors.length) throw new Error(`console errors:\n${errors.join("\n")}`);
  console.log(`✓ web gallery: ${files.length} documents play, draw and respond`);
} finally {
  await browser?.close();
  server.kill();
}

async function importPlaywright() {
  try {
    return await import("playwright");
  } catch {
    return createRequire(import.meta.url)("playwright");
  }
}
