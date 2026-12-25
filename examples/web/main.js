// Gallery host for the Kineto web runtime: pick a document, play it, drive its
// inputs and watch what its listeners fire. Served from the repository root
// (see README.md), so these paths resolve to the committed runtime and assets.
import { attachPointerEvents, loadKinetoRuntime } from "../../runtimes/web/src/index.js";

const ASSETS = new URL("../../packages/kineto_runtime/example/assets/", import.meta.url);
const element = (id) => document.getElementById(id);
const canvas = element("kineto-canvas");

/** What is on screen: its player and how to let go of it. */
let open = null;
let frames = 0;

// Exposed for automated smoke checks (examples/web/smoke.mjs).
function publish(state) {
  globalThis.__kinetoExample = { ...globalThis.__kinetoExample, ...state };
}

function report(text) {
  element("status").textContent = text;
  publish({ status: text });
}

function log(text) {
  element("log").textContent = `${text}\n${element("log").textContent}`.slice(0, 4000);
  publish({ log: element("log").textContent });
}

async function fetchAsset(path) {
  const response = await fetch(new URL(path, ASSETS));
  if (!response.ok) throw new Error(`${path}: HTTP ${response.status}`);
  return response;
}

/** Plays the sounds the document fired. A `.kvk` names a file; the page ships it. */
function playFiredSounds(player, catalogue) {
  for (const id of player.takeFiredAudioEvents()) {
    const file = catalogue.get(id);
    log(`sound ${file ?? id}`);
    if (!file) continue;
    new Audio(new URL(`sounds/${file}`, ASSETS)).play().catch((error) => log(`sound blocked: ${error.name}`));
  }
}

function control(machine, input, player) {
  const set = (write) => {
    try {
      write();
    } catch (error) {
      report(`error: ${error.message ?? error}`);
    }
  };
  if (input.kind === "trigger") {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = `Fire ${input.name}`;
    button.onclick = () => set(() => player.setTrigger(machine.id, input.name));
    return button;
  }
  const label = document.createElement("label");
  const field = document.createElement("input");
  const value = document.createElement("output");
  if (input.kind === "bool") {
    field.type = "checkbox";
    field.checked = input.defaultBool;
    field.onchange = () => set(() => player.setBool(machine.id, input.name, field.checked));
  } else {
    // The gallery's numbers all run from -1 or 0 to 1.
    Object.assign(field, { type: "range", min: -1, max: 1, step: 0.01, value: input.defaultNumber });
    value.textContent = Number(input.defaultNumber).toFixed(2);
    field.oninput = () => {
      value.textContent = field.valueAsNumber.toFixed(2);
      set(() => player.setNumber(machine.id, input.name, field.valueAsNumber));
    };
  }
  label.append(input.name, field, value);
  return label;
}

async function show(KinetoWasmPlayer, entry) {
  const bytes = new Uint8Array(await (await fetchAsset(`gallery/${entry.file}`)).arrayBuffer());
  open?.detach();
  open?.player.free();
  const player = new KinetoWasmPlayer(bytes);
  const catalogue = new Map(player.audioEvents().map((event) => [event.id, event.sourceName]));
  const machines = player.stateMachines();
  open = {
    player,
    catalogue,
    machines,
    states: "",
    detach: attachPointerEvents(player, canvas, {
      onFired: (kind, fired) => log(`${kind}: ${fired} listener${fired === 1 ? "" : "s"}`),
    }),
  };
  player.play();
  frames = 0;
  element("play").textContent = "Pause";
  element("covers").textContent = entry.covers;
  element("try").textContent = entry.try;
  element("log").textContent = "";
  element("controls").replaceChildren(
    ...machines.flatMap((machine) =>
      player.machineInputs(machine.id).map((input) => control(machine, input, player)),
    ),
  );
  for (const button of element("documents").children) {
    button.setAttribute("aria-pressed", String(button.dataset.file === entry.file));
  }
  publish({ document: entry.file, frames, log: "" });
  report("playing");
}

function startLoop() {
  let last = performance.now();
  function frame(now) {
    const delta = Math.min((now - last) / 1000, 0.1);
    last = now;
    if (open) {
      try {
        open.player.advance(delta);
        playFiredSounds(open.player, open.catalogue);
        const states = open.machines.map((machine) => open.player.activeState(machine.id)).join(", ");
        if (states !== open.states) log(`state ${states}`);
        open.states = states;
        open.player.renderToCanvasElement(canvas);
        publish({ frames: ++frames });
      } catch (error) {
        report(`error: ${error.message ?? error}`);
        return;
      }
    }
    requestAnimationFrame(frame);
  }
  requestAnimationFrame(frame);
}

async function main() {
  const { KinetoWasmPlayer } = await loadKinetoRuntime();
  const gallery = await (await fetchAsset("gallery/gallery.json")).json();
  const select = (entry) =>
    show(KinetoWasmPlayer, entry).catch((error) => report(`error: ${error.message ?? error}`));
  element("documents").append(
    ...gallery.map((entry) => {
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = entry.title;
      button.dataset.file = entry.file;
      button.onclick = () => select(entry);
      return button;
    }),
  );
  element("play").onclick = () => {
    if (!open) return;
    const playing = open.player.isPlaying();
    playing ? open.player.pause() : open.player.play();
    element("play").textContent = playing ? "Play" : "Pause";
    report(playing ? "paused" : "playing");
  };
  startLoop();
  await select(gallery[0]);
}

main().catch((error) => {
  report(`error: ${error.message ?? error}`);
  console.error(error);
});
