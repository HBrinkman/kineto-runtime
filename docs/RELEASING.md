# Packaging and releasing

**Distribution must be verified per channel.** Checked on 2026-12-28: pub.dev has `kineto_runtime` 0.1.0-dev.1 and 0.1.0-dev.2 (see [Published versions](#published-versions)), GitHub Releases has the Swift package 0.1.0-dev.2, and Maven Central and npm have nothing. Do not equate source checkout, staged artifacts, registry publication and physical-device support. This file describes how the distributable packages are built
and checked, and the steps a release would take. Every step that publishes
something is manual, needs the accounts listed at the end, and cannot be done
by CI.

| Package | Distribution form | Staged by | Staged at (ignored by Git) |
| --- | --- | --- | --- |
| Swift (`KinetoRuntime`, `KinetoRuntimeC`) | root `Package.swift` + `KinetoRuntimeC.xcframework.zip` binary target | `scripts/package_swift.sh` | `build/dist/swift/` |
| Flutter (`kineto_runtime`) | pub.dev package with the engine bundled for iOS, Android and web | `scripts/package_flutter.sh` | `build/dist/flutter/kineto_runtime/` |
| Android (`com.keyvotion.kineto:kineto-runtime`) | Maven Central bundle: AAR with the engine bundled, sources, javadoc, POM | `scripts/package_android.sh` | `build/dist/android/` |

The Android package can be built and checked, but has not been published. npm
packaging is out of scope here.

## Swift

### What is built

`scripts/package_swift.sh`:

1. builds the engine (`metal-render`) for `aarch64-apple-ios`,
   `aarch64-apple-ios-sim` and `x86_64-apple-ios` with
   `tool/refresh_runtime_xcframework.sh`, and lipos the two simulator
   architectures together;
2. checks every slice with `tool/verify_xcframework.sh`: architectures match
   `Info.plist`, every object is built for the slice's platform (iOS vs iOS
   simulator) and for iOS 15.0, every C ABI function is defined, the headers
   match `engine/kineto_engine/kineto_engine.h`;
3. stages a copy with debug symbols stripped (`strip -S`), checks it again,
   and adds `LICENSE`, `THIRD_PARTY_NOTICES.md` and `licenses/`;
4. writes `KinetoRuntimeC.xcframework.zip` with `tool/deterministic_zip.py`
   (sorted entries, fixed timestamps and permissions), its
   `swift package compute-checksum` value, `SHA256SUMS` and `build-info.json`.

Layout of the zip:

```
KinetoRuntimeC.xcframework/
  Info.plist
  ios-arm64/                    libkineto_engine.a      (arm64, iOS)
  ios-arm64_x86_64-simulator/   libkineto_engine_sim.a  (arm64 + x86_64, iOS simulator)
  */Headers/                    kineto_engine.h, module.modulemap
LICENSE
THIRD_PARTY_NOTICES.md
licenses/RUST_LICENSE_TEXTS.txt, licenses/rust-crates.tsv
```

### Reproducibility

Inputs are pinned: `engine/Cargo.lock` (`--locked`), Rust 1.95.0, iOS
deployment target 15.0. Absolute paths (checkout, cargo home, target
directory) are remapped out of the binaries, and `ZERO_AR_DATE=1` zeroes
archive timestamps. The target directory is remapped after the checkout
(rustc applies the last matching prefix), in both spellings cargo uses for it.
`tool/check_binary_paths.py` fails packaging if any bundled `.a`, `.so` or
`.wasm` still names a path on the build machine (the Android NDK linker's own
build-path ident is the one allowed exception).
`scripts/package_swift.sh --check-reproducible` rebuilds
everything in an empty target directory and fails unless the zip is
byte-identical. Builds on different Xcode versions have not been compared.

### Consumer checks

`tool/test_swift_consumer.sh` creates two packages in a temporary directory
and runs `xcodebuild build-for-testing` for `generic/platform=iOS` and
`generic/platform=iOS Simulator`:

- a `.package(path:)` dependency on the repository root, using the Swift API;
- a `.binaryTarget(path:)` on a copy of the zip, using the C ABI: the same
  bytes a `binaryTarget(url:checksum:)` resolves to after download.

It links the test bundles and checks the C ABI is in the linked binary. It
does not run anything.

### Release steps

The checksum has to be in the tagged commit, so it comes first and the tag last.

1. On a clean checkout of the commit to release: `scripts/package_swift.sh
   --check-reproducible`, then `tool/test_swift_consumer.sh`.
2. The download URL is known before the release exists:
   `https://github.com/HBrinkman/kineto-runtime/releases/download/<version>/KinetoRuntimeC.xcframework.zip`.
   `scripts/package_swift.sh --asset-url <url>` prints the `releasedBinary` lines
   for `Package.swift`. Commit those on a release branch and nothing else: the zip
   must stay the one step 1 built.
3. Tag that commit with the version (`0.1.0`; SwiftPM needs a semantic version) and
   push the tag. Make a **draft** release on it, upload
   `build/dist/swift/KinetoRuntimeC.xcframework.zip` unchanged, and publish the
   draft right away: until then the tag resolves but the download fails.
   A branch that keeps the released manifest cannot build the engine from source,
   so do not merge it into `main`.
4. From a machine without this checkout, add
   `.package(url: "https://github.com/HBrinkman/kineto-runtime.git", exact: "<version>")`
   and run `tool/test_swift_consumer.sh`-style builds against it.

   `swift package resolve` can wait on a keychain prompt for github.com; the
   package is public, so `--disable-keychain` is fine.

A `.package(url:)` dependency on any other commit resolves but does not link:
the static libraries are not in Git.

## Flutter

### What is staged

`scripts/package_flutter.sh` (add `--build` to build the iOS and Android
libraries first) copies `packages/kineto_runtime` into
`build/dist/flutter/kineto_runtime` and makes it self-contained:

- the Kotlin sources linked from `runtimes/android` become real files;
- `ios/kineto_runtime/KinetoRuntimeC.xcframework` is the stripped, verified
  XCFramework from the Swift step. Both the plugin's `Package.swift` (Swift
  Package Manager) and `kineto_runtime.podspec` (CocoaPods) link it;
