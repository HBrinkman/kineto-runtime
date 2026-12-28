#!/usr/bin/env bash
# Create a brand-new Android app outside the repository that depends on the
# Kineto runtime by Maven coordinate, and build it: debug, and release with R8
# (minified), which is where a library with missing keep rules breaks. Build
# only: nothing is installed or launched.
#
#   tool/test_android_consumer.sh [--repository DIR | --central VERSION] [--keep]
#
#   --repository DIR   staged Maven repository (default
#                      build/dist/android/repository)
#   --central VERSION  the published package, downloaded from Maven Central
#   --keep             keep the temporary app and print its path
#
# Checks that both APKs carry the two engine libraries, 16 KB aligned, with the
# code, data and exports of the package's AAR. The app plays a sample .kvk, so a kept APK can be
# installed on an emulator to see it draw.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
fail() { echo "error: $*" >&2; exit 1; }
REPO="$ROOT/build/dist/android/repository"
CENTRAL=""
KEEP=0
while (($#)); do
  case "$1" in
    --repository) REPO="$(cd "${2:?}" && pwd -P)"; shift ;;
    --central) CENTRAL="${2:?--central needs a version}"; shift ;;
    --keep) KEEP=1 ;;
    -h | --help) sed -n '2,18p' "$0"; exit 0 ;;
    *) echo "error: unknown argument $1" >&2; exit 2 ;;
  esac
  shift
done
SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-/opt/homebrew/share/android-commandlinetools}}"
export ANDROID_HOME="$SDK"

WORK="$(mktemp -d "${TMPDIR:-/tmp}/kineto-android-consumer.XXXXXX")"
((KEEP)) || trap 'rm -rf -- "$WORK"' EXIT

if [[ -n "$CENTRAL" ]]; then
  VERSION="$CENTRAL"
  SOURCE='mavenCentral()'
