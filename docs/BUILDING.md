# Building and installing from source

Two packages are published as a pre-release and need no build: Flutter on
[pub.dev](https://pub.dev/packages/kineto_runtime), and Swift as a
[GitHub release](https://github.com/HBrinkman/kineto-runtime/releases). There is no
CocoaPods trunk, Maven or npm package. The integrations below build from a clone,
unless they say otherwise.

Use a specific commit SHA when you depend on this repository; `main` moves.

## Prerequisites

| Tool | Version tested | Needed for |
| --- | --- | --- |
| Rust (`rustup`, `cargo`) | 1.95.0 | everything |
| `flatc` | exactly **25.12.19** (`flatbuffers-build` refuses others) | everything: `build.rs` compiles `schema/kineto_runtime.fbs` |
| Python 3 | 3.10+ | scripts and checks |
| Node.js | 24+ | web parity runner |
| `wasm-bindgen-cli` | exactly **0.2.122** (matches `engine/Cargo.lock`) | rebuilding the web package only |
| Flutter | 3.47.2 (pubspec floor 3.44) | the Flutter package |
| Xcode | Swift 5.10+ (tested with Xcode 27.1); Rust targets `aarch64-apple-ios`, `aarch64-apple-ios-sim`, `x86_64-apple-ios` | iOS |
| Android SDK 36, NDK (r29 tested by the build script), JDK 17; Rust targets `aarch64-linux-android`, `x86_64-linux-android` | | Android |

`flatc` can come from your package manager if the version matches, or from the
[v25.12.19 release](https://github.com/google/flatbuffers/releases/tag/v25.12.19).
Point `FLATC_PATH` at it if it is not on `PATH`.

```sh
scripts/bootstrap.sh check   # what is installed
scripts/bootstrap.sh host    # build the engine for this machine
scripts/bootstrap.sh test    # every host-side check (what CI runs)
```

## Where build output goes

Cargo run from `engine/` writes to `<repo>/build/cargo` (set in
`engine/.cargo/config.toml`; `CARGO_TARGET_DIR` overrides it). Cargo run
elsewhere with `--manifest-path engine/Cargo.toml` uses `engine/target`. The
scripts ask cargo where it wrote rather than assuming either.

## Generated files

| File | Committed? | Regenerate with |
| --- | --- | --- |
| `engine/kineto_engine/kineto_engine.h` | yes | any cargo build (`build.rs`, cbindgen) |
| Rust FlatBuffers bindings | no, in cargo's `OUT_DIR` | any cargo build |
| `runtimes/web/pkg/*`, mirrored to `packages/kineto_runtime/web/pkg/*` | yes | `scripts/bootstrap.sh web` |
| `KinetoRuntimeC.xcframework/*/*.a` (iOS) | **no** | `scripts/bootstrap.sh ios` |
| `**/src/main/jniLibs/*/libkineto_engine.so` (Android) | **no** | `scripts/bootstrap.sh android` |
| Host `libkineto_engine.dylib` / `.so` | no | `scripts/bootstrap.sh host` |

The native libraries are not committed: each rebuild produces different bytes
(about 45 MB device / 88 MB simulator for iOS), and committed copies go stale
silently. The iOS headers, module map and `Info.plist` are committed.

## Swift Package (iOS)

**Released version, no build needed:** in Xcode, *File > Add Package
Dependencies…*, enter `https://github.com/HBrinkman/kineto-runtime.git` and pick
*Exact Version* `0.1.0-dev.2`; or from another package:

```swift
.package(url: "https://github.com/HBrinkman/kineto-runtime.git", exact: "0.1.0-dev.2")
// target dependency:
.product(name: "KinetoRuntime", package: "kineto-runtime")
```

SwiftPM downloads the engine from the GitHub release and checks its checksum.

**From source:** the repository root has a `Package.swift` (products `KinetoRuntime`, the Swift
API, and `KinetoRuntimeC`, the raw C ABI). Its binary target is the locally
built `runtimes/swift/KinetoRuntime/Artifacts/KinetoRuntimeC.xcframework`,
whose static libraries are ignored by Git, so build them first:

```sh
git clone https://github.com/HBrinkman/kineto-runtime.git
cd kineto-runtime
git checkout <commit-sha>
rustup target add aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios
scripts/bootstrap.sh ios
```

Then add the clone as a local package: in Xcode, *File > Add Package
Dependencies… > Add Local…* and choose the clone's root; or from another
package:

```swift
.package(path: "../kineto-runtime")
// target dependency:
.product(name: "KinetoRuntime", package: "kineto-runtime")
```

A `.package(url:)` dependency on a branch or an ordinary commit resolves but
**does not link**: only the commit of a release tag sets the manifest's
`releasedBinary` to the uploaded, checksummed XCFramework zip (see
[RELEASING.md](RELEASING.md)). `runtimes/swift/KinetoRuntime/Package.swift`
still works as a local package on its own.

Platform: iOS 15+. Device `arm64`; simulator `arm64` + `x86_64`. No macOS,
tvOS, visionOS or Mac Catalyst slice is built.

To produce the distributable zip and its checksum, and to build throwaway
consumer packages against both forms:

```sh
scripts/package_swift.sh          # build/dist/swift/KinetoRuntimeC.xcframework.zip
tool/test_swift_consumer.sh       # device + simulator build-for-testing
```

## Flutter package

`packages/kineto_runtime` is the development copy (`publish_to: none`). It
links into `runtimes/` (the Kotlin sources, the iOS XCFramework, `licenses/`)
and has no native libraries until you build them, so it must be used from a
full checkout. `scripts/package_flutter.sh` stages the self-contained,
publishable package with the libraries bundled; see
[RELEASING.md](RELEASING.md).

To use the released package, depend on `kineto_runtime: 0.1.0-dev.2` from pub.dev.

**From source:** a path dependency on a clone where you have built the native
libraries for your targets:

```yaml
dependencies:
  kineto_runtime:
    path: ../kineto-runtime/packages/kineto_runtime
```

**Git dependency:** pub can fetch the package from Git:

```yaml
dependencies:
  kineto_runtime:
    git:
      url: https://github.com/HBrinkman/kineto-runtime.git
      path: packages/kineto_runtime
      ref: <commit-sha>
```

That gives you the Dart API, and the committed web runtime. It does **not**
give you iOS or Android native libraries: they are not committed, and pub's
checkout in its cache has not been built. For iOS or Android, use the path
dependency above.

Host (macOS/Linux) Dart tests load the engine through `dart:ffi`. Run
`scripts/bootstrap.sh host`; the loader finds `build/cargo/debug` or
`engine/target/debug`, or set `KINETO_ENGINE_DYLIB` to the library path.

## Android (Kotlin)

`runtimes/android/KinetoRuntime` is a Gradle library module, not a Maven
artifact.

```sh
export ANDROID_NDK_HOME=/path/to/ndk
scripts/bootstrap.sh android     # builds arm64-v8a and x86_64
```

```kotlin
// settings.gradle.kts
include(":KinetoRuntime")
project(":KinetoRuntime").projectDir = file("<clone>/runtimes/android/KinetoRuntime")

// app/build.gradle.kts
dependencies { implementation(project(":KinetoRuntime")) }
```

`minSdk` 24, compile SDK 36, Java 17. `armeabi-v7a` is not built. The module's
`preBuild` fails with a pointer to the script if the libraries are missing.

## Web

`runtimes/web` is a private ES module package (`"private": true`, not on
npm). The wasm and its TypeScript types are committed under `runtimes/web/pkg`.
For checkout-based development, use a file dependency such as
`"@kineto/runtime": "file:../kineto-runtime/runtimes/web"`.

```sh
cd runtimes/web && node ../parity/run_wasm_parity.mjs   # check the committed wasm
```

Build a local npm tarball from the reviewed WASM already in the checkout.
The staging script needs Node.js and creates a fresh `kineto-runtime`
subdirectory. It validates the source package name, version and entry points
before staging. Staged files use mode `0644` and directories use `0755`,
regardless of the caller's umask. An existing `kineto-runtime` path stops staging.

```sh
out=$(mktemp -d)
scripts/package_web.sh --out "$out"
npm pack --dry-run --ignore-scripts "$out/kineto-runtime"
npm pack --ignore-scripts --pack-destination "$out" "$out/kineto-runtime"
```

Install the resulting `kineto-runtime-<version>.tgz` in your app with
`npm install /path/to/kineto-runtime-<version>.tgz`. The tarball includes the
ESM loader, TypeScript declarations, WASM, README, MIT license, and third-party
notices. Installation uses the packaged binary and needs no Rust or FlatBuffers
toolchain.

```js
import { loadKinetoRuntime } from "@kineto/runtime";

const { KinetoWasmPlayer } = await loadKinetoRuntime();
```

The default loader fetches `kineto_engine_bg.wasm` next to the generated module.
Preserve that relative location when serving the package and use the
`application/wasm` content type. If the app serves WASM at a different URL,
deploy the package's `@kineto/runtime/kineto_engine_bg.wasm` asset there and
pass the URL to the same loader.

```js
const wasmUrl = new URL("/assets/kineto_engine_bg.wasm", location.href);
const { KinetoWasmPlayer } = await loadKinetoRuntime({ module_or_path: wasmUrl });
```

TypeScript ESM projects can use `NodeNext` or `Bundler` resolution. Include
`DOM` and `ESNext.Disposable` in the TypeScript `lib` list when targeting ES2022.
To verify a tarball in a fresh consumer, install the test tools outside the
checkout and run the consumer test.

```sh
npm install --prefix "$out/test-tools" --no-save --no-package-lock playwright@1.61.0 typescript@5.9.3
export PLAYWRIGHT_BROWSERS_PATH="$out/browsers"
node "$out/test-tools/node_modules/playwright/cli.js" install --only-shell chromium
NODE_PATH="$out/test-tools/node_modules" node runtimes/parity/run_web_package_consumer.mjs \
  "$out"/kineto-runtime-*.tgz "$out/test-tools/node_modules/typescript/bin/tsc" "$out/consumer"
```

Rendering on the web is a Canvas 2D fallback; see `runtimes/web/README.md`
for the API and what the web runtime does not support yet.

To rebuild the wasm after changing `engine/kineto_engine/src/wasm.rs`:

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.122
scripts/bootstrap.sh web
```
