import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const goal = [124, 152];
const restBase = [100, 120];
const shinLength = 40;
const tolerance = 0.001;
const schema = fileURLToPath(new URL("../../schema/kineto_runtime.fbs", import.meta.url));
const spaceModes = [["omitted", undefined], ["false", false], ["true", true]];
const rotations = [1, 2].flatMap((version) => spaceModes.map(([label, worldSpace]) => ({
  id: `v${version}-${label}`,
  version,
  worldSpace,
  mode: "loop",
})));
const cases = [
  ...rotations,
  { id: "pointer-carried", mode: "pointer" },
  { id: "pointer-planted", worldSpace: true, mode: "pointer" },
  { id: "shared-scale", mode: "scale", scale: 1.25, expected: [155, 190] },
  { id: "nested-scale", mode: "scale", scale: 1.25, nested: true, expected: [155, 198.75] },
  { id: "nested-zero", mode: "scale", scale: 0, nested: true, expected: [0, 0] },
];

const { KinetoWasmPlayer } = await loadShippedRuntime();
const flatc = (...args) => execFileSync("flatc", args, { encoding: "utf8", timeout: 10000 });
assert.equal(flatc("--version").trim(), "flatc version 25.12.19", "IK fixtures require pinned flatc");
console.log("flatc version 25.12.19");