else
  poms=("$REPO"/com/keyvotion/kineto/kineto-runtime/*/*.pom)
  [[ ${#poms[@]} -eq 1 && -f "${poms[0]}" ]] || fail "expected one staged version in $REPO (run scripts/package_android.sh)"
  VERSION="$(basename "$(dirname "${poms[0]}")")"
  cp -R "$REPO" "$WORK/repository"
  SOURCE='maven { url = rootDir.resolve("repository").toURI() }'
fi

APP="$WORK/app"
mkdir -p "$APP/gradle/wrapper" "$APP/src/main/java/com/example/consumer" "$APP/src/main/assets"
[[ -z "$CENTRAL" ]] && mv "$WORK/repository" "$APP/repository"
cp "$ROOT/runtimes/android/gradlew" "$APP/"
cp "$ROOT/runtimes/android/gradle/wrapper/"* "$APP/gradle/wrapper/"
cp "$ROOT/packages/kineto_runtime/example/assets/sample.kvk" "$APP/src/main/assets/"

cat >"$APP/settings.gradle.kts" <<GRADLE
pluginManagement { repositories { google(); mavenCentral(); gradlePluginPortal() } }
dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        exclusiveContent {
            forRepository { $SOURCE }
            filter { includeGroup("com.keyvotion.kineto") }
        }
        google()
        mavenCentral()
    }
}
rootProject.name = "consumer"
GRADLE
cat >"$APP/build.gradle.kts" <<GRADLE
plugins { id("com.android.application") version "9.0.1" }

android {
    namespace = "com.example.consumer"
    compileSdk = 36
    defaultConfig {
        applicationId = "com.example.consumer"
        minSdk = 24
        targetSdk = 36
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"))
            signingConfig = signingConfigs.getByName("debug")
        }
    }
}

dependencies { implementation("com.keyvotion.kineto:kineto-runtime:$VERSION") }

tasks.register("printKinetoAar") {
    val aars = configurations.named("releaseRuntimeClasspath").map { c ->
        c.incoming.artifactView { componentFilter { it.displayName.startsWith("com.keyvotion.kineto:") } }.files
    }
    doLast { println("AAR " + aars.get().single { it.extension == "aar" }) }
}
GRADLE

cat >"$APP/src/main/AndroidManifest.xml" <<'XML'
<manifest xmlns:android="http://schemas.android.com/apk/res/android">
    <application android:label="Kineto consumer">
        <activity android:name=".MainActivity" android:exported="true">
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity>
    </application>
</manifest>
XML
cat >"$APP/src/main/java/com/example/consumer/MainActivity.kt" <<'KT'
package com.example.consumer

import android.app.Activity
import android.os.Bundle
import android.util.Log
import app.kineto.runtime.KinetoPlayer
import app.kineto.runtime.KinetoPlayerView

class MainActivity : Activity() {
    private lateinit var player: KinetoPlayer
    private lateinit var view: KinetoPlayerView

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        player = KinetoPlayer.loadAsset(this, "sample.kvk")
        view = KinetoPlayerView(this)
        var frames = 0
        view.onFrame = { if (++frames == 60) Log.i("KinetoConsumer", "drew 60 frames") }
        view.onError = { Log.e("KinetoConsumer", "failed: $it") }
        view.player = player
        setContentView(view)
    }

    override fun onDestroy() {
        view.player = null
        player.close()
        super.onDestroy()
    }
}
KT

echo "==> building an app on com.keyvotion.kineto:kineto-runtime:$VERSION ($([[ -n "$CENTRAL" ]] && echo "Maven Central" || echo "staged repository"))"
log="$WORK/gradle.log"
(cd "$APP" && ./gradlew --no-daemon --console=plain :printKinetoAar :assembleDebug :assembleRelease) >"$log" 2>&1 ||
  { tail -60 "$log" >&2; fail "consumer build failed"; }
AAR="$(sed -n 's/^AAR //p' "$log")"
[[ -f "$AAR" ]] || fail "could not find the resolved AAR"

for type in debug release; do
  apk="$APP/build/outputs/apk/$type/app-$type.apk"
  [[ -f "$apk" ]] || apk="$(ls "$APP/build/outputs/apk/$type/"*.apk)"
  python3 -I - "$AAR" "$apk" <<'PY'
import struct, sys, zipfile

def loaded(elf):
    """Sections the device loads. The app's build strips the symbol table when an
    NDK is installed, so whole files may differ; these may not."""
    offset, = struct.unpack_from("<Q", elf, 40)
    size, count, names = struct.unpack_from("<HHH", elf, 58)
    headers = [struct.unpack_from("<IIQQQQ", elf, offset + i * size) for i in range(count)]
    strings = headers[names][4]
    out = {}
    for name, kind, flags, _, start, length in headers:
        if flags & 2 and kind != 8:  # SHF_ALLOC, not SHT_NOBITS
            label = elf[strings + name : elf.index(b"\0", strings + name)].decode()
            out[label] = elf[start : start + length]
    return out

with zipfile.ZipFile(sys.argv[1]) as aar, zipfile.ZipFile(sys.argv[2]) as apk:
    libs = {n for n in apk.namelist() if n.endswith("libkineto_engine.so")}
    if libs != {"lib/arm64-v8a/libkineto_engine.so", "lib/x86_64/libkineto_engine.so"}:
        raise SystemExit(f"error: engine libraries in the APK: {sorted(libs)}")
    for name in libs:
        got, want = loaded(apk.read(name)), loaded(aar.read("jni/" + name[4:]))
        if not {".text", ".rodata", ".dynsym"} <= want.keys():
            raise SystemExit(f"error: cannot read the sections of {name}")
        if got != want:
            raise SystemExit(f"error: {name} differs from the package")
PY
  "$SDK/build-tools/36.0.0/zipalign" -c -P 16 4 "$apk" >/dev/null || fail "$type APK is not 16 KB aligned"
  echo "ok  $type  $(du -h "$apk" | awk '{print $1}')  $apk"
done
((KEEP)) && echo "kept: $APP"
echo "OK: a new app builds against the package (debug, and release with R8)"
