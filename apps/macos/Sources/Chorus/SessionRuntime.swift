import AppKit
import CChorus
import Combine
import Foundation
import PDFKit
import UniformTypeIdentifiers

/// Names one session across the whole app: ids restart at 1 in every
/// project's store, so an id alone names several sessions.
struct StoreSession: Hashable, Sendable {
    /// Store path as Rust names it in pushes (symlinks resolved).
    let store: String
    let id: Int64

    init(store: String, id: Int64) {
        self.store = store
        self.id = id
    }

    /// From any spelling of the path.
    init(db: String, id: Int64) {
        self.init(store: Self.canonical(db), id: id)
    }

    static func canonical(_ db: String) -> String {
        guard let p = realpath(db, nil) else { return db }
        defer { free(p) }
        return String(cString: p)
    }
}

/// JSON in and out of the C ABI, shared by `Engine` and `SessionRuntime`.
protocol CoreJSON {}
extension CoreJSON {
    static func string(from p: UnsafeMutablePointer<CChar>?) -> String {
        guard let p else { return "" }
        defer { chorus_string_free(p) }
        return String(cString: p)
    }

    static func decode<T: Decodable>(_ type: T.Type, _ json: String) -> T? {
        guard let data = json.data(using: .utf8) else { return nil }
        return try? JSONDecoder().decode(T.self, from: data)
    }

    static func jsonArray(_ items: [String]) -> String {
        guard let data = try? JSONEncoder().encode(items),
              let s = String(data: data, encoding: .utf8) else { return "[]" }
        return s
    }
}

extension CoreJSON where Self: AnyObject {
    /// Publish only a real change. Anything on `Engine`, or on the session on
    /// screen, redraws the whole window (~60 ms), and most reads after a
    /// switch or a timer bring back what is already there.
    @MainActor
    func update<T: Equatable>(_ path: ReferenceWritableKeyPath<Self, T>, _ new: T) {
        if self[keyPath: path] != new { self[keyPath: path] = new }
    }
}

/// What the C callbacks point at. A turn's thread may call back after the
/// session was closed, so the box is never freed (a few bytes per opened
/// session) and only finds the runtime while it still exists.
final class CallbackBox: @unchecked Sendable {
    weak var runtime: SessionRuntime?
    init(_ runtime: SessionRuntime) { self.runtime = runtime }

    static func runtime(_ ctx: UnsafeMutableRawPointer) -> SessionRuntime? {
        Unmanaged<CallbackBox>.fromOpaque(ctx).takeUnretainedValue().runtime
    }
}

/// One open session: its Rust handle, its own serial queue, and everything the
/// window shows about it. Several live side by side, so an agent keeps working
/// while the person looks at another session. `Engine` owns them and points
/// `current` at the one on screen. All logic is in Rust (design rule 2.3).
@MainActor
final class SessionRuntime: ObservableObject, CoreJSON {
    /// App-wide state (agents, accounts, session lists) and session switching.
    weak var app: Engine?
    /// Agents this session's lead started, oldest first.
    var subagents: [Engine.SubagentInfo] {
        (app?.subagentsByDB[db] ?? []).filter { $0.parent_sess == sessionID }.sorted { $0.created_ms < $1.created_ms }
    }
    /// Ledger this session lives in; "" for the empty screen.
    let db: String
    let folder: String
    /// This session's own copy of `folder`, when it has one: started while
    /// another session was at work there (Rust decides).
    @Published private(set) var copyPath: String?
    /// The pages of this session, for the person and for its agents.
    let browser = BrowserModel()
    /// Where the agent's files are: the copy, or the project folder itself.
    var workdir: String { copyPath ?? folder }
    /// What the copy has that the project does not. Refreshed after each turn.
    @Published private(set) var copyStatus: CopyStatus?
    /// Files both sides changed, from the last try to merge.
    @Published private(set) var copyConflict: [String] = []
    @Published private(set) var merging = false
    /// What the last merge did. Shown while the copy has nothing new.
    @Published var mergeNote: String?
    /// What the person has typed and queued here.
    let composer: Composer
    /// Set once the session has an id.
    private(set) var key: StoreSession?
    /// For keeping the most recently used sessions open.
    var lastShown = Date()
    /// It has been on screen, so its thread may still be drawn.
    private(set) var wasShown = false

    init(app: Engine? = nil, db: String = "", folder: String = "", composer: Composer) {
        self.app = app
        self.db = db
        self.folder = folder
        self.composer = composer
    }

    private var ioQueue: DispatchQueue { Engine.ioQueue }

    /// Created while its first message was still being typed, so the agent
    /// could start meanwhile (`ShellModel.warmUp`).
    var startedEarly = false
    /// Created early and never used: nothing to keep once it is left.
    var isAbandoned: Bool { startedEarly && events.isEmpty && canClose }

    /// The Rust handle is open.
    var isOpen: Bool { handle != nil }

    /// Closing this one now loses nothing: no turn, no question, nothing
    /// queued, and no handoff held in the Rust handle's memory.
    var canClose: Bool {
        !busy && !opening && draft == nil && waitingForYou == 0 && !composer.pinsSession && handoffPrep == .none
    }

    @Published var events: [LedgerEvent] = []
    @Published var attachments: [SessionAttachment] = []
    /// Stop was pressed and the turn has not ended yet: a question that was
    /// already on its way closes itself.
    var stopping = false
    @Published var busy = false {
        didSet {
            guard busy != oldValue else { return }
            stopping = false
            // After the code that ended the turn has published its result.
            DispatchQueue.main.async { [self] in app?.busyChanged(self) }
        }
    }
    /// The relay chain of a plan waiting for the user's approval (plan mode);
    /// nil when there is none. Cleared by any new message or session switch.
    @Published var pendingPlanAgents: String?
    @Published var lastError: String?
    @Published var sessionID: Int64 = -1
    @Published var contextUsed: Int64?
    @Published var contextWindow: Int64?
    @Published var sessionTokensIn: Int64 = 0
    @Published var sessionTokensOut: Int64 = 0
    @Published var sessionCostUSD: Double? = nil
    /// goal / done / pending for this session — the context tier the design
    /// never trims. Empty only before the first turn.
    @Published var taskState = ""
    /// Turns that read something from outside the project (E2), computed in
    /// Rust from the ledger; views only look a label up.
    @Published var turnTaints: [TurnTaint] = []
    struct TurnTaint: Decodable {
        let user_seq: Int64
        let last_seq: Int64
        let label: String
    }
    private struct TurnTaintsResult: Decodable { let turns: [TurnTaint]? }

    /// The label of the tainted turn that contains ledger row `seq`, if any.
    func taintLabel(forSeq seq: Int64) -> String? {
        turnTaints.first { seq >= $0.user_seq && seq <= $0.last_seq }?.label
    }
    /// Events with no stored summary rungs yet. Non-zero just means the next
    /// compaction pass has work, not that anything is wrong.
    @Published var uncompacted: Int64 = 0

    /// The Rust engine handle, carried onto `queue` and back.
    ///
    /// `OpaquePointer` is not `Sendable`, and the compiler is right to object:
    /// the Rust side owns a SQLite connection that must not be touched from two
    /// threads at once. What actually makes this safe is that *every* use goes
    /// through one **serial** `DispatchQueue`. This box states that invariant in
    /// the type system instead of leaving a dozen warnings that all repeat the
    /// same thing — and anyone who later reaches for a second queue to make
    /// compaction "not block" has to argue with this comment first.
    private struct Handle: @unchecked Sendable {
        let raw: OpaquePointer
    }

    private var handle: Handle?
    private let queue = DispatchQueue(label: "chorus.engine")
    /// The read-only twin of `handle` (`chorus_reader_open`). Used only on
    /// `readQueue`, never on `queue`: SQLite WAL lets it read while a turn on
    /// `queue` writes, so the thread and diff move mid-turn without breaking
    /// the one-writer rule above (CLAUDE.md 7.7). It never writes.
    private var reader: Handle?
    private let readQueue = DispatchQueue(label: "chorus.reader", qos: .userInitiated)
    /// Highest real ledger seq on screen; the delta pull starts after it.
    private var lastSeq: Int64 = 0
    /// Pending warm-tier pass; cancelled whenever the user sends something,
    /// so compaction never makes a new message wait.
    private var compactWork: DispatchWorkItem?

    /// A new session before its first message: in-memory only (Rust
    /// `drafts`), so pressing ✎ and walking away leaves no empty row.
    struct DraftInfo: Codable, Equatable { let id: UInt64; let db: String; let cwd: String }
    @Published var draft: DraftInfo?

    struct SessionUsage: Codable {
        let context_used: Int64?
        let context_window: Int64?
        let tokens_in: Int64?
        let tokens_out: Int64?
        let cost_usd: Double?
    }
    struct SessionUsageResult: Codable { let ok: Bool; let usage: SessionUsage? }

    // MARK: interactive permission

    struct PermissionAsk: Identifiable {
        let id = UUID()
        /// Agent name the turn runs on (may carry `@account`), from Rust.
        let agent: String
        let tool: String
        let kind: String
        let detail: String
        /// Why this ask is stricter than usual (the turn read something from
        /// outside the project); from Rust, nil for an ordinary ask.
        var tainted: String? = nil
        /// What a paired phone calls this ask; nil when phones are not served.
        var askID: String? = nil
    }
    @Published var pendingAsk: PermissionAsk? { didSet { app?.promptsChanged(self) } }
    nonisolated private let permGate = DispatchSemaphore(value: 0)
    /// What the callback returns to Rust: 0 deny, 1 once, 2 for this session.
    /// Written on the main actor before the gate opens, read after it.
    nonisolated(unsafe) private var permAnswer: Int32 = 0

    enum PermissionAnswer: Int32 { case deny = 0, once = 1, session = 2 }

