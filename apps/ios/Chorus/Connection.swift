import Foundation
import Observation

@MainActor @Observable
final class Connection {
    let api: API
    var machine = ""
    var sessions: [Session] = []
    var threads: [String: Conversation] = [:]
    var online = false
    var offline = false
    var refreshID = UUID()
    var streamID = UUID()
    var expired = false
    private var indexRequest = UUID()

    init(_ pairing: Pairing) {
        api = API(endpoint: pairing.endpoint, token: pairing.token)
    }

    func problem(_ error: Error) -> String {
        if case APIError.unauthorized = error { expired = true }
        if let known = error as? LocalizedError, let description = known.errorDescription { return description }
        return "ติดต่อ Mac ไม่ได้"
    }

    func refresh() async {
        let request = UUID()
        indexRequest = request
        do {
            let index = try await api.sessions()
            guard request == indexRequest, !Task.isCancelled else { return }
            machine = index.machine
            let current = Dictionary(uniqueKeysWithValues: sessions.map { ($0.id, $0) })
            sessions = index.sessions.map { item in
                if let newer = current[item.id], newer.updatedAt > item.updatedAt { return newer }
                return item
            }
            offline = false
        } catch {
            guard !Task.isCancelled, request == indexRequest else { return }
            _ = problem(error)
            offline = true
        }
    }

    func watch() async {
        var backoff = Backoff()
        while !Task.isCancelled && !expired {
            let start = ContinuousClock.now
            do {
                try await api.events { event in await self.apply(event) }
            } catch {
                guard !Task.isCancelled else { return }
                _ = problem(error)
                if expired { return }
            }
            guard !Task.isCancelled else { return }
            online = false
            offline = true
            if start.duration(to: .now) >= .seconds(25) { backoff = Backoff() }
            do { try await Task.sleep(for: .seconds(backoff.next())) } catch { return }
        }
    }

    private func apply(_ event: Event) {
        guard !Task.isCancelled else { return }
        switch event {
        case .connected:
            online = true
            refreshID = UUID()
        case .session(let session):
            if let i = sessions.firstIndex(where: { $0.id == session.id }) {
                sessions[i] = session
            } else { sessions.append(session) }
            if session.status != "running" { threads[session.id]?.live = nil }
        case .message(let id, let message):
            threads[id, default: Conversation()].merge([message])
            if message.kind == "agent" { threads[id]?.live = nil }
        case .live(let live):
            threads[live.session, default: Conversation()].live = live
        case .ask(let id, let ask):
            threads[id, default: Conversation()].update(ask)
        }
    }

    func load(_ id: String, older: Bool = false) async throws {
        let previous = threads[id] ?? Conversation()
        let before = older ? previous.messages.first?.seq : nil
        let page = try await api.page(id, before: before)
        try Task.checkCancellation()
        var thread = threads[id] ?? Conversation()
        if older || thread.messages.first?.seq == nil ||
            (thread.messages.first?.seq ?? .max) >= (page.messages.first?.seq ?? .max) {
            thread.more = page.more
        }
        thread.merge(page.messages)
        if !older && previous.askRevision == thread.askRevision {
            thread.update(page.ask)
        }
        if !older && page.session.status != "running" && thread.live?.text == previous.live?.text {
            thread.live = nil
        }
        threads[id] = thread
        if let index = sessions.firstIndex(where: { $0.id == id }),
           sessions[index].updatedAt < page.session.updatedAt { sessions[index] = page.session }
    }
}