- `android/src/main/jniLibs/{arm64-v8a,x86_64}/libkineto_engine.so`, debug info
  stripped, after checking each is the right ELF machine and exports every JNI
  and C ABI symbol;
- `web/pkg` (wasm, glue, types), checked identical to `runtimes/web/pkg`;
- `LICENSE`, `THIRD_PARTY_NOTICES.md`, `licenses/` (Rust crate texts, Flutter
  BSD, Gradle Apache-2.0/NOTICE), `CHANGELOG.md`, `README.md`, `example/`;
- `BUILD_INFO.json`: source commit, toolchain and the sha256 of each binary;
- `pubspec.yaml` without `publish_to: none`.

It then runs `flutter pub get` and `dart pub publish --dry-run` in the staged
directory and keeps the output in `build/dist/flutter/pub-dry-run.txt`. The
dry run uploads nothing. The checkout's own `pubspec.yaml` keeps
`publish_to: none`, so publishing from the checkout is refused.

### Consumer checks

`tool/test_flutter_consumer.sh` runs `flutter create` in a temporary
directory, depends on a pristine copy of the staged package, and builds:
`web` (release), `apk` (debug), `ios-spm` and `ios-pods` (release, no code
signing, then `tool/check_runtime_symbols.sh` on `Runner`), and `ios-sim`
(debug simulator). Build only.

### Release steps

1. Bump `version` in `packages/kineto_runtime/pubspec.yaml`, its podspec, README and
   `example/pubspec.lock`, and in `runtimes/web/package.json`; add the version to
   `CHANGELOG.md`; commit.
2. `scripts/package_flutter.sh --build` and `tool/test_flutter_consumer.sh` on
   a clean checkout of that commit. Read `pub-dry-run.txt`.
3. Record device evidence for each platform (see
   `docs/PLATFORM_SUPPORT.md`): so far the Swift
   and Flutter examples have run on one iPad, and nothing on an Android device.
