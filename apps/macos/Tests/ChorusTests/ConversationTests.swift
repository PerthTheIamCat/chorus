import XCTest
@testable import Chorus

/// What the thread draws from the ledger: tool rows, Markdown blocks, titles.
@MainActor
final class ConversationTests: XCTestCase {
    // MARK: tool rows

    func testAnEditShowsItsFileAndOnlyTheLinesThatChanged() throws {
        var run = ToolRun(firstSeq: 1)
        run.add(kind: "tool_call", body: "edit: Edit src/a.rs")
        run.add(kind: "diff", body: "--- src/a.rs\n+++ src/a.rs\n- fn a() {\n-   1\n- }\n+ fn a() {\n+   2\n+   3\n+ }\n")
        run.add(kind: "tool_result", body: "Edit src/a.rs → completed")
        let s = try XCTUnwrap(run.steps.first)
        XCTAssertEqual(run.steps.count, 1)
        XCTAssertEqual([s.added, s.removed], [2, 1])
        XCTAssertEqual(s.file, "a.rs")
        XCTAssertEqual(s.state, .ok)
        XCTAssertEqual(run.summary, "แก้ 1 ไฟล์ +2 −1")
    }

    func testACommandSaysWhetherItPassed() {
        var run = ToolRun(firstSeq: 1)
        run.add(kind: "tool_call", body: "execute: cargo test\n--all")
        run.add(kind: "tool_call", body: "execute: ls")
        run.add(kind: "tool_result", body: "cargo test --all → completed\n[exit 101]\nerror: boom\nat a.rs")
        run.add(kind: "tool_result", body: "ls → completed\na.rs")
        XCTAssertEqual(run.steps.map(\.title), ["cargo test --all", "ls"])
        XCTAssertEqual(run.steps.map(\.state), [.failed, .ok])
        XCTAssertEqual(run.steps[0].exit, 101)
        XCTAssertEqual(run.steps[0].output, "error: boom\nat a.rs")
        XCTAssertEqual(run.summary, "รัน 2 คำสั่ง · ล้ม 1")
    }

    func testReadsNameTheFileAndMCPToolsAreNotCommands() {
        XCTAssertEqual(ToolStep(id: 0, call: "read: Read /w/src/lib.rs (1 - 20)").file, "lib.rs (1 - 20)")
        XCTAssertEqual(ToolStep(id: 0, call: "execute: chorus: app").kind, .other)
        XCTAssertEqual(ToolStep(id: 0, call: "git commit -m 'fix: x'").title, "git commit -m 'fix: x'")
    }

    func testASubagentIsOneRowWithItsResult() {
        var run = ToolRun(firstSeq: 1)
        run.add(kind: "tool_call", body: #"{"event":"subagent_spawned","sessionId":"c1","name":"scout"}"#)
        run.add(kind: "tool_result", body: #"{"event":"subagent_state","sessionId":"c1","state":"completed","message":"found it"}"#)
        XCTAssertEqual(run.steps.map(\.label), ["scout"])
        XCTAssertEqual(run.steps.first?.state, .ok)
        XCTAssertEqual(run.steps.first?.output, "found it")
    }

    // MARK: Markdown

    func testTables() {
        let b = MarkdownBody.blocks("before\n| a | b |\n|---|--:|\n| `x|y` | 1 |\n| only |\n\nafter")
        XCTAssertEqual(b.count, 3)
        guard case let .table(t) = b[1] else { return XCTFail("table expected") }
        XCTAssertEqual(t.header, ["a", "b"])
        XCTAssertEqual(t.alignment, [.leading, .trailing])
        XCTAssertEqual(t.rows, [["`x|y`", "1"], ["only", ""]])
    }

    func testAPipeInProseIsNotATable() {
        let b = MarkdownBody.blocks("run a | b\nthen stop")
        guard b.count == 1, case .prose = b[0] else { return XCTFail("one paragraph expected") }
    }

    func testListsKeepTheirDepth() {
        let b = MarkdownBody.blocks("1. one\n   - sub\n     more\n2. two\n\n3. three\n- [x] done\n\nend")
        guard b.count == 2, case let .list(items) = b[0] else { return XCTFail("a list and a paragraph expected") }
        XCTAssertEqual(items.map(\.depth), [0, 1, 0, 0, 0])
        XCTAssertEqual(items.map(\.marker), ["1.", "•", "2.", "3.", "•"])
        XCTAssertEqual(items[1].text, "sub\nmore")
        XCTAssertEqual(items[4].done, true)
    }

    func testHeadingsRulesAndQuotes() {
        let b = MarkdownBody.blocks("## Title\ntext\n---\n> quoted\n#tag")
        XCTAssertEqual(b.count, 5)
        guard case .heading(2, "Title") = b[0], case .rule = b[2], case .quote("quoted") = b[3], case .prose("#tag") = b[4]
        else { return XCTFail("\(b)") }
    }

    // MARK: titles

    func testShortTitles() {
        XCTAssertEqual(ShellModel.shortTitle("แก้หน้า login"), "แก้หน้า login")
        XCTAssertEqual(ShellModel.shortTitle("\n# Fix it\nmore"), "Fix it")
        XCTAssertEqual(ShellModel.shortTitle("/plan ทำหน้าใหม่"), "ทำหน้าใหม่")
        let long = ShellModel.shortTitle("please rewrite the whole settings page so it is simpler")
        XCTAssertEqual(long, "please rewrite the whole settings page so…")
    }
}
