#!/usr/bin/env bash
# Build fresh, throwaway Swift packages that consume the Kineto runtime the
# way an app would, for iOS device and iOS simulator. Build and link only:
# nothing is installed on or launched in a device or simulator.
#
#   tool/test_swift_consumer.sh [--zip PATH | --prebuilt-only STAGE]
#                               [--keep] [--device-only | --simulator-only]
#
# Consumers (each in a new temporary directory, outside the repository):
#   source  `.package(path: <repo>)` on the root Package.swift, product
#           KinetoRuntime, Swift API (KinetoPlayer).
#   zip     `.binaryTarget(path: KinetoRuntimeC.xcframework.zip)` with a
#           copy of the distribution zip (default build/dist/swift), C ABI
#           only. This is what a `binaryTarget(url:checksum:)` resolves to
#           after download, so it checks the zip's layout and contents.
#   prebuilt-only  detached SDK and Consumer siblings, linked via a relative
#           local package dependency. STAGE is the stage/ output of
#           scripts/package_swift.sh. No source or zip fallback is used.
#
# Each builds its test bundle with `xcodebuild build-for-testing`, which links
# the static libraries into a loadable binary, for generic/platform=iOS and
# generic/platform=iOS Simulator. The script then checks the linked binary
# defines the C ABI the Flutter plugin resolves with dlsym.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ZIP="$ROOT/build/dist/swift/KinetoRuntimeC.xcframework.zip"
ZIP_SPECIFIED=0
PREBUILT=""
KEEP=0
DESTS=("iOS" "iOS Simulator")
SWIFT_ROOT="runtimes/swift/KinetoRuntime"
XCFRAMEWORK="KinetoRuntimeC.xcframework"
PREBUILT_FILES=(
  "$XCFRAMEWORK/Info.plist"
  "$XCFRAMEWORK/ios-arm64/libkineto_engine.a"
  "$XCFRAMEWORK/ios-arm64/Headers/kineto_engine.h"
  "$XCFRAMEWORK/ios-arm64/Headers/module.modulemap"
  "$XCFRAMEWORK/ios-arm64_x86_64-simulator/libkineto_engine_sim.a"
  "$XCFRAMEWORK/ios-arm64_x86_64-simulator/Headers/kineto_engine.h"
  "$XCFRAMEWORK/ios-arm64_x86_64-simulator/Headers/module.modulemap"
  LICENSE THIRD_PARTY_NOTICES.md licenses/RUST_LICENSE_TEXTS.txt licenses/rust-crates.tsv
)

usage_error() { echo "error: $*" >&2; exit 2; }
fail() { echo "FAIL: $*" >&2; exit 1; }

while (($#)); do
  case "$1" in
    --keep) KEEP=1 ;;
    --device-only) DESTS=("iOS") ;;
    --simulator-only) DESTS=("iOS Simulator") ;;
    --zip | --prebuilt-only)
      [[ $# -ge 2 && -n "$2" && "$2" != --* ]] || usage_error "$1 requires a path"
      if [[ "$1" == --zip ]]; then
        ZIP="$2"
        ZIP_SPECIFIED=1
      else
        PREBUILT="$2"
      fi
      shift ;;
    -h | --help) sed -n '2,23p' "$0"; exit 0 ;;
    *) usage_error "unknown argument $1" ;;
  esac
  shift
done

