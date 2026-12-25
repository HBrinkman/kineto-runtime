import XCTest
@testable import KinetoRuntime

final class KinetoRuntimeTests: XCTestCase {
    func testInvalidDataThrowsLoadError() {
        do {
            _ = try KinetoPlayer(data: Data([0x00, 0x01, 0x02]))
            XCTFail("Expected invalid .kvk data to throw")
        } catch {
            let description = String(describing: error)

            XCTAssertTrue(description.contains("Kineto load failed"))
            XCTAssertTrue(description.contains("Unable to load .kvk data"))
        }
    }

    /// Text the engine returns lives until the next call on the player, so two
    /// threads without a lock read memory the other just freed.
    func testAPlayerCanBeUsedFromSeveralThreads() throws {
        let url = try XCTUnwrap(
            Bundle.module.url(forResource: "pointer_binding", withExtension: "kvk")
        )
        let player = try KinetoPlayer(contentsOf: url)
        let machines = player.stateMachines()
        let clips = player.clips()

        DispatchQueue.concurrentPerform(iterations: 2_000) { index in
            do {
                switch index % 4 {
                case 0:
                    try player.advance(0.016)
                case 1:
                    try player.pointerMoved(x: Double(index % 200), y: 50)
                case 2:
                    XCTAssertEqual(player.stateMachines(), machines)
                default:
                    XCTAssertEqual(player.clips(), clips)
                }
            } catch {
                XCTFail("\(error)")
            }
        }
    }
}
