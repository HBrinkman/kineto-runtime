# Kineto Runtime

Playback engine and integration SDKs for the **Kineto animation runtime**.

Kineto is an iPad-first animation editor. It exports runtime documents
(`.kvk`) that this runtime loads, animates, runs state machines for and
renders inside a host application. The editor is a separate, private product;
this repository contains only the runtime.

## Status

**Pre-release source baseline (2026-12-01).** The Flutter package manifest declares 0.1.0-dev.1 and this source checkout is not itself publishable. The staging script builds the distribution package. GitHub Releases was empty at the audit; this does not establish whether an independent pub.dev upload happened. The website repository describes a Flutter prerelease on pub.dev, but the registry could not be independently accessed during this audit. Verify [pub.dev package](https://pub.dev/packages/kineto_runtime) and [GitHub Releases](https://github.com/HBrinkman/kineto-runtime/releases) before claiming install availability.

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

- **iOS (Swift):** build the libraries (`scripts/bootstrap.sh ios`), then add
  the clone's root as a *local* package (`.package(path:)`). A `.package(url:)`
  dependency resolves but cannot link until a release publishes the
  XCFramework zip: the binaries are not in Git.
- **Android:** build the libraries (`scripts/bootstrap.sh android`), then
  include `runtimes/android/KinetoRuntime` as a Gradle module.
- **Flutter:** path dependency on `packages/kineto_runtime` in a clone with
  native libraries built. A Git dependency (`path: packages/kineto_runtime`)
  works for the Dart API and web only. The publishable package, with the
  libraries bundled, is staged by `scripts/package_flutter.sh`.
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
