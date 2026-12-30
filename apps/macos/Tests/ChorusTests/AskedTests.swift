import XCTest
@testable import Chorus

@MainActor
final class AskedTests: XCTestCase {
    private var seq: Int64 = 0
    private func ev(_ kind: String, _ body: String, actor: String = "claude") -> LedgerEvent {
        seq += 1
        return LedgerEvent(seq: seq, kind: kind, actor: actor, body: body, model_id: nil)
    }
    private func asked(_ json: String) -> LedgerEvent { ev("decision", AskedRecord.marker + json, actor: "chorus") }
    private func shape(_ items: [ThreadItem]) -> [String] {
        items.map {
            switch $0 {
            case .head: "head"
            case .message(let e): "msg:\(e.body)"
            case .tools(let r): "tools:\(r.steps.count)"
            case .asked(_, let r): "asked:" + r.map(\.kind).joined(separator: ",")
            case .handoff: "handoff"
            case .note: "note"
            }
        }
    }

    func testAnswersStandWhereTheyWereAsked() {
        // Rust writes the answers while the turn runs, ahead of its rows.
        let events = [
            ev("msg", "ทำตะกร้า", actor: "user"),
            asked(#"{"kind":"question","agent":"claude","title":"เก็บที่ไหน","options":["ก","ข"],"chosen":1,"answer":"ข","sent":"User answered: ข"}"#),
            asked(#"{"kind":"permission","agent":"claude","title":"npm install pg","tool":"npm install pg","answer":"once"}"#),
            ev("tool_call", "read: Read a.js"),
            ev("tool_call", "other: mcp__chorus__chorus_ask_user"),
            ev("tool_result", "mcp__chorus__chorus_ask_user → completed\nUser answered: ข"),
            ev("msg", "ได้เลย"),
            ev("tool_call", "execute: npm install pg"),
            ev("msg", "เสร็จ"),
        ]
        XCTAssertEqual(shape(ThreadView.fold(events, busy: false)),
                       ["msg:ทำตะกร้า", "head", "tools:1", "asked:question", "msg:ได้เลย", "asked:permission", "tools:1", "msg:เสร็จ"])
    }

    func testAnAnswerNoCallClaimsIsStillShown() {
        let events = [ev("msg", "x", actor: "user"),
                      asked(#"{"kind":"permission","title":"rm -rf build","answer":"deny"}"#),
                      ev("msg", "หยุดแล้ว")]
        XCTAssertEqual(shape(ThreadView.fold(events, busy: false)), ["msg:x", "head", "asked:permission", "msg:หยุดแล้ว"])
        XCTAssertFalse(shape(ThreadView.fold(events, busy: true)).contains("asked:permission"), "the live turn draws it")
    }

    func testWhatWasSaidReadsPlainly() throws {
        let q = try XCTUnwrap(AskedRecord(ledger: AskedRecord.marker + #"{"kind":"question","title":"t","answer":""}"#))
        XCTAssertEqual(q.said, "ให้ agent ตัดสินใจเอง")
        XCTAssertTrue(q.refused)
        let s = AskedRecord(kind: "secret", agent: "", title: "KEY", answer: "once")
        XCTAssertEqual(s.said, "ใส่ค่าแล้ว ใช้แค่ตอนนี้")
        XCTAssertNil(AskedRecord(ledger: "chorus:intent {}"))
    }
}
