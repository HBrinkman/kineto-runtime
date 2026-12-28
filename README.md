# Kineto Runtime

Playback engine and integration SDKs for the **Kineto animation runtime**.

Kineto is an iPad-first animation editor. It exports runtime documents
(`.kvk`) that this runtime loads, animates, runs state machines for and
renders inside a host application. The editor is a separate, private product;
this repository contains only the runtime.

## Status

**Pre-release.** The source is at version 0.1.0-dev.2. The Swift and
Flutter packages were tested on one iPad; Android and web have not been tested on a
physical device.
Two packages are published, both as a pre-release: Flutter on
[pub.dev](https://pub.dev/packages/kineto_runtime), and Swift as a
[GitHub release](https://github.com/HBrinkman/kineto-runtime/releases); check there
which version is the latest. Use Android and web from a clone (see below).

Use [platform support](docs/PLATFORM_SUPPORT.md) for evidence levels, not a marketing support claim. See [releasing](docs/RELEASING.md) for package staging and distribution verification. APIs may change.

## What is here

| Path | What |
| --- | --- |
| `engine/kineto_engine` | Rust engine: document loading, animation, bones/IK, constraints, state machines, listeners, audio events, vello rendering; C ABI, JNI and wasm bindings |
| `schema/kineto_runtime.fbs` | `.kvk` document format (FlatBuffers) |
| `Package.swift`, `runtimes/swift/KinetoRuntime` | Swift package for iOS (Metal) |
| `runtimes/android` | Kotlin library for Android, and a sample host |
| `runtimes/web` | ES module + wasm (Canvas 2D rendering) |
| `packages/kineto_runtime` | Flutter plugin (iOS, Android, web) and example app |
| `runtimes/parity` | fixture table every runtime is checked against |
| `examples/` | example apps: iOS (SwiftUI), web; index of the Android and Flutter ones |

## Getting started

Prerequisites, per-platform builds and installation:
**[docs/BUILDING.md](docs/BUILDING.md)**.

```sh
git clone https://github.com/HBrinkman/kineto-runtime.git
cd kineto-runtime
scripts/bootstrap.sh check   # which prerequisites are installed
scripts/bootstrap.sh test    # engine, web and Flutter host checks
```

Install paths, in short:

- **iOS (Swift):** in Xcode, *File > Add Package Dependencies…*, enter
  `https://github.com/HBrinkman/kineto-runtime.git` and pick *Exact Version*
  `0.1.0-dev.2`. The engine is downloaded prebuilt. Depend on a release tag, not on
  `main` or a commit: the binaries are not in Git, so those do not link.
- **Android:** build the libraries (`scripts/bootstrap.sh android`), then
  include `runtimes/android/KinetoRuntime` as a Gradle module.
- **Flutter:** `kineto_runtime: 0.1.0-dev.2` from pub.dev, with the engine
  bundled. To use the source, add a path dependency on `packages/kineto_runtime` in
  a clone with native libraries built; a Git dependency works for the Dart API
  and web only.
- **Web:** the committed `runtimes/web` package, via a file dependency or a
  copy.

## License

The runtime source is MIT-licensed ([LICENSE](LICENSE)). Third-party
components keep their own licenses: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
Where this code came from: [PROVENANCE.md](PROVENANCE.md).

Contributions: [CONTRIBUTING.md](CONTRIBUTING.md). Security reports:
[SECURITY.md](SECURITY.md).

## Documentation

- [Kineto website](https://Kineto.keyvotion.com)
- [Kineto documentation](https://Kineto.keyvotion.com/docs/)

## Contact

[hello@keyvotion.com](mailto:hello@keyvotion.com)
