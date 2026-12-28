# KinetoRuntime

Plays an exported `.kvk` in a native iOS app. The Rust engine evaluates and
renders; this package is the Swift surface over it.

```swift
import KinetoRuntime

let player = try KinetoPlayer(contentsOf: kvkURL)
let controller = KinetoPlayerViewController(player: player)
controller.onError = { print("Kineto: \($0)") }

try player.setTrigger("press", in: "machine-button")
try player.setNumber(0.5, input: "pointerX", in: "machine-button")
```

Calls throw `KinetoRuntimeError` with the engine's reason: a document that does not
load, an unknown name, an input of another kind.

The controller moves time itself, once per frame, and delivers touch. It shows an
error over the drawing unless `showsErrors` is false; `lastError` and `onError`
report it either way. `player.pause()` stops the timeline only;
`controller.isPlaybackEnabled = false` freezes everything.

A `.kvk` names its sounds and carries none. `KinetoAudioDirector` plays the ones a
state machine fires, `controller.timelineAudio` those of the timeline, both from a
`KinetoAudioLibrary` of files the app ships. The app's audio session is
left alone unless you call `KinetoAudioSession.activatePlayback()`.

The iOS simulator cannot run the renderer: logic and touch work there, drawing
does not.

## Install it

Add `https://github.com/HBrinkman/kineto-runtime.git` in Xcode with *Exact Version*
`0.1.0-dev.2`. The engine comes prebuilt with the release.

## Build it from source

The package links `KinetoRuntimeC.xcframework`, generated from
`engine/kineto_engine` with `metal-render` enabled for iOS device and simulator.
Its headers and `Info.plist` are committed, its two `.a` libraries are not. Run this
once before the package will link:

```sh
tool/refresh_runtime_xcframework.sh   # from the repo root
```

See `docs/BUILDING.md` for the other ways to build and install it.
