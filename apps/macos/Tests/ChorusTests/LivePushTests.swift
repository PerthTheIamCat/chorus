import XCTest
@testable import Chorus

final class LivePushTests: XCTestCase {
    private func push(_ sid: Int64, _ seq: Int64, _ kind: String, _ text: String = "", store: String = "/a.db") -> LivePush {
        LivePush(store: store, session_id: sid, seq: seq, kind: kind, text: text)
    }

    func testDecodesTheFFIShape() throws {
        let json = #"{"store":"/a.db","session_id":7,"seq":42,"kind":"usage","text":"12000\t200000"}"#
        let p = try JSONDecoder().decode(LivePush.self, from: Data(json.utf8))
        XCTAssertEqual(p, push(7, 42, "usage", "12000\t200000"))
    }

    /// Two sessions streaming at once, one of them with the same id in another
    /// project's store: each gets only its own, both reach the sidebar status.
    @MainActor
    func testRoutesByStoreAndSessionID() {
        let engine = Engine()
        let a = SessionRuntime(app: engine, db: "/a.db", composer: Composer())
        let f = LiveFold.apply([
            push(1, 3, "message", "hello "), push(1, 3, "message", "there"),
            push(1, 3, "usage", "12000\t200000"),
            push(1, 3, "tool", "Read a"), push(1, 3, "tool_done", "completed\tRead a"),
        ], lastSeq: 3, turn: a.live, contextUsed: nil, contextWindow: nil)
        XCTAssertEqual(f.turn.message, "hello there")
        XCTAssertEqual(f.contextUsed, 12000)
        XCTAssertEqual(f.contextWindow, 200000)
        XCTAssertEqual(f.turn.tools.map(\.state), ["completed"])
        XCTAssertTrue(f.diffChanged)

        engine.absorb([push(1, 3, "status", "running"), push(1, 9, "status", "queued", store: "/b.db"),
                       push(1, 9, "status", "running", store: "/b.db")])
        XCTAssertEqual(engine.sessionStatus, [
            StoreSession(store: "/a.db", id: 1): "running", StoreSession(store: "/b.db", id: 1): "running",
        ])
    }

    /// Claude announces a call before its arguments are known, and names it after.
    func testACallGetsItsRealName() {
        let f = LiveFold.apply([push(1, 1, "tool", "Terminal\texecute"), push(1, 1, "tool_title", "Terminal\tcargo test"),
                                push(1, 1, "tool_done", "completed\tcargo test")],
                               lastSeq: 1, turn: .init(), contextUsed: nil, contextWindow: nil)
        XCTAssertEqual(f.turn.tools.map(\.title), ["cargo test"])
        XCTAssertEqual(f.turn.tools.first?.step.kind, .run)
        XCTAssertEqual(f.turn.tools.map(\.state), ["completed"])
    }

    /// A relay moved on: the next agent starts with an empty row of its own.
    func testTheNextAgentDoesNotInheritRunningTools() {
        let f = LiveFold.apply([push(1, 1, "tool", "cat a\texecute"), push(1, 1, "message", "half"),
                                push(1, 1, "agent", "codex"), push(1, 1, "tool", "ls\texecute")],
                               lastSeq: 1, turn: .init(), contextUsed: nil, contextWindow: nil)
        XCTAssertEqual(f.agent, "codex")
        XCTAssertEqual(f.turn.message, "")
        XCTAssertEqual(f.turn.tools.map(\.title), ["ls"])
    }

    func testOurOwnToolsSayWhatTheyAreDoing() {
        XCTAssertEqual(ChorusTool.doing("browser", "chorus: browser (open http://localhost:3000/a)"), "เปิด localhost:3000/a")
        XCTAssertEqual(ChorusTool.doing("browser", "mcp__chorus__browser (type)"), "พิมพ์")
        XCTAssertNil(ChorusTool.doing("browser", "mcp__chorus__browser"))
        XCTAssertNil(ChorusTool.doing("memory_propose", "memory_propose (open x)"))
    }