    /// Called from the C callback on the engine's background thread. Publishes
    /// the ask to the UI and blocks until `answerPermission` is called.
    nonisolated func askPermissionBlocking(_ json: String) -> Int32 {
        struct Raw: Codable { let agent: String?; let tool: String?; let kind: String?; let detail: String?; let tainted: String?; let ask_id: String? }
        let raw = (try? JSONDecoder().decode(Raw.self, from: Data(json.utf8)))
        Task { @MainActor in
            self.pendingAsk = PermissionAsk(
                agent: raw?.agent ?? self.liveAgent ?? "agent",
                tool: raw?.tool ?? "action", kind: raw?.kind ?? "", detail: raw?.detail ?? "",
                tainted: raw?.tainted, askID: raw?.ask_id)
            if !self.stopping, let ask = self.pendingAsk {
                self.announceWaiting(AgentPromptNotice.permission(agent: ask.agent, what: ask.detail.isEmpty ? ask.tool : ask.detail))
            }
            if self.stopping { self.dismissAgentPrompts() }
        }
        permGate.wait()
        return permAnswer
    }

    func answerPermission(_ answer: PermissionAnswer) {
        // Two places show a computer-use question (thread and floating bar): a
        // second answer would be taken as the reply to the next question.
        guard let ask = pendingAsk else { return }
        let computer = ask.kind == "computer"
        live.note(AskedRecord(kind: computer ? "computer" : "permission", agent: ask.agent,
                              title: ask.detail.isEmpty ? ask.tool : ask.detail, tool: computer ? "" : ask.tool,
                              answer: answer == .deny ? "deny" : answer == .session ? "session" : "once"))
        permAnswer = answer.rawValue
        pendingAsk = nil
        permGate.signal()
    }

    // MARK: agent questions (`chorus_ask_user`)

    struct AgentQuestion: Identifiable {
        let id = UUID()
        let agent: String
        let question: String
        /// Why the agent stopped to ask; empty when it did not say.
        let reason: String
        let options: [String]
        /// Index into `options` the agent suggests.
        let recommended: Int?
        let allowOther: Bool
        /// See `PermissionAsk.askID`.
        var askID: String? = nil
    }
    @Published var pendingQuestion: AgentQuestion? { didSet { app?.promptsChanged(self) } }
    /// Credential the agent asked for (`chorus_request_secret`) — a sheet,
    /// because the value must never sit in the transcript.
    @Published var pendingSecret: SecretRequest? { didSet { app?.promptsChanged(self) } }
    /// Versions the agent offers (`chorus_offer_variants`) — a card in the chat.
    @Published var pendingVariants: VariantOffer? { didSet { app?.promptsChanged(self) } }
    nonisolated let secretGate = PromptGate<SecretAnswer>()
    nonisolated let variantsGate = PromptGate<VariantChoice>()
    /// How many things in the open session wait for the person (sidebar badge).
    var waitingForYou: Int {
        (pendingAsk == nil ? 0 : 1) + (pendingQuestion == nil ? 0 : 1) + (pendingSecret == nil ? 0 : 1) + (pendingVariants == nil ? 0 : 1)
    }
    /// Composer hint after a turn (`chorus_suggest_reply`); nil = none.
    @Published var nextHint: String?
    nonisolated private let questionGate = DispatchSemaphore(value: 0)
    /// Serialises questions from parallel agents: one sheet at a time.
    nonisolated private let questionLock = NSLock()
    /// Written on the main actor, read by the waiting MCP thread after the
    /// semaphore — the gate orders the two, so no actor protects it.
    nonisolated(unsafe) private var questionAnswer: String?

    /// UTF-8 of `text` that fits `cap - 1` bytes, cut on a character
    /// boundary so Rust never sees half a code point.
    nonisolated static func answerBytes(_ text: String, cap: Int) -> [UInt8] {
        var bytes: [UInt8] = []
        for ch in text {
            let b = Array(String(ch).utf8)
            if bytes.count + b.count > cap - 1 { break }
            bytes += b
        }
        return bytes
    }

    /// Called on an MCP server thread. Publishes the question and blocks
    /// until `answerQuestion`; `nil` = closed without an answer.
    nonisolated func askQuestionBlocking(_ json: String) -> String? {
        struct Raw: Codable {
            let agent: String?; let question: String?; let reason: String?
            let options: [String]?; let recommended: Int?; let allow_other: Bool?; let ask_id: String?
        }
        guard let raw = try? JSONDecoder().decode(Raw.self, from: Data(json.utf8)) else { return nil }
        questionLock.lock()
        defer { questionLock.unlock() }
        let agent = raw.agent, question = raw.question ?? ""
        let options = raw.options ?? [], allowOther = raw.allow_other ?? true
        let reason = raw.reason ?? "", recommended = raw.recommended, askID = raw.ask_id
        Task { @MainActor in
            let who = agent ?? self.liveAgent ?? "agent"
            self.pendingQuestion = AgentQuestion(
                agent: who, question: question, reason: reason, options: options,
                recommended: recommended, allowOther: allowOther, askID: askID)
            if self.stopping { self.dismissAgentPrompts(); return }
            self.announceWaiting(AgentPromptNotice.question(agent: who, question: question))
        }
        questionGate.wait()
        return questionAnswer
    }

    func answerQuestion(_ text: String?) {
        guard let q = pendingQuestion else { return }
        live.note(AskedRecord(kind: "question", agent: q.agent, title: q.question, reason: q.reason, options: q.options,
                              chosen: text.flatMap { q.options.firstIndex(of: $0) }, answer: text ?? ""))
        questionAnswer = text
        pendingQuestion = nil
        questionGate.signal()
    }

    /// Turns block the engine queue until they finish, so the ledger cannot be
    /// re-read mid-turn. Without this the user's own message vanished into a
    /// blank thread until the answer landed. The synthetic row (negative seq)
    /// is replaced wholesale by the next `refresh()`.
    private var echoCounter: Int64 = 0
    private func echoUser(_ text: String) {
        compactWork?.cancel()
        pendingPlanAgents = nil
        live = LiveTurn()
        activity.line = ""
        lastThoughts = ""
        // Already shown while the router was choosing (`echoPending`): replace it.
        events.removeAll { $0.seq < 0 }
        echoCounter += 1
        events.append(LedgerEvent(seq: Int64.min + echoCounter, kind: "msg", actor: "user", body: text, model_id: nil))
        turnStartedAt = Date()
    }

    /// Show what the person just sent before a turn exists to carry it (the
    /// router is still choosing who answers). `echoUser` replaces it when the
    /// turn starts; `clearEcho` drops it if the send is called off.
    func echoPending(_ text: String) {
        events.removeAll { $0.seq < 0 }
        echoCounter += 1
        events.append(LedgerEvent(seq: Int64.min + echoCounter, kind: "msg", actor: "user", body: text, model_id: nil))
    }

    func clearEcho() {
        guard !busy, events.contains(where: { $0.seq < 0 }) else { return }
        events.removeAll { $0.seq < 0 }
    }

    @Published var turnStartedAt: Date?

    /// What the running turn is doing right now, streamed from the agent.
    /// Display only — the ledger refresh after the turn is the record.
    struct LiveTurn {
        struct Tool: Identifiable {
            let id = UUID()
            var title: String
            var kind = ""
            var state = "running"
            /// How much of the message had been written when it was called.
            var at = 0
            /// Not a call: something the person was asked, and their answer.
            var asked: AskedRecord?
            var step: ToolStep {
                var s = ToolStep(id: 0, call: "\(kind): \(title)")
                s.state = state == "running" ? .running : state == "failed" ? .failed : .ok
                return s
            }
        }
        var thoughts = ""
        var message = ""
        var tools: [Tool] = []
        var isEmpty: Bool { thoughts.isEmpty && message.isEmpty && tools.isEmpty }

        /// Shown at once; the ledger's own record replaces it after the turn.
        mutating func note(_ asked: AskedRecord) {
            tools.append(Tool(title: "", state: "completed", at: message.utf8.count, asked: asked))
        }

        enum Part { case text(String), tools([ToolStep]), asked([AskedRecord]) }
        /// What was said and done, in the order it happened.
        var parts: [Part] {
            var out: [Part] = []
            var said = message.startIndex
            func say(to end: String.Index) {
                let t = message[said..<end].trimmingCharacters(in: .whitespacesAndNewlines)
                if !t.isEmpty { out.append(.text(t)) }
                said = end
            }
            for tool in tools {
                let at = message.utf8.index(message.startIndex, offsetBy: tool.at, limitedBy: message.endIndex) ?? message.endIndex
                if at > said { say(to: at) }
                if let asked = tool.asked {
                    if case .asked(let before)? = out.last { out[out.count - 1] = .asked(before + [asked]) } else { out.append(.asked([asked])) }
                    continue
                }
                let step = tool.step
                // The waiting card and then the answer stand for the call.
                if AskedRecord.kind(ofTool: step.chorusTool) != nil { continue }
                if case .tools(let steps)? = out.last {
                    out[out.count - 1] = .tools(steps + [step])
                } else {
                    out.append(.tools([step]))
                }
            }
            say(to: message.endIndex)
            return out
        }
    }
    /// Its own observable so a streamed token re-renders the live row only,
    /// not every view that observes `Engine` (the whole ~4k-line window).
    let liveStream = LiveStream()
    /// The tool running now, for the sidebar: changes per call, not per token.
    let activity = Activity()
    var live: LiveTurn {
        get { liveStream.turn }
        set { liveStream.turn = newValue }
    }
    @Published var liveAgent: String? = nil
    /// What the person marked in the changes, kept when the panel shows something else.
    struct ReviewNotes: Equatable {
        var kept: Set<String> = []
        var comments: [String: String] = [:]
    }
    @Published var notes = ReviewNotes()
    /// The finished turn's reasoning. Agents send it but it is not stored in
    /// the ledger, so it lives here until the next turn starts.
    @Published var lastThoughts = ""
    /// The active file the agent is looking at or editing (Security D3 confined).
    @Published var agentFocusFile: String? = nil