validate_prebuilt() {
  local path kind link
  PREBUILT="$(python3 -I -c 'import os, sys; print(os.path.abspath(sys.argv[1]))' "$PREBUILT")"
  [[ ! -L "$PREBUILT" ]] || fail "prebuilt stage must not be a symlink"
  [[ -d "$PREBUILT" ]] || fail "prebuilt stage directory missing: $PREBUILT"
  link="$(find "$PREBUILT" -type l -print -quit)"
  [[ -z "$link" ]] || fail "symlink in prebuilt stage: ${link#"$PREBUILT"/}"
  for path in "${PREBUILT_FILES[@]}"; do
    case "$path" in
      *.a) kind=archive ;;
      */Headers/*) kind="header or module map" ;;
      *.plist) kind=plist ;;
      *) kind=notice ;;
    esac
    [[ -f "$PREBUILT/$path" && -s "$PREBUILT/$path" ]] || fail "missing or empty staged $kind: $path"
  done
  # The verifier uses paths from this plist. Require the producer's two fixed slices first.
  python3 -I - "$PREBUILT/$XCFRAMEWORK/Info.plist" <<'PY'
import plistlib
import sys

expected = {
    ("ios-arm64", "libkineto_engine.a", "Headers", "ios", None, ("arm64",)),
    ("ios-arm64_x86_64-simulator", "libkineto_engine_sim.a", "Headers", "ios", "simulator", ("arm64", "x86_64")),
}
fields = {
    "LibraryIdentifier", "LibraryPath", "HeadersPath", "BinaryPath",
    "SupportedPlatform", "SupportedPlatformVariant", "SupportedArchitectures",
}
try:
    with open(sys.argv[1], "rb") as file:
        libraries = plistlib.load(file)["AvailableLibraries"]
    if not isinstance(libraries, list) or any(not isinstance(lib, dict) for lib in libraries):
        raise ValueError("unexpected slice records")
    for lib in libraries:
        if lib.keys() - fields:
            raise SystemExit("FAIL: unsupported staged XCFramework slice metadata")
        if not isinstance(lib["SupportedArchitectures"], list):
            raise ValueError("unexpected architectures")
    actual = {
        (lib["LibraryIdentifier"], lib["LibraryPath"], lib["HeadersPath"],
         lib["SupportedPlatform"], lib.get("SupportedPlatformVariant"),
         tuple(sorted(lib["SupportedArchitectures"])))
        for lib in libraries
    }
    if len(libraries) != len(expected) or actual != expected:
        raise ValueError("unexpected slices")
    for lib in libraries:
        if "BinaryPath" in lib and lib["BinaryPath"] != lib["LibraryPath"]:
            raise SystemExit(f"FAIL: invalid staged XCFramework BinaryPath for {lib['LibraryIdentifier']}")
except (OSError, KeyError, TypeError, ValueError, AttributeError, plistlib.InvalidFileException):
    raise SystemExit("FAIL: invalid staged XCFramework slice declarations")
PY
  "$ROOT/tool/verify_xcframework.sh" "$PREBUILT/$XCFRAMEWORK"
}

if [[ -n "$PREBUILT" ]]; then
  ((ZIP_SPECIFIED == 0)) || usage_error "--prebuilt-only cannot be combined with --zip"
  validate_prebuilt
elif ((ZIP_SPECIFIED)); then
  ZIP="$(cd "$(dirname "$ZIP")" && pwd)/$(basename "$ZIP")"
fi

WORK="$(mktemp -d "${TMPDIR:-/tmp}/kineto-swift-consumer.XXXXXX")"
# Kept on failure (and with --keep) so the logs and products can be read.
cleanup() { if (($? == 0 && KEEP == 0)); then rm -rf "$WORK"; else echo "work directory kept: $WORK" >&2; fi; }
trap cleanup EXIT
FIXTURE="$SWIFT_ROOT/Tests/KinetoRuntimeTests/Fixtures/pointer_binding.kvk"

check_linked_symbols() {
  local bin="$1" arch="${2:-}" defined symbol symbol_type=""
  if [[ -n "$arch" ]]; then
    defined="$(nm -arch "$arch" -gU "$bin")" || fail "cannot read symbols in $bin ($arch)"
    symbol_type="T "
  else
    defined="$(nm -gU "$bin" 2>/dev/null)"
  fi
  for symbol in _kineto_load _kineto_advance _kineto_render _kineto_destroy; do
    grep -q " ${symbol_type}${symbol}\$" <<<"$defined" || fail "$symbol not linked into $bin${arch:+ ($arch)}"
  done
}

build() {
  local dir="$1" scheme="$2" dest="$3" bundle="${4:-}"
  local derived="$WORK/derived-$scheme-${dest//[^A-Za-z]/}"
  if [[ -n "$bundle" ]]; then
    set -- -disableAutomaticPackageResolution -skipPackageUpdates
  else
    set --
  fi
  echo "==> $scheme: build-for-testing ($dest)"
  (cd "$dir" && xcodebuild -quiet build-for-testing \
    -scheme "$scheme" \
    -destination "generic/platform=$dest" \
    -derivedDataPath "$derived" \
    "$@" CODE_SIGNING_ALLOWED=NO) >"$derived.log" 2>&1 || {
    tail -40 "$derived.log" >&2
    echo "FAIL: $scheme ($dest); full log $derived.log" >&2
    exit 1
  }
  local bin
  if [[ -n "$bundle" ]]; then
    bin="$(find "$derived/Build/Products" -path "*/$bundle.xctest/$bundle" -type f -perm -u+x)"
    [[ -n "$bin" && "$bin" != *$'\n'* ]] || fail "expected one linked $bundle executable in $derived"
  else
    bin="$(find "$derived/Build/Products" -path '*.xctest/*' -type f -perm -u+x ! -name '*.dylib' | head -n 1)"
    [[ -n "$bin" ]] || fail "no linked test bundle in $derived"
  fi
  local archs
  archs="$(lipo -archs "$bin")"
  if [[ -n "$bundle" ]]; then
    local expected actual arch
    local -a linked_archs
    case "$dest" in
      iOS) expected=arm64 ;;
      'iOS Simulator') expected='arm64 x86_64' ;;
      *) fail "unexpected prebuilt destination: $dest" ;;
    esac
    [[ -n "$archs" && "$archs" != *$'\n'* ]] || fail "invalid architectures for $bin"
    read -r -a linked_archs <<<"$archs"
    actual="$(printf '%s\n' "${linked_archs[@]}" | LC_ALL=C sort | paste -sd ' ' -)"
    [[ "$actual" == "$expected" ]] || fail "$bundle ($dest) architectures [$actual], expected [$expected]"
    for arch in "${linked_archs[@]}"; do
      check_linked_symbols "$bin" "$arch"
      echo "ok  $bundle  $dest  $arch  four defined C ABI symbols"
    done
  else
    check_linked_symbols "$bin"
  fi
  echo "ok  $scheme  $dest  $archs  $(basename "$bin")"
}

