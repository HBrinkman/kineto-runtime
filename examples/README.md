# Example apps

| Platform | Where | Uses | Build |
| --- | --- | --- | --- |
| iOS (SwiftUI) | [`examples/ios-swiftui`](ios-swiftui) | root `Package.swift` as a local package, `KinetoPlayerViewController` | `scripts/bootstrap.sh ios`, then open `KinetoExample.xcodeproj` |
| Web | [`examples/web`](web) | `runtimes/web` ES module, Canvas 2D | `node examples/web/serve.mjs` |
| Android (Kotlin) | [`runtimes/android/sample`](../runtimes/android/sample) | `KinetoRuntime` Gradle module, `KinetoPlayerView` | `scripts/bootstrap.sh android`, then `cd runtimes/android && ./gradlew :sample:assembleDebug` |
| Flutter (iOS, Android, web) | [`packages/kineto_runtime/example`](../packages/kineto_runtime/example) | `kineto_runtime` by path | native libraries as above, then `flutter run` |

Every example is the same gallery: a picker, the player, a control for each
state machine input, and a log of states, listeners and sounds. They share
`packages/kineto_runtime/example/assets/gallery/` (documents plus
`gallery.json`, which says what to look at) and `assets/sounds/`, because a
`.kvk` names its sounds and carries none.

| Document | Covers | Try |
| --- | --- | --- |
| Motion | easing, gradients, stroke trim, path morph, corner radius | compare the four balls: linear, smooth, overshoot, hold |
| Effects | shadows, blur, soft mask, multiply, group opacity, even-odd fill | the stripes fade at the mask's edge; the violet squares fade as one |
| Text | embedded font, kerning, alignment, justify, text on a path | line breaks are the same on every platform |
| Rig | bones, IK in World and Follows Rig, attached artwork, Follow Path | the dark foot stays planted while the hips move |
| Buttons | tap, hover, toggles, crossfades, two layers, a sound | tap the heart and the switch; hover with a mouse |
| Blend | number inputs, 1D and 2D blend, a trigger | drag `speed`, `lookX`, `lookY`; fire `jump` |
| Follow | a target that follows the pointer | drag across the face, then let go |

To test your own export, replace a file in that folder or add one with an entry
in `gallery.json`; every example picks it up on the next build. Then update
`licenses/media-manifest.tsv` if you commit it.

None contains signing settings, a development team
or app icons; set your own before running on a device.

CI builds all four on every pull request (`.github/workflows/packaging.yml`,
`.github/workflows/runtime-tests.yml`); the web example is also loaded in
headless Chromium. CI runs nothing on a device. The sample's device tests
(`./gradlew :sample:connectedDebugAndroidTest`, on an emulator) open every
gallery document and tap the like button.
