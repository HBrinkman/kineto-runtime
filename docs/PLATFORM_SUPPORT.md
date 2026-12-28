# Platform support

**Status: pre-release source evidence.** The matrix below is historical test evidence, not proof of registry publication or current physical-device support. See [Published versions](RELEASING.md#published-versions) for what is on a registry. The only physical-device evidence is the iPad runs [below](#device-runs).

## Evidence levels

| Level | Meaning |
| --- | --- |
| **CI** | Run by the `runtime-tests` workflow on GitHub-hosted Ubuntu. Check actual workflow runs for the pinned commit; workflow presence alone is not a pass. |
| **Host** | Ran on a macOS host through the C ABI / wasm / Dart FFI. |
| **Compile** | Builds. Says nothing about behaviour. |
| **Package** | The staged distributable (`scripts/package_swift.sh`, `scripts/package_flutter.sh`) was built, verified and consumed by a new, throwaway app or package that compiled and linked against it (`tool/test_swift_consumer.sh`, `tool/test_flutter_consumer.sh`). Build only: nothing was launched. |
| **Upstream emulator / simulator** | Recorded by the private source repository at the extraction commit on an Android 16 (API 36) arm64 emulator or the iOS simulator. Not re-run in this repository. |
| **Device** | Physical hardware. Only the Swift and Flutter packages, on one iPad: see [Device runs](#device-runs). |

The iOS simulator cannot draw with this renderer (it lacks the indirect
execution vello needs), so a simulator run proves logic, touch and lifecycle,
not pixels. An emulator render says nothing about Adreno, Mali or other real
GPU drivers.

## Matrix

| Target | Package | Rendering | Evidence | Install |
| --- | --- | --- | --- | --- |
| Engine (Rust) | `engine/kineto_engine` | vello scene building (`vello-render`) | Host; CI workflow | source |
| Web | `runtimes/web` | Canvas 2D fallback (no WebGPU yet) | Host (wasm parity in Node); `examples/web` plays and draws in headless Chromium with no console errors; CI workflow | committed wasm, file dependency |
| Flutter web | `packages/kineto_runtime` | Canvas 2D via the web runtime | Package: a new app on the staged package builds for web with the wasm bundled unchanged. `runtimes/parity/run_flutter_web_smoke.mjs` draws every gallery document in headless Chromium and taps one (local run, 2026-12-24) | path or git dependency; staged pub package |
| iOS (Swift) | `Package.swift` (root), `runtimes/swift/KinetoRuntime` | Metal via wgpu/vello | Package: the distribution zip and the root package link into new consumer packages for device and simulator; the package's own tests and `examples/ios-swiftui` build for both. XCTests not run here (CI runs them on a simulator). Upstream simulator for logic. Device: `examples/ios-swiftui` on one iPad, 2026-12-28 | package URL at a release tag (prebuilt engine); local Swift package after `scripts/bootstrap.sh ios` |
| Flutter iOS | `packages/kineto_runtime` | Metal platform view | Package: a new app on the staged package builds for device (release, Swift Package Manager and CocoaPods; all FFI symbols linked) and simulator. Upstream simulator for logic. Device: the package's example on one iPad, 2026-12-28 | path dependency on a built clone; staged pub package |
| Android (Kotlin) | `runtimes/android/KinetoRuntime` | Vulkan/GLES via wgpu/vello | Compile: library (AAR) and `sample` APK build. Emulator (local run, 2026-12-24): the library's and the sample's device tests, including every gallery document drawn | Gradle module after `scripts/bootstrap.sh android` |
| Flutter Android | `packages/kineto_runtime` | native `SurfaceView` | Package: a new app on the staged package builds an APK with both ABIs. Emulator (local run, 2026-12-24): device tests, and the smoke script's draw, tap and resume | path dependency on a built clone; staged pub package |
| Flutter desktop (macOS/Linux) | `packages/kineto_runtime` | none: FFI logic only, `unsupported` for views | Host (macOS) Dart tests; CI workflow (Linux) | path dependency |
| Windows, tvOS, visionOS, Mac Catalyst, macOS native | — | — | none | not supported |

Android ABIs: `arm64-v8a` and `x86_64` only. iOS: device `arm64`, simulator
`arm64` + `x86_64`.

## Device runs

| Date | Device | What ran | Result |
| --- | --- | --- | --- |
| 2026-12-28 | iPad Pro 11-inch (3rd generation, `iPad13,4`), iPadOS 27.2.1 | `examples/ios-swiftui`, Release build, with the sources of `ba0de0d` | Screenshots show all seven gallery documents drawn, without an error. By hand, reported as working: tap with sound, two touches at once, dragging, inputs and blends, returning from the background, rotation |
| 2026-12-28 | The same iPad | `packages/kineto_runtime/example`, Release build, with the sources of `60f1cc8` (built from source, not the staged package) | By hand, reported as working: the animations, and the sound when the heart is tapped. Returning from the background and rotation were not reported separately |

Frame rate, memory and the time to the first frame were not measured. No iPhone,
no Android device and no web build ran on hardware.

## Document versions

| `Document.version` | Adds | A runtime that only reads version 1 |
| --- | --- | --- |
| 1 | everything before pose features | — |
| 2 | `Group.solo_child_id`; `SoloIndex`, `DrawOrder`, `BonePositionX`, `BonePositionY` track kinds | ignores them: every child of a swap group draws, siblings keep file order, joints stay where the file put them |

Writers set 2 only when a file uses one of these, so a file without them is
unchanged. This runtime reads both and refuses anything newer: the file does not
load, and the reason names both versions and says to update the runtime. The fields are appended, so the C ABI and
the wasm API are unchanged. `DrawOrder` is a position among siblings (the other
children of the same group, or the other root nodes), never a scene-wide
z-index. Evidence: `engine/kineto_engine/tests/pose_runtime.rs` (host, per
frame against an editor-generated table) and the `pose_*` / `scene_swap_*`
entries in `runtimes/parity/runtime_fixtures.json` (wasm in Node; Android and
Flutter runners read the same table but were not run here).

## Damaged and hostile files

A `.kvk` may come from an untrusted source. Loading fails, on every platform,
for a file no document can mean: cycles in bones or groups, numbers that are not
finite, limits the wrong way round, groups nested more than 64 deep, masks that
would cost more than 200,000 draws, images over 16,384 pixels a side or 256 MB
decoded (1 GB for all image nodes together), and fonts whose layout tables
overlap. While playing, a node past 10 million units is not drawn and a dash
pattern too fine to draw becomes a solid line.

An internal error stops the player that hit it, not the app: the C ABI returns a
failure status and keeps the reason in `kineto_last_error_message`; the web
wrappers throw a `KinetoError` with `status: "internalError"`. Running out of memory or stack cannot be caught.

A player takes one call at a time. The Swift and Kotlin players lock for the
app; on the C ABI the host does that itself.

Evidence: `engine/kineto_engine/tests/untrusted_files.rs` and `mutated_files.rs`
(fixtures damaged at random; set `KINETO_MUTATIONS` for a longer run).

## Known limits

- Audio: a `.kvk` carries no audio bytes, so the app ships the files. The Swift
  and Android packages play them with `KinetoAudioDirector`, the Flutter view
  with `sounds:`. Plain web reports which sound fired and leaves playback to
  the page. Playback was heard on one iPad, with the Swift
  and Flutter packages. Both examples leave the audio session alone, so silent
  mode mutes them.
- Android: a document without an opaque background draws on a `TextureView`, which
  costs more than the `SurfaceView` an opaque one gets.
- The first native view in a process compiles GPU pipelines, on a background
  thread; the animation appears when that is done. The time it takes on real
  devices is unmeasured. Later views reuse the result.
- A view on any platform reports a renderer failure rather than crashing; there
  is no fallback renderer.
- The staged Swift zip and Flutter package carry the Rust crates' license
  texts next to the binaries. An app's in-app license screen does not pick
  them up automatically; the app must include them (see the package README).