write_consumer() {
  local dir="$1" sdk_path="$2" fixture="$3"
  mkdir -p "$dir/Sources/Consumer" "$dir/Tests/ConsumerTests"
  cp "$fixture" "$dir/Tests/ConsumerTests/pointer_binding.kvk"
  cat >"$dir/Package.swift" <<EOF
// swift-tools-version: 5.10
import PackageDescription
let package = Package(
    name: "Consumer",
    platforms: [.iOS(.v15)],
    products: [.library(name: "Consumer", targets: ["Consumer"])],
    dependencies: [.package(name: "KinetoRuntime", path: "$sdk_path")],
    targets: [
        .target(name: "Consumer", dependencies: [.product(name: "KinetoRuntime", package: "KinetoRuntime")]),
        .testTarget(name: "ConsumerTests", dependencies: ["Consumer"], resources: [.copy("pointer_binding.kvk")]),
    ]
)
EOF
  cat >"$dir/Sources/Consumer/Consumer.swift" <<'EOF'
import Foundation
import KinetoRuntime
import UIKit

public enum Consumer {
    public static func load(_ data: Data) throws -> (machines: Int, controller: UIViewController) {
        let player = try KinetoPlayer(data: data)
        try player.advance(1.0 / 60.0)
        return (player.stateMachines().count, KinetoPlayerViewController(player: player))
    }
}
EOF
  cat >"$dir/Tests/ConsumerTests/ConsumerTests.swift" <<'EOF'
import Consumer
import XCTest

final class ConsumerTests: XCTestCase {
    func testLoadsFixture() throws {
        let url = try XCTUnwrap(Bundle.module.url(forResource: "pointer_binding", withExtension: "kvk"))
        let result = try Consumer.load(Data(contentsOf: url))
        XCTAssertGreaterThan(result.machines, 0)
    }
}
EOF
}

