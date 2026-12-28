#!/usr/bin/env bash
# Stage the Android library as a Maven Central bundle. Never uploads.
#
#   scripts/package_android.sh [--build] [--out DIR] [--sign KEY]
#
#   --build     build the engine libraries first (scripts/bootstrap.sh android);
#               otherwise they must already be built
#   --out DIR   staging root (default build/dist/android, ignored by Git)
#   --sign KEY  sign every file with this GnuPG key (fingerprint, or a key id)
#               and write the bundle to upload. gpg asks for the passphrase.
#
# Output:
#   DIR/repository/            Maven repository with the AAR, sources, javadoc,
#                              POM and Gradle metadata, unsigned; what
#                              tool/test_android_consumer.sh builds against
#   DIR/central-bundle.zip     only with --sign: the same files plus .asc
#                              signatures and .md5/.sha1 checksums
#   DIR/build-info.json        source commit, toolchain, sha256 of each file
#
# The version is the one in packages/kineto_runtime/pubspec.yaml: all Kineto
# runtime packages share it.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
[ -f "$HOME/.cargo/env" ] && source "$HOME/.cargo/env"

fail() { echo "error: $*" >&2; exit 1; }

OUT="$ROOT/build/dist/android"
BUILD=0
KEY=""
while (($#)); do
  case "$1" in
    --build) BUILD=1 ;;
    --out) OUT="$(mkdir -p "${2:?--out needs a directory}" && cd "$2" && pwd)"; shift ;;
    --sign) KEY="${2:?--sign needs a key}"; shift ;;
    -h | --help) sed -n '2,22p' "$0"; exit 0 ;;
    *) echo "error: unknown argument $1" >&2; exit 2 ;;
  esac
  shift
done
if [[ -n "$KEY" ]]; then
  command -v gpg >/dev/null || fail "--sign needs gpg (brew install gnupg)"
  gpg --list-secret-keys "$KEY" >/dev/null 2>&1 || fail "no secret key for $KEY"
fi
((BUILD)) && scripts/bootstrap.sh android

VERSION="$(sed -nE 's/^version: *([^ ]+)$/\1/p' packages/kineto_runtime/pubspec.yaml)"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] || fail "unexpected version: $VERSION"
MODULE="runtimes/android/KinetoRuntime"
COORDINATE="com/keyvotion/kineto/kineto-runtime/$VERSION"

SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-/opt/homebrew/share/android-commandlinetools}}"
export ANDROID_HOME="$SDK"
NDK="${ANDROID_NDK_HOME:-${ANDROID_NDK_ROOT:-}}"
[[ -n "$NDK" ]] || NDK="$(find "$SDK/ndk" -maxdepth 1 -mindepth 1 -type d | sort -V | tail -n 1)"
STRIP="$(ls "$NDK"/toolchains/llvm/prebuilt/*/bin/llvm-strip 2>/dev/null | head -n 1)" || true
[[ -x "$STRIP" ]] || fail "llvm-strip not found; set ANDROID_NDK_HOME"

# The documentation generator inside the Android Gradle plugin fails on JDK 25.
JAVA="${JAVA_HOME:+$JAVA_HOME/bin/}java"
java_major="$("$JAVA" -version 2>&1 | sed -nE 's/.*version "([0-9]+).*/\1/p')"
[[ "$java_major" == 17 || "$java_major" == 21 ]] || fail "needs JDK 17 or 21, found ${java_major:-none}; set JAVA_HOME"

echo "==> engine libraries, debug info stripped (as in the Flutter package)"
rm -rf "$OUT/jniLibs" "$OUT/repository" "$OUT/signed" "$OUT/central-bundle.zip" "$OUT/build-info.json"
for abi in arm64-v8a x86_64; do
  so="$MODULE/src/main/jniLibs/$abi/libkineto_engine.so"
  [[ -s "$so" ]] || fail "$so missing; run scripts/bootstrap.sh android (or pass --build)"
  mkdir -p "$OUT/jniLibs/$abi"
  "$STRIP" --strip-debug -o "$OUT/jniLibs/$abi/libkineto_engine.so" "$so"
done
python3 -I tool/check_binary_paths.py "$OUT/jniLibs" || fail "a library embeds a build-machine path"

echo "==> AAR, sources, javadoc, POM ($VERSION)"
STAGED="$MODULE/build/kineto-local-maven"
rm -rf "$STAGED"
(cd runtimes/android && ./gradlew --no-daemon --console=plain -q \
  -PkinetoLocalMaven=true "-PkinetoMavenVersion=$VERSION" "-PkinetoMavenJniLibs=$OUT/jniLibs" \
  :KinetoRuntime:publishKinetoLocalTestPublicationToKinetoLocalTestRepository)
mkdir -p "$OUT/repository"
cp -R "$STAGED/." "$OUT/repository/"

