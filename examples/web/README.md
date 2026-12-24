# Web example

A static page that plays the documents in
`packages/kineto_runtime/example/assets/gallery` with the committed web runtime
(`runtimes/web`), drawn by the Canvas 2D renderer. `attachPointerEvents` delivers
taps, drags and hover; the page adds a control for each state machine input,
play and pause, a log, and an `Audio` element for each sound that fires.

No build step and no dependencies. From the repository root:

```sh
node examples/web/serve.mjs        # prints http://127.0.0.1:8787/examples/web/
```

The page imports `../../runtimes/web/src/index.js`, so it must be served from
the repository root, as `serve.mjs` does. To use the runtime in your own site,
copy `runtimes/web/pkg` and `runtimes/web/src` from a known commit.

`node examples/web/smoke.mjs` opens every document in headless Chromium and
checks that it draws and responds (needs Playwright, see the script).

See `runtimes/web/README.md` for the API and what the web runtime does not
support yet.