    /// One frame of this session's own pushes (`Engine` sorts them).
    func absorb(_ batch: [LivePush]) {
        let f = LiveFold.apply(batch, lastSeq: lastSeq, turn: live,
                               contextUsed: contextUsed, contextWindow: contextWindow)
        // One assignment per frame, and only when something on screen moved.
        // Not after the turn: a batch still in flight when it ended would
        // put the finished reply back as a ghost live row.
        if busy, f.turn.thoughts != live.thoughts || f.turn.message != live.message
            || f.turn.tools.map(\.state) != live.tools.map(\.state) || f.turn.tools.map(\.title) != live.tools.map(\.title) {
            live = f.turn
            let doing = live.tools.last { $0.state == "running" }.map { "\($0.step.verb) \($0.step.label)" } ?? ""
            if activity.line != doing { activity.line = doing }
        }
        if busy, let a = f.agent?.split(separator: "@").first.map(String.init), a != liveAgent { liveAgent = a }
        // The agent's own plan, already in checklist shape (replaces the list).
        if let plan = f.plan, plan != checklist { checklist = plan }
        if f.contextUsed != contextUsed { contextUsed = f.contextUsed }
        if f.contextWindow != contextWindow { contextWindow = f.contextWindow }
        if let focus = f.focusFile { agentFocusFile = focus }
        if f.pull { pullDelta() }
        // git runs only for the session on screen; the others catch up when shown.
        if f.diffChanged, app?.current === self { scheduleLiveDiff() }
    }

    private var pulling = false
    private var pullAgain = false
    /// Fetch rows past `lastSeq` on the read-only handle and append them.
    /// One pull in flight at a time; pushes that land meanwhile ask for one
    /// more, so a burst becomes at most two reads.
    private func pullDelta() {
        guard let r = reader else { return }
        if pulling { pullAgain = true; return }
        pulling = true
        let after = lastSeq, sid = sessionID
        readQueue.async { [weak self] in
            let json = Self.string(from: chorus_reader_events_since(r.raw, after))
            let rows = Self.decode([LedgerEvent].self, json)
            DispatchQueue.main.async {
                guard let self else { return }
                self.pulling = false
                if sid == self.sessionID, let rows { self.merge(rows) }
                if self.pullAgain { self.pullAgain = false; self.pullDelta() }
            }
        }
    }

    /// Append a delta. The echoed user row (negative seq) goes once the real
    /// one lands — or once the turn is over, if it never did.
    private func merge(_ rows: [LedgerEvent]) {
        let fresh = rows.filter { $0.seq > lastSeq }
        let dropEcho = !busy || fresh.contains { $0.actor == "user" }
        guard !fresh.isEmpty || (dropEcho && events.contains { $0.seq < 0 }) else { return }
        var next = dropEcho ? events.filter { $0.seq >= 0 } : events
        next.append(contentsOf: fresh)
        events = next
        if let top = fresh.last?.seq { lastSeq = max(lastSeq, top) }
    }

    @Published var diffScope: String = "session" {
        didSet { scheduleLiveDiff() }
    }
    @Published var showChorusWrittenFiles: Bool = false {
        didSet { scheduleLiveDiff() }
    }

    private struct MarkReviewedResult: Codable {
        let ok: Bool?
        let base: String?
    }

    private struct CheckUserCommitResult: Codable {
        let ok: Bool?
        let moved: Bool?
    }

    func markReviewed(completion: @escaping (String?) -> Void = { _ in }) {
        guard let h = handle else { completion(nil); return }
        queue.async { [weak self] in
            let json = Self.string(from: chorus_mark_reviewed(h.raw))
            let r = Self.decode(MarkReviewedResult.self, json)
            DispatchQueue.main.async {
                guard let self else { return }
                self.scheduleLiveDiff()
                completion(r?.base)
            }
        }
    }

    func checkUserCommit() {
        guard let h = handle else { return }
        queue.async { [weak self] in
            let json = Self.string(from: chorus_check_user_commit(h.raw))
            let r = Self.decode(CheckUserCommitResult.self, json)
            if r?.moved == true {
                DispatchQueue.main.async {
                    self?.scheduleLiveDiff()
                }
            }
        }
    }

    private var liveDiffPending = false
    private var liveDiffAt = Date.distantPast
    /// Recompute the diff on the read-only handle, at most once a second
    /// (it shells out to git). Feeds the Changes pane and the tree badges.
    func scheduleLiveDiff() {
        guard !liveDiffPending, reader != nil else { return }
        liveDiffPending = true
        let wait = max(0, 1 - Date().timeIntervalSince(liveDiffAt))
        DispatchQueue.main.asyncAfter(deadline: .now() + wait) { [weak self] in
            guard let self, let r = self.reader else { self?.liveDiffPending = false; return }
            let sid = self.sessionID
            let scope = self.diffScope
            let incProjected = self.showChorusWrittenFiles ? 1 : 0
            self.readQueue.async { [weak self] in
                let json = scope.withCString { cScope in
                    Self.string(from: chorus_reader_working_diff_scoped(r.raw, cScope, Int32(incProjected)))
                }
                let result = Self.decode(DiffResult.self, json)
                let diff = result?.diff
                let tests = Set(result?.test_files ?? [])
                let hunks = diff.map(parseHunks)
                DispatchQueue.main.async {
                    guard let self else { return }
                    self.liveDiffPending = false
                    self.liveDiffAt = Date()
                    if sid == self.sessionID, let diff, let hunks, diff != self.workingDiff {
                        self.setWorkingDiff(diff, hunks: hunks, testFiles: tests)
                    }
                }
            }
        }
    }

    /// Turn finished: keep the reasoning, drop the live view (the ledger now has the rest).
    private func endLive() {
        app?.loadUsage()
        app?.loadAgents()
        if !live.thoughts.isEmpty { lastThoughts = live.thoughts }
        live = LiveTurn()
        activity.line = ""
        liveAgent = nil
        refreshSessionUsage()
    }

    /// Refresh token usage and cost from reader.
    func refreshSessionUsage() {
        guard let r = reader else { return }
        readQueue.async { [weak self] in
            let json = Self.string(from: chorus_reader_usage(r.raw))
            let u = Self.decode(SessionUsageResult.self, json)?.usage
            DispatchQueue.main.async {
                guard let self else { return }
                if let u {
                    if let cu = u.context_used { self.update(\.contextUsed, cu) }
                    if let cw = u.context_window { self.update(\.contextWindow, cw) }
                    self.update(\.sessionTokensIn, u.tokens_in ?? 0)
                    self.update(\.sessionTokensOut, u.tokens_out ?? 0)
                    self.update(\.sessionCostUSD, u.cost_usd)
                }
            }
        }
    }

    /// Stop button: this session only. Kills the agent process; the turn thread then returns an
    /// error, which `stopped` turns into a plain note instead of a red banner.
    func cancel() {
        stopping = busy
        if let key {
            _ = key.store.withCString { Self.string(from: chorus_cancel_session($0, key.id)) }
        }
        dismissAgentPrompts()
    }

    /// Matches `MAX_FILE_BYTES` in chorus-ffi's `chorus_import_attachment`.
    nonisolated static let maxAttachmentBytes = 20 * 1024 * 1024