COMMIT="$(git rev-parse HEAD)"
DIRTY=false
git diff --quiet HEAD -- engine schema runtimes/android scripts/package_android.sh licenses LICENSE THIRD_PARTY_NOTICES.md || DIRTY=true
python3 -I - "$OUT" "$COORDINATE" "$VERSION" "$COMMIT" "$DIRTY" <<'PY'
import hashlib, io, json, pathlib, subprocess, sys, zipfile
import xml.etree.ElementTree as ET

out, coordinate, version, commit, dirty = pathlib.Path(sys.argv[1]), *sys.argv[2:6]
folder = out / "repository" / coordinate
base = f"kineto-runtime-{version}"
files = {suffix: folder / (base + suffix) for suffix in (".aar", ".pom", ".module", "-sources.jar", "-javadoc.jar")}

def check(ok, message):
    if not ok:
        raise SystemExit(f"error: {message}")

for path in files.values():
    check(path.is_file(), f"not staged: {path.name}")
extra = {p.name for p in folder.iterdir() if p.suffix not in (".md5", ".sha1", ".sha256", ".sha512")} - {p.name for p in files.values()}
check(not extra, f"unexpected files: {sorted(extra)}")

with zipfile.ZipFile(files[".aar"]) as aar:
    libs = {n for n in aar.namelist() if n.endswith(".so")}
    check(libs == {f"jni/{abi}/libkineto_engine.so" for abi in ("arm64-v8a", "x86_64")}, f"native libraries: {sorted(libs)}")
    for name in libs:
        check(aar.read(name) == (out / "jniLibs" / name[4:]).read_bytes(), f"{name} is not the checked library")
    with zipfile.ZipFile(io.BytesIO(aar.read("classes.jar"))) as classes:
        for name in ("LICENSE", "THIRD_PARTY_NOTICES.md", "licenses/RUST_LICENSE_TEXTS.txt", "licenses/rust-crates.tsv"):
            source = pathlib.Path(name).read_bytes()
            check(classes.read("META-INF/kineto/runtime/" + name) == source, f"notice differs: {name}")
with zipfile.ZipFile(files["-sources.jar"]) as jar:
    check(any(n.endswith("app/kineto/runtime/KinetoPlayer.kt") for n in jar.namelist()), "sources jar has no Kotlin sources")
with zipfile.ZipFile(files["-javadoc.jar"]) as jar:
    check(any("KinetoPlayer" in n or "-kineto-player" in n for n in jar.namelist()), "javadoc jar has no page for KinetoPlayer")

ns = {"m": "http://maven.apache.org/POM/4.0.0"}
pom = ET.parse(files[".pom"]).getroot()
for tag in ("groupId", "artifactId", "version", "packaging", "name", "description", "url", "licenses/m:license/m:name",
            "licenses/m:license/m:url", "developers/m:developer/m:name", "scm/m:url", "scm/m:connection", "scm/m:developerConnection"):
    check((pom.findtext("m:" + tag, namespaces=ns) or "").strip(), f"POM has no {tag}")
check(pom.findtext("m:version", namespaces=ns) == version, "POM version differs")

gradle_version = next(line for line in open("runtimes/android/gradle/wrapper/gradle-wrapper.properties") if line.startswith("distributionUrl")).rsplit("/", 1)[1].strip()
info = {
    "coordinate": f"com.keyvotion.kineto:kineto-runtime:{version}",
    "source_commit": commit,
    "source_dirty": dirty == "true",
    "rustc": subprocess.run(["rustc", "--version"], capture_output=True, text=True).stdout.strip(),
    "gradle": gradle_version,
    "files": {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in files.values()},
    "libraries": {p.parent.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted((out / "jniLibs").glob("*/*.so"))},
}
(out / "build-info.json").write_text(json.dumps(info, indent=2, sort_keys=True) + "\n")
print(json.dumps(info, indent=2, sort_keys=True))
PY
echo "==> staged $OUT/repository"

[[ -n "$KEY" ]] || { echo "Not signed: pass --sign KEY for the bundle Maven Central accepts."; exit 0; }

echo "==> signing"
mkdir -p "$OUT/signed/$COORDINATE"
for f in "$OUT/repository/$COORDINATE/"*; do
  case "$f" in *.md5 | *.sha1 | *.sha256 | *.sha512) continue ;; esac
  cp "$f" "$OUT/signed/$COORDINATE/"
  file="$OUT/signed/$COORDINATE/$(basename "$f")"
  # "!" signs with exactly this key: Central does not accept a signing subkey.
  gpg --armor --detach-sign --local-user "${KEY%!}!" --output "$file.asc" "$file"
  gpg --verify "$file.asc" "$file" 2>/dev/null || fail "signature does not verify: $file"
  openssl md5 -r "$file" | cut -d' ' -f1 | tr -d '\n' >"$file.md5"
  openssl sha1 -r "$file" | cut -d' ' -f1 | tr -d '\n' >"$file.sha1"
done
python3 -I tool/deterministic_zip.py --base "$OUT/signed" --output "$OUT/central-bundle.zip" com
echo "==> bundle: $OUT/central-bundle.zip ($(du -h "$OUT/central-bundle.zip" | awk '{print $1}'))"
