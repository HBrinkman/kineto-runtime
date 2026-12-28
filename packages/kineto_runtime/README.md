# kineto_runtime

Flutter player for **Kineto** runtime documents (`.kvk`): loads a document,
runs its animations and state machines, and draws it in a platform view.
The engine is written in Rust; this package calls its C ABI through
`dart:ffi` on iOS and Android, and a wasm build of it on the web.

**Pre-release.** The API may still change. See the
[platform support matrix](https://github.com/HBrinkman/kineto-runtime/blob/main/docs/PLATFORM_SUPPORT.md)
for what has been verified on which platform, and how. This package has not
been tested on a physical device yet; the engine it shares with the Swift package
was, on one iPad.

## Platforms

| Platform | View | Engine delivery |
| --- | --- | --- |
| iOS 15+ | `UiKitView` drawing with Metal | `ios/kineto_runtime/KinetoRuntimeC.xcframework` (device arm64; simulator arm64 + x86_64), linked statically. Swift Package Manager and CocoaPods both work |
| Android (minSdk 24) | `AndroidView` with a `SurfaceView` | `android/src/main/jniLibs/{arm64-v8a,x86_64}/libkineto_engine.so`. No `armeabi-v7a` |
| Web | `HtmlElementView` canvas, Canvas 2D | `web/pkg/kineto_engine_bg.wasm`, loaded as a package asset |
| macOS / Linux desktop | none (`unsupported` view) | not bundled; FFI logic only, with a library you build |

The prebuilt libraries are part of the published package: no Rust toolchain
is needed to use it. They are built from the repository commit named in the
release notes with `scripts/package_flutter.sh`.

## Install

```yaml
dependencies:
  kineto_runtime: 0.1.0-dev.2
```

Upgrading from 0.1.0-dev.1? The changelog lists what changed for your code. To
work on the package itself, depend on a built checkout instead; see
[Building and installing from source](https://github.com/HBrinkman/kineto-runtime/blob/main/docs/BUILDING.md).

## Use

```dart
import 'package:kineto_runtime/kineto_runtime.dart';

final player = await KinetoPlayer.loadAsset('assets/hero.kvk');

// In a build method:
player.asWidget();

// Drive a state machine:
for (final machine in player.stateMachines()) {
  for (final input in player.inputs(machine.id)) {
    debugPrint('${machine.name}.${input.name}');
  }
}
player.setBool('machine-id', 'isHovered', true);
player.setTrigger('machine-id', 'tap');

// When done:
player.dispose();
```

`KinetoPlayer.loadBytesAsync(bytes)` loads from memory on every platform.
Calls throw a `KinetoRuntimeException` with a `status` and the engine's reason.
`KinetoPlayerView(onError:)` tells the app when drawing or advancing fails.
A number input takes the value its author chose; only a property bound to it is
limited to 0 to 1.

A `.kvk` names its sounds and carries none. Ship the files as assets:

```dart
KinetoPlayerView(
  player: player,
  sounds: KinetoSounds.fromAssets(['assets/sounds/pop.wav']),
);
```

On iOS the package leaves the app's audio session alone. Pass
`iosAudioSession: KinetoIosAudioSession.playback` to be heard with the ring switch
off.

The `example/` app plays a bundled document.

## Known limits

- The iOS simulator cannot draw with this renderer (it lacks the indirect
  execution vello needs): logic, touch and lifecycle run, pixels do not.
- Android: a document without an opaque background draws on a `TextureView`, which
  costs more than the `SurfaceView` an opaque one gets.
- Web: rendering uses Canvas 2D. `KinetoPlayer.loadBytes` cannot work there,
  because the engine loads asynchronously; use `loadBytesAsync` or `loadAsset`.

## Licenses

The package source is MIT (`LICENSE`). The bundled native and wasm libraries
statically link third-party Rust crates under permissive licenses; their
license and notice texts are in `licenses/RUST_LICENSE_TEXTS.txt`, listed in
`THIRD_PARTY_NOTICES.md`. **If you ship an app with this package, include
those notices** with the app's other open-source notices.
