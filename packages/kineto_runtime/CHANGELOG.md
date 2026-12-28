# Changelog

## 0.1.0-dev.2 (2026-12-28)

Flutter web now shows only the animation and reacts to touch. In 0.1.0-dev.1 it
drew a status panel around it and ignored the pointer.

Changes that can break your code:

- `KvkPlayer` is gone: use `KinetoPlayer.loadBytes`.
- `KinetoPlayer.load(File)` is gone: use
  `KinetoPlayer.loadBytesAsync(await file.readAsBytes())`.
- `KinetoPlayer.loadBytes` no longer takes `bindings`, and `nativeHandleAddress`,
  `kinetoRuntimeViewType` and `parseKinetoRecords` are no longer public.
- `KinetoPlayer` is one abstract class for every platform. Only this package
  implements it.
- `KinetoPlayerView` fires Pointer Enter and Exit listeners, for a mouse or stylus
  too, and sends an exit when a finger lifts.
- A damaged `.kvk`, or one made for a newer runtime, does not load. The reason
  says which.
- Dart 3.4 or newer.

New:

- Web: text, images, gradients, shadows and masks are drawn.
- Web: play, pause, choosing an animation, listing state machines, inputs and
  clips, pointer moves and audio events work as on iOS and Android.
- `KinetoPlayerView(sounds:)` with `KinetoSounds`: play the sounds an app ships
  for a document. On iOS the app's audio session is left alone unless you ask.
- `KinetoPlayerView(onError:)`: the app hears what stopped the drawing.
- `KinetoPlayer.isPlaying`, and `pointerMoved` returns how many listeners fired.
- Loading says why it failed.
- Drawing: blur, inner shadow, soft masks, group layers, shaped text and text on a
  path, and Follow Path and Transform constraints.

Fixed:

- Android: what is behind a document without a background shows through instead
  of black.
- iOS and Android: translucent edges no longer show too light.
- An animation no longer jumps after the app was in the background.
- Images and fonts are decoded once per player, and native views share one GPU
  device that is set up on a background thread.
- An internal engine error stops the player that hit it, not the app.

The example was tested on one iPad: animations, touch and sound. Android and web
have not been tested on a physical device yet.

## 0.1.0-dev.1 (2026-11-11)

First development pre-release, for testing on real projects and devices.

- Dart API over the Kineto engine C ABI (`KinetoPlayer`): load `.kvk`
  documents, advance, play/pause, select animations, state-machine inputs
  (bool, number, trigger), pointer events and hit testing, audio event
  reporting, diagnostics.
- `KinetoPlayer.asWidget()`: iOS `UiKitView` (Metal), Android `AndroidView`
  (`SurfaceView`), web `HtmlElementView` (Canvas 2D fallback).
- Published package bundles the prebuilt engine: `KinetoRuntimeC.xcframework`
  (iOS device arm64, simulator arm64 + x86_64), `libkineto_engine.so`
  (Android arm64-v8a, x86_64) and the wasm web runtime, with their
  third-party license texts.
