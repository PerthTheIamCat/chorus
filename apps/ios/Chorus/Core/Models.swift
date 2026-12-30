import Foundation

struct Session: Decodable, Identifiable, Sendable {
    let id, project, title, agent, model, status, preview: String
    let updatedAt: Int64

    static func first(_ a: Self, _ b: Self) -> Bool {
        if (a.status == "waiting") != (b.status == "waiting") { return a.status == "waiting" }
        return a.updatedAt > b.updatedAt
    }
}

struct Message: Decodable, Identifiable, Sendable {
    let seq: Int
    let kind, text: String
    let agent, status: String?
    let at: Int64
    var id: Int { seq }
}

struct Ask: Decodable, Identifiable, Sendable {
    let id, kind, agent, title, detail: String
    let options: [String]
    let allowOther: Bool
}

struct IndexResponse: Decodable {
    let machine: String
    let sessions: [Session]
}

struct Page: Decodable {
    let session: Session
    let messages: [Message]
    let more: Bool
    let ask: Ask?
}

struct Change: Decodable, Identifiable {
    let path, status: String
    let added, removed: Int
    var id: String { path }
}

struct Receipt: Decodable {
    let accepted, queued: Bool
}

struct Pairing: Codable, Sendable {
    let endpoint: URL
    let token: String
}
