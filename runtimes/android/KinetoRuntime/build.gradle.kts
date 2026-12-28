import java.io.File
import java.nio.file.Files
import java.nio.file.LinkOption
import javax.inject.Inject
import org.gradle.api.DefaultTask
import org.gradle.api.file.ConfigurableFileCollection
import org.gradle.api.file.DirectoryProperty
import org.gradle.api.file.FileSystemOperations
import org.gradle.api.publish.PublishingExtension
import org.gradle.api.publish.maven.MavenPublication
import org.gradle.api.publish.maven.tasks.PublishToMavenLocal
import org.gradle.api.publish.maven.tasks.PublishToMavenRepository
import org.gradle.api.tasks.InputFiles
import org.gradle.api.tasks.OutputDirectory
import org.gradle.api.tasks.PathSensitive
import org.gradle.api.tasks.PathSensitivity
import org.gradle.api.tasks.TaskAction

plugins {
    id("com.android.library")
}

// Fixtures live where the other runtimes read them, addressed by repo-relative
// path in runtime_fixtures.json. They are copied, not moved, so Android runs the
// same bytes and the same expectations as the wasm parity runner.
val repoRoot = rootDir.resolve("../..").canonicalFile
val parityAssetsDir = layout.buildDirectory.dir("generated/parityAssets")
val copyParityAssets = tasks.register<Copy>("copyParityAssets") {
    into(parityAssetsDir)
    from(repoRoot) {
        include(
            "runtimes/parity/runtime_fixtures.json",
            "packages/kineto_runtime/example/assets/*.kvk",
            "engine/kineto_engine/tests/fixtures/*.kvk",
        )
    }
}

// libkineto_engine.so is generated, not committed (docs/BUILDING.md). Say
// so here: without this check the build succeeds and the app dies at
// System.loadLibrary, on the device, with an UnsatisfiedLinkError.
val checkKinetoEngineLibs = tasks.register("checkKinetoEngineLibs") {
    val libs = listOf("arm64-v8a", "x86_64").map {
        file("src/main/jniLibs/$it/libkineto_engine.so")
    }
    doLast {
        val missing = libs.filterNot { it.isFile }
        check(missing.isEmpty()) {
            "Missing ${missing.joinToString()}.\nRun scripts/build_runtime_android.sh from the repo root."
        }
    }
}

