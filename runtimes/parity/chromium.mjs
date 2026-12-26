import { existsSync, readdirSync } from "node:fs";
import { createRequire } from "node:module";
import { homedir } from "node:os";
import { resolve } from "node:path";

// Playwright's own Chromium if installed; otherwise KINETO_CHROMIUM, or the
// newest headless shell already in the Playwright cache (a newer build than
// this Playwright pins still speaks its protocol), so the check needs no
// download on a machine that has any.
export async function launchChromium(options = {}) {
  const { chromium } = await importPlaywright();
  try {
    return await chromium.launch({ headless: true, ...options });
  } catch (error) {
    const fallback = process.env.KINETO_CHROMIUM ?? cachedHeadlessShell();
    if (!fallback) throw error;
    console.warn(`using ${fallback}`);
    return chromium.launch({ headless: true, ...options, executablePath: fallback });
  }
}

function cachedHeadlessShell() {
  const cache =
    process.env.PLAYWRIGHT_BROWSERS_PATH ??
    (process.platform === "darwin"
      ? resolve(homedir(), "Library/Caches/ms-playwright")
      : resolve(homedir(), ".cache/ms-playwright"));
  if (!existsSync(cache)) return null;
  const candidates = readdirSync(cache)
    .filter((name) => name.startsWith("chromium_headless_shell-"))
    .sort((a, b) => Number(b.split("-")[1]) - Number(a.split("-")[1]));
  for (const name of candidates) {
    for (const platform of ["chrome-headless-shell-mac-arm64", "chrome-headless-shell-mac-x64", "chrome-headless-shell-linux64"]) {
      const binary = resolve(cache, name, platform, "chrome-headless-shell");
      if (existsSync(binary)) return binary;
    }
  }
  return null;
}

async function importPlaywright() {
  try {
    return await import("playwright");
  } catch {
    const require = createRequire(new URL("../web/package.json", import.meta.url));
    return require("playwright");
  }
}