assemble_prebuilt_sdk() {
  local sdk="$1" path dest digest staged_digest
  # Copy only tracked Swift source, tests and resources from the producer checkout.
  git -C "$ROOT" ls-files -z --error-unmatch -- Package.swift \
    "$SWIFT_ROOT/Sources/KinetoRuntime" "$SWIFT_ROOT/Tests/KinetoRuntimeTests" >"$WORK/sdk-files"
  while IFS= read -r -d '' path; do
    [[ -f "$ROOT/$path" && ! -L "$ROOT/$path" ]] || fail "invalid Swift SDK input: $path"
    mkdir -p "$sdk/$(dirname "$path")"
    cp "$ROOT/$path" "$sdk/$path"
  done <"$WORK/sdk-files"

  for path in "${PREBUILT_FILES[@]}"; do
    case "$path" in
      "$XCFRAMEWORK"/*) dest="$sdk/$SWIFT_ROOT/Artifacts/$path" ;;
      *) dest="$sdk/$path" ;;
    esac
    mkdir -p "$(dirname "$dest")"
    cp "$PREBUILT/$path" "$dest"
    if [[ "$path" == *.a ]]; then
      digest="$(shasum -a 256 <"$dest")"
      staged_digest="$(shasum -a 256 <"$PREBUILT/$path")"
      [[ "$digest" == "$staged_digest" ]] || fail "detached archive differs: $path"
      echo "ok  detached archive SHA-256 ${digest%% *}  $path"
    fi
  done
}

if [[ -n "$PREBUILT" ]]; then
  echo "==> mode: prebuilt-only (link only)"
  assemble_prebuilt_sdk "$WORK/SDK"
  write_consumer "$WORK/Consumer" ../SDK "$WORK/SDK/$FIXTURE"
  for dest in "${DESTS[@]}"; do
    build "$WORK/Consumer" Consumer "$dest" ConsumerTests
  done
  echo "OK: prebuilt Swift consumer linked for ${DESTS[*]} (build-for-testing only)"
  exit 0
fi

# --- source: root manifest by local path -----------------------------------
write_consumer "$WORK/source" "$ROOT" "$ROOT/$FIXTURE"

# --- zip: the distribution artifact as a binary target ----------------------
if [[ -f "$ZIP" ]]; then
  mkdir -p "$WORK/zip/Sources/ZipConsumer" "$WORK/zip/Tests/ZipConsumerTests"
  cp "$ZIP" "$WORK/zip/KinetoRuntimeC.xcframework.zip"
  cat >"$WORK/zip/Package.swift" <<'EOF'
// swift-tools-version: 5.10
import PackageDescription
let package = Package(
    name: "ZipConsumer",
    platforms: [.iOS(.v15)],
    products: [.library(name: "ZipConsumer", targets: ["ZipConsumer"])],
    targets: [
        .binaryTarget(name: "KinetoRuntimeC", path: "KinetoRuntimeC.xcframework.zip"),
        .target(
            name: "ZipConsumer",
            dependencies: ["KinetoRuntimeC"],
            linkerSettings: [.linkedFramework("Metal"), .linkedFramework("QuartzCore")]
        ),
        .testTarget(name: "ZipConsumerTests", dependencies: ["ZipConsumer"]),
    ]
)
EOF
  cat >"$WORK/zip/Sources/ZipConsumer/ZipConsumer.swift" <<'EOF'
import KinetoRuntimeC

public enum ZipConsumer {
    /// Loads bytes through the raw C ABI; false when the engine rejects them.
    public static func load(_ bytes: [UInt8]) -> Bool {
        var status = KinetoStatus_Ok
        let handle = bytes.withUnsafeBufferPointer { buffer in
            kineto_load(buffer.baseAddress, UInt(buffer.count), &status)
        }
        guard let handle else { return false }
        _ = kineto_advance(handle, 0.016)
        kineto_destroy(handle)
        return status == KinetoStatus_Ok
    }

    public static func render(_ handle: OpaquePointer, _ surface: UnsafeMutableRawPointer) -> KinetoStatus {
        kineto_render(handle, surface)
    }
}
EOF
  cat >"$WORK/zip/Tests/ZipConsumerTests/ZipConsumerTests.swift" <<'EOF'
import XCTest
import ZipConsumer

final class ZipConsumerTests: XCTestCase {
    func testRejectsGarbage() { XCTAssertFalse(ZipConsumer.load([0, 1, 2])) }
}
EOF
else
  echo "warning: $ZIP not found; run scripts/package_swift.sh first. Skipping the zip consumer." >&2
fi

for dest in "${DESTS[@]}"; do
  build "$WORK/source" Consumer "$dest"
  [[ -d "$WORK/zip" ]] && build "$WORK/zip" ZipConsumer "$dest"
done

if [[ -d "$WORK/zip" ]]; then
  # The zip's notices must survive extraction next to the XCFramework.
  extracted="$(find "$WORK" -path '*/artifacts/*' -name THIRD_PARTY_NOTICES.md | head -n 1)"
  if [[ -n "$extracted" ]]; then
    echo "ok  notices extracted with the binary: $(ls "$(dirname "$extracted")" | tr '\n' ' ')"
  else
    echo "note: SwiftPM did not keep the zip's notice files in its artifacts directory" >&2
  fi
fi

echo "OK: Swift consumers build and link for device and simulator (build only; nothing was run)"
