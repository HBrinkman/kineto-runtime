import KinetoRuntimeC
import QuartzCore
import XCTest
@testable import KinetoRuntime

/// What a view does around the engine's drawing: the clock it feeds the player,
/// the layer it hands over, and where the GPU is set up.
@MainActor
final class KinetoSurfaceTests: XCTestCase {
    func testShouldNotJumpAheadAfterTheAppWasInTheBackground() {
        XCTAssertEqual(KinetoFrameClock.delta(from: nil, to: 100), 0)
        XCTAssertEqual(KinetoFrameClock.delta(from: 100, to: 100.016), 0.016, accuracy: 1e-9)
        XCTAssertEqual(KinetoFrameClock.delta(from: 100, to: 700), 0.05)
        XCTAssertEqual(KinetoFrameClock.delta(from: 100, to: 99), 0)
    }

    func testShouldLeaveAFittingLayerAlone() {
        let layer = CountingLayer()
        let size = CGSize(width: 100, height: 50)

        let fitted = layer.fit(size, scale: 2)
        XCTAssertEqual(fitted.width, 200)
        XCTAssertEqual(fitted.height, 100)
        let writes = layer.sizeWrites
        for _ in 0..<10 {
            _ = layer.fit(size, scale: 2)
        }
        XCTAssertEqual(layer.sizeWrites, writes, "the same size must not reconfigure the layer")

        _ = layer.fit(CGSize(width: 60, height: 50), scale: 2)
        XCTAssertEqual(layer.drawableSize, CGSize(width: 120, height: 100))
        // An empty view still has a valid surface.
        XCTAssertEqual(layer.fit(.zero, scale: 2).width, 1)
    }

    func testShouldSetUpTheGPUOffTheMainThreadAndAnswerOnIt() {
        let answered = expectation(description: "answered")
        var hasReturned = false
        KinetoGPU.prepare {
            XCTAssertTrue(Thread.isMainThread)
            #if targetEnvironment(simulator)
            // The simulator never gets a GPU ready, so this is never the short way.
            XCTAssertTrue(hasReturned)
            #endif
            answered.fulfill()
        }
        hasReturned = true
        wait(for: [answered], timeout: 30)
    }
}

private final class CountingLayer: CAMetalLayer {
    private(set) var sizeWrites = 0

    override var drawableSize: CGSize {
        get { super.drawableSize }
        set {
            sizeWrites += 1
            super.drawableSize = newValue
        }
    }
}
