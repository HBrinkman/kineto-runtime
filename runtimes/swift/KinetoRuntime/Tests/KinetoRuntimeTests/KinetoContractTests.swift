import AVFoundation
@testable import KinetoRuntime
import XCTest

/// What every SDK promises a host, the same on each platform.
@MainActor
final class KinetoContractTests: XCTestCase {
    private func data(_ name: String) throws -> Data {
        try Data(contentsOf: XCTUnwrap(Bundle.module.url(forResource: name, withExtension: "kvk")))
    }

    /// Compiles only while the package adds no `play()` of its own to
    /// `AVAudioPlayer`: the host app's own call would be ambiguous.
    func testShouldLeaveAVAudioPlayerAlone() {
        func play(_ player: AVAudioPlayer) {
            player.play()
        }
        XCTAssertNil(try? AVAudioPlayer(data: Data()).play())
        _ = play
    }

    func testShouldSayWhyADocumentDoesNotLoad() {
        for (bytes, reason) in [(Data(), "empty"), (Data("<html>not found</html>".utf8), ": ")] {
            XCTAssertThrowsError(try KinetoPlayer(data: bytes)) { error in
                guard case let KinetoRuntimeError.loadFailed(status, message) = error else {
                    return XCTFail("unexpected \(error)")
                }
                XCTAssertEqual(status, .loadFailed)
                XCTAssertTrue(message.contains(reason), message)
            }
        }
    }

    func testShouldTellAWrongKindFromAnUnknownInput() throws {
        let player = try KinetoPlayer(data: data("sounds_demo"))
        XCTAssertThrowsError(try player.setBool(true, input: "press", in: "machine-button")) {
            XCTAssertTrue("\($0)".contains("is a trigger, not a bool"), "\($0)")
        }
        XCTAssertThrowsError(try player.setBool(true, input: "nope", in: "machine-button")) {
            XCTAssertTrue("\($0)".contains("Unknown input name"), "\($0)")
        }
    }

    func testShouldStartPlayingAndReportProgressBeforeTheFirstFrame() throws {
        let player = try KinetoPlayer(data: data("sounds_demo"))
        XCTAssertTrue(player.isPlaying)
        try player.pause()
        XCTAssertFalse(player.isPlaying)
        XCTAssertEqual(try player.transitionProgress(in: "machine-button"), 0)
        XCTAssertThrowsError(try player.transitionProgress(in: "nope"))
    }

    func testShouldSurviveADocumentThatNamesASoundTwice() {
        let event = KinetoPlayer.AudioEvent(id: "a", name: "First", sourceName: nil)
        let director = KinetoAudioDirector(events: [event, event])
        XCTAssertEqual(director.play(["a"]), 0)

        let clip = KinetoPlayer.ActiveAudioClip(
            trackID: "t", assetID: "a", fileName: "a.wav", sourcePosition: 0, volume: 1
        )
        KinetoTimelineAudio().sync([clip, clip])
    }

    func testShouldDropWhatFiredBeforeAnythingCouldBeHeard() throws {
        let player = try KinetoPlayer(data: data("sounds_demo"))
        try player.setTrigger("press", in: "machine-button")
        for _ in 0..<5 {
            try player.advance(0.02)
        }
        _ = KinetoAudioDirector(player: player)
        XCTAssertEqual(player.takeFiredAudioEvents(), [])
    }

    func testShouldReportARendererFailureOnceAndKeepItOffScreenWhenAsked() throws {
        let controller = KinetoPlayerViewController(player: try KinetoPlayer(data: data("sounds_demo")))
        var errors: [Error] = []
        var frames = 0
        controller.onError = { errors.append($0) }
        controller.onFrame = { frames += 1 }
        controller.showsErrors = false

        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 400, height: 300))
        window.rootViewController = controller
        window.makeKeyAndVisible()
        #if targetEnvironment(simulator)
        runMainLoop { controller.lastError != nil }
        #endif
        // Long enough for a second report, if there were one.
        RunLoop.main.run(until: Date().addingTimeInterval(0.3))

        #if targetEnvironment(simulator)
        // The simulator cannot run the renderer.
        XCTAssertEqual(errors.count, 1, "\(errors)")
        XCTAssertNotNil(controller.lastError)
        XCTAssertEqual(frames, 0)
        #endif
        XCTAssertFalse(controller.view.subviews.contains { $0 is UILabel && !$0.isHidden })
        window.isHidden = true
    }
}
