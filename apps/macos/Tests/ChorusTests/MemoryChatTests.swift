import XCTest
@testable import Chorus

final class MemoryChatTests: XCTestCase {
    private let chosen = MemoryChatModel(agent: "codex", providerLabel: "Codex", model: "gpt", modelLabel: "GPT")

    func testDraftCarriesChosenModelScopeAndSelectedNotesOnly() {
        let request = MemoryChatRequest(target: chosen, global: true)
        let text = request.prompt(notes: [
            MemoryDraft(text: "Use metric units", selected: true, source: "T3 Code"),
            MemoryDraft(text: "Do not include this", selected: false, source: "Claude Code"),
        ])
        XCTAssertEqual(MemoryChatRequest.scope(in: text), true)
        XCTAssertEqual(MemoryChatRequest.selectedLabel(in: text), "Codex · GPT")
        XCTAssertTrue(text.contains("[T3 Code] Use metric units"))
        XCTAssertFalse(text.contains("Do not include this"))
    }

    func testOnlyStructuredRepliesInMemoryChatCanBeReviewed() throws {
        let request = MemoryChatRequest(target: chosen, global: false).prompt(notes: [])
        let json = #"""
        ```json
        {"chorus_memory":1,"items":["Use metric units","Two\nlines"],"limitations":"No access to other providers"}
        ```
        """#
        let event = LedgerEvent(seq: 4, kind: "msg", actor: "codex", body: json, model_id: "gpt")
        XCTAssertNil(MemoryChatReview(event: event, request: "ordinary chat"))
        let review = try XCTUnwrap(MemoryChatReview(event: event, request: request))
        XCTAssertFalse(review.global)
        XCTAssertEqual(review.model, "gpt")
        XCTAssertEqual(review.drafts.map(\.selected), [true, false])
        XCTAssertEqual(review.limitations, "No access to other providers")
        let user = LedgerEvent(seq: 5, kind: "msg", actor: "user", body: json, model_id: nil)
        XCTAssertNil(MemoryChatReview(event: user, request: request))
    }
}
