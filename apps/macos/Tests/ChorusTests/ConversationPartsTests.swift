import XCTest
@testable import Chorus

final class ConversationPartsTests: XCTestCase {
    /// Reset times come as each provider writes them; the app shows one clock.
    func testResetTimesReadAsOneClock() {
        XCTAssertEqual(QuotaRow.clock("resets 9:50pm (Asia/Bangkok)"), "21:50")
        XCTAssertEqual(QuotaRow.clock("12am"), "00:00")
        XCTAssertEqual(QuotaRow.clock("21:05"), "21:05")
        XCTAssertNil(QuotaRow.clock("in 3 days"))
    }

    func testFollowingTheEndStopsWhenHeightsAlternate() {
        let tail = TailGuard()
        XCTAssertTrue((1...50).allSatisfy { tail.mayScroll(height: CGFloat($0) * 22) }, "a growing reply is followed")
        tail.reset()
        let scrolls = (0..<100).filter { tail.mayScroll(height: $0.isMultiple(of: 2) ? 900 : 914) }
        XCTAssertEqual(scrolls.count, 2)
    }

    /// Lines the core writes for the next agent, as the person reads them.
    func testBriefLinesReadInThai() {
        XCTAssertEqual(TaskSection.plain("edited 2: a.js, b.js"), "แก้ 2 ไฟล์: a.js, b.js")
        XCTAssertTrue(TaskSection.plain("check the tests edited alongside code last turn (tests/a.js +1): confirm the spec "
                                        + "changed, not that a test was bent to pass").contains("(tests/a.js +1)"))
        XCTAssertEqual(TaskSection.plain("อื่น ๆ"), "อื่น ๆ")
    }
}