android {
    namespace = "app.kineto.runtime"
    compileSdk = 36

    defaultConfig {
        minSdk = 24
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    sourceSets {
        getByName("main") {
            jniLibs.setSrcDirs(listOf("src/main/jniLibs"))
        }
        getByName("androidTest") {
            assets.srcDir(parityAssetsDir.get().asFile)
        }
    }
}

tasks.named("preBuild") {
    dependsOn(checkKinetoEngineLibs, copyParityAssets)
}

kotlin {
    compilerOptions {
        jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17
    }
}

dependencies {
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test:runner:1.7.0")
    androidTestImplementation("androidx.test:core-ktx:1.7.0")
    androidTestImplementation("androidx.test.ext:junit:1.3.0")
}

// Two callers use this publication: the detached consumer harness, with a test
// coordinate, and scripts/package_android.sh, which passes kinetoMavenVersion for
// the real one. Both write to a fixed file repository in the build directory:
// no Gradle task here can upload anything.
abstract class PrepareKinetoLocalMavenNotices @Inject constructor(
    private val fileSystem: FileSystemOperations
) : DefaultTask() {
    @get:InputFiles
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val rootNotices: ConfigurableFileCollection

    @get:InputFiles
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val dependencyNotices: ConfigurableFileCollection

    @get:OutputDirectory
    abstract val outputDirectory: DirectoryProperty

    @TaskAction
    fun collectNotices() {
        fileSystem.sync {
            into(outputDirectory)
            from(rootNotices) { into("META-INF/kineto/runtime") }
            from(dependencyNotices) { into("META-INF/kineto/runtime/licenses") }
        }
    }
}

if (providers.gradleProperty("kinetoLocalMaven").orNull == "true") {
    apply(plugin = "maven-publish")

    val releaseVersion = providers.gradleProperty("kinetoMavenVersion").orNull
    val packagedJniLibs = providers.gradleProperty("kinetoMavenJniLibs").orNull

    val rootNoticeFiles = listOf("LICENSE", "THIRD_PARTY_NOTICES.md").map(repoRoot::resolve)
    val dependencyNoticeFiles = listOf("licenses/RUST_LICENSE_TEXTS.txt", "licenses/rust-crates.tsv").map(repoRoot::resolve)
    val missingNotices = (rootNoticeFiles + dependencyNoticeFiles).filterNot { it.isFile }
    check(missingNotices.isEmpty()) { "Missing notices for local Maven staging: $missingNotices" }
    val prepareNotices = tasks.register<PrepareKinetoLocalMavenNotices>("prepareKinetoLocalMavenNotices") {
        rootNotices.from(rootNoticeFiles)
        dependencyNotices.from(dependencyNoticeFiles)
    }
    androidComponents {
        onVariants(selector().withBuildType("release")) { variant ->
            checkNotNull(variant.sources.resources).addGeneratedSourceDirectory(prepareNotices) { it.outputDirectory }
        }
    }
    android {
        publishing {
            singleVariant("release") {
                withSourcesJar()
                if (releaseVersion != null) withJavadocJar()
            }
        }
        if (packagedJniLibs != null) {
            // Already stripped and checked by the script: package those bytes as they are.
            sourceSets.getByName("main").jniLibs.setSrcDirs(listOf(file(packagedJniLibs)))
            packaging.jniLibs.keepDebugSymbols += "**/libkineto_engine.so"
        }
    }

    val localRepository = layout.buildDirectory.dir("kineto-local-maven")
    extensions.configure<PublishingExtension> {
        repositories {
            maven {
                name = "KinetoLocalTest"
                url = localRepository.get().asFile.toURI()
            }
        }
        publications {
            create<MavenPublication>("kinetoLocalTest") {
                groupId = if (releaseVersion == null) "invalid.kineto" else "com.keyvotion.kineto"
                artifactId = "kineto-runtime"
                version = releaseVersion ?: "0.0.0-local"
                // Maven Central refuses a POM without any one of these.
                pom {
                    name.set(if (releaseVersion == null) "Kineto Android runtime (local test)" else "Kineto Android runtime")
                    description.set("Plays interactive vector animations exported from Kineto (.kvk) in native Android apps.")
                    url.set("https://kineto.keyvotion.com")
                    licenses {
                        license {
                            name.set("MIT")
                            url.set("https://github.com/HBrinkman/kineto-runtime/blob/main/LICENSE")
                        }
                    }
                    developers {
                        developer {
                            id.set("HBrinkman")
                            name.set("HBrinkman")
                            url.set("https://github.com/HBrinkman")
                        }
                    }
                    scm {
                        url.set("https://github.com/HBrinkman/kineto-runtime")
                        connection.set("scm:git:https://github.com/HBrinkman/kineto-runtime.git")
                        developerConnection.set("scm:git:ssh://git@github.com/HBrinkman/kineto-runtime.git")
                    }
                }
            }
        }
    }
    afterEvaluate {
        extensions.getByType<PublishingExtension>().publications.named<MavenPublication>("kinetoLocalTest") {
            from(components["release"])
        }
    }
    tasks.withType<PublishToMavenLocal>().configureEach { enabled = false }
    tasks.withType<PublishToMavenRepository>().configureEach {
        doFirst {
            val destination = localRepository.get().asFile
            check(repository.url.scheme == "file" && File(repository.url) == destination) {
                "Expected the fixed Kineto file repository"
            }
            check(!Files.exists(destination.toPath(), LinkOption.NOFOLLOW_LINKS)) {
                "Local Maven staging repository already exists: ${destination.path}"
            }
        }
    }
}
