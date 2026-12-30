import CChorus
import XCTest
@testable import Chorus

/// Several sessions open at once, on real stores but with no agent.
@MainActor
final class SessionRuntimeTests: XCTestCase {
    private var root: URL!
    private var engine: Engine!

    override func setUp() async throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("chorus-rt-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        // Never the memory of the person running the tests.
        setenv("CHORUS_DATA_DIR", root.appendingPathComponent("data").path, 1)
        setenv("CHORUS_STATE_DIR", root.appendingPathComponent("state").path, 1)
        engine = Engine()
    }

    override func tearDown() async throws {
        engine.runtimes.forEach { $0.close() }
        try await Task.sleep(for: .milliseconds(200))
        try? FileManager.default.removeItem(at: root)
    }

    /// A project folder and its store with `n` sessions, ids 1…n.
    private func project(_ name: String, sessions n: Int) throws -> (db: String, folder: String) {
        let folder = root.appendingPathComponent(name)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let db = folder.appendingPathComponent("s.db").path
        for i in 1...n {
            let h = try XCTUnwrap(chorus_engine_open(db, folder.path, "s\(i)"))
            chorus_engine_free(h)
        }
        return (db, folder.path)
    }

    private func wait(_ what: String, _ ok: () -> Bool) async throws {
        for _ in 0..<500 {
            if ok() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTFail("timed out: \(what)")
    }

    private func open(_ p: (db: String, folder: String), _ id: Int64) async throws -> SessionRuntime {
        engine.reopen(db: p.db, sessionID: id, folder: p.folder)
        let key = StoreSession(db: p.db, id: id)
        try await wait("open \(id)") { self.engine.current.key == key }
        return engine.current
    }

    /// The same id in two projects is two sessions; what was typed stays with
    /// each, and going back reuses the open handle at once.
    func testSwitchingKeepsEachSessionsOwnState() async throws {
        let a = try project("a", sessions: 1), b = try project("b", sessions: 1)
        let first = try await open(a, 1)
        first.composer.text = "half a message"
        let second = try await open(b, 1)
        XCTAssertFalse(first === second)
        XCTAssertEqual(second.composer.text, "")

        let start = Date()
        engine.reopen(db: a.db, sessionID: 1, folder: a.folder)
        XCTAssertTrue(engine.current === first, "no reopen, no wait")
        XCTAssertLessThan(Date().timeIntervalSince(start), 0.1)
        XCTAssertEqual(engine.current.composer.text, "half a message")
    }

    /// Only the session on screen redraws the window.
    func testOffScreenChangesDoNotRedrawTheWindow() async throws {
        let a = try project("a", sessions: 2)
        let one = try await open(a, 1), two = try await open(a, 2)
        var redraws = 0
        let sub = engine.objectWillChange.sink { redraws += 1 }
        defer { sub.cancel() }
        one.contextUsed = 5
        XCTAssertEqual(redraws, 0)
        two.contextUsed = 5
        XCTAssertEqual(redraws, 1)
    }

    /// Idle sessions past the last few are closed; one that is working, or has
    /// a message queued, never is. Typed text survives the closing.
    func testClosesOnlyIdleSessions() async throws {
        let p = try project("a", sessions: 8)
        let busy = try await open(p, 1)
        busy.busy = true
        let queued = try await open(p, 2)
        queued.composer.queued = [.init(send: .init(model: "m", text: "t", attachments: [], explicitAgent: false))]
        let typed = try await open(p, 3)
        typed.composer.text = "keep me"
        for id in 4...8 { _ = try await open(p, Int64(id)) }
        let open = Set(engine.runtimes.compactMap { $0.key?.id })
        XCTAssertEqual(open, [1, 2, 5, 6, 7, 8])
        XCTAssertTrue(busy.isOpen && queued.isOpen)
        XCTAssertFalse(typed.isOpen)
        let again = try await self.open(p, 3)
        XCTAssertEqual(again.composer.text, "keep me")
    }

    /// Clicking two rows quickly ends on the last one, and both open once.
    func testTheLastClickWins() async throws {
        let p = try project("a", sessions: 2)
        engine.reopen(db: p.db, sessionID: 1, folder: p.folder)
        engine.reopen(db: p.db, sessionID: 2, folder: p.folder)
        engine.reopen(db: p.db, sessionID: 1, folder: p.folder)
        engine.reopen(db: p.db, sessionID: 2, folder: p.folder)
        XCTAssertTrue(engine.switching)
        try await wait("both open") { self.engine.runtimes.filter(\.isOpen).count == 2 }
        try await wait("last click") { self.engine.current.key?.id == 2 }
        XCTAssertFalse(engine.switching)
        XCTAssertEqual(engine.runtimes.filter { $0.key?.id == 1 }.count, 1)
    }

    /// A question off screen reaches the sidebar and is answered in its own session.
    func testAQuestionStaysInItsSession() async throws {
        let p = try project("a", sessions: 2)
        let one = try await open(p, 1)
        _ = try await open(p, 2)
        let answered = expectation(description: "agent got the answer")
        DispatchQueue.global().async {
            let r = one.askPermissionBlocking(#"{"agent":"codex","tool":"rm","kind":"computer"}"#)
            XCTAssertEqual(r, 1)
            answered.fulfill()
        }
        let key = try XCTUnwrap(one.key)
        try await wait("badge") { self.engine.attention[key] == 1 }
        XCTAssertNil(engine.pendingAsk, "not on the session being read")
        XCTAssertTrue(engine.appAsker === one)
        one.answerPermission(.once)
        await fulfillment(of: [answered], timeout: 5)
        try await wait("badge gone") { self.engine.attention[key] == nil }
    }

    /// A phone uses a session without changing what is on screen, and its
    /// answer counts only for the question it was shown.
    func testAPhoneWorksBehindTheWindow() async throws {
        let p = try project("a", sessions: 2)
        let shown = try await open(p, 2)
        var used: [SessionRuntime?] = []
        engine.withSession(db: p.db, sessionID: 1, folder: p.folder) { used.append($0) }
        engine.withSession(db: p.db, sessionID: 1, folder: p.folder) { used.append($0) }
        try await wait("opened") { used.count == 2 }
        let behind = try XCTUnwrap(used[0])
        XCTAssertTrue(used[1] === behind, "opened once")
        XCTAssertTrue(engine.current === shown)
        XCTAssertFalse(engine.switching)

        let answered = expectation(description: "answered")
        DispatchQueue.global().async {
            XCTAssertEqual(behind.askQuestionBlocking(#"{"question":"สีไหน","options":["แดง"],"ask_id":"q7"}"#), "แดง")
            answered.fulfill()
        }
        try await wait("card") { behind.pendingQuestion != nil }
        XCTAssertFalse(behind.answerFromPhone("q6", "เขียว"))
        XCTAssertTrue(behind.answerFromPhone("q7", "แดง"))
        XCTAssertFalse(behind.answerFromPhone("q7", "แดง"))
        await fulfillment(of: [answered], timeout: 5)
    }

    /// After Stop the last line is Chorus's; who answers here is still Codex.
    func testChorusItselfIsNotTheAgentThatAnswered() async throws {
        let rt = try await open(try project("a", sessions: 1), 1)
        rt.events = [("user", "ทำ"), ("codex", "กำลังทำ"), ("chorus", "คุณหยุดเทิร์นนี้")].enumerated().map {
            LedgerEvent(seq: Int64($0), kind: "msg", actor: $1.0, body: $1.1, model_id: nil)
        }
        XCTAssertEqual(rt.lastAnsweringAgent, "codex")
    }

    /// Stop ends a turn that waits for a permission answer, also when the
    /// question arrives just after the press; the next turn is asked again.
    func testStopClosesAPermissionQuestion() async throws {
        let rt = try await open(try project("a", sessions: 1), 1)
        rt.busy = true
        func ask() -> XCTestExpectation {
            let e = expectation(description: "denied")
            DispatchQueue.global().async {
                XCTAssertEqual(rt.askPermissionBlocking(#"{"agent":"claude","tool":"sleep 30","kind":"execute"}"#), 0)
                e.fulfill()
            }
            return e
        }
        let shown = ask()
        try await wait("card") { rt.pendingAsk != nil }
        rt.cancel()
        await fulfillment(of: [shown], timeout: 5)
        await fulfillment(of: [ask()], timeout: 5)
        XCTAssertNil(rt.pendingAsk)

        rt.busy = false
        rt.busy = true
        let next = ask()
        try await wait("asked again") { rt.pendingAsk != nil }
        rt.answerPermission(.deny)
        await fulfillment(of: [next], timeout: 5)
        rt.busy = false
    }

    /// Deleting names the project: the same id elsewhere is untouched.
    func testDeletesInTheRightProject() async throws {
        let a = try project("a", sessions: 1), b = try project("b", sessions: 1)
        _ = try await open(a, 1)
        _ = try await open(b, 1)
        engine.deleteSession(db: a.db, id: 1)
        try await wait("list") { self.engine.sessionsByDB[a.db]?.isEmpty == true }
        XCTAssertEqual(engine.current.key, StoreSession(db: b.db, id: 1))
        engine.loadSessions(db: b.db)
        try await wait("b's list") { self.engine.sessionsByDB[b.db]?.count == 1 }
    }

    /// Deleting a session names the work that would go with its own copy, and
    /// does not claim there is none when it could not look.
    func testDeletingACopyNamesWhatIsLost() {
        XCTAssertEqual(ShellModel.copyLoss([]), "ไฟล์ในโปรเจกต์ไม่ถูกแตะ")
        XCTAssertTrue(ShellModel.copyLoss(nil).contains("ตรวจสำเนาแยกไม่ได้"))
        let text = ShellModel.copyLoss((1...7).map { "f\($0).rs" })
        XCTAssertTrue(text.contains("7 ไฟล์: f1.rs") && text.hasSuffix("และอีก 2 ไฟล์"), text)
    }

    /// A session in the project folder itself has no copy.
    func testAnOrdinarySessionWorksInItsProject() async throws {
        let p = try project("plain", sessions: 1)
        let rt = try await open(p, 1)
        XCTAssertNil(rt.copyPath)
        XCTAssertEqual(rt.workdir, p.folder)
        let unmerged = await engine.unmergedFiles(db: p.db, id: 1)
        XCTAssertEqual(unmerged, [])
    }
}
