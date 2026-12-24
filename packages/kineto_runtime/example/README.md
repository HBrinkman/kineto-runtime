# Kineto Runtime Example

Flutter gallery for the Kineto runtime package: a picker over `assets/gallery/`,
the player, a control for each state machine input, sounds from
`assets/sounds/`, and a log of states and listeners (`lib/gallery.dart`).

`flutter run --dart-define=KINETO_ASSET=assets/sample.kvk` opens one document
with the runtime's diagnostics instead.

Current platform behavior:

- iOS: `UiKitView` -> `CAMetalLayer` -> Rust/vello/wgpu Metal.
- Android: `AndroidView` -> the native runtime's `KinetoPlayerView` -> `SurfaceView`
  -> Rust/vello/wgpu. Build the engine first: `scripts/build_runtime_android.sh`.
- Web: Flutter `HtmlElementView` canvas -> wasm-bindgen Rust player ->
  Canvas2D render fallback.

Touch is read on the Flutter side and shared by Android and iOS. What is proven on
which platform: `docs/PLATFORM_SUPPORT.md` at the repo root.

For direct bytes, prefer `await KinetoPlayer.loadBytesAsync(bytes)` in
cross-platform code. Native code can still use sync `KinetoPlayer.loadBytes`.

Run on a connected device, simulator, emulator, or Chrome:

```sh
flutter run -d <device-id>
```

Android checks, on an emulator only:

```sh
flutter test integration_test/runtime_device_test.dart -d emulator-5554
ANDROID_SERIAL=emulator-5554 ../../../scripts/runtime_android_flutter_smoke.sh
```