4. `cd build/dist/flutter/kineto_runtime && GIT_CEILING_DIRECTORIES="$PWD/.." dart pub publish`
   (without the variable, pub sees the staged copy as ignored by this
   repository's Git and finds no files). **A published
   pub.dev version cannot be deleted or replaced**; it can only be retracted
   within seven days. Publish from the staged directory only.

## Android

### What is built

`scripts/package_android.sh` (needs JDK 17 or 21; add `--build` to build the
engine libraries first):

1. strips debug info from the two engine libraries exactly as the Flutter
   package does, and checks them with `tool/check_binary_paths.py`;
2. builds the AAR, sources jar, javadoc jar, POM and Gradle metadata as
   `com.keyvotion.kineto:kineto-runtime:<version>`, with the version from
   `packages/kineto_runtime/pubspec.yaml`, into a local file repository. The
   Gradle build has no task that uploads;
3. checks the AAR holds those same libraries and all notices, and that the POM
   has every element Maven Central requires;
4. with `--sign KEY`: signs each file with GnuPG and writes
   `build/dist/android/central-bundle.zip`, the file to upload.

The Kotlin package stays `app.kineto.runtime`; only the Maven group is
`com.keyvotion.kineto`.

### Consumer checks

`tool/test_android_consumer.sh` creates an app in a temporary directory that
depends on the coordinate, builds it as debug and as release with R8, and checks
that both APKs carry the package's engine libraries, 16 KB aligned. Build only.
With `--keep` the app stays, to install on an emulator. `--central <version>` does
the same against the published package.

### Setup, once

1. An account on <https://central.sonatype.com>. Register the namespace
   `com.keyvotion`, put the verification key it shows in a TXT record on
   `keyvotion.com` itself (no subdomain), and only then press verify: a check that
   comes too early is cached. The namespace covers group IDs below it, such as
   `com.keyvotion.kineto`.
2. A GnuPG key: `gpg --quick-gen-key "<name> <email>" rsa4096 sign 2y`. The name and
   email are public. Publish it with
   `gpg --keyserver keyserver.ubuntu.com --send-keys <fingerprint>`, and keep a backup of
   the key and its passphrase outside this repository.

### Release steps

1. On a clean checkout of the commit to release:
   `scripts/package_android.sh --build --sign <fingerprint>`, then
   `tool/test_android_consumer.sh`. `source_dirty` in `build-info.json` must be `false`.
2. On <https://central.sonatype.com/publishing>, choose *Publish Component* and
   upload `central-bundle.zip`. Central validates it and then waits; at this point it can
   still be dropped.
3. Press *Publish*. **A version on Maven Central can never be changed or
   deleted**; a fix needs a new version.
4. When it is available: `tool/test_android_consumer.sh --central <version>`, then record it below.

## Accounts and setup a release needs

- **GitHub:** write access to `HBrinkman/kineto-runtime` to push the tag and
  create the release; the Swift zip is a release asset.
- **pub.dev:** the Google account that uploaded `kineto_runtime`, ideally a verified publisher for the
  project's domain, which needs DNS verification of that domain.
- **Apple:** none for packaging. Static libraries are not code-signed; apps
  sign them with their own identity. Device testing needs a development team.
- **Android:** none for packaging. Publishing needs the Maven Central account,
  verified namespace and GnuPG key described under [Android](#android).
- **CI:** `.github/workflows/packaging.yml` runs on the `macos-26` GitHub-hosted
  image (Xcode 26.6 by default). To run it on the maintainer's Mac (Xcode 27.1),
  a self-hosted runner with the label `kineto-runtime-build`, dispatch the
  workflow with `local` on. Do that before a release, so both Xcode versions
  have built it.


## Distribution evidence checklist

For each version record registry URL, package version, commit/tag, artifact hash, date checked, fresh-consumer install/build result, platform runtime result and limitations. Separate Flutter pub.dev, Swift GitHub binary/tag, Android distribution and Web integration. A staged package or successful build is not publication or device playback. Update README and platform matrix only when the corresponding evidence exists. No registry or package release action is part of this documentation change.

## Published versions

| Package | Version | Published | Source commit | Archive SHA-256 | Checks |
| --- | --- | --- | --- | --- | --- |
| [Swift package](https://github.com/HBrinkman/kineto-runtime/releases/tag/0.1.0-dev.2) (GitHub release) | 0.1.0-dev.2 | 2026-12-28 | `4dc4b2a` (tag; engine sources of `a7146a4`) | `d84fa729b729035cbbe0af1431db7ec34af58127035db5579702d14278c6a198` | A new package that depends on the tag by URL downloaded the zip with an empty cache and links for device and simulator (build only) |
| [`kineto_runtime`](https://pub.dev/packages/kineto_runtime) (pub.dev) | 0.1.0-dev.2 | 2026-12-28 | `5021dee` | `7293ad67eb1241a0ed4805b1bf049ce3255a50e401bf67b1b7901daf264e4c80` | The downloaded archive has the staged package's files. A new app that depends on it by version builds for web and Android (build only). The same app on the staged package drew and reacted to touch on an Android 16 emulator and in Chromium. iOS: consumer builds of the staged package |
| `kineto_runtime` (pub.dev) | 0.1.0-dev.1 | 2026-11-11 | `57d7f2f` | `3017d42fb63dfee42c49653657f7b2ff7a59e1bc687fd88178c1bb927bc68de9` | Not recorded here |
