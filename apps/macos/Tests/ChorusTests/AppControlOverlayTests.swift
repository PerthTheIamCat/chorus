import XCTest
@testable import Chorus

final class AppControlOverlayTests: XCTestCase {
    func testStepsDecodeWithAndWithoutAPoint() throws {
        let act = try JSONDecoder().decode(AppControlStep.self, from: Data(
            #"{"event":"act","agent":"claude","app":"Notes","what":"กด","x":10,"y":20.5}"#.utf8))
        XCTAssertEqual(act.y, 20.5)
        let menu = try JSONDecoder().decode(AppControlStep.self, from: Data(
            #"{"event":"act","agent":"codex","app":"Notes","what":"เมนู"}"#.utf8))
        XCTAssertNil(menu.x)
        XCTAssertEqual(try JSONDecoder().decode(AppControlStep.self, from: Data(#"{"event":"end"}"#.utf8)).event, "end")
    }

    @MainActor func testAccountsReadLikeTheThread() {
        XCTAssertEqual(AppControlOverlay.label("codex@personal"), "Codex (personal)")
        XCTAssertEqual(AppControlOverlay.label("claude"), "Claude")
        XCTAssertEqual(AppControlOverlay.label("My MCP agent"), "My MCP agent")
    }

    @MainActor func testThePointerTipLandsOnThePoint() {
        // Top-left of the panel is the arrow's tip.
        let o = AppControlOverlay.panelOrigin(x: 100, y: 40, mainHeight: 900, size: NSSize(width: 150, height: 44))
        XCTAssertEqual(o.x, 100)
        XCTAssertEqual(o.y + 44, 860)
    }
}
