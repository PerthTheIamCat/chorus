import Foundation

struct SubagentLedgerPayload: Decodable {
    let event: String
    let sessionId: String
    let parentSessionId: String?
    let name: String?
    let task: String?
    let state: String?
    let message: String?
}

/// design §7, at its smallest. Every action goes straight to `Engine`,