    /// Size gate that runs before a single byte is read or mapped, so a
    /// 2 GB video is refused at once instead of after queueing behind a turn.
    static func attachmentRejection(_ url: URL) -> String? {
        guard let values = try? url.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey]) else {
            return "อ่านข้อมูลไฟล์ไม่ได้"
        }
        guard values.isRegularFile == true else { return "เลือกได้เฉพาะไฟล์" }
        guard let size = values.fileSize, size <= maxAttachmentBytes else { return "ไฟล์หนึ่งต้องไม่เกิน 20 MB" }
        return nil
    }

    /// Copy a selected file into the session immediately. PDF text and image
    /// normalization stay local; the original bytes remain in the session.
    func importFile(_ url: URL, completion: @escaping (DraftAttachment?, String?) -> Void) {
        guard let h = handle else { completion(nil, "เปิด session ก่อนแนบไฟล์"); return }
        do {
            let access = url.startAccessingSecurityScopedResource()
            defer { if access { url.stopAccessingSecurityScopedResource() } }
            if let reason = Self.attachmentRejection(url) { completion(nil, reason); return }
        }
        queue.async {
            let access = url.startAccessingSecurityScopedResource()
            defer { if access { url.stopAccessingSecurityScopedResource() } }
            do {
                // Bounded read: the file may have grown since the size check.
                let fh = try FileHandle(forReadingFrom: url)
                defer { try? fh.close() }
                let bytes = try fh.read(upToCount: Self.maxAttachmentBytes + 1) ?? Data()
                guard bytes.count <= Self.maxAttachmentBytes else {
                    throw ImportError.message("ไฟล์หนึ่งต้องไม่เกิน 20 MB")
                }
                let mime = UTType(filenameExtension: url.pathExtension)?.preferredMIMEType ?? "application/octet-stream"
                let prepared = Self.prepareAttachment(bytes, mime: mime, filename: url.lastPathComponent)
                let json = Self.callImport(h.raw, name: url.lastPathComponent, mime: mime,
                                           bytes: bytes, derivedText: prepared.text,
                                           normalized: prepared.image, normalizedMime: prepared.imageMime)
                let result = Self.decode(ImportedAttachmentResult.self, json)
                DispatchQueue.main.async {
                    if let item = result?.attachment, result?.ok == true {
                        completion(DraftAttachment(id: item.id, name: item.name, mediaType: item.media_type,
                                                   size: item.size, agentReadable: item.readable), nil)
                    } else { completion(nil, result?.error ?? "แนบไฟล์ไม่สำเร็จ") }
                }
            } catch {
                DispatchQueue.main.async { completion(nil, error.localizedDescription) }
            }
        }
    }

    func importImage(_ data: Data, mime: String, completion: @escaping (DraftAttachment?, String?) -> Void) {
        guard let h = handle else { completion(nil, "เปิด session ก่อนแนบรูป"); return }
        queue.async {
            let prepared = Self.prepareAttachment(data, mime: mime, filename: "pasted-image.png")
            let json = Self.callImport(h.raw, name: "pasted-image.png", mime: mime, bytes: data,
                                       derivedText: nil, normalized: prepared.image, normalizedMime: prepared.imageMime)
            let result = Self.decode(ImportedAttachmentResult.self, json)
            DispatchQueue.main.async {
                if let item = result?.attachment, result?.ok == true {
                    completion(DraftAttachment(id: item.id, name: item.name, mediaType: item.media_type,
                                               size: item.size, agentReadable: item.readable), nil)
                } else { completion(nil, result?.error ?? "แนบรูปไม่สำเร็จ") }
            }
        }
    }

    func deleteAttachment(_ id: Int64) {
        guard let h = handle else { return }
        queue.async { [weak self] in
            let json = Self.string(from: chorus_delete_attachment(h.raw, id))
            let result = Self.decode(SimpleResult.self, json)
            DispatchQueue.main.async {
                if result?.ok != true { self?.lastError = result?.error ?? "ลบไฟล์ไม่ได้" }
                self?.loadAttachments()
            }
        }
    }

    func loadAttachments() {
        guard let h = handle else { return }
        queue.async { [weak self] in
            let json = Self.string(from: chorus_list_attachments(h.raw))
            let rows = Self.decode(SessionAttachmentList.self, json)?.attachments
            DispatchQueue.main.async { if let rows { self?.attachments = rows } }
        }
    }

    private enum ImportError: LocalizedError {
        case message(String)
        var errorDescription: String? { if case .message(let value) = self { value } else { nil } }
    }

    nonisolated private static func prepareAttachment(_ bytes: Data, mime: String, filename: String)
        -> (text: String?, image: Data?, imageMime: String?) {
        if mime == "application/pdf" {
            let text = PDFDocument(data: bytes)?.string
            return (text?.isEmpty == false ? text : nil, nil, nil)
        }
        if mime.hasPrefix("image/") {
            if mime == "image/png" || mime == "image/jpeg" { return (nil, nil, nil) }
            let bitmap = NSBitmapImageRep(data: bytes)
                ?? NSImage(data: bytes)?.tiffRepresentation.flatMap(NSBitmapImageRep.init(data:))
            return (nil, bitmap?.representation(using: .png, properties: [:]), "image/png")
        }
        let sourceExtensions: Set<String> = ["txt", "md", "json", "jsonl", "yaml", "yml", "toml", "xml", "csv", "tsv", "swift", "rs", "ts", "tsx", "js", "jsx", "py", "go", "java", "kt", "c", "h", "cpp", "hpp", "css", "html", "sql", "sh", "zsh", "rb", "php", "svelte", "vue", "log"]
        if mime.hasPrefix("text/") || sourceExtensions.contains(URL(fileURLWithPath: filename).pathExtension.lowercased()) {
            return (String(data: bytes, encoding: .utf8), nil, nil)
        }
        return (nil, nil, nil)
    }

    nonisolated private static func callImport(_ h: OpaquePointer, name: String, mime: String,
                                                bytes: Data, derivedText: String?, normalized: Data?,
                                                normalizedMime: String?) -> String {
        name.withCString { namePointer in
            mime.withCString { mimePointer in
                bytes.withUnsafeBytes { raw in
                    let original = raw.bindMemory(to: UInt8.self).baseAddress
                    return (derivedText ?? "").withCString { textPointer in
                        (normalized ?? Data()).withUnsafeBytes { imageRaw in
                            let image = imageRaw.bindMemory(to: UInt8.self).baseAddress
                            return (normalizedMime ?? "").withCString { imageMimePointer in
                                string(from: chorus_import_attachment(h, namePointer, mimePointer,
                                    original, bytes.count, derivedText == nil ? nil : textPointer,
                                    normalized == nil ? nil : image, normalized?.count ?? 0,
                                    normalizedMime == nil ? nil : imageMimePointer))
                            }
                        }
                    }
                }
            }
        }
    }

    nonisolated private static func jsonIDs(_ ids: [Int64]) -> String {
        guard let data = try? JSONEncoder().encode(ids), let text = String(data: data, encoding: .utf8) else { return "[]" }
        return text
    }

    struct RoutePresetOption: Codable, Hashable, Identifiable {
        let id: String
        let label: String
        let hint: String
    }
    private struct RoutePresetState: Decodable {
        let ok: Bool
        let preset: String?
        let label: String?
        let presets: [RoutePresetOption]?
    }

    /// This session's route preset (`economy` | `balanced` | `max`), its Thai
    /// label, and every option, all as Rust reports them.
    @Published var routePreset = "balanced"
    @Published var routePresetLabel = "สมดุล"
    @Published var routePresets: [RoutePresetOption] = []

    nonisolated static let defaultRoutePresetKey = "chorus.routePreset.default"

    /// Read the session's preset on `queue`; a session that has none yet this
    /// run gets the Settings default.
    nonisolated private static func initialRoutePreset(_ h: OpaquePointer) -> String {
        let json = string(from: chorus_route_preset(h))
        guard let state = decode(RoutePresetState.self, json), state.preset == nil else { return json }
        let fallback = UserDefaults.standard.string(forKey: defaultRoutePresetKey) ?? "balanced"
        return fallback.withCString { string(from: chorus_set_route_preset(h, $0)) }
    }

    private func applyRoutePreset(_ json: String) {
        guard let state = Self.decode(RoutePresetState.self, json), state.ok else { return }
        if let presets = state.presets { routePresets = presets }
        if let preset = state.preset { routePreset = preset }
        if let label = state.label { routePresetLabel = label }
    }

    func setRoutePreset(_ id: String) {
        guard let h = handle else { return }
        queue.async { [weak self] in
            let json = id.withCString { Self.string(from: chorus_set_route_preset(h.raw, $0)) }
            DispatchQueue.main.async { self?.applyRoutePreset(json) }
        }
    }

    /// The normal turn. What the agent asks pops a dialog; `agents` is the
    /// relay chain, so a provider at its limit hands over to the next one.
    func sendAuto(_ prompt: String, agents: String, attachments: [Int64] = []) {
        guard let h = handle, let ctx = context, !busy else { return }
        busy = true; lastError = nil
        let first = agents.split(separator: ",").first.map(String.init) ?? agents
        let clean = first.split(separator: "@", maxSplits: 1).first.map(String.init) ?? first
        liveAgent = clean
        PowerManager.shared.beginActivity(reason: "Chorus Interactive Turn (\(clean))")
        echoUser(prompt)
        let idsJSON = Self.jsonIDs(attachments)
        let cb: @convention(c) (UnsafeMutableRawPointer?, UnsafePointer<CChar>?) -> Int32 = { ctx, ask in
            guard let ctx, let ask else { return 0 }
            return CallbackBox.runtime(ctx)?.askPermissionBlocking(String(cString: ask)) ?? 0
        }
        queue.async { [weak self] in
            let json = prompt.withCString { p in
                agents.withCString { a in
                    idsJSON.withCString { ids in
                        Self.string(from: chorus_run_turn_auto(h.raw, a, p, ids, cb, ctx.raw))
                    }
                }
            }
            let r = Self.decode(TurnResult.self, json)
            DispatchQueue.main.async {
                PowerManager.shared.endActivity()
                self?.busy = false
                self?.endLive()
                if let r, r.ok {
                    // A handoff reports no usage; keep the last known numbers.
                    if let u = r.context_used { self?.contextUsed = u }
                    if let w = r.context_window { self?.contextWindow = w }
                } else if !Self.isStop(r?.error) {
                    self?.lastError = r?.error ?? "turn failed"
                }
                self?.refresh()
                self?.compactIfIdle()
            }
        }
    }

    /// Run one turn, then refresh the transcript.
    /// `level` mirrors `Policy::from_level` in chorus-cli/session.rs:
    /// 0 deny · 1 read-only (auto-allow reads, deny writes/commands/network) · 2 allow all.
    func send(_ prompt: String, agent: String, level: Int32, attachments: [Int64] = []) {
        guard let h = handle, !busy else { return }
        busy = true
        let clean = agent.split(separator: "@", maxSplits: 1).first.map(String.init) ?? agent
        liveAgent = clean
        PowerManager.shared.beginActivity(reason: "Chorus Turn (\(clean))")
        echoUser(prompt)
        lastError = nil
        let idsJSON = Self.jsonIDs(attachments)
        queue.async { [weak self] in
            let json = prompt.withCString { p in
                agent.withCString { a in
                    idsJSON.withCString { ids in
                        Self.string(from: chorus_run_turn_with_attachments(h.raw, a, p, ids, level))
                    }
                }
            }
            let result = Self.decode(TurnResult.self, json)
            DispatchQueue.main.async {
                PowerManager.shared.endActivity()
                self?.busy = false
                self?.endLive()
                if let r = result, r.ok {
                    self?.contextUsed = r.context_used
                    self?.contextWindow = r.context_window
                } else {
                    if !Self.isStop(result?.error) { self?.lastError = result?.error ?? "turn failed" }
                }
                self?.refresh()
                self?.compactIfIdle()
            }
        }
    }

    /// Run one turn against a relay chain (comma-separated agent names).
    func sendRelay(
        _ prompt: String, agents: String, level: Int32, attachments: [Int64] = [], memoryReview: Bool = false,
        memoryAccounts: [String] = []
    ) {
        guard let h = handle, !busy else { return }
        busy = true; lastError = nil
        let first = agents.split(separator: ",").first.map(String.init) ?? agents
        let clean = first.split(separator: "@", maxSplits: 1).first.map(String.init) ?? first
        liveAgent = clean
        PowerManager.shared.beginActivity(reason: "Chorus Relay (\(clean))")
        echoUser(prompt)
        let idsJSON = Self.jsonIDs(attachments)
        queue.async { [weak self] in
            let json = prompt.withCString { p in
                agents.withCString { a in
                    if memoryReview {
                        guard let data = try? JSONEncoder().encode(memoryAccounts) else { return "" }
                        return String(decoding: data, as: UTF8.self).withCString {
                            Self.string(from: chorus_run_memory_team(h.raw, a, p, $0))
                        }
                    }
                    return idsJSON.withCString { ids in
                        Self.string(from: chorus_run_relay_with_attachments(h.raw, a, p, ids, level))
                    }
                }
            }
            let obj = Self.decode(TurnResult.self, json)
            DispatchQueue.main.async {
                PowerManager.shared.endActivity()
                self?.busy = false
                self?.endLive()
                if let r = obj, r.ok {
                    // Every composer turn goes through relay; dropping these
                    // left the context pane stuck on "no turn yet".
                    if let u = r.context_used { self?.contextUsed = u }
                    if let w = r.context_window { self?.contextWindow = w }
                } else if !Self.isStop(obj?.error) { self?.lastError = obj?.error ?? "relay failed" }
                self?.refresh()
                if !memoryReview { self?.compactIfIdle() }
            }
        }
    }

    /// Plan mode: one read-only turn that answers with a plan. Rust forces
    /// read-only and adds the plan instructions to the prompt; on success the
    /// chain is kept so `approvePlan` can hand the same agents the go-ahead.
    func sendPlan(_ prompt: String, agents: String, attachments: [Int64] = []) {
        guard let h = handle, !busy else { return }
        busy = true; lastError = nil
        let first = agents.split(separator: ",").first.map(String.init) ?? agents
        liveAgent = first.split(separator: "@", maxSplits: 1).first.map(String.init) ?? first
        PowerManager.shared.beginActivity(reason: "Chorus Plan (\(liveAgent ?? first))")
        echoUser(prompt)
        let idsJSON = Self.jsonIDs(attachments)
        queue.async { [weak self] in
            let json = prompt.withCString { p in
                agents.withCString { a in
                    idsJSON.withCString { ids in
                        Self.string(from: chorus_run_plan_with_attachments(h.raw, a, p, ids))
                    }
                }
            }
            let obj = Self.decode(TurnResult.self, json)
            DispatchQueue.main.async {
                PowerManager.shared.endActivity()
                self?.busy = false
                self?.endLive()
                if let r = obj, r.ok {
                    if let u = r.context_used { self?.contextUsed = u }
                    if let w = r.context_window { self?.contextWindow = w }
                    self?.pendingPlanAgents = agents
                } else if !Self.isStop(obj?.error) { self?.lastError = obj?.error ?? "plan failed" }
                self?.refresh()
                self?.compactIfIdle()
            }
        }
    }

    /// Orchestra mode turn. Who leads, its read-only permission, failover to
    /// the backup and the children's caps are all decided in Rust; this only
    /// passes the Settings values through.
    func sendOrchestra(_ prompt: String, primary: String, backup: String,
                       concurrency: Int, maxChildren: Int, maxMinutes: Int,
                       level: Int32, attachments: [Int64] = []) {
        guard let h = handle, !busy else { return }
        busy = true; lastError = nil
        PowerManager.shared.beginActivity(reason: "Chorus Orchestra")
        echoUser(prompt)
        let idsJSON = Self.jsonIDs(attachments)
        queue.async { [weak self] in
            let json = prompt.withCString { p in
                idsJSON.withCString { ids in
                    primary.withCString { pr in
                        backup.withCString { bk in
                            Self.string(from: chorus_run_orchestra(
                                h.raw, p, ids, pr, bk,
                                Int32(concurrency), Int32(maxChildren), Int32(maxMinutes), level))
                        }
                    }
                }
            }
            let obj = Self.decode(TurnResult.self, json)
            DispatchQueue.main.async {
                PowerManager.shared.endActivity()
                self?.busy = false
                self?.endLive()
                if let r = obj, r.ok {
                    if let u = r.context_used { self?.contextUsed = u }
                    if let w = r.context_window { self?.contextWindow = w }
                } else if !Self.isStop(obj?.error) { self?.lastError = obj?.error ?? "orchestra failed" }
                self?.refresh()
                self?.compactIfIdle()
            }
        }
    }

    /// Compare mode — fork per agent, run the prompt on each.
    func compare(_ prompt: String, agents: String, level: Int32, options: String? = nil,
                 completion: @escaping (String) -> Void) {
        guard let h = handle, !busy else { return }
        busy = true; lastError = nil
        PowerManager.shared.beginActivity(reason: "Chorus Compare")
        queue.async { [weak self] in
            let json = prompt.withCString { p in
                agents.withCString { a in
                    if let options {
                        return options.withCString { o in
                            Self.string(from: chorus_compare_ex(h.raw, a, p, level, o))
                        }
                    }
                    return Self.string(from: chorus_compare(h.raw, a, p, level))
                }
            }
            DispatchQueue.main.async {
                PowerManager.shared.endActivity()
                self?.busy = false
                self?.endLive()
                self?.refresh()
                completion(json)
            }
        }
    }

    /// Hand the session to another agent.
    func handoff(to: String, reason: String, goal: String, done: [String], pending: [String], level: Int32,
                 completion: @escaping (HandoffResult?) -> Void) {
        guard let h = handle, !busy else { return }
        busy = true
        lastError = nil
        let doneJSON = Self.jsonArray(done)
        let pendingJSON = Self.jsonArray(pending)
        queue.async { [weak self] in
            let json = to.withCString { t in
                reason.withCString { r in
                    goal.withCString { g in
                        doneJSON.withCString { d in
                            pendingJSON.withCString { p in
                                Self.string(from: chorus_handoff(h.raw, t, r, g, d, p, level))
                            }
                        }
                    }
                }
            }
            let result = Self.decode(HandoffResult.self, json)
            DispatchQueue.main.async {
                self?.busy = false
                self?.endLive()
                if result?.ok != true { self?.lastError = result?.error ?? "handoff failed" }
                self?.refresh()
                completion(result)
            }
        }
    }

    /// `chorus_working_diff` runs `git add -A` under the hood (checkpoint.rs)
    /// — on a large or iCloud-synced workspace that can take a while, so
    /// this hops to the background queue rather than blocking whatever
    /// thread called `refresh()` (including the main thread, since several
    /// call sites are already inside a `DispatchQueue.main.async`).
    static func isStop(_ e: String?) -> Bool { e?.contains("หยุดโดยผู้ใช้") == true }

    func refresh() {
        guard let h = handle else { return }
        refreshCopy()
        // The thread comes from the delta pull on the read-only handle; only
        // without one (no file-backed store) does it fall back to a full read.
        if reader != nil { pullDelta() }
        let full = reader == nil
        queue.async { [weak self] in
            let eventsJSON = full ? Self.string(from: chorus_transcript_json(h.raw)) : ""
            let attachmentsJSON = Self.string(from: chorus_list_attachments(h.raw))
            let diffJSON = Self.string(from: chorus_working_diff(h.raw))
            // Parse here, off the main thread, once per refresh — views read
            // `diffHunks` instead of re-parsing the diff on every render.
            let diffResult = Self.decode(DiffResult.self, diffJSON)
            let diff = diffResult.map { $0.diff ?? "" }
            let tests = Set(diffResult?.test_files ?? [])
            let hunks = diff.map(parseHunks)
            let memJSON = Self.string(from: chorus_memory_state(h.raw))
            let taskJSON = Self.string(from: chorus_task_state(h.raw))
            let warmJSON = Self.string(from: chorus_uncompacted(h.raw))
            let taintJSON = Self.string(from: chorus_turn_taints_json(h.raw))
            DispatchQueue.main.async {
                guard let self else { return }
                if let t = Self.decode(TurnTaintsResult.self, taintJSON)?.turns, t.map(\.last_seq) != self.turnTaints.map(\.last_seq) {
                    self.turnTaints = t
                }
                if full, let rows = Self.decode([LedgerEvent].self, eventsJSON) {
                    self.events = rows
                    self.lastSeq = rows.last(where: { $0.seq > 0 })?.seq ?? 0
                }
                if let rows = Self.decode(SessionAttachmentList.self, attachmentsJSON)?.attachments {
                    self.update(\.attachments, rows)
                }
                if let t = Self.decode(TaskStateResult.self, taskJSON) {
                    self.update(\.taskState, t.text ?? "")
                }
                if let w = Self.decode(WarmTierResult.self, warmJSON) {
                    self.update(\.uncompacted, w.pending ?? 0)
                }
                if let diff, let hunks, diff != self.workingDiff {
                    self.setWorkingDiff(diff, hunks: hunks, testFiles: tests)
                }
                self.update(\.uncommitted, diffResult?.uncommitted)
                if let s = Self.decode(MemoryState.self, memJSON) {
                    self.update(\.facts, s.facts ?? [])
                    self.update(\.pending, s.pending ?? [])
                }
            }
        }
    }

    private struct TaskStateResult: Codable {
        let ok: Bool?
        let text: String?
    }
    private struct WarmTierResult: Codable {
        let ok: Bool?
        let pending: Int64?
    }
    private struct CompactResult: Codable {
        let ok: Bool?
        let compacted: Int?
        let remaining: Int?
        let model: String?
        let error: String?
    }
    private struct HandoffAutoResult: Codable {
        let ok: Bool?; let to: String?; let goal: String?; let echo_back: String?; let error: String?
    }
    /// Live task checklist from chorus_task_update for the current session.
    @Published var checklist: [ChecklistItem] = []

    /// Pin the model an agent runs. Must be called for the picker to mean
    /// anything: the engine defaults to whatever the agent's own CLI is
    /// configured for, so without this the picker changes a label and nothing
    /// else — which is exactly what it did until this existed.
    func setModel(agent: String, model: String) {
        guard let h = handle else { return }
        queue.async {
            agent.withCString { a in
                model.withCString { m in
                    _ = Self.string(from: chorus_set_model(h.raw, a, m))
                }
            }
        }
    }

    /// Start `agent`'s bridge ahead of the turn (see `chorus_prewarm`).
    func prewarm(agent: String) {
        guard let h = handle else { return }
        queue.async {
            agent.withCString { a in
                _ = Self.string(from: chorus_prewarm(h.raw, a))
            }
        }
    }

    /// Task checklist items for a session.
    struct ChecklistItem: Identifiable, Codable, Equatable {
        var id: String { text }
        let text: String
        let done: Bool
        let in_progress: Bool
    }
    struct ChecklistResult: Codable {
        let ok: Bool
        let items: [ChecklistItem]?
    }

    func loadChecklist(db: String, sessionID: Int64) {
        guard sessionID >= 0 else {
            self.checklist = []
            return
        }
        ioQueue.async { [weak self] in
            let json = db.withCString { Self.string(from: chorus_get_checklist_json($0, sessionID)) }
            let r = Self.decode(ChecklistResult.self, json)
            DispatchQueue.main.async {
                self?.checklist = r?.items ?? []
            }
        }
    }

    /// Numbers for the metrics strip; nil until the first read for this session.
    @Published var metrics: SessionMetrics?
    private struct MetricsResult: Codable { let ok: Bool; let metrics: SessionMetrics? }

    /// Ask Rust for the strip's numbers (store read by path, off the main
    /// thread: the limit lookup may spawn the agent CLI on a cold cache).
    /// The account is the agent that spoke last; no match = no limit chip.
    func refreshMetrics(db: String) {
        let sid = sessionID
        guard sid >= 0 else { metrics = nil; return }
        let account = events.last(where: \.isReply)?.actor ?? ""
        ioQueue.async { [weak self] in
            let json = db.withCString { d in
                account.withCString { a in Self.string(from: chorus_session_metrics(d, sid, a)) }
            }
            let r = Self.decode(MetricsResult.self, json)
            DispatchQueue.main.async {
                guard let self, self.sessionID == sid else { return }
                self.update(\.metrics, r?.metrics)
            }
        }
    }

    /// Hand the session to another agent with nothing typed by the user: the
    /// brief is built from task state the ledger already holds. This is the
    /// difference between "switch agent" being a form and being a button.
    func handoffAuto(to: String, level: Int32) {
        guard let h = handle, !busy else { return }
        // Handing over now: nothing is left to ride with the next message.
        cancelHandoffPrep()
        busy = true
        lastError = nil
        liveAgent = to
        queue.async { [weak self] in
            let json = to.withCString { Self.string(from: chorus_handoff_auto(h.raw, $0, level)) }
            let r = Self.decode(HandoffAutoResult.self, json)
            DispatchQueue.main.async {
                guard let self else { return }
                self.busy = false
                if r?.ok != true { self.lastError = r?.error ?? "ส่งต่อไม่สำเร็จ" }
                self.refresh()
                self.compactIfIdle()
            }
        }
    }

    // MARK: - Handoff prepared by switching model

    /// The brief Rust built when the user picked another provider's model.
    struct PreparedHandoff: Codable, Equatable {
        let ok: Bool?
        let to: String?
        let from: String?
        let goal: String?
        let done: [String]?
        let pending: [String]?
        let constraints: [String]?
        let markdown: String?
        let error: String?
    }

    enum HandoffPrep: Equatable {
        case none
        case preparing(String)
        case ready(PreparedHandoff)
        case failed(String)
    }

    /// There is no "hand over" button: choosing another provider's model in the
    /// composer prepares the handoff in the background, and the next message
    /// carries it. Rust builds the brief from the ledger by rules (no model
    /// call) and holds it; this only mirrors its state for the composer.
    @Published var handoffPrep: HandoffPrep = .none

    /// The agent that answered last in this session, from the ledger.
    var lastAnsweringAgent: String? {
        guard let actor = events.last(where: \.isReply)?.actor else { return nil }
        let base = String(actor.split(separator: "@", maxSplits: 1).first ?? Substring(actor))
        return app?.agents.first(where: { base == $0.id || base.hasPrefix($0.id) })?.id ?? base
    }

    func prepareHandoff(to: String) {
        guard let h = handle, sessionID >= 0 else { return }
        handoffPrep = .preparing(to)
        // Same serial queue as the turns: a switch made mid-turn is prepared
        // when the turn ends, which is when it can first matter.
        queue.async { [weak self] in
            let json = to.withCString { Self.string(from: chorus_prepare_handoff(h.raw, $0)) }
            let r = Self.decode(PreparedHandoff.self, json)
            DispatchQueue.main.async {
                guard let self, case .preparing(let want) = self.handoffPrep, want == to else { return }
                if r?.ok == true, let r { self.handoffPrep = .ready(r) }
                else { self.handoffPrep = .failed(r?.error ?? "เตรียมส่งต่อไม่สำเร็จ") }
            }
        }
    }

    /// The user switched back (or to the same provider): nothing to hand over.
    func cancelHandoffPrep() {
        guard handoffPrep != .none else { return }
        handoffPrep = .none
        guard let h = handle else { return }
        queue.async { _ = Self.string(from: chorus_cancel_handoff(h.raw)) }
    }

    /// A turn to `agent` is starting: if it carries the prepared handoff, the
    /// strip has done its job. (Rust consumes the brief inside the turn.)
    func consumeHandoffPrep(for agent: String) {
        switch handoffPrep {
        case .ready(let p) where p.to == agent: handoffPrep = .none
        case .preparing(let to) where to == agent: handoffPrep = .none
        case .failed: handoffPrep = .none
        default: break
        }
    }

    private struct InspectionResult: Codable {
        let ok: Bool?
        let inspection: ContextInspection?
        let error: String?
    }

    /// What the agent saw, as numbers and a list of what was shortened or
    /// left out — and, with `target` (an agent id), what that agent would get
    /// if the session were handed to it now. Rust builds all of it read-only
    /// (no memory counters bumped, no model call); `completion` gets nil when
    /// there is no open session or the call failed.
    func contextInspection(budget: Int64 = 120_000, target: String = "",
                           completion: @escaping (ContextInspection?) -> Void) {
        guard let h = handle else { return completion(nil) }
        queue.async {
            let json = target.withCString { t in
                Self.string(from: chorus_context_inspect(h.raw, budget, t))
            }
            let r = Self.decode(InspectionResult.self, json)
            DispatchQueue.main.async { completion(r?.inspection) }
        }
    }

    /// Exactly what a turn would hand the agent right now — not a summary of
    /// it, the thing itself. The app claims to carry context between agents;
    /// this is the button that lets someone check.
    func assembledContext(budget: Int64 = 120_000, completion: @escaping (String, Int64) -> Void) {
        guard handle != nil else { return completion("(ยังไม่ได้เปิด session)", 0) }
        contextInspection(budget: budget) { i in
            completion(i?.text ?? "(ประกอบ context ไม่สำเร็จ)", i?.tokens ?? 0)
        }
    }

    /// Fill in missing summary rungs — the warm tier the context assembler
    /// reads. This is the one call that is *allowed* to be slow (it may run a
    /// local model per event), which is exactly why context assembly never
    /// does this work itself.
    ///
    /// It shares `queue` with turns on purpose: the Rust engine handle owns a
    /// SQLite connection that is not safe to touch from two threads, and
    /// `queue` being serial is what keeps that true today. So each pass is
    /// deliberately small — a long session catches up over several turns
    /// instead of making the next turn wait on one big pass.
    func compactIfIdle(limit: Int32 = 40) {
        compactWork?.cancel()
        let work = DispatchWorkItem { [weak self] in self?.compactNow(limit: limit) }
        compactWork = work
        // Wait for the user to go quiet first: a pass holds the engine queue
        // for up to the compaction budget, and the next message would wait on it.
        DispatchQueue.main.asyncAfter(deadline: .now() + 8, execute: work)
    }

    func compactNow(limit: Int32) {
        guard let h = handle, !busy else { return }
        queue.async { [weak self] in
            let json = Self.string(from: chorus_compact(h.raw, limit))
            let r = Self.decode(CompactResult.self, json)
            DispatchQueue.main.async {
                guard let self else { return }
                if let remaining = r?.remaining {
                    self.uncompacted = Int64(remaining)
                }
                LearnIdle.runIfDue(db: self.db)
            }
        }
    }

    /// Set together through `setWorkingDiff` so they never disagree.
    @Published private(set) var workingDiff = ""
    @Published private(set) var diffHunks: [DiffHunk] = []
    /// Files in `diffHunks`, in diff order.
    @Published private(set) var diffFiles: [String] = []

    /// Changed files Rust classified as tests; the Changes pane labels them.
    @Published private(set) var testFiles: Set<String> = []

    /// Changed files git has not committed; nil when the folder is not a git repo.
    @Published fileprivate(set) var uncommitted: [String]?

    func setWorkingDiff(_ diff: String, hunks: [DiffHunk], testFiles: Set<String> = []) {
        workingDiff = diff
        diffHunks = hunks
        self.testFiles = testFiles
        diffFiles = hunks.map(\.file).reduce(into: [String]()) { if !$0.contains($1) { $0.append($1) } }
    }
    @Published var facts: [String] = []
    @Published var pending: [Proposal] = []

    struct Proposal: Codable, Identifiable, Equatable {
        let id: Int64
        let scope: Int64
        let text: String
        /// "fact" | "lesson" | "retire" — decided in Rust; absent from older cores.
        let kind: String?
        let replaces: Int64?
        let evidence: String?
        let suspicious: Bool?
    }
    private struct MemoryState: Codable {
        let ok: Bool?
        let facts: [String]?
        let pending: [Proposal]?
    }

    /// On `queue`, never the main thread: the handle's SQLite connection may
    /// be in use by a running turn, and a main-thread call both raced it and
    /// froze the window while it waited.
    /// Which project's memory this session shares, for the Memory pane label.
    @Published var memoryScope: String?

    func manageMemory(_ action: MemoryAction, global: Bool, completion: @escaping (MemoryReply) -> Void) {
        let h = handle
        let path = ProjectStore.globalMemoryPath
        guard global || h != nil else {
            completion(MemoryReply(error: "เปิดแชตก่อนจัดการความจำ"))
            return
        }
        guard let data = try? JSONEncoder().encode(action),
              let json = String(data: data, encoding: .utf8) else {
            completion(MemoryReply(error: "เตรียมข้อมูลไม่ได้"))
            return
        }
        queue.async { [weak self] in
            let raw = path.withCString { personal in
                json.withCString { Self.string(from: chorus_memory_center(h?.raw, global ? personal : nil, $0)) }
            }
            let reply = Self.decode(MemoryReply.self, raw) ?? MemoryReply(error: "อ่านความจำไม่ได้")
            DispatchQueue.main.async {
                guard let self, self.handle?.raw == h?.raw else { return }
                completion(reply)
                if !global && reply.ok == true && action.action != .list { self.refreshMemory() }
            }
        }
    }

    /// Share facts/approve queue with every folder in the project. Queued
    /// right after open, so it lands before the first turn can.
    /// The project's folders, so agents in this session see the others too.
    func setProjectFolders(_ folders: [String]) {
        guard let h = handle,
              let data = try? JSONEncoder().encode(folders),
              let json = String(data: data, encoding: .utf8) else { return }
        queue.async { [weak self] in
            let res = json.withCString { Self.string(from: chorus_set_project_folders(h.raw, $0)) }
            let r = Self.decode(SimpleResult.self, res)
            DispatchQueue.main.async {
                if r?.ok != true { self?.lastError = "ตั้งโฟลเดอร์ของโปรเจกต์ไม่ได้: \(r?.error ?? "unknown")" }
            }
        }
    }

    func setMemoryDB(_ path: String, projectName: String) {
        guard let h = handle else { return }
        queue.async { [weak self] in
            let json = path.withCString { Self.string(from: chorus_set_memory_db(h.raw, $0)) }
            let r = Self.decode(SimpleResult.self, json)
            DispatchQueue.main.async {
                guard let self else { return }
                if r?.ok == true { self.memoryScope = projectName } else {
                    self.memoryScope = nil
                    self.lastError = "ผูกความจำโปรเจกต์ไม่ได้: \(r?.error ?? "unknown")"
                }
                self.refreshMemory()
            }
        }
    }

    func refreshMemory() {
        guard let h = handle else { return }
        queue.async { [weak self] in
            let json = Self.string(from: chorus_memory_state(h.raw))
            let s = Self.decode(MemoryState.self, json)
            DispatchQueue.main.async {
                guard let self, let s else { return }
                self.update(\.facts, s.facts ?? [])
                self.update(\.pending, s.pending ?? [])
            }
        }
    }

    func review(_ id: Int64, approve: Bool) {
        guard let h = handle else { return }
        // Optimistic: drop the row now, the store catches up on `queue`.
        pending.removeAll { $0.id == id }
        queue.async { _ = Self.string(from: chorus_memory_review(h.raw, id, approve ? 1 : 0)) }
        refreshMemory()
    }

    // All three below run `git` under the hood (checkpoint.rs) — off the
    // main thread for the same reason as `open`/`refresh`.

    func snapshot() {
        guard let h = handle else { return }
        queue.async { [weak self] in
            _ = "manual checkpoint".withCString { chorus_snapshot(h.raw, $0) }
            DispatchQueue.main.async { self?.refresh() }
        }
    }

    /// Reverse-apply `patch` (the hunks the user rejected).
    func rejectHunks(_ patch: String) {
        guard let h = handle else { return }
        queue.async { [weak self] in
            let r = patch.withCString { Self.string(from: chorus_reject_hunks(h.raw, $0)) }
            let obj = Self.decode(SimpleResult.self, r)
            DispatchQueue.main.async {
                if obj?.ok != true { self?.lastError = obj?.error ?? "เอาส่วนนี้ออกไม่ได้" }
                self?.refresh()
            }
        }
    }

    /// Roll the workspace back to the session start. Destructive.
    func revertToStart() {
        guard let h = handle else { return }
        queue.async { [weak self] in
            let r = "".withCString { Self.string(from: chorus_restore(h.raw, $0)) }
            let obj = Self.decode(SimpleResult.self, r)
            DispatchQueue.main.async {
                if obj?.ok != true { self?.lastError = obj?.error ?? "ย้อนไฟล์ไม่สำเร็จ" }
                self?.refresh()
            }
        }
    }

    func addReviewComment(path: String, line: Int, comment: String, snippet: String?) {
        guard let h = handle else { return }
        queue.async {
            _ = path.withCString { cPath in
                comment.withCString { cComment in
                    if let s = snippet {
                        s.withCString { cSnip in
                            Self.string(from: chorus_add_review_comment(h.raw, cPath, Int32(line), cComment, cSnip))
                        }
                    } else {
                        Self.string(from: chorus_add_review_comment(h.raw, cPath, Int32(line), cComment, nil))
                    }
                }
            }
        }
    }

    func fetchPendingReviewComments(completion: @escaping ([Engine.ReviewComment]) -> Void) {
        guard let h = handle else { completion([]); return }
        queue.async {
            let json = Self.string(from: chorus_pending_review_comments(h.raw))
            let res = Self.decode(Engine.PendingCommentsResponse.self, json)
            DispatchQueue.main.async {
                completion(res?.comments ?? [])
            }
        }
    }

    func clearReviewComments() {
        guard let h = handle else { return }
        queue.async {
            _ = Self.string(from: chorus_clear_review_comments(h.raw))
        }
    }

    func fetchReviewSteeringPrompt(completion: @escaping (String) -> Void) {
        guard let h = handle else { completion(""); return }
        queue.async {
            let json = Self.string(from: chorus_review_steering_prompt(h.raw))
            let res = Self.decode(Engine.SteeringPromptResponse.self, json)
            DispatchQueue.main.async {
                completion(res?.prompt ?? "")
            }
        }
    }

    func updateSessionCost(db: String, id: Int64) {
        guard id >= 0, !db.isEmpty else {
            self.sessionCostUSD = nil
            return
        }
        ioQueue.async {
            let cost = db.withCString { cDb in
                chorus_session_cost_usd(cDb, id)
            }
            DispatchQueue.main.async {
                self.update(\.sessionCostUSD, cost < 0.0 ? nil : cost)
            }
        }
    }

    /// Timeline buttons. Same rewind as a message's right-click menu: the
    /// chat continues in a fork (nothing is deleted) and files are restored
    /// after a snapshot of the current tree. `ws`/`sessionID` are kept for the
    /// call sites; the open engine handle is the session that is rewound.
    func rewindCheckpoint(db: String, ws: String, sessionID: Int64, targetSeq: Int64, mode: String, completion: @escaping (Bool, String?) -> Void) {
        guard sessionID == self.sessionID, !ws.isEmpty else {
            completion(false, "session หรือโฟลเดอร์ไม่ถูกต้อง")
            return
        }
        rewind(beforeSeq: targetSeq,
               code: mode != "ledger_only",
               conversation: mode != "code_only",
               db: db) { _, error in completion(error == nil, error) }
    }

    private struct RewindResult: Codable {
        let ok: Bool
        let session_id: Int64?
        let text: String?
        let error: String?
    }

    /// Rewind to just before the user's message `seq`; Rust decides what that
    /// means (fork, file restore, backup snapshot). On success the fork is
    /// opened and `completion` gets the message text to offer again.
    func rewind(beforeSeq seq: Int64, code: Bool, conversation: Bool, db: String,
                completion: @escaping (_ text: String?, _ error: String?) -> Void) {
        guard let h = handle, !busy else {
            completion(nil, "รอให้ agent ทำงานเสร็จก่อนแล้วค่อยย้อน")
            return
        }
        let current = sessionID
        queue.async { [weak self] in
            let json = Self.string(from: chorus_rewind_before_json(h.raw, seq, code ? 1 : 0, conversation ? 1 : 0))
            let r = Self.decode(RewindResult.self, json)
            DispatchQueue.main.async {
                guard let self else { return }
                guard let r, r.ok, let id = r.session_id else {
                    completion(nil, r?.error ?? "ย้อนกลับไม่สำเร็จ")
                    return
                }
                if code { self.setWorkingDiff("", hunks: []) }
                if id != current { self.app?.reopen(db: db, sessionID: id, folder: self.folder) } else { self.refresh() }
                completion(r.text, nil)
            }
        }
    }

    @Published public var lastVerification: Engine.VerificationData? = nil
    @Published public var isVerifyingWorkspace: Bool = false
    public var isVerifying: Bool { isVerifyingWorkspace }

    func verifyWorkspace(ws: String, completion: ((Engine.VerificationData?, String?) -> Void)? = nil) {
        guard !ws.isEmpty else { return }
        isVerifyingWorkspace = true
        ioQueue.async { [weak self] in
            let json = ws.withCString { cWs in
                Self.string(from: chorus_verify_workspace_json(cWs))
            }
            let res = Self.decode(Engine.VerifyWorkspaceResponse.self, json)
            DispatchQueue.main.async { [weak self] in
                self?.isVerifyingWorkspace = false
                if res?.ok == true {
                    self?.lastVerification = res?.verification
                    completion?(res?.verification, nil)
                } else {
                    completion?(nil, res?.error ?? "ตรวจสอบโค้ดไม่สำเร็จ")
                }
            }
        }
    }

    func verifyWorkspace(workspace: String, completion: @escaping (Engine.VerificationResult?, String?) -> Void) {
        verifyWorkspace(ws: workspace) { data, err in
            completion(data, err)
        }
    }

    // MARK: open and close

    /// True from the start of `open` until the handle is live or failed.
    private(set) var opening = false

    /// Open the handle and read its transcript off the main thread (a first
    /// snapshot of a big folder is slow), then publish everything in one step.
    /// `done(false)` leaves the runtime as it was, with `lastError` set.
    func open(_ make: @escaping @Sendable () -> OpaquePointer?, done: @escaping (Bool) -> Void) {
        guard handle == nil, !opening else { return }
        opening = true
        lastError = nil
        let personalPath = ProjectStore.globalMemoryPath
        let ctx = CallbackContext(raw: Unmanaged.passRetained(CallbackBox(self)).toOpaque())
        context = ctx
        queue.async {
            let h = make()
            // Every session starts with the user's computer-use switch.
            if let h {
                // Agents may ask the person a question in any mode, not only
                // "ask first" — a question is not a permission.
                chorus_set_question_callback(h, AgentPromptCallbacks.question, ctx.raw)
                chorus_set_secret_callback(h, AgentPromptCallbacks.secret, ctx.raw)
                chorus_set_variants_callback(h, AgentPromptCallbacks.variants, ctx.raw)
                chorus_set_browser_callback(h, AgentPromptCallbacks.browser, ctx.raw)
                Self.applySettings(h)
            }
            let personalResult = h.flatMap { handle in
                personalPath.withCString { path in
                    Self.decode(SimpleResult.self, Self.string(from: chorus_set_global_memory(handle, path)))
                }
            }
            let eventsJSON = h.map { Self.string(from: chorus_transcript_json($0)) } ?? ""
            let presetJSON = h.map { Self.initialRoutePreset($0) } ?? ""
            let attachmentsJSON = h.map { Self.string(from: chorus_list_attachments($0)) } ?? ""
            let usageJSON = h.map { Self.string(from: chorus_session_usage($0)) } ?? ""
            let r = h.flatMap { chorus_reader_open($0) }.map(Handle.init)
            let place = h.flatMap { Self.decode(Place.self, Self.string(from: chorus_session_place($0))) }
            let opened = h.map(Handle.init)
            DispatchQueue.main.async {
                self.opening = false
                guard let opened else {
                    self.lastError = "เปิด session ไม่ได้ (โฟลเดอร์ยังอยู่ไหม?)"
                    done(false)
                    return
                }
                // Seed the meter from the stored usage; nil only for a session
                // that never reported any.
                let usage = Self.decode(SessionUsageResult.self, usageJSON)?.usage
                self.contextUsed = usage?.context_used
                self.contextWindow = usage?.context_window
                self.sessionTokensIn = usage?.tokens_in ?? 0
                self.sessionTokensOut = usage?.tokens_out ?? 0
                self.sessionCostUSD = usage?.cost_usd
                if personalResult?.ok != true {
                    self.lastError = personalResult?.error ?? "เปิดความจำกลางไม่ได้"
                }
                self.handle = opened
                self.reader = r
                self.copyPath = place?.project == nil ? nil : place?.cwd
                self.draft = nil
                self.sessionID = chorus_engine_session_id(opened.raw)
                self.key = StoreSession(db: self.db, id: self.sessionID)
                self.events = Self.decode([LedgerEvent].self, eventsJSON) ?? []
                self.lastSeq = self.events.last(where: { $0.seq > 0 })?.seq ?? 0
                self.attachments = Self.decode(SessionAttachmentList.self, attachmentsJSON)?.attachments ?? []
                self.applyRoutePreset(presetJSON)
                self.loadChecklist(db: self.db, sessionID: self.sessionID)
                self.refresh()
                done(true)
            }
        }
    }

    /// First message of a draft: create its session, then `then()` once the
    /// handle is live (the caller sends from there). On failure the draft
    /// stays and the error shows, so the send can be retried.
    func commitDraft(title: String = "session", then: @escaping () -> Void) {
        guard let d = draft else { return }
        open({ title.withCString { chorus_draft_commit(d.id, $0) } }) { [weak self] ok in
            guard let self, ok else { return }
            self.app?.sessionOpened(self)
            then()
        }
    }

    /// Free the handles once queued work is done. The runtime is finished
    /// after this; `Engine` drops it.
    func close() {
        compactWork?.cancel()
        browser.closeAll()
        dismissAgentPrompts()
        if pendingAsk != nil { answerPermission(.deny) }
        if let r = reader {
            reader = nil
            readQueue.async { chorus_reader_free(r.raw) }
        }
        guard let h = handle else { return }
        handle = nil
        queue.async { chorus_engine_free(h.raw) }
    }

    /// The Settings switches a handle carries. Runs on the handle's queue.
    nonisolated private static func applySettings(_ h: OpaquePointer) {
        let d = UserDefaults.standard
        chorus_set_computer_use(h, d.bool(forKey: Engine.computerUseKey) ? 1 : 0)
        chorus_set_claude_chrome(h, d.bool(forKey: Engine.claudeChromeKey) ? 1 : 0)
        chorus_set_claude_auto_memory(h, d.bool(forKey: Engine.claudeAutoMemoryKey) ? 1 : 0)
        chorus_set_hide_secret_files(h, Engine.hideSecretFiles ? 1 : 0)
    }

    /// A Settings switch changed: this session follows from its next turn.
    func settingsChanged() {
        guard let h = handle else { return }
        queue.async { Self.applySettings(h.raw) }
    }

    /// Back on screen: catch up on what is not kept current off screen.
    func shown() {
        lastShown = Date()
        wasShown = true
        guard isOpen else { return }
        if busy { return scheduleLiveDiff() }
        // Another session may have changed the folder or the shared memory.
        refresh()
    }

    /// `chorus_monitor_json` with this session's handle, so a clean-up cannot
    /// race its connection and its checkpoint base is protected from a prune.
    func monitor(_ request: String, completion: @escaping (String) -> Void) {
        let h = handle
        queue.async {
            let s = Self.string(from: chorus_monitor_json(h?.raw, request))
            DispatchQueue.main.async { completion(s) }
        }
    }

    /// Delete this session's rows after the handle is gone.
    func closeThenDelete(force: Bool = false, done: @escaping (String?) -> Void) {
        let db = db, id = sessionID
        close()
        queue.async {
            let json = db.withCString { Self.string(from: chorus_delete_session($0, id, force ? 1 : 0)) }
            let r = Self.decode(SimpleResult.self, json)
            DispatchQueue.main.async { done(r?.ok == true ? nil : r?.error ?? "unknown") }
        }
    }

    // MARK: its own copy of the project

    private struct Place: Decodable { let cwd: String?; let project: String? }
    struct CopyStatus: Decodable, Equatable {
        let files: [String]
        /// New files that look like secrets; never merged.
        let left_out: [String]
        /// Files still holding conflict markers.
        let conflicts: [String]
    }
    private struct CopyResult: Decodable { let ok: Bool; let result: String?; let files: [String]?; let prompt: String?; let error: String? }

    /// Off the engine queue: it only reads files, and git may take a moment.
    private func refreshCopy() {
        guard let copy = copyPath, !busy else { return }
        ioQueue.async { [weak self] in
            let s = Self.decode(CopyStatus.self, copy.withCString { Self.string(from: chorus_copy_status($0)) })
            DispatchQueue.main.async {
                guard let self, self.copyStatus != s else { return }
                self.copyStatus = s
            }
        }
    }

    /// Bring the copy's work into the project (uncommitted). A conflict leaves
    /// the project alone and lists the files.
    func mergeCopy() {
        guard let h = handle, copyPath != nil, !merging, !busy else { return }
        merging = true
        mergeNote = nil
        queue.async { [weak self] in
            let r = Self.decode(CopyResult.self, Self.string(from: chorus_copy_merge(h.raw)))
            DispatchQueue.main.async {
                guard let self else { return }
                self.merging = false
                self.copyConflict = r?.result == "conflict" ? r?.files ?? [] : []
                switch r?.result {
                case "merged": self.mergeNote = "รวมเข้าโปรเจกต์แล้ว \(r?.files?.count ?? 0) ไฟล์ ยังไม่ได้ commit"
                case "nothing": self.mergeNote = "ไม่มีอะไรต้องรวม"
                case "conflict": break
                default: self.lastError = "รวมไม่ได้: \(r?.error ?? "unknown")"
                }
                self.refresh()
            }
        }
    }

    /// Bring the project's side of the conflict into the copy. `then` gets the
    /// message that asks the agent to settle it (Rust writes it).
    func takeConflicts(then: @escaping (String) -> Void) {
        guard let h = handle, !merging, !busy else { return }
        merging = true
        queue.async { [weak self] in
            let r = Self.decode(CopyResult.self, Self.string(from: chorus_copy_take_conflicts(h.raw)))
            DispatchQueue.main.async {
                guard let self else { return }
                self.merging = false
                guard r?.ok == true else {
                    self.lastError = "ดึงจุดที่ชนมาไว้ในสำเนาไม่ได้: \(r?.error ?? "unknown")"
                    return
                }
                self.copyConflict = []
                if r?.files?.isEmpty == false, let prompt = r?.prompt {
                    then(prompt)
                } else {
                    // Settled meanwhile: nothing for an agent to do.
                    self.mergeCopy()
                }
            }
        }
    }

    private struct CallbackContext: @unchecked Sendable {
        let raw: UnsafeMutableRawPointer
    }
    private var context: CallbackContext?
}

// MARK: - Next-message hint (composer Tab)

extension SessionRuntime {
    private struct Exchange: Codable { let ok: Bool; let user: String?; let agent: String? }
    private struct Hint: Codable { let ok: Bool; let text: String? }

    /// Read the last exchange on the turn queue (it touches SQLite), then ask
    /// the local model off it — a slow Ollama must never hold up a turn.
    func loadNextHint(model: String) {
        guard let h = handle, !model.isEmpty else { return }
        let session = sessionID
        queue.async { [weak self] in
            let ex = Self.decode(Exchange.self, Self.string(from: chorus_last_exchange(h.raw)))
            guard let user = ex?.user, let agent = ex?.agent, !agent.isEmpty else { return }
            DispatchQueue.global(qos: .utility).async {
                let json = model.withCString { m in user.withCString { u in agent.withCString { a in
                    Self.string(from: chorus_suggest_reply(m, u, a)) } } }
                let hint = Self.decode(Hint.self, json)?.text
                DispatchQueue.main.async {
                    // Dropped if a new turn started or the session changed meanwhile.
                    guard let self, !self.busy, self.sessionID == session else { return }
                    self.nextHint = hint
                }
            }
        }
    }
}
