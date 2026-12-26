let modulePromise = null;

async function ensureModule() {
  if (!modulePromise) {
    modulePromise = import("./pkg/kineto_engine.js").then(async (module) => {
      await module.default();
      containEngineErrors(module.KinetoWasmPlayer);
      return module;
    });
  }
  return modulePromise;
}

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
        failures.set(this, stopped);
        // Its memory cannot be given back; keep the collector from trying.
        this.__destroy_into_raw?.();
        throw stopped;
      }
    };
  }
  if (Symbol.dispose) Player.prototype[Symbol.dispose] = Player.prototype.free;
}

globalThis.__kinetoRuntimeBridge = {
  async createPlayer(bytes) {
    const module = await ensureModule();
    return new module.KinetoWasmPlayer(bytes);
  },
  advance(player, deltaSeconds) {
    player.advance(deltaSeconds);
  },
  setBool(player, stateMachineId, inputName, value) {
    player.setBool(stateMachineId, inputName, value);
  },
  setTrigger(player, stateMachineId, inputName) {
    player.setTrigger(stateMachineId, inputName);
  },
  activeState(player, stateMachineId) {
    return player.activeState(stateMachineId) ?? null;
  },
  activeTransition(player, stateMachineId) {
    return player.activeTransition(stateMachineId) ?? null;
  },
  transitionProgress(player, stateMachineId) {
    return player.transitionProgress(stateMachineId);
  },
  hitTestDocumentPoint(player, x, y) {
    return player.hitTestDocumentPoint(x, y) ?? null;
  },
  renderToCanvas(player, canvasId) {
    player.renderToCanvas(canvasId);
  },
  dispose(player) {
    player.free();
  },
};

await ensureModule();
