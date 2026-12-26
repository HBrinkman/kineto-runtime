import initKinetoRuntime, {
  initSync,
  KinetoWasmPlayer,
} from "../pkg/kineto_engine.js";

/**
 * Keeps an internal engine error inside the player that hit it.
 *
 * The engine stops such a call with a trap, which leaves the player unusable:
 * every later call, `free()` included, would throw an unrelated "recursive use
 * of an object". Instead the player reports what happened, on that call and
 * on every one after it, and can still be freed.
 */
function containEngineErrors(Player) {
  const failures = new WeakMap();
  for (const name of Object.getOwnPropertyNames(Player.prototype)) {
    const method = Player.prototype[name];
    if (name === "constructor" || name.startsWith("__") || typeof method !== "function") continue;
    Player.prototype[name] = function (...args) {
      const failure = failures.get(this);
      if (failure) {
        if (name === "free") return undefined;
        if (name === "lastError") return failure.message;
        throw failure;
      }
      try {
        return method.apply(this, args);
      } catch (error) {
        if (!(error instanceof WebAssembly.RuntimeError)) throw error;
        const stopped = new Error(`Kineto player stopped after an internal error: ${error.message}`);
        stopped.cause = error;
        stopped.name = "KinetoError";
        stopped.status = "internalError";
        failures.set(this, stopped);
        // Its memory cannot be given back; keep the collector from trying.
        this.__destroy_into_raw?.();
        throw stopped;
      }
    };
  }
  if (Symbol.dispose) Player.prototype[Symbol.dispose] = Player.prototype.free;
}

containEngineErrors(KinetoWasmPlayer);

export { initKinetoRuntime, initSync, KinetoWasmPlayer };

export async function loadKinetoRuntime(input) {
  const module = await initKinetoRuntime(input);
  return { module, KinetoWasmPlayer };
}

export function diagnostics() {
  return {
    platform: "web",
    renderer: "Canvas2D, drawing the engine's render scene like the vello renderer",
  };
}

/**
 * Forwards a canvas's pointer input to a player, the way the native views do:
 *
 * - `pointerdown` / `pointerup` → `pointerEvent("down" | "up", …)`;
 * - `pointermove` (a drag, or a mouse hovering with no button down) →
 *   `pointerMoved(…)`, which fires Pointer Enter / Exit listeners;
 * - `pointerleave` and `pointercancel`, and a touch or pen lifting after its
 *   `up` → `pointerEvent("exit", …)`, so whatever was hovered fires Exit.
 *
 * Points are mapped from CSS pixels to canvas pixels to document space with
 * `player.documentPoint`, so the canvas may be any CSS size. Errors from the
 * player go to `onError` (default `console.error`) rather than out of an
 * event handler.
 *
 * Returns a function that removes the listeners.
 */
export function attachPointerEvents(player, canvas, options = {}) {
  const onFired = options.onFired ?? (() => {});
  const onError = options.onError ?? ((error) => console.error(error));

  const toDocument = (event) => {
    const rect = canvas.getBoundingClientRect();
    const sx = rect.width > 0 ? canvas.width / rect.width : 1;
    const sy = rect.height > 0 ? canvas.height / rect.height : 1;
    const x = (event.clientX - rect.left) * sx;
    const y = (event.clientY - rect.top) * sy;
    const point = player.documentPoint(canvas.width, canvas.height, x, y);
    return [point[0], point[1]];
  };

  const deliver = (kind, event) => {
    try {
      const [x, y] = toDocument(event);
      const fired =
        kind === "move" ? player.pointerMoved(x, y) : player.pointerEvent(kind, x, y);
      if (fired > 0) onFired(kind, fired);
    } catch (error) {
      onError(error);
    }
  };

  const down = (event) => {
    // Keep receiving moves and the up when a drag leaves the canvas.
    canvas.setPointerCapture?.(event.pointerId);
    deliver("down", event);
  };
  const up = (event) => {
    deliver("up", event);
    // A finger or pen that lifts is no longer over anything.
    if (event.pointerType !== "mouse") deliver("exit", event);
  };
  const move = (event) => deliver("move", event);
  const exit = (event) => deliver("exit", event);
  // The browser took the gesture over, to scroll for instance. The press is
  // over, so it ends with an up like on the other platforms: otherwise what a
  // down set stays set.
  const cancel = (event) => {
    deliver("up", event);
    deliver("exit", event);
  };

  canvas.addEventListener("pointerdown", down);
  canvas.addEventListener("pointerup", up);
  canvas.addEventListener("pointermove", move);
  canvas.addEventListener("pointerleave", exit);
  canvas.addEventListener("pointercancel", cancel);
  return () => {
    canvas.removeEventListener("pointerdown", down);
    canvas.removeEventListener("pointerup", up);
    canvas.removeEventListener("pointermove", move);
    canvas.removeEventListener("pointerleave", exit);
    canvas.removeEventListener("pointercancel", cancel);
  };
}
