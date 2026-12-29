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
}
