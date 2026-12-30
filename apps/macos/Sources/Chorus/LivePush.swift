import Foundation

/// One signal from `chorus_set_push_callback`. Every push names its session,
/// so several turns at once (Orchestra children) never mix.
struct LivePush: Decodable, Sendable, Equatable {
    /// Store path (symlinks resolved): session ids restart at 1 in each.
    let store: String
    let session_id: Int64
    /// Newest ledger seq the session is known to have.
    let seq: Int64
    let kind: String
    let text: String

    var key: StoreSession { StoreSession(store: store, id: session_id) }
}

/// What one frame's batch of pushes asks the window to change. Pure, so the
/// routing is testable without a running turn.
struct LiveFold {
    var turn: Engine.LiveTurn
    var contextUsed: Int64?
    var contextWindow: Int64?
    /// The visible session's ledger moved past what is on screen: pull the delta.
    var pull = false
    /// A tool finished on screen: the workspace may have changed.
    var diffChanged = false
    /// Focus file reported by tool or chorus_show_file
    var focusFile: String? = nil
    /// The agent's latest plan (ACP `plan`), whole: it replaces the checklist.
    var plan: [Engine.ChecklistItem]? = nil

    /// Who is answering, when it is not (or no longer) who was asked.
    var agent: String? = nil

    static func extractFocusPath(from text: String) -> String? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.starts(with: "chorus_show_file") {
            if let start = trimmed.firstIndex(of: "("), let end = trimmed.lastIndex(of: ")") {
                let inner = trimmed[trimmed.index(after: start)..<end].trimmingCharacters(in: .whitespacesAndNewlines)
                let path = inner.split(separator: ",").first?.trimmingCharacters(in: CharacterSet(charactersIn: "\"\' "))
                return path.flatMap { $0.isEmpty ? nil : String($0) }
            }
            let parts = trimmed.split(separator: " ", omittingEmptySubsequences: true)
            if parts.count > 1 {
                return String(parts[1]).trimmingCharacters(in: CharacterSet(charactersIn: "\"\' "))
            }
        }
        return nil
    }

    /// The latest `queued` | `running` | `idle` | `failed` of every session
    /// that reported, on screen or not (sidebar badges).
    static func statuses(in batch: [LivePush]) -> [StoreSession: String] {
        batch.filter { $0.kind == "status" }.reduce(into: [:]) { $0[$1.key] = $1.text }
    }

    /// `batch` holds one session's pushes.
    static func apply(_ batch: [LivePush], lastSeq: Int64,
                      turn: Engine.LiveTurn, contextUsed: Int64?, contextWindow: Int64?) -> LiveFold {
        var f = LiveFold(turn: turn, contextUsed: contextUsed, contextWindow: contextWindow)
        for p in batch {
            switch p.kind {
            case "thought": f.turn.thoughts += p.text
            case "message": f.turn.message += p.text
            case "tool":
                // `title\tkind`, the ACP kind last: a title may hold a tab.
                let tab = p.text.lastIndex(of: "\t")
                let title = String(p.text[..<(tab ?? p.text.endIndex)])
                f.turn.tools.append(.init(title: title, kind: tab.map { String(p.text[p.text.index(after: $0)...]) } ?? "",
                                          at: f.turn.message.utf8.count))
                if let focus = extractFocusPath(from: title) {
                    f.focusFile = focus
                }
            // A call announced before its arguments were known gets its name.
            case "tool_title":
                let parts = p.text.split(separator: "\t", maxSplits: 1, omittingEmptySubsequences: false).map(String.init)
                if parts.count == 2, let i = f.turn.tools.lastIndex(where: { $0.state == "running" && $0.title == parts[0] }) {
                    f.turn.tools[i].title = parts[1]
                }
            case "show_file":
                f.focusFile = p.text.trimmingCharacters(in: CharacterSet(charactersIn: "\"\' "))
            case "tool_done":
                let parts = p.text.split(separator: "\t", maxSplits: 1).map(String.init)
                let state = parts.first ?? "completed"
                let title = parts.count > 1 ? parts[1] : ""
                if let i = f.turn.tools.lastIndex(where: { $0.state == "running" && (title.isEmpty || $0.title == title) })
                    ?? f.turn.tools.lastIndex(where: { $0.state == "running" }) {
                    f.turn.tools[i].state = state
                }
                if let focus = extractFocusPath(from: title) {
                    f.focusFile = focus
                }
                f.diffChanged = true
            case "usage":
                // `used\tsize`, either side may be empty.
                let parts = p.text.split(separator: "\t", omittingEmptySubsequences: false)
                if let used = parts.first.flatMap({ Int64($0) }) { f.contextUsed = used }
                if parts.count > 1, let size = Int64(parts[1]) { f.contextWindow = size }
            case "plan":
                if let items = try? JSONDecoder().decode([Engine.ChecklistItem].self, from: Data(p.text.utf8)) {
                    f.plan = items
                }
            // Someone starts answering. What the one before did is in the
            // ledger by now, so it is not theirs to show as running.
            case "agent":
                f.agent = p.text
                f.turn = .init()
            case "events":
                if p.seq > lastSeq { f.pull = true }
            default: break
            }
        }
        return f
    }
}

/// Collects pushes from the turn's thread and hands them to the main thread in
/// batches. A reply streams dozens of chunks a second; drawing each one was
/// most of a turn's CPU, so text waits for the next `text` beat and everything
/// else (a tool, a status) goes out with the next frame.
final class PushCoalescer: @unchecked Sendable {
    private let lock = NSLock()
    private var pending: [LivePush] = []
    private var due: DispatchTime?
    private var delivered = DispatchTime(uptimeNanoseconds: 0)
    private let frame: TimeInterval
    private let text: TimeInterval
    private let deliver: @MainActor ([LivePush]) -> Void

    init(frame: TimeInterval = 1.0 / 60.0, text: TimeInterval = 0.125, deliver: @escaping @MainActor ([LivePush]) -> Void) {
        self.frame = frame
        self.text = text
        self.deliver = deliver
    }

    /// Any thread.
    func enqueue(_ p: LivePush) {
        lock.lock()
        pending.append(p)
        var at = DispatchTime.now() + frame
        if ["message", "thought", "usage"].contains(p.kind) { at = max(at, delivered + text) }
        let schedule = due.map { at < $0 } ?? true
        if schedule { due = at }
        lock.unlock()
        guard schedule else { return }
        DispatchQueue.main.asyncAfter(deadline: at) { [self] in
            MainActor.assumeIsolated { if let batch = drain(at) { deliver(batch) } }
        }
    }

    /// `nil` when a more urgent push already took this batch.
    private func drain(_ at: DispatchTime) -> [LivePush]? {
        lock.lock()
        defer { lock.unlock() }
        guard due == at else { return nil }
        let batch = pending
        pending = []
        due = nil
        delivered = .now()
        return batch
    }
}
