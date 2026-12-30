import Foundation

struct Conversation {
    var messages: [Message] = []
    var more = false
    var live: Live?
    var ask: Ask?
    var askRevision = 0

    mutating func update(_ value: Ask?) {
        ask = value
        askRevision += 1
    }

    mutating func merge(_ incoming: [Message]) {
        var byID = Dictionary(uniqueKeysWithValues: messages.map { ($0.seq, $0) })
        for message in incoming { byID[message.seq] = message }
        messages = byID.values.sorted { $0.seq < $1.seq }
    }

    var rows: [[Message]] {
        var result: [[Message]] = []
        for message in messages {
            if message.kind == "tool", result.last?.first?.kind == "tool" {
                result[result.count - 1].append(message)
            } else { result.append([message]) }
        }
        return result
    }
}
