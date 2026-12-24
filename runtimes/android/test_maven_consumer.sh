#!/usr/bin/env bash
# Stage the test Maven coordinate or build a detached, unsigned Kotlin app.
# Supply an unpacked public export with the two engine libraries and an
# isolated GRADLE_USER_HOME containing the pinned wrapper and build dependencies.
#
# Usage:
#   test_maven_consumer.sh stage EXPORT
#   test_maven_consumer.sh consume EXPORT NEW_WORK_DIR [--missing-coordinate | --online]
#
# Stage and consume default to offline. --missing-coordinate uses a fresh empty
# file repository. --online can warm public build dependencies in a separate
# disposable consumer. Only use fresh work directories outside either source
# tree. No task installs or launches the app.

set -euo pipefail

fail() { echo "error: $*" >&2; exit 1; }
usage() { sed -n '2,13p' "$0"; }
# The suffix keeps command substitution from trimming part of a path.
physical_dir() (
  cd -P -- "$1" || exit
  printf '%s.' "$PWD"
)

if [[ ${1:-} == --help || ${1:-} == -h ]]; then usage; exit 0; fi
if (($# < 2)); then usage >&2; exit 2; fi

action="$1"
export_dir="$(physical_dir "$2")"
export_dir="${export_dir%.}"
shift 2
root="$(physical_dir "$(dirname "${BASH_SOURCE[0]}")/../..")"
root="${root%.}"
android="$export_dir/runtimes/android"
[[ -x "$android/gradlew" && -f "$android/KinetoRuntime/build.gradle.kts" ]] ||
  fail "expected an Android source export at $export_dir"
if git -C "$export_dir" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  fail "use a detached source export outside a Git working tree"
fi

: "${GRADLE_USER_HOME:?set GRADLE_USER_HOME to the isolated, seeded Gradle home}"
GRADLE_USER_HOME="$(physical_dir "$GRADLE_USER_HOME")"
GRADLE_USER_HOME="${GRADLE_USER_HOME%.}"
export GRADLE_USER_HOME
case "$GRADLE_USER_HOME/" in
  "$root/"* | "$export_dir/"* | "${HOME:-}/.gradle/"*) fail "Gradle home must be isolated from source trees and the default cache" ;;
esac
mkdir -p "$GRADLE_USER_HOME/jvm-home"

gradle() {
  local project="$1"
  shift
  (cd "$project" && ./gradlew --no-daemon --console=plain --no-build-cache --max-workers=2 --info \
    -Pandroid.builder.sdkDownload=false -Porg.gradle.java.installations.auto-download=false \
    "-Duser.home=$GRADLE_USER_HOME/jvm-home" "$@")
}

repository="$android/KinetoRuntime/build/kineto-local-maven"
coordinate_dir="invalid/kineto/kineto-runtime/0.0.0-local"
case "$action" in
  stage)
    (($# == 0)) || fail "stage takes only the export path"
    [[ ! -e "$repository" && ! -L "$repository" ]] || fail "staging repository already exists: $repository"
    gradle "$android" --offline -PkinetoLocalMaven=true \
      :KinetoRuntime:publishKinetoLocalTestPublicationToKinetoLocalTestRepository
    echo "staged: $repository"
    exit 0
    ;;
  consume)
    (($# == 1 || $# == 2)) || fail "consume takes an export and a new work directory"
    ;;
  *) fail "unknown action: $action" ;;
esac

option="${2:-}"
case "$option" in
  "" | --missing-coordinate | --online) ;;
  *) fail "unknown consumer option: $option" ;;