    /// The agent's own plan arrives whole and already in checklist shape.
    func testPlanPushReplacesTheChecklist() {
        let plan = #"[{"text":"Read","done":true,"in_progress":false},{"text":"Fix","done":false,"in_progress":true}]"#
        let f = LiveFold.apply([push(1, 1, "plan", plan)], lastSeq: 1,
                               turn: .init(), contextUsed: nil, contextWindow: nil)
        XCTAssertEqual(f.plan?.map(\.text), ["Read", "Fix"])
        XCTAssertEqual(f.plan?.map(\.in_progress), [false, true])
        let bad = LiveFold.apply([push(1, 1, "plan", "not json")], lastSeq: 1,
                                 turn: .init(), contextUsed: nil, contextWindow: nil)
        XCTAssertNil(bad.plan)
    }

    /// A push for rows already on screen asks for nothing; a newer one asks
    /// for a pull even if the pushes before it were lost.
    func testPullsOnlyWhenTheLedgerIsAhead() {
        let seen = LiveFold.apply([push(1, 5, "events")], lastSeq: 5,
                                  turn: .init(), contextUsed: nil, contextWindow: nil)
        XCTAssertFalse(seen.pull)
        let ahead = LiveFold.apply([push(1, 8, "events")], lastSeq: 5,
                                   turn: .init(), contextUsed: nil, contextWindow: nil)
        XCTAssertTrue(ahead.pull)
    }

    @MainActor
    func testCoalescesABurstIntoOneDelivery() {
        let done = expectation(description: "delivered")
        var deliveries: [[LivePush]] = []
        let c = PushCoalescer(frame: 0.05) { batch in
            deliveries.append(batch)
            done.fulfill()
        }
        DispatchQueue.global().sync {
            for i in 0..<200 { c.enqueue(push(1, 1, "message", "\(i)")) }
        }
        wait(for: [done], timeout: 2)
        XCTAssertEqual(deliveries.count, 1)
        XCTAssertEqual(deliveries.first?.count, 200)
    }

    /// Text waits for its beat; a tool or a status does not, and takes the
    /// text before it along, in order.
    @MainActor
    func testTextWaitsForItsBeatAndToolsDoNot() {
        var deliveries: [[String]] = []
        var times: [Date] = []
        let done = expectation(description: "delivered")
        done.expectedFulfillmentCount = 3
        var c: PushCoalescer!
        // Each step starts from the delivery before it, so a busy machine
        // cannot merge them.
        c = PushCoalescer(frame: 0.01, text: 2) { batch in
            deliveries.append(batch.map(\.kind))
            times.append(Date())
            if deliveries.count == 1 {
                c.enqueue(self.push(1, 1, "message", "b"))
                c.enqueue(self.push(1, 1, "tool", "ls\texecute"))
            } else if deliveries.count == 2 {
                c.enqueue(self.push(1, 1, "message", "c"))
            }
            done.fulfill()
        }
        c.enqueue(push(1, 1, "message", "a"))
        wait(for: [done], timeout: 20)
        XCTAssertEqual(deliveries, [["message"], ["message", "tool"], ["message"]])
        guard times.count == 3 else { return }
        XCTAssertLessThan(times[1].timeIntervalSince(times[0]), 1.5)
        XCTAssertGreaterThan(times[2].timeIntervalSince(times[1]), 1.5)
    }

    /// Cutting a reply in two must never change how it reads, at any point of
    /// its arrival.
    func testALiveReplyCutInTwoReadsTheSame() {
        let reply = """
        # หัวข้อ

        ย่อหน้าแรก `code`
        บรรทัดสอง

        - หนึ่ง
        - สอง

          ต่อจากสอง

        - สาม

        **ตัวหนา** หลังรายการ

        1. ก

        2. ข

        ```swift
        let a = 1

        let b = 2
        ```

        > อ้างอิง

        | a | b |
        |---|---|
        | 1 | 2 |

        ---

        จบ
        """
        var cuts = Set<Int>()
        for end in reply.indices {
            let text = String(reply[..<end])
            let cut = LiveMarkdown.cut(text)
            cuts.insert(text.utf8.distance(from: text.startIndex, to: cut))
            XCTAssertEqual(MarkdownBody.blocks(String(text[..<cut])) + MarkdownBody.blocks(String(text[cut...])),
                           MarkdownBody.blocks(text), "…\(text.suffix(30))")
        }
        XCTAssertGreaterThan(cuts.count, 5)
    }
}
