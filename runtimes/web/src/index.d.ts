export interface KinetoRuntimeDiagnostics {
  platform: "web";
  renderer: string;
}

export { initSync, KinetoWasmPlayer } from "../pkg/kineto_engine";
export { default as initKinetoRuntime } from "../pkg/kineto_engine";

export function loadKinetoRuntime(input?: unknown): Promise<{
  module: unknown;
  KinetoWasmPlayer: typeof import("../pkg/kineto_engine").KinetoWasmPlayer;
}>;

export function diagnostics(): KinetoRuntimeDiagnostics;

/** What `attachPointerEvents` delivered when a listener fired. */
export type KinetoPointerKind = "down" | "up" | "move" | "exit";

export interface AttachPointerOptions {
  /** Called when a delivery fired at least one listener. */
  onFired?: (kind: KinetoPointerKind, fired: number) => void;
  /** Called with errors from the player; default `console.error`. */
  onError?: (error: unknown) => void;
}

/**
 * Wires a canvas's pointer events to the player: down/up → `pointerEvent`,
 * move/hover → `pointerMoved`, leave and a touch lift → `pointerEvent("exit")`,
 * cancel → up, then exit, so nothing stays pressed. Returns a function that detaches the listeners.
 */
export function attachPointerEvents(
  player: import("../pkg/kineto_engine").KinetoWasmPlayer,
  canvas: HTMLCanvasElement,
  options?: AttachPointerOptions,
): () => void;

// The shapes of the plain objects the player's list methods return
// (wasm-bindgen types them as `Array<any>`).

/** `KinetoWasmPlayer.stateMachines()` entries. */
export interface KinetoStateMachineInfo {
  id: string;
  name: string;
}

/** `KinetoWasmPlayer.machineInputs(id)` entries. */
export interface KinetoMachineInputInfo {
  id: string;
  name: string;
  kind: "bool" | "trigger" | "number";
  defaultBool: boolean;
  defaultNumber: number;
}

/** `KinetoWasmPlayer.animations()` entries; `duration` in seconds. */
export interface KinetoAnimationInfo {
  id: string;
  name: string;
  duration: number;
}

/** `KinetoWasmPlayer.audioAssets()` entries. */
export interface KinetoAudioAssetInfo {
  assetId: string;
  fileName: string;
  duration: number;
}

/** `KinetoWasmPlayer.activeAudioClips()` entries. */
export interface KinetoActiveAudioClip {
  trackId: string;
  assetId: string;
  fileName: string;
  sourcePosition: number;
  volume: number;
}