esac
work="$1"
[[ "$work" == /* ]] || work="$PWD/$work"
work_name="${work##*/}"
[[ -n "$work_name" && "$work_name" != . && "$work_name" != .. ]] || fail "expected a new work directory"
work_parent="$(physical_dir "${work%/*}/")"
work="${work_parent%.}/$work_name"
work_parent="${work_parent%.}"
case "$work/" in
  "$root/"* | "$export_dir/"*) fail "consumer must be outside both source trees" ;;
esac
if git -C "$work_parent" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  fail "consumer must be outside a Git working tree"
fi
mkdir "$work" || fail "consumer work directory must be new: $work"
mkdir -p "$work/gradle/wrapper" "$work/src/main/java/app/kineto/mavenconsumer"
cp "$android/gradlew" "$work/gradlew"
cp "$android/gradle/wrapper/gradle-wrapper.jar" "$android/gradle/wrapper/gradle-wrapper.properties" \
  "$work/gradle/wrapper/"

if [[ "$option" == --missing-coordinate ]]; then
  mkdir "$work/repository"
else
  [[ -f "$repository/$coordinate_dir/kineto-runtime-0.0.0-local.module" ]] ||
    fail "local staging metadata is missing: $repository"
  links="$(find -P "$repository" -type l -print -quit)"
  [[ -z "$links" ]] || fail "local staging repository contains a symlink: $links"
  cp -R "$repository" "$work/repository"
fi

cat >"$work/settings.gradle.kts" <<'EOF'
pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        exclusiveContent {
            forRepository {
                maven {
                    name = "KinetoLocalTest"
                    url = rootDir.resolve("repository").toURI()
                    metadataSources {
                        gradleMetadata()
                        mavenPom()
                    }
                }
            }
            filter { includeGroup("invalid.kineto") }
        }
        google()
        mavenCentral()
    }
}

rootProject.name = "kineto-maven-consumer"
EOF

cat >"$work/build.gradle.kts" <<'EOF'
import java.security.MessageDigest
import org.gradle.api.artifacts.component.ModuleComponentIdentifier
import org.gradle.api.artifacts.component.ProjectComponentIdentifier
import org.gradle.api.artifacts.result.ResolvedDependencyResult

plugins {
    id("com.android.application") version "9.0.1"
}

android {
    namespace = "app.kineto.mavenconsumer"
    compileSdk = 36

    defaultConfig {
        applicationId = "app.kineto.mavenconsumer"
        minSdk = 24
        targetSdk = 36
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    buildTypes {
        release { isMinifyEnabled = false }
    }
    packaging {
        jniLibs.useLegacyPackaging = false
    }
}
kotlin {
    compilerOptions {
        jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17
    }
}

dependencies {
    implementation("invalid.kineto:kineto-runtime:0.0.0-local")
}

tasks.register("verifyKinetoMavenResolution") {
    doLast {
        val incoming = configurations.getByName("releaseRuntimeClasspath").incoming
        val artifact = incoming.artifactView {
            componentFilter {
                it is ModuleComponentIdentifier && it.group == "invalid.kineto"
            }
        }.artifacts.artifacts.single()
        val module = artifact.id.componentIdentifier as ModuleComponentIdentifier
        check(module.group == "invalid.kineto" && module.module == "kineto-runtime" && module.version == "0.0.0-local")
        val resolution = incoming.resolutionResult
        val root = resolution.rootComponent.get()
        check(resolution.allComponents.none { it.id is ProjectComponentIdentifier && it.id != root.id })
        val dependency = root.dependencies.filterIsInstance<ResolvedDependencyResult>().single {
            it.selected.id == module
        }
        check(dependency.selected.dependencies.filterIsInstance<ResolvedDependencyResult>().any {
            val id = it.selected.id as? ModuleComponentIdentifier
            id?.group == "org.jetbrains.kotlin" && id.module == "kotlin-stdlib"
        }) { "The runtime's published variant must resolve its Kotlin standard library dependency" }

        val staged = layout.projectDirectory.file(
            "repository/invalid/kineto/kineto-runtime/0.0.0-local/kineto-runtime-0.0.0-local.aar"
        ).asFile
        val actual = artifact.file.readBytes()
        check(actual.contentEquals(staged.readBytes())) { "Resolved AAR differs from the relocated Maven artifact" }
        val sha = MessageDigest.getInstance("SHA-256").digest(actual).joinToString("") { "%02x".format(it) }
        println("Resolved ${module.displayName} AAR SHA-256 $sha via the exclusive file repository")
        dependency.selected.dependencies.filterIsInstance<ResolvedDependencyResult>().forEach {
            println("Runtime dependency ${module.displayName} -> ${it.selected.id.displayName}")
        }
    }
}
EOF

cat >"$work/src/main/AndroidManifest.xml" <<'EOF'
<manifest xmlns:android="http://schemas.android.com/apk/res/android">
    <application android:label="Kineto Maven Consumer">
        <activity android:name=".MainActivity" android:exported="false" />
    </application>
</manifest>
EOF

cat >"$work/src/main/java/app/kineto/mavenconsumer/MainActivity.kt" <<'EOF'
package app.kineto.mavenconsumer

import android.app.Activity
import android.os.Bundle
import app.kineto.runtime.KinetoPlayer
import app.kineto.runtime.KinetoPlayerView

class MainActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val view = KinetoPlayerView(this)
        view.onFrame = { observe(view.player) }
        view.onPointerEvent = { event, count -> title = "${event.name} ($count)" }
        setContentView(view)
    }

    private fun observe(player: KinetoPlayer?) {
        if (player != null && !player.isClosed) {
            title = player.activeState("default") ?: "Kineto"
        }
    }
}
EOF

if [[ "$option" == --missing-coordinate ]]; then
  gradle "$work" --offline :verifyKinetoMavenResolution
  fail "the coordinate resolved from an empty repository"
fi

if [[ "$option" == --online ]]; then
  gradle "$work" :verifyKinetoMavenResolution :assembleRelease
else
  gradle "$work" --offline :verifyKinetoMavenResolution :assembleRelease
fi

apks=("$work"/build/outputs/apk/release/*-unsigned.apk)
[[ ${#apks[@]} -eq 1 && -f "${apks[0]}" ]] || fail "expected one unsigned release APK"
apk="${apks[0]}"
aar="$work/repository/$coordinate_dir/kineto-runtime-0.0.0-local.aar"
python3 -I - "$aar" "$apk" <<'PY'
import io
import sys
import zipfile

with zipfile.ZipFile(sys.argv[1]) as aar, zipfile.ZipFile(sys.argv[2]) as apk:
    if len(set(apk.namelist())) != len(apk.namelist()):
        raise SystemExit("APK contains duplicate entries")
    if "classes.dex" not in apk.namelist():
        raise SystemExit("APK is missing classes.dex")
    expected = {f"lib/{abi}/libkineto_engine.so" for abi in ("arm64-v8a", "x86_64")}
    if {name for name in apk.namelist() if name.startswith("lib/") and name.endswith(".so")} != expected:
        raise SystemExit("APK native library set differs from the two supported Kineto ABIs")
    for name in sorted(expected):
        if apk.getinfo(name).compress_type != zipfile.ZIP_STORED or apk.read(name) != aar.read("jni/" + name[4:]):
            raise SystemExit(f"APK library is compressed or differs from the staged AAR: {name}")
    with zipfile.ZipFile(io.BytesIO(aar.read("classes.jar"))) as classes:
        for relative in ("LICENSE", "THIRD_PARTY_NOTICES.md", "licenses/RUST_LICENSE_TEXTS.txt", "licenses/rust-crates.tsv"):
            name = "META-INF/kineto/runtime/" + relative
            if apk.read(name) != classes.read(name):
                raise SystemExit(f"APK notice differs from the staged AAR: {name}")
print("APK contains both unchanged stored JNI libraries and all four unchanged notices")
PY
sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
[[ -n "$sdk" ]] || fail "set ANDROID_HOME for APK alignment verification"
"$sdk/build-tools/36.0.0/zipalign" -c -P 16 4 "$apk"
echo "built: $apk"
