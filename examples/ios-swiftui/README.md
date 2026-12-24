# iOS example (SwiftUI)

A SwiftUI gallery of the documents in
`packages/kineto_runtime/example/assets/gallery`, played with
`KinetoPlayerViewController`: a control for each state machine input, play and
pause, sounds through `KinetoAudioDirector`, and a log. It depends on the
repository's root `Package.swift` as a local package (`../..`) and bundles the
`gallery` and `sounds` folders by reference. The launch argument
`-file button.kvk` opens that document first.

```sh
scripts/bootstrap.sh ios                 # from the repository root, once
open examples/ios-swiftui/KinetoExample.xcodeproj
```

Pick your own team under *Signing & Capabilities* to run it on a device. The
iOS simulator runs the app but cannot draw with this renderer (it lacks the
indirect execution vello needs), so the player area stays empty there.

Command-line build, no signing:

```sh
cd examples/ios-swiftui
xcodebuild build -project KinetoExample.xcodeproj -scheme KinetoExample \
  -destination 'generic/platform=iOS' CODE_SIGNING_ALLOWED=NO
```

iOS 17+ (the app); the runtime package itself supports iOS 15+.
