import Foundation

extension JSONDecoder {
    static var mobile: JSONDecoder {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return decoder
    }
}

struct Live: Decodable, Sendable {
    let session, agent, text: String
}

enum Event: Sendable {
    case connected
    case session(Session)
    case message(String, Message)
    case live(Live)
    case ask(String, Ask?)
}

// URLSession.AsyncBytes.lines can discard blank lines, which delimit SSE records.
struct SSE {
    private var line: [UInt8] = []
    private var afterCR = false
    private var name = ""
    private var payload: [String] = []

    mutating func feed(_ byte: UInt8) throws -> Event? {
        defer { afterCR = byte == 13 }
        if afterCR && byte == 10 { return nil }
        guard byte == 10 || byte == 13 else {
            line.append(byte)
            return nil
        }
        if !line.isEmpty {
            defer { line.removeAll(keepingCapacity: true) }
            let field = String(decoding: line, as: UTF8.self)
            guard let colon = field.firstIndex(of: ":") else { return nil }
            var value = field[field.index(after: colon)...]
            if value.first == " " { value = value.dropFirst() }
            switch field[..<colon] {
            case "event": name = String(value)
            case "data": payload.append(String(value))
            default: break
            }
            return nil
        }
        defer { name = ""; payload.removeAll() }
        guard !payload.isEmpty else { return nil }
        struct Envelope: Decodable { let session: String; let message: Message }
        struct Prompt: Decodable { let session: String; let ask: Ask? }
        let data = Data(payload.joined(separator: "\n").utf8)
        let decoder = JSONDecoder.mobile
        switch name {
        case "session": return .session(try decoder.decode(Session.self, from: data))
        case "live": return .live(try decoder.decode(Live.self, from: data))
        case "message":
            let item = try decoder.decode(Envelope.self, from: data)
            return .message(item.session, item.message)
        case "ask":
            let item = try decoder.decode(Prompt.self, from: data)
            return .ask(item.session, item.ask)
        default: return nil
        }
    }
}

struct Backoff {
    private var delay = 1
    mutating func next() -> Int {
        defer { delay = min(30, delay * 2) }
        return delay
    }
}
