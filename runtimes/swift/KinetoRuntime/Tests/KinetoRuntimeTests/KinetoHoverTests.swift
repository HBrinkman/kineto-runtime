import XCTest
@testable import KinetoRuntime

/// Pointer Enter / Exit through the C ABI and the view controller.
///
/// `hover.kvk` is written by the engine's `tests/hover.rs`: a group `button`
/// at (400,200) holding `icon` (400..440 × 200..240) on an 800×600 canvas,
/// with Enter and Exit listeners on both, and Down and Up on `button`.
@MainActor
final class KinetoHoverTests: XCTestCase {
    private func makePlayer() throws -> KinetoPlayer {
        let url = try XCTUnwrap(
            Bundle.module.url(forResource: "hover", withExtension: "kvk"),
            "hover.kvk fixture is missing from the test bundle"
        )
        return try KinetoPlayer(contentsOf: url)
    }

    func testAMoveOntoAChildIsLeftByAnExitAnywhere() throws {
        let player = try makePlayer()
        try player.pointerMoved(x: 410, y: 210)
        // The exit lands over nothing, and still exits the icon and its group.
        XCTAssertEqual(try player.pointerEvent(.exit, x: 790, y: 590), 2)
        XCTAssertEqual(try player.pointerEvent(.exit, x: 790, y: 590), 0)
    }

    func testAMoveOffExitsSoTheExitEventHasNothingLeft() throws {
        let player = try makePlayer()
        try player.pointerMoved(x: 410, y: 210)
        try player.pointerMoved(x: 700, y: 500)
        XCTAssertEqual(try player.pointerEvent(.exit, x: 700, y: 500), 0)
    }

    func testATapEntersPressesReleasesAndTheLiftExits() throws {
        let player = try makePlayer()
        XCTAssertEqual(try player.pointerEvent(.down, x: 410, y: 210), 3)
        XCTAssertEqual(try player.pointerEvent(.up, x: 410, y: 210), 1)
        XCTAssertEqual(try player.pointerEvent(.exit, x: 410, y: 210), 2)
    }

    private func host(_ controller: KinetoPlayerViewController) -> UIWindow {
        // 1024×768 fits the 800×600 canvas exactly at 1.28×.
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 1024, height: 768))
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(0.3))
        return window
    }

    private let overIcon = CGPoint(x: 410 * 1.28, y: 210 * 1.28)

    func testAPointerHoverReachesTheEngine() throws {
        let player = try makePlayer()
        let controller = KinetoPlayerViewController(player: player, autoplay: false)
        let window = host(controller)

        controller.handleHover(.began, at: overIcon)

        XCTAssertEqual(try player.pointerEvent(.exit, x: 0, y: 0), 2)
        window.isHidden = true
    }

    func testAHoverEndingExitsWhatWasHovered() throws {
        let player = try makePlayer()
        let controller = KinetoPlayerViewController(player: player, autoplay: false)
        let window = host(controller)

        controller.handleHover(.began, at: overIcon)
        controller.handleHover(.ended, at: CGPoint(x: 1020, y: 760))

        XCTAssertEqual(try player.pointerEvent(.exit, x: 0, y: 0), 0)
        window.isHidden = true
    }
}