let checks = 0;
let failures = 0;
const scratch = mkdtempSync(join(tmpdir(), "kineto-web-ik-"));
try {
  for (const entry of cases) {
    const bytes = generateFixture(entry);
    let player;
    try {
      player = new KinetoWasmPlayer(bytes);
    } catch (cause) {
      throw new Error(`${entry.id}: synthetic document failed to load`, { cause });
    }
    try {
      switch (entry.mode) {
        case "loop": checkLoop(player, entry); break;
        case "pointer": checkPointer(player, entry); break;
        case "scale": checkScale(player, entry); break;
        default: throw new Error(`${entry.id}: unknown IK conformance mode`);
      }
    } finally {
      player.free();
    }
  }
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
if (failures) throw new Error(`Web IK carrier: ${failures} of ${checks} coordinate checks failed`);
console.log(`Web IK carrier passed ${checks} coordinate checks across ${cases.length} synthetic documents`);

async function loadShippedRuntime() {
  let loadKinetoRuntime;
  try {
    ({ loadKinetoRuntime } = await import("../web/src/index.js"));
    assert.equal(typeof loadKinetoRuntime, "function", "loadKinetoRuntime export missing");
  } catch (cause) {
    throw new Error("Web IK carrier loader unavailable", { cause });
  }
  const wasmPath = new URL("../web/pkg/kineto_engine_bg.wasm", import.meta.url);
  let wasm;
  try {
    wasm = readFileSync(wasmPath);
  } catch (cause) {
    throw new Error("Web IK carrier WASM asset unreadable", { cause });
  }
  try {
    const runtime = await loadKinetoRuntime({ module_or_path: wasm });
    assert.equal(typeof runtime.KinetoWasmPlayer, "function", "KinetoWasmPlayer export missing");
    console.log(`Web IK carrier WASM SHA-256 ${sha256(wasm)}`);
    return runtime;
  } catch (cause) {
    throw new Error("Web IK carrier WASM initialization failed", { cause });
  }
}

function sha256(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

function generateFixture(entry) {
  const json = join(scratch, `${entry.id}.json`);
  writeFileSync(json, JSON.stringify(buildDocument(entry)));
  const defaults = entry.worldSpace === false ? ["--force-defaults"] : [];
  flatc("--binary", "--strict-json", ...defaults, "-o", scratch, schema, json);
  const bytes = readFileSync(join(scratch, `${entry.id}.kvk`));
  assert.equal(bytes.toString("ascii", 4, 8), "KRTM", entry.id);
  const document = bytes.readUInt32LE(0);
  const version = tableField(bytes, document, 0);
  assert.equal(version === undefined ? 1 : bytes.readUInt16LE(version), entry.version ?? 1, entry.id);
  // Document.ik_targets is field 9. IkTarget.world_space is field 11.
  const targets = tableField(bytes, document, 9);
  assert.notEqual(targets, undefined, `${entry.id}: missing IK target vector`);
  const vector = targets + bytes.readUInt32LE(targets);
  assert.equal(bytes.readUInt32LE(vector), 1, `${entry.id}: IK target count`);
  const element = vector + 4;
  const target = element + bytes.readUInt32LE(element);
  const world = tableField(bytes, target, 11);
  if (entry.worldSpace === undefined) {
    assert.equal(world, undefined, `${entry.id}: world_space slot must be absent`);
  } else {
    assert.notEqual(world, undefined, `${entry.id}: world_space slot must be stored`);
    assert.equal(bytes.readUInt8(world), Number(entry.worldSpace), `${entry.id}: stored world_space`);
  }
  console.log(`Fixture ${entry.id} v${entry.version ?? 1} world_space ` +
    `${world === undefined ? "absent" : `stored ${bytes.readUInt8(world)}`} SHA-256 ${sha256(bytes)}`);
  return bytes;
}

function tableField(bytes, table, index) {
  const vtable = table - bytes.readInt32LE(table);
  const entry = 4 + 2 * index;
  const offset = entry < bytes.readUInt16LE(vtable) ? bytes.readUInt16LE(vtable + entry) : 0;
  return offset ? table + offset : undefined;
}

function buildDocument({ version = 1, worldSpace, mode, scale, nested }) {
  const bones = [
    { id: "hips", local_x: 100, local_y: 100, length: 20 },
    { id: "thigh", parent_id: "hips", local_y: 20, length: 40 },
    { id: "shin", parent_id: "thigh", local_y: 40, length: shinLength },
  ];
  const target = { id: "goal", chain_root_id: "thigh", position_x: goal[0], position_y: goal[1] };
  if (worldSpace !== undefined) target.world_space = worldSpace;
  if (mode === "pointer") target.follows_pointer = true;

  // Point-sized markers expose copied transforms without a rectangle-center offset.
  const markers = [["target-marker", "goal"], ["shin-marker", "shin"], ["thigh-marker", "thigh"]];
  const nodes = markers.map(([id]) => ({
    id, name: id, component_type: "Shape",
    component: { geometry_type: "Rectangle", geometry: { width: 0, height: 0 } },
  }));
  const constraints = markers.map(([id, source]) => ({
    id: `${id}-pose`, kind: "Copy", constrained_id: id, source_id: source,
    copy_position: true, copy_rotation: source === "shin",
  }));

  const tracks = [];
  if (mode === "scale") {
    bones[0].group_id = "rig-space";
    target.parent_id = nested ? "input-space" : "rig-space";
    nodes.push(group("rig-space", nested ? ["input-space"] : []));
    tracks.push(track("rig-space", "ScaleX", 1, scale), track("rig-space", "ScaleY", 1, scale));
    if (nested) {
      nodes.push(group("input-space", []));
      tracks.push(track("input-space", "PositionY", 0, 7));
    }
  } else {
    tracks.push(track("hips", "BoneRotation", 0, Math.PI / 2));
    if (version === 2) tracks.push(track("thigh", "BonePositionX", 0, 4));
  }

  return {
    name: "Synthetic Web IK conformance", version, canvas_width: 320, canvas_height: 240,
    nodes, bones, constraints, ik_targets: [target],
    ik_chains: [{
      id: "leg", root_bone_id: "thigh", effector_bone_id: "shin", target_id: "goal",
      solver_kind: "TwoBone", bend_direction: 1,
    }],
    animations: [{ id: "pose", name: "Pose", duration: 2, loop_mode: "Loop", tracks }],
  };
}

function group(id, childIds) {
  return { id, name: id, component_type: "Group", component: { child_ids: childIds } };
}

function track(id, property, start, end) {
  const trackId = `${id}-${property}`;
  return {
    id: trackId, target_node_id: id, property,
    keyframes: [start, end].map((value, time) => ({
      id: `${trackId}-${time}`, time, scalar_value: value, interpolation: "Linear",
    })),
  };
}

function checkLoop(player, { id, version, worldSpace }) {
  // A quarter-turn about (100,100) maps goal offset (24,52) to (-52,24).
  // v2 then adds the thigh's keyed four-unit local X as four units of world Y.
  const turnedGoal = worldSpace ? goal : [48, version === 2 ? 128 : 124];
  const turnedBase = [80, version === 2 ? 104 : 100];
  // Web exposes advance, so loop through the same clip times on a single player.
  checkPose(player, `${id} t=0`, goal, restBase);
  player.advance(1);
  checkPose(player, `${id} t=1`, turnedGoal, turnedBase);
  player.advance(1);
  checkPose(player, `${id} wrapped t=0`, goal, restBase);
  player.advance(1);
  checkPose(player, `${id} repeated t=1`, turnedGoal, turnedBase);
}

function checkPointer(player, { id, worldSpace }) {
  const turnedGoal = worldSpace ? goal : [48, 124];
  player.advance(1);
  checkPose(player, `${id} before pointer`, turnedGoal, [80, 100]);
  // The 320x240 artboard fits an 800x480 surface at scale 2, with an 80px left margin.
  const point = Array.from(player.documentPoint(300, 280, 800, 480));
  checkPoint(`${id} document point`, point, [110, 140]);
  assert(point.length === 2 && point.every(Number.isFinite), `${id}: invalid document point`);
  player.pointerEvent("down", ...point);
  // Snap applies on a positive tick. The last rotation key holds until the loop wraps.
  player.advance(0.25);
  checkPose(player, `${id} down`, [110, 140], [80, 100]);
  player.pointerEvent("up", ...point);
  player.advance(0);
  checkPose(player, `${id} up`, turnedGoal, [80, 100]);
}

function checkScale(player, { id, expected }) {
  // The origin-centered scale acts after the nested control's seven-unit Y translation.
  checkPose(player, `${id} t=0`, goal);
  player.advance(1);
  checkPose(player, `${id} t=1`, expected);
}

function checkPose(player, label, expected, base) {
  const target = markerPosition(player, "target-marker");
  const [x, y] = markerPosition(player, "shin-marker");
  const rotation = player.overrideScalar("shin-marker", "rotation");
  // The shin's length is authored along local +Y. Compute the tip from the solved pose.
  const tip = [x, y, rotation].every(Number.isFinite)
    ? [x - shinLength * Math.sin(rotation), y + shinLength * Math.cos(rotation)]
    : [NaN, NaN];
  checkPoint(`${label} target`, target, expected);
  checkPoint(`${label} solved tip`, tip, expected);
  if (base) checkPoint(`${label} thigh base`, markerPosition(player, "thigh-marker"), base);
}

function markerPosition(player, id) {
  return [player.overrideScalar(id, "positionX"), player.overrideScalar(id, "positionY")];
}

function checkPoint(label, actual, expected) {
  const matches = actual.length === 2 && actual.every(Number.isFinite) &&
    Math.hypot(actual[0] - expected[0], actual[1] - expected[1]) <= tolerance;
  checks += 1;
  if (!matches) failures += 1;
  const coords = actual.map((value) => Number.isFinite(value) ? value.toFixed(6) : String(value));
  console.log(`${matches ? "PASS" : "FAIL"} ${label} expected (${expected.join(", ")}) actual (${coords.join(", ")})`);
}
