import Foundation

private actor Recorder {
    var connected = false
    var snapshots: [String] = []
    var completed = false
    var asked = false
    var cleared = false
    var running = false

    func receive(_ event: Event) {
        switch event {
        case .connected: connected = true
        case .live(let value) where value.session == "shop-2": snapshots.append(value.text)
        case .message("shop-2", let message) where message.kind == "agent": completed = true
        case .ask("shop-2", let ask):
            if ask != nil { asked = true } else { cleared = true }
        case .session(let session) where session.status == "running": running = true
        default: break
        }
    }

    func verify() {
        precondition(asked && cleared && running && completed)
        precondition(snapshots.count > 1 && snapshots[1].hasPrefix(snapshots[0]))
    }
}

@main
struct LogicTests {
    @MainActor static func main() async throws {
        var backoff = Backoff()
        precondition((0..<7).map { _ in backoff.next() } == [1, 2, 4, 8, 16, 30, 30])
        var parser = SSE()
        let input = ": ping\r\n\r\nevent: ignored\ndata: {}\n\nevent: ask\r\ndata: {\"session\":\"ไทย\",\r\ndata: \"ask\":null,\"extra\":true}\r\n\r\n"
        let records = try input.utf8.compactMap { try parser.feed($0) }
        guard records.count == 1, case .ask("ไทย", nil) = records[0] else { fatalError("SSE") }
        let blocks = Markdown.parse("**ไทย**\n```ts\r\n  one()\r\n```\nท้าย\n```\ntwo")
        guard blocks.count == 4, case .text(let styled) = blocks[0],
              String(styled.characters) == "ไทย", styled.runs.first?.inlinePresentationIntent == .stronglyEmphasized,
              case .code("  one()") = blocks[1], case .code("two") = blocks[3] else { fatalError("Markdown") }
        do { _ = try API.parse("chorus://pair?endpoint=file:///invalid"); fatalError("link") }
        catch APIError.invalidLink {}
        let pin = String(repeating: "a", count: 64)
        _ = try API.parse("chorus://pair?token=t&endpoint=https%3A%2F%2F192.168.1.5%3A47832%23pin%3D\(pin)%26host%3DMac.local")
        // Without encryption, or without knowing which Mac: never.
        for bad in ["http%3A%2F%2F192.168.1.5%3A47832", "https%3A%2F%2F192.168.1.5%3A47832", "https%3A%2F%2F192.168.1.5%3A47832%23pin%3Dabc"] {
            if (try? API.parse("chorus://pair?token=t&endpoint=" + bad)) != nil { fatalError(bad) }
        }
        print("PASS SSE framing, backoff, Markdown, invalid link")

        guard let link = readLine() else { fatalError("Missing mock") }
        let pairing = try await API.pair(link, device: "Test")
        let api = API(endpoint: pairing.endpoint, token: pairing.token)
        let health = try await api.health()
        precondition(health == "ok")
        // Without a QR code: the digits are the ones the Mac computes (knock.rs).
        let (a, one, two) = (String(repeating: "a", count: 64), String(repeating: "1", count: 64), String(repeating: "2", count: 64))
        precondition(Knock.code(pin: a, number: one, nonce: two) == "541291")
        var digits = ""
        let knocked = try await Knock(pairing.endpoint).pair(device: "Test") { digits = $0 }
        precondition(digits.count == 6 && knocked.token == pairing.token && knocked.endpoint == pairing.endpoint)
        let anonymous = API(endpoint: pairing.endpoint, token: nil)
        do { _ = try await anonymous.sessions(); fatalError("401") } catch APIError.unauthorized {}
        do { try await anonymous.events { _ in }; fatalError("stream 401") } catch APIError.unauthorized {}
        let revoked = Connection(Pairing(endpoint: pairing.endpoint, token: ""))
        await revoked.refresh()
        precondition(revoked.expired)
        let connection = Connection(pairing)
        await connection.refresh()
        try await connection.load("shop-1")
        try await connection.load("shop-1", older: true)
        precondition(connection.threads["shop-1"]?.messages.count == 84)
        let index = try await api.sessions()
        precondition(index.sessions.sorted(by: Session.first).first?.status == "waiting")
        let page = try await api.page("shop-1")
        precondition(page.more && page.messages.count == 60 && page.ask?.kind == "permission")
        let older = try await api.page("shop-1", before: page.messages.first?.seq)
        var conversation = Conversation()
        conversation.merge(page.messages)
        conversation.merge(older.messages)
        conversation.merge(page.messages)
        precondition(!older.more && conversation.messages.count == 84 && conversation.rows.count == 83)
        let files = try await api.changes("shop-1")
        let diff = try await api.diff("shop-1", path: files[0].path)
        precondition(files.count == 2 && diff.contains("+  return"))
        print("PASS pair, health, HTTP/SSE 401, sessions, paging, deduplication, tools, changes, diff")

        let recorder = Recorder()
        let stream = Task { try await api.events { await recorder.receive($0) } }
        defer { stream.cancel() }
        for _ in 0..<100 {
            if await recorder.connected { break }
            try await Task.sleep(for: .milliseconds(20))
        }
        let id = "shop-2"
        let client = UUID()
        for _ in 0..<2 { _ = try await api.send("question", to: id, client: client) }
        try await Task.sleep(for: .milliseconds(200))
        let question = try await api.page(id)
        guard let ask = question.ask, ask.kind == "question", ask.allowOther else { fatalError("question") }
        precondition(question.messages.filter { $0.text == "question" }.count == 1)
        try await api.answer(ask.id, text: "SQLite")
        try await api.answer(ask.id, text: "SQLite")
        for _ in 0..<100 {
            if await recorder.completed { break }
            try await Task.sleep(for: .milliseconds(100))
        }
        await recorder.verify()
        _ = try await api.send("หยุด", to: id, client: UUID())
        try await Task.sleep(for: .milliseconds(200))
        try await api.stop(id)
        let stopped = try await api.page(id)
        precondition(stopped.session.status == "idle" && stopped.messages.last?.kind == "note")
        if let permission = page.ask { try await api.answer(permission.id, text: "once") }
        print("PASS SSE session/message/live/ask, duplicate send, question, 409, stop, permission")
    }

}
