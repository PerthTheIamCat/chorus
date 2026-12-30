import CChorus
import Combine
import AppKit
import Foundation
import PDFKit
import UniformTypeIdentifiers

/// A ledger event as the shell sees it. Mirrors the FFI JSON.
struct LedgerEvent: Codable, Identifiable, Hashable {
    let seq: Int64
    let kind: String
    let actor: String
    let body: String
    let model_id: String?
    let cost_usd: Double?
    var id: Int64 { seq }
    /// Said by an agent: not the person, nor Chorus noting a stopped turn.
    var isReply: Bool { kind == "msg" && actor != "user" && actor != "chorus" }

    init(seq: Int64, kind: String, actor: String, body: String, model_id: String?, cost_usd: Double? = nil) {
        self.seq = seq
        self.kind = kind
        self.actor = actor
        self.body = body
        self.model_id = model_id
        self.cost_usd = cost_usd
    }
}

struct SessionAttachment: Decodable, Identifiable, Hashable {
    let id: Int64
    let name: String
    let media_type: String
    let size: Int64
    let status: String
    let readable: Bool
    let event_seq: Int64?
}

struct SessionAttachmentList: Decodable {
    let ok: Bool
    let attachments: [SessionAttachment]?
}

struct TurnResult: Codable {
    let ok: Bool
    let user_seq: Int64?
    let agent_event_count: Int?
    let message: String?
    let context_used: Int64?
    let context_window: Int64?
    let stop_reason: String?
    let error: String?
}

struct DiffResult: Codable {
    let ok: Bool?
    let diff: String?
    /// Changed paths Rust judged to be tests (drawn as a "แก้เทสต์" label).
    let test_files: [String]?
    /// Of those, what git has not committed yet; nil when the folder is not a git repo.
    var uncommitted: [String]? = nil
}

struct SimpleResult: Codable {
    let ok: Bool?
    let error: String?
}

struct ImportedAttachmentResult: Decodable {
    struct Item: Decodable {
        let id: Int64
        let name: String
        let media_type: String
        let size: Int64
        let readable: Bool
    }
    let ok: Bool
    let attachment: Item?
    let error: String?
}

private struct CatalogPlanResult: Decodable {
    let ok: Bool
    let error: String?
    let plan: InstallPlan?
}

private struct DashboardResult: Decodable {
    let ok: Bool
    let error: String?
    let dashboard: ToolDashboard?
}

private struct CatalogProgressResult: Decodable {
    let progress: CatalogProgress?
}

private struct CatalogLatestResult: Decodable {
    struct Row: Decodable { let id: String; let installed: String; let latest: String }
    let ok: Bool
    let entries: [Row]?
}

private struct CatalogListResult: Decodable {
    struct Entry: Decodable {
        struct Installed: Decodable {
            struct Health: Decodable { let healthy: Bool; let detail: String }
            let version: String
            let artifact_integrity: String?
            let health: Health
        }
        let id: String
        let title: String
        let source: String
        let maintainer: String
        let license: String
        let modes: [String]
        let required_runtimes: [String]
        let actions: [String]
        let project_access: [String]
        let network: String
        let secret_names: [String]
        let installed: Installed?
        let enabled: Bool
        let can_remove: Bool
        let missing_installer: String?
        let brew_formula: String?
        let installed_method: String?
    }
    let ok: Bool
    let entries: [Entry]?
    let error: String?
}

private struct RouterModelsResult: Decodable {
    struct Item: Decodable {
        let name: String
        let size_bytes: UInt64?
    }
    let ok: Bool
    let models: [Item]?
    let error: String?
}

struct HandoffResult: Codable {
    let ok: Bool
    let handoff_seq: Int64?
    let from: String?
    let to: String?
    let brief_markdown: String?
    let echo_back: String?
    let stop_reason: String?
    let error: String?
}

/// Thin Swift front for the Chorus C ABI. All logic is in Rust; this class
/// only marshals strings and hops threads (design rule 2.3).
///
/// It holds what the whole app shares (agents, accounts, session lists) and
/// the open sessions. Everything about one session is a `SessionRuntime`;
/// `engine.busy`, `engine.events` and the rest read the one on screen. Code
/// that finishes later (a closure, a queued send) must keep its own runtime:
/// `current` may be another session by then.
@MainActor
@dynamicMemberLookup
final class Engine: ObservableObject, CoreJSON {
    // MARK: open sessions

    /// The session on screen.
    @Published private(set) var current: SessionRuntime
    /// Every open one, the one on screen included.
    private(set) var runtimes: [SessionRuntime] = []
    /// Only the session on screen redraws the window. The others reach the
    /// sidebar through `sessionStatus` and `attention`.
    private var currentChanges: AnyCancellable?
    /// The session being opened to replace the one on screen, which stays
    /// until then: clearing first made every switch blink through an empty view.
    @Published private var next: SessionRuntime?
    private var openings: [StoreSession: SessionRuntime] = [:]
    /// Who else waits for a session being opened (`withSession`).
    private var waiters: [StoreSession: [(SessionRuntime?) -> Void]] = [:]
    var switching: Bool { next != nil }
    /// Idle sessions kept open besides the one on screen, so going back is instant.
    static let keepIdle = 3
    /// What was typed and chosen in sessions that were closed to save memory.
    private var parkedComposers: [StoreSession: Composer] = [:]
    /// Questions waiting for the person, per open session (sidebar badge).
    @Published private(set) var attention: [StoreSession: Int] = [:]
    /// Some session asked or was answered.
    let prompts = PassthroughSubject<Void, Never>()

    /// Set by `ShellModel`, which owns what happens around a turn.
    var onOpened: (SessionRuntime) -> Void = { _ in }
    var onShown: (SessionRuntime) -> Void = { _ in }
    var onBusyChanged: (SessionRuntime) -> Void = { _ in }

    init() {
        let blank = SessionRuntime(composer: Composer())
        current = blank
        blank.app = self
        runtimes = [blank]
        followCurrent()
    }

    subscript<T>(dynamicMember path: KeyPath<SessionRuntime, T>) -> T { current[keyPath: path] }

    subscript<T>(dynamicMember path: ReferenceWritableKeyPath<SessionRuntime, T>) -> T {
        get { current[keyPath: path] }
        set { current[keyPath: path] = newValue }
    }

    private func followCurrent() {
        currentChanges = current.objectWillChange.sink { [weak self] in self?.objectWillChange.send() }
    }

    /// The turn on screen waits for another session (one writer per folder,
    /// and the limit on turns at once).
    var isQueued: Bool { isQueued(current) }
    func isQueued(_ rt: SessionRuntime) -> Bool { rt.key.flatMap { sessionStatus[$0] } == "queued" }

    private var storeKeys: [String: String] = [:]
    /// `StoreSession.canonical`, remembered: the sidebar asks for every row.
    func storeKey(_ db: String) -> String {
        if let k = storeKeys[db] { return k }
        let k = StoreSession.canonical(db)
        if FileManager.default.fileExists(atPath: db) { storeKeys[db] = k }
        return k
    }

    func runtime(_ key: StoreSession) -> SessionRuntime? { runtimes.first { $0.key == key } }

    /// The session whose agent asks to use an app on this Mac, wherever the
    /// person is looking (Rust lets one ask at a time).
    var appAsker: SessionRuntime? { runtimes.first { $0.pendingAsk?.kind == "computer" } }

    /// Put a session on screen. Nothing about it is reopened or reread first.
    private func show(_ rt: SessionRuntime) {
        next = nil
        guard rt !== current else { return }
        showMemoryCenter = false
        current = rt
        followCurrent()
        rt.shown()
        onShown(rt)
        trim()
    }

    /// Open a stored session, or go back to it if it is already open.
    func reopen(db: String, sessionID: Int64, folder: String) {
        let key = StoreSession(db: db, id: sessionID)
        if let rt = runtime(key) { show(rt); return }
        if let rt = openings[key] { next = rt; return }
        next = beginOpening(key, db: db, folder: folder)
    }

    /// Use a stored session without putting it on screen (a paired phone sent
    /// it something). `nil` when it cannot be opened.
    func withSession(db: String, sessionID: Int64, folder: String, _ use: @escaping (SessionRuntime?) -> Void) {
        let key = StoreSession(db: db, id: sessionID)
        if let rt = runtime(key) { return use(rt) }
        waiters[key, default: []].append(use)
        if openings[key] == nil { beginOpening(key, db: db, folder: folder) }
    }

    @discardableResult
    private func beginOpening(_ key: StoreSession, db: String, folder: String) -> SessionRuntime {
        loadSubagents(db: db)
        let rt = SessionRuntime(app: self, db: db, folder: folder,
                                composer: parkedComposers.removeValue(forKey: key) ?? Composer(like: current.composer))
        openings[key] = rt
        let id = key.id
        rt.open({ chorus_engine_reopen(db, id) }) { [weak self, weak rt] ok in
            guard let self, let rt else { return }
            self.openings[key] = nil
            let wanted = self.next === rt
            let waiting = self.waiters.removeValue(forKey: key) ?? []
            guard ok else {
                waiting.forEach { $0(nil) }
                if wanted {
                    self.current.lastError = rt.lastError
                    self.next = nil
                    self.onShown(self.current)
                }
                return
            }
            self.runtimes.append(rt)
            self.sessionOpened(rt)
            // Before `trim`: a session given work is not idle.
            waiting.forEach { $0(rt) }
            // Another row was clicked meanwhile: keep this one ready, off screen.
            if wanted { self.show(rt) } else { self.trim() }
        }
        return rt
    }

    /// A session got its handle (opened, or a draft's first message).
    func sessionOpened(_ rt: SessionRuntime) { onOpened(rt) }

    private struct DraftResult: Codable { let ok: Bool; let draft: DraftInfo?; let reused: Bool?; let error: String? }

    /// A new session before its first message: in-memory only (Rust
    /// `drafts`), so pressing ✎ and walking away leaves no empty row. Shows
    /// the unsent one for `cwd` if there is one (Rust decides).
    func openDraft(db: String, cwd: String) {
        let json = db.withCString { d in cwd.withCString { Self.string(from: chorus_draft_open(d, $0)) } }
        guard let d = Self.decode(DraftResult.self, json)?.draft else {
            current.lastError = "เปิด session ใหม่ไม่ได้"
            return
        }
        if let rt = runtimes.first(where: { $0.draft?.id == d.id }) { show(rt); return }
        let rt = SessionRuntime(app: self, db: d.db, folder: cwd, composer: Composer(like: current.composer))
        rt.draft = d
        runtimes.append(rt)
        show(rt)
    }

    /// Drafts worth a sidebar row: the one on screen, and any with something in it.
    var drafts: [SessionRuntime] {
        runtimes.filter { $0.draft != nil && ($0 === current || !$0.composer.isEmpty || $0.opening) }
    }

    /// The sessions whose threads stay laid out: the one on screen and the last
    /// few before it, in a steady order. Laying a thread out is most of a switch.
    var drawn: [SessionRuntime] {
        let last = runtimes.filter { $0 !== current && $0.wasShown && $0.isOpen }
            .sorted { $0.lastShown > $1.lastShown }.prefix(Self.keepIdle)
        return runtimes.filter { rt in rt === current || last.contains { $0 === rt } }
    }

    /// Close idle sessions past the last few used, and forget empty drafts.
    private func trim() {
        for rt in runtimes where rt !== current && rt.isOpen && rt.isAbandoned && rt.composer.isEmpty {
            deleteSession(db: rt.db, id: rt.sessionID)
        }
        for rt in runtimes where rt !== current && !rt.isOpen && !rt.opening && (rt.draft == nil || rt.composer.isEmpty) {
            drop(rt)
        }
        let idle = runtimes.filter { $0 !== current && $0.isOpen && $0.canClose }
            .sorted { $0.lastShown > $1.lastShown }
        for rt in idle.dropFirst(Self.keepIdle) {
            if let key = rt.key { parkedComposers[key] = rt.composer }
            rt.close()
            drop(rt)
        }
    }

    private func drop(_ rt: SessionRuntime) {
        runtimes.removeAll { $0 === rt }
        if let key = rt.key { attention[key] = nil }
    }

    /// Leave a session that no longer exists.
    private func leave(_ rt: SessionRuntime) {
        if rt === current {
            let blank = SessionRuntime(app: self, composer: Composer(like: rt.composer))
            runtimes.append(blank)
            show(blank)
        }
        drop(rt)
    }

    func busyChanged(_ rt: SessionRuntime) {
        onBusyChanged(rt)
        if !rt.busy { trim() }
    }

    func promptsChanged(_ rt: SessionRuntime) {
        // `didSet` runs inside the change; read the total after it.
        DispatchQueue.main.async { [self] in
            if let key = rt.key {
                let n = rt.waitingForYou + (rt.composer.pendingRoute == nil ? 0 : 1)
                if (attention[key] ?? 0) != n { attention[key] = n == 0 ? nil : n }
            }
            prompts.send()
        }
    }

    private struct FilesResult: Decodable { let ok: Bool; let files: [String]?; let error: String? }

    /// Work that exists only in this session's own copy of the project. `nil`
    /// when it could not be read.
    func unmergedFiles(db: String, id: Int64) async -> [String]? {
        await withCheckedContinuation { done in
            ioQueue.async {
                let r = Self.decode(FilesResult.self, db.withCString { Self.string(from: chorus_unmerged_files($0, id)) })
                done.resume(returning: r?.ok == true ? r?.files ?? [] : nil)
            }
        }
    }

    /// Delete a session for good, stopping it first if it is working. Rust
    /// refuses while its copy holds unmerged work, unless `force`.
    func deleteSession(db: String, id: Int64, force: Bool = false) {
        let key = StoreSession(db: db, id: id)
        SpotlightIndexer.shared.deleteSession(id: id)
        parkedComposers[key] = nil
        if let s = sessionsByDB[db]?.first(where: { $0.id == id }), s.copy == true {
            // Shells opened in its copy lose their folder.
            TerminalStore.shared.tabs(for: s.cwd).forEach(TerminalStore.shared.close)
        }
        let done: (String?) -> Void = { [weak self] error in
            if let error { self?.lastError = "ลบไม่ได้: \(error)" }
            self?.loadSessions(db: db)
        }
        if let rt = runtime(key) {
            if rt.busy { rt.cancel() }
            leave(rt)
            rt.closeThenDelete(force: force, done: done)
            return
        }
        ioQueue.async {
            let json = db.withCString { Self.string(from: chorus_delete_session($0, id, force ? 1 : 0)) }
            let r = Self.decode(SimpleResult.self, json)
            DispatchQueue.main.async { done(r?.ok == true ? nil : r?.error ?? "unknown") }
        }
    }

    // MARK: how many turns at once

    /// Unset = what suits this Mac's memory (Rust decides).
    nonisolated static let turnLimitKey = "chorus.turnLimit"
    struct TurnLimit: Decodable { let limit: Int; let `default`: Int }

    /// `n` ≤ 0 goes back to the default for this Mac.
    @discardableResult
    func setTurnLimit(_ n: Int) -> TurnLimit? {
        Self.decode(TurnLimit.self, Self.string(from: chorus_set_turn_limit(Int64(n))))
    }

    // MARK: app-wide state

    /// For calls that take a store or a folder instead of an open session.
    private let queue = DispatchQueue(label: "chorus.stores")
    /// Active sessions currently being renamed by AI (for loading indicator feedback).
    @Published var renamingSessionIDs: Set<StoreSession> = []
    /// `queued` | `running` | `idle` | `failed` per session, from `status`
    /// pushes — every session, open or not (sidebar badges).
    @Published private(set) var sessionStatus: [StoreSession: String] = [:]
    /// For FFI calls that take no engine handle (agent/session/skill lists).
    /// They used to sit on `queue` behind a running turn, so the sidebar and
    /// pickers stayed empty or stale until the agent finished — the main
    /// reason the window felt like it wasn't responding.
    nonisolated static let ioQueue = DispatchQueue(label: "chorus.io", qos: .userInitiated, attributes: .concurrent)
    private var ioQueue: DispatchQueue { Self.ioQueue }
    private let catalogQueue = DispatchQueue(label: "chorus.catalog", qos: .utility)
    private let routerSetupQueue = DispatchQueue(label: "chorus.routerSetup", qos: .utility)
    private let monitorQueue = DispatchQueue(label: "chorus.monitor", qos: .utility)
    @Published var catalog: [CatalogIntegration] = []
    @Published var catalogError: String?
    @Published var catalogActionError: String?
    @Published var catalogActionResult: CatalogActionResult?
    @Published var catalogWorking: Set<String> = []
    @Published var catalogBackgroundStatus: String?
    @Published var catalogProgress: CatalogProgress?
    /// An integration another screen wants the install sheet opened for.
    @Published var requestedInstall: String?
    private var catalogProgressTimer: Timer?
    @Published var routerModels: [String]?
    @Published var routerChecking = false
    @Published var routerDownloading = false
    @Published var routerSetupError: String?
    private var ollamaProcess: Process?

    private struct IDsResult: Codable { let ok: Bool; let ids: [Int64]?; let error: String? }

    /// Sessions with nothing in them across `dbs` (one per project folder).
    /// The one on screen is never counted, nor one with a turn (Rust checks).
    func emptySessionCount(dbs: [String], completion: @escaping (Int) -> Void) {
        let shown = current.key
        ioQueue.async {
            let n = dbs.reduce(0) { sum, db in
                let keep = shown.flatMap { $0.store == StoreSession.canonical(db) ? $0.id : nil } ?? -1
                let json = db.withCString { Self.string(from: chorus_empty_sessions($0, keep)) }
                return sum + (Self.decode(IDsResult.self, json)?.ids?.count ?? 0)
            }
            DispatchQueue.main.async { completion(n) }
        }
    }

    /// "ลบ session ที่ว่าง": delete them; Rust re-checks each one first.
    func deleteEmptySessions(dbs: [String], completion: @escaping (Int) -> Void) {
        let shown = current.key
        // An open one off screen that says nothing yet would be left without its rows.
        let stores = Set(dbs.map(StoreSession.canonical))
        for rt in runtimes where rt !== current && rt.canClose && rt.events.isEmpty {
            if let key = rt.key, stores.contains(key.store) { rt.close(); drop(rt) }
        }
        ioQueue.async { [weak self] in
            var deleted = 0
            var failure: String?
            for db in dbs {
                let keep = shown.flatMap { $0.store == StoreSession.canonical(db) ? $0.id : nil } ?? -1
                let json = db.withCString { Self.string(from: chorus_delete_empty_sessions($0, keep)) }
                let r = Self.decode(IDsResult.self, json)
                if r?.ok == true { deleted += r?.ids?.count ?? 0 } else { failure = r?.error ?? "unknown" }
            }
            DispatchQueue.main.async {
                if let failure { self?.lastError = "ลบ session ที่ว่างไม่ได้: \(failure)" }
                for db in dbs { self?.loadSessions(db: db) }
                completion(deleted)
            }
        }
    }

    /// Rename or delete a session by store path; neither needs it open.
    func renameSession(db: String, id: Int64, title: String) {
        ioQueue.async { [weak self] in
            let json = db.withCString { d in title.withCString { Self.string(from: chorus_rename_session(d, id, $0)) } }
            let r = Self.decode(SimpleResult.self, json)
            DispatchQueue.main.async {
                if r?.ok != true { self?.lastError = "เปลี่ยนชื่อไม่ได้: \(r?.error ?? "unknown")" }
                self?.loadSessions(db: db)
            }
        }
    }

    /// Automatically generate a concise title for a session using AI (local Ollama fast model or intelligent fallback).
    func renameSessionWithAI(db: String, id: Int64, sampleText: String? = nil, completion: ((String?) -> Void)? = nil) {
        let key = StoreSession(db: db, id: id)
        renamingSessionIDs.insert(key)
        let installedModels = self.routerModels ?? []

        let currentPrompt = (sampleText?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false)
            ? sampleText
            : self.events.first(where: { $0.actor == "user" || $0.kind == "msg" })?.body

        ioQueue.async { [weak self] in
            let textToSummarize = (currentPrompt ?? "New Session")
                .trimmingCharacters(in: .whitespacesAndNewlines)
                .replacingOccurrences(of: "\n", with: " ")

            let cleanPrompt = String(textToSummarize.prefix(80))

            // Candidate models for local title summarization in order of quality/speed
            // (Exclude router policies like chorus-openthai-systemone / tev1 which only output route JSON)
            let candidateModels = ["qwen2.5:3b", "qwen3:1.7b", "llama3.2:1b", "iapp/openthai-systemone:0.8b"]
            let chosenModel = candidateModels.first(where: { installedModels.contains($0) }) ?? "qwen2.5:3b"

            guard let url = URL(string: "http://127.0.0.1:11434/api/generate") else {
                let fallback = Self.fallbackTitle(from: cleanPrompt)
                DispatchQueue.main.async {
                    self?.renamingSessionIDs.remove(key)
                    self?.renameSession(db: db, id: id, title: fallback)
                    completion?(fallback)
                }
                return
            }

            var req = URLRequest(url: url)
            req.httpMethod = "POST"
            req.timeoutInterval = 8.0
            req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            let payload: [String: Any] = [
                "model": chosenModel,
                "prompt": "ข้อความ: \"\(cleanPrompt)\"\nสรุปเป็นชื่อหัวข้อสั้นๆ ภาษาไทย 3-4 คำเท่านั้น ตอบเฉพาะชื่อ (ห้ามใส่เครื่องหมายคำพูดหรือวงเล็บ):",
                "stream": false,
                "options": [
                    "num_predict": 18,
                    "temperature": 0.2
                ]
            ]
            req.httpBody = try? JSONSerialization.data(withJSONObject: payload)

            let task = URLSession.shared.dataTask(with: req) { data, _, _ in
                var generatedTitle: String? = nil
                if let data = data,
                   let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
                    var raw = json["response"] as? String ?? ""
                    if let thinkEnd = raw.range(of: "</think>") {
                        raw = String(raw[thinkEnd.upperBound...])
                    }
                    let cleaned = raw.trimmingCharacters(in: .whitespacesAndNewlines)
                        .trimmingCharacters(in: CharacterSet(charactersIn: "\"'`“”。.:：-—"))
                    if !cleaned.isEmpty && cleaned.count <= 40 && !cleaned.contains("\n") {
                        generatedTitle = cleaned
                    }
                }

                let finalTitle = generatedTitle ?? Self.fallbackTitle(from: cleanPrompt)
                DispatchQueue.main.async {
                    self?.renamingSessionIDs.remove(key)
                    self?.renameSession(db: db, id: id, title: finalTitle)
                    completion?(finalTitle)
                }
            }
            task.resume()
        }
    }

    nonisolated private static func fallbackTitle(from prompt: String) -> String {
        let trimmed = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty { return "session ใหม่" }
        let words = trimmed.split(separator: " ").prefix(4).joined(separator: " ")
        return String(words.prefix(30))
    }
    // Settings › ภาษา — stored here because extensions cannot hold state.
    @Published var grammars: [GrammarRow] = []
    @Published var grammarWorking: Set<String> = []
    @Published var grammarError: String?

    private var pushRegistered = false
    private lazy var pushes = PushCoalescer { [weak self] batch in self?.absorb(batch) }

    /// Subscribe to every session's pushes. The callback runs on the turn's
    /// thread; it only decodes and queues — the window hears at most one
    /// batch per frame.
    func registerProgress() {
        guard !pushRegistered else { return }
        pushRegistered = true
        // The context is the coalescer, not the engine: it is the one thing
        // here that may be touched off the main actor. `self` keeps it alive.
        let cb: @convention(c) (UnsafeMutableRawPointer?, UnsafePointer<CChar>?) -> Void = { ctx, json in
            guard let ctx, let json else { return }
            guard let p = try? JSONDecoder().decode(LivePush.self, from: Data(String(cString: json).utf8)) else { return }
            Unmanaged<PushCoalescer>.fromOpaque(ctx).takeUnretainedValue().enqueue(p)
        }
        chorus_set_push_callback(cb, Unmanaged.passUnretained(pushes).toOpaque())
    }

    /// Hand one frame of pushes to the sessions they name.
    func absorb(_ batch: [LivePush]) {
        for (key, status) in LiveFold.statuses(in: batch) where sessionStatus[key] != status {
            sessionStatus[key] = status
        }
        for (key, pushes) in Dictionary(grouping: batch, by: \.key) { runtime(key)?.absorb(pushes) }
    }

    /// Router runs on the engine's independent I/O queue and receives only a
    /// summary of this new message, never the session history or file bytes.
    func proposeRoute(taskJSON: String, candidatesJSON: String, routerModel: String, preset: String,
                      completion: @escaping (String) -> Void) {
        ioQueue.async {
            let json = taskJSON.withCString { task in
                candidatesJSON.withCString { candidates in
                    routerModel.withCString { model in
                        preset.withCString { p in
                            Self.string(from: chorus_route_json(task, candidates, model, p))
                        }
                    }
                }
            }
            DispatchQueue.main.async { completion(json) }
        }
    }

    func loadCatalog(project: String, automaticUpdates: Bool = false) {
        if automaticUpdates { catalogBackgroundStatus = "กำลังตรวจเวอร์ชันเครื่องมือผ่าน Homebrew…" }
        catalogQueue.async { [weak self] in
            func list() -> CatalogListResult? {
                let json = project.withCString { Self.string(from: chorus_catalog_list_json($0)) }
                return Self.decode(CatalogListResult.self, json)
            }
            var result = list()
            var updateFailures: [String] = []
            // Nothing is pinned: ask the official registries what is current, so
            // an upstream release shows as "มีเวอร์ชันใหม่" without a Chorus release.
            let latest: [String: String] = {
                let json = Self.string(from: chorus_catalog_latest_json())
                let rows = Self.decode(CatalogLatestResult.self, json)?.entries ?? []
                return Dictionary(rows.map { ($0.id, $0.latest) }, uniquingKeysWith: { a, _ in a })
            }()
            if automaticUpdates, let entries = result?.entries {
                for entry in entries {
                    guard let installed = entry.installed, entry.brew_formula != nil,
                          let newest = latest[entry.id],
                          installed.version.compare(newest, options: .numeric) == .orderedAscending else { continue }
                    DispatchQueue.main.async {
                        self?.catalogBackgroundStatus = "Homebrew กำลังอัปเดต \(entry.title)…"
                        self?.catalogWorking.insert(entry.id)
                    }
                    let json = project.withCString { path in
                        entry.id.withCString { id in
                            "update".withCString { action in
                                Self.string(from: chorus_catalog_action_json(path, id, action))
                            }
                        }
                    }
                    if Self.decode(SimpleResult.self, json)?.ok != true {
                        updateFailures.append(entry.title)
                    }
                    DispatchQueue.main.async { self?.catalogWorking.remove(entry.id) }
                }
                result = list()
            }
            DispatchQueue.main.async {
                guard let self else { return }
                if automaticUpdates { self.catalogBackgroundStatus = nil }
                if result?.ok == true, let entries = result?.entries {
                    self.catalog = entries.compactMap { entry in
                        guard let source = URL(string: entry.source) else { return nil }
                        return CatalogIntegration(
                            id: entry.id, title: entry.title, maintainer: entry.maintainer,
                            license: entry.license, sourceURL: source,
                            latestVersion: latest[entry.id], modes: entry.modes,
                            requiredRuntimes: entry.required_runtimes, actions: entry.actions,
                            projectAccess: entry.project_access, networkBehavior: entry.network,
                            requiredSecretNames: entry.secret_names,
                            installedVersion: entry.installed?.version,
                            isHealthy: entry.installed?.health.healthy,
                            healthMessage: entry.installed?.health.detail,
                            integrity: entry.installed?.artifact_integrity,
                            isEnabledForProject: entry.enabled,
                            isWorking: self.catalogWorking.contains(entry.id),
                            canRemove: entry.can_remove,
                            missingInstaller: entry.missing_installer,
                            brewFormula: entry.brew_formula,
                            installedMethod: entry.installed_method)
                    }
                    self.catalogError = updateFailures.isEmpty ? nil
                        : "อัปเดต \(updateFailures.joined(separator: ", ")) ไม่สำเร็จ"
                } else { self.catalogError = result?.error ?? "โหลดรายการเครื่องมือไม่ได้" }
            }
        }
    }

    func loadDashboard(project: String, id: String, completion: @escaping (ToolDashboard?, String?) -> Void) {
        catalogQueue.async {
            let json = project.withCString { path in
                id.withCString { Self.string(from: chorus_catalog_dashboard_json(path, $0)) }
            }
            let result = Self.decode(DashboardResult.self, json)
            DispatchQueue.main.async { completion(result?.dashboard, result?.ok == true ? nil : (result?.error ?? "โหลดแดชบอร์ดไม่ได้")) }
        }
    }

    private struct ToolActionResult: Decodable {
        let ok: Bool
        let error: String?
        let result: ToolActionOutput?
    }

    func runToolAction(project: String, id: String, key: String,
                       completion: @escaping (ToolActionOutput?, String?) -> Void) {
        catalogQueue.async {
            let json = project.withCString { path in
                id.withCString { identifier in
                    key.withCString { Self.string(from: chorus_catalog_run_json(path, identifier, $0)) }
                }
            }
            let result = Self.decode(ToolActionResult.self, json)
            DispatchQueue.main.async { completion(result?.result, result?.ok == true ? nil : (result?.error ?? "สั่งงานไม่ได้")) }
        }
    }

    /// Ask the core what `action` would create or remove. Touches nothing.
    func loadCatalogPlan(project: String, id: String, action: String,
                         completion: @escaping (InstallPlan?, String?) -> Void) {
        catalogQueue.async {
            let json = project.withCString { path in
                id.withCString { identifier in
                    action.withCString { operation in
                        Self.string(from: chorus_catalog_plan_json(path, identifier, operation))
                    }
                }
            }
            let result = Self.decode(CatalogPlanResult.self, json)
            DispatchQueue.main.async { completion(result?.plan, result?.ok == true ? nil : (result?.error ?? "อ่านรายการไม่ได้")) }
        }
    }

    private func pollCatalogProgress() {
        catalogProgressTimer?.invalidate()
        catalogProgressTimer = Timer.scheduledTimer(withTimeInterval: 0.25, repeats: true) { [weak self] _ in
            // A separate queue: the action holds `catalogQueue` until it ends.
            DispatchQueue.global(qos: .userInitiated).async {
                let json = Self.string(from: chorus_catalog_progress_json())
                let progress = Self.decode(CatalogProgressResult.self, json)?.progress
                DispatchQueue.main.async { if progress != nil { self?.catalogProgress = progress } }
            }
        }
    }

    private func stopCatalogProgress() {
        catalogProgressTimer?.invalidate()
        catalogProgressTimer = nil
        catalogProgress = nil
    }

    /// `action`: install, install_enable, update, remove, enable, disable.
    func catalogAction(project: String, id: String, action: String) {
        catalogActionError = nil
        catalogActionResult = nil
        catalogWorking.insert(id)
        catalog = catalog.map { entry in
            var entry = entry
            if entry.id == id { entry.isWorking = true }
            return entry
        }
        pollCatalogProgress()
        catalogQueue.async { [weak self] in
            let json = project.withCString { path in
                id.withCString { identifier in
                    action.withCString { operation in
                        Self.string(from: chorus_catalog_action_json(path, identifier, operation))
                    }
                }
            }
            let result = Self.decode(SimpleResult.self, json)
            DispatchQueue.main.async {
                self?.stopCatalogProgress()
                self?.catalogWorking.remove(id)
                let failure = result?.ok == true ? nil : (result?.error ?? "จัดการเครื่องมือไม่สำเร็จ")
                self?.catalogActionError = failure
                self?.catalogActionResult = CatalogActionResult(id: id, action: action, error: failure)
                self?.loadCatalog(project: project)
            }
        }
    }

    /// The router uses a local Ollama service. Inventory is a cheap readiness
    /// check and avoids sending a real prompt merely to discover setup state.
    func loadRouterModels() {
        routerChecking = true
        routerSetupQueue.async { [weak self] in
            let json = "chorus-openthai-systemone:0.8b".withCString { Self.string(from: chorus_router_models_json($0)) }
            let result = Self.decode(RouterModelsResult.self, json)
            DispatchQueue.main.async {
                // A router must be a local model within the agreed 2 GB cap.
                self?.routerModels = result?.ok == true
                    ? result?.models?.filter {
                        guard let size = $0.size_bytes else { return false }
                        return size > 0 && size <= 2_000_000_000
                    }.map(\.name)
                    : nil
                self?.routerChecking = false
            }
        }
    }

    /// Download only after the user presses the setup card's button. The Rust
    /// router uses the same loopback transport as normal routing, so macOS ATS
    /// does not make the setup check disagree with actual routing.
    func pullRouterModel(_ model: String) {
        guard !routerDownloading, routerModels != nil,
              !model.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        routerDownloading = true
        routerSetupError = nil
        routerSetupQueue.async { [weak self] in
            let json = model.withCString { Self.string(from: chorus_router_pull_json($0)) }
            let result = Self.decode(SimpleResult.self, json)
            DispatchQueue.main.async {
                self?.routerDownloading = false
                self?.routerSetupError = result?.ok == true ? nil : (result?.error ?? "ดาวน์โหลดโมเดลไม่สำเร็จ")
                if result?.ok == true { self?.loadRouterModels() }
            }
        }
    }

    func startOllama(executable: URL) {
        guard ollamaProcess?.isRunning != true else { loadRouterModels(); return }
        routerSetupError = nil
        let process = Process()
        process.executableURL = executable
        process.arguments = ["serve"]
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        do {
            try process.run()
            ollamaProcess = process
            DispatchQueue.main.asyncAfter(deadline: .now() + 3) { [weak self] in
                self?.loadRouterModels()
            }
        } catch {
            routerSetupError = "เปิด Ollama ไม่สำเร็จ: \(error.localizedDescription)"
        }
    }

    // MARK: - 1-Click In-Process Local Models Manager

    struct LocalModelStatus: Identifiable, Decodable {
        var id: String { spec.id }
        struct Spec: Decodable {
            let id: String
            let display_name: String
            let filename: String
            let download_url: String
            let expected_size_bytes: Int64
            let min_disk_free_bytes: Int64
            let purpose: String
        }
        let status: String
        let spec: Spec
        let path: String?
        let size_bytes: Int64?
        let free_disk_bytes: Int64?
        let can_download: Bool?
        let reason: String?
        
        var isInstalled: Bool {
            status == "ready"
        }
    }

    private struct ModelManagerListResponse: Decodable {
        let ok: Bool
        let models: [LocalModelStatus]?
        let error: String?
    }

    @Published var localModels: [LocalModelStatus] = []
    @Published var isDownloadingLocalModel: Bool = false
    @Published var localModelDownloadProgress: Double = 0.0
    @Published var localModelDownloadStatusText: String = ""
    @Published var localModelError: String? = nil
    private var modelDownloadTask: URLSessionDownloadTask?
    private var modelDownloadID: UUID?
    var canCancelLocalModelDownload: Bool { modelDownloadTask != nil }

    /// System monitor request (`chorus_monitor_json`; the window builds the
    /// JSON, Rust decides). Snapshots touch no SQLite, so they run on their
    /// own queue and never wait behind a turn. Clean-ups that write a store
    /// or the shadow repo go through `queue` with the handle, so they cannot
    /// race the engine's connection and the open session's checkpoint base
    /// is protected from a prune.
    func monitor(_ request: String, onEngineQueue: Bool = false, completion: @escaping (String) -> Void) {
        if onEngineQueue {
            current.monitor(request, completion: completion)
        } else {
            monitorQueue.async {
                let s = Self.string(from: chorus_monitor_json(nil, request))
                DispatchQueue.main.async { completion(s) }
            }
        }
    }

    func loadLocalModels() {
        routerSetupQueue.async { [weak self] in
            let json = Self.string(from: chorus_model_manager_list_json())
            let res = Self.decode(ModelManagerListResponse.self, json)
            DispatchQueue.main.async {
                if let models = res?.models {
                    self?.localModels = models
                }
            }
        }
    }

    func downloadLocalModel(_ spec: LocalModelStatus.Spec) {
        guard !isDownloadingLocalModel else { return }
        guard let url = URL(string: spec.download_url), url.scheme?.lowercased() == "https" else {
            localModelError = "URL สำหรับดาวน์โหลดโมเดลไม่ถูกต้อง"
            return
        }

        isDownloadingLocalModel = true
        localModelDownloadProgress = 0.0
        localModelDownloadStatusText = "กำลังเริ่มดาวน์โหลด..."
        localModelError = nil
        let downloadID = UUID()
        modelDownloadID = downloadID

        let sessionConfig = URLSessionConfiguration.default
        let session = URLSession(configuration: sessionConfig)

        let task = session.downloadTask(with: url) { [weak self] tempURL, response, error in
            // URLSession owns tempURL only until this callback returns.
            // Move it synchronously before dispatching installation to another queue.
            let ownedFile: Result<URL, Error> = Result {
                if let error { throw error }
                guard let response = response as? HTTPURLResponse,
                      response.statusCode == 200,
                      response.url?.scheme?.lowercased() == "https" else {
                    throw URLError(.badServerResponse)
                }
                guard let tempURL else { throw URLError(.fileDoesNotExist) }
                let destination = FileManager.default.temporaryDirectory
                    .appendingPathComponent("chorus-model-\(downloadID.uuidString).gguf")
                try FileManager.default.moveItem(at: tempURL, to: destination)
                return destination
            }
            session.finishTasksAndInvalidate()
            DispatchQueue.main.async {
                guard let self, self.modelDownloadID == downloadID else {
                    if case .success(let url) = ownedFile { Self.removeStagedModelDownload(at: url) }
                    return
                }
                self.modelDownloadTask = nil
                switch ownedFile {
                case .failure(let error):
                    self.isDownloadingLocalModel = false
                    self.modelDownloadID = nil
                    self.localModelError = "ดาวน์โหลดไม่สำเร็จ: \(error.localizedDescription)"
                case .success(let url):
                    self.localModelDownloadStatusText = "กำลังตรวจสอบและติดตั้งโมเดล..."
                    self.finalizeLocalModel(tempPath: url.path, modelId: spec.id, downloadID: downloadID)
                }
            }
        }

        self.modelDownloadTask = task
        task.resume()
    }

    func cancelLocalModelDownload() {
        // Once the transfer has completed, installation is already committed to its queue.
        guard modelDownloadTask != nil else { return }
        modelDownloadTask?.cancel()
        modelDownloadTask = nil
        modelDownloadID = nil
        isDownloadingLocalModel = false
        localModelDownloadStatusText = "ยกเลิกการดาวน์โหลดแล้ว"
    }

    private func finalizeLocalModel(tempPath: String, modelId: String, downloadID: UUID) {
        routerSetupQueue.async { [weak self] in
            defer { Self.removeStagedModelDownload(at: URL(fileURLWithPath: tempPath)) }
            let json = tempPath.withCString { cTemp in
                modelId.withCString { cId in
                    Self.string(from: chorus_model_manager_finalize_json(cTemp, cId))
                }
            }
            struct FinRes: Decodable { let ok: Bool; let error: String? }
            let res = Self.decode(FinRes.self, json)
            DispatchQueue.main.async {
                guard let self, self.modelDownloadID == downloadID else { return }
                self.isDownloadingLocalModel = false
                self.modelDownloadID = nil
                if res?.ok == true {
                    self.localModelDownloadStatusText = "ติดตั้งสำเร็จเรียบร้อย"
                    self.localModelError = nil
                    self.loadLocalModels()
                } else {
                    self.localModelError = res?.error ?? "การตรวจสอบและติดตั้งโมเดลล้มเหลว"
                }
            }
        }
    }

    private nonisolated static func removeStagedModelDownload(at url: URL) {
        guard FileManager.default.fileExists(atPath: url.path) else { return }
        do {
            try FileManager.default.removeItem(at: url)
        } catch {
            NSLog("Local model staging cleanup failed (error %ld)", (error as NSError).code)
        }
    }

    func deleteLocalModel(modelId: String) {
        routerSetupQueue.async { [weak self] in
            let json = modelId.withCString { cId in
                Self.string(from: chorus_model_manager_delete_json(cId))
            }
            struct DelRes: Decodable { let ok: Bool; let error: String? }
            let res = Self.decode(DelRes.self, json)
            DispatchQueue.main.async {
                if res?.ok == true {
                    self?.loadLocalModels()
                } else {
                    self?.localModelError = res?.error ?? "ไม่สามารถลบโมเดลได้"
                }
            }
        }
    }

    // MARK: - Auto Router Learning Memory Flywheel

    struct LearnedRoute: Identifiable, Codable, Hashable {
        let id: Int64
        let prompt: String
        let chosen_model: String
        let chosen_agent: String
        let reason: String
        let created_ms: Int64
        let preset: String?
    }

    @Published var learnedRoutes: [LearnedRoute] = []
    @Published var isLoadingLearnedRoutes = false

    func loadLearnedRoutes(workspace: String? = nil) {
        isLoadingLearnedRoutes = true
        let ws = workspace ?? ""
        routerSetupQueue.async { [weak self] in
            let json = ws.withCString { cWs in
                Self.string(from: chorus_router_list_learned_json(cWs))
            }
            struct R: Codable { let ok: Bool; let routes: [LearnedRoute]? }
            let res = Self.decode(R.self, json)
            DispatchQueue.main.async {
                self?.isLoadingLearnedRoutes = false
                if let routes = res?.routes {
                    self?.learnedRoutes = routes
                }
            }
        }
    }

    /// Record a choice the user made, under this session's preset. Never
    /// call it with the router's own pick.
    func recordLearnedRoute(workspace: String? = nil, prompt: String, model: String, agent: String, reason: String, preset: String) {
        guard !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        let ws = workspace ?? ""
        routerSetupQueue.async { [weak self] in
            let _ = ws.withCString { cWs in
                prompt.withCString { cP in
                    model.withCString { cM in
                        agent.withCString { cA in
                            reason.withCString { cR in
                                preset.withCString { cPr in
                                    Self.string(from: chorus_router_record_learned_json(cWs, cP, cM, cA, cR, cPr))
                                }
                            }
                        }
                    }
                }
            }
            DispatchQueue.main.async {
                self?.loadLearnedRoutes(workspace: workspace)
            }
        }
    }

    func clearLearnedRoutes(workspace: String? = nil, completion: (() -> Void)? = nil) {
        let ws = workspace ?? ""
        routerSetupQueue.async { [weak self] in
            let _ = ws.withCString { cWs in
                Self.string(from: chorus_router_clear_learned_json(cWs))
            }
            DispatchQueue.main.async {
                self?.learnedRoutes = []
                completion?()
            }
        }
    }

    // MARK: - Computer use

    /// `nonisolated`: read on `queue` when a session handle is created.
    nonisolated static let computerUseKey = "chorus.computerUse"

    struct ComputerPermissions: Codable, Equatable {
        let supported: Bool
        let screen_recording: Bool
        let accessibility: Bool
    }

    /// What macOS has granted Chorus. `request` shows the Screen Recording
    /// prompt first (macOS shows it once per app).
    func computerPermissions(request: Bool = false) -> ComputerPermissions? {
        Self.decode(ComputerPermissions.self, Self.string(from: chorus_computer_permissions_json(request ? 1 : 0)))
    }

    nonisolated static let claudeChromeKey = "chorus.claudeChrome"
    /// Let Claude Code keep its own auto memory. Off unless the user turns it on:
    /// Chorus memory is the single source (rust: `provider_memory_env`).
    nonisolated static let claudeAutoMemoryKey = "chorus.claudeAutoMemory"

    nonisolated static let hideSecretFilesKey = "chorus.hideSecretFiles"
    /// On unless the user turned it off (`bool(forKey:)` would read unset as off).
    nonisolated static var hideSecretFiles: Bool {
        UserDefaults.standard.object(forKey: hideSecretFilesKey) as? Bool ?? true
    }

    func setHideSecretFiles(_ on: Bool) {
        UserDefaults.standard.set(on, forKey: Self.hideSecretFilesKey)
        runtimes.forEach { $0.settingsChanged() }
    }

    struct SecretEntry: Decodable, Identifiable {
        let name: String
        let kind: String
        var id: String { name }
    }

    /// Names Chorus remembers, never values (the values are in the Keychain).
    func secrets() -> [SecretEntry] {
        Self.decode([SecretEntry].self, Self.string(from: chorus_secrets_json())) ?? []
    }

    func forgetSecret(_ name: String) {
        _ = Self.string(from: chorus_secret_forget(name))
    }

    /// Claude in Chrome (Claude's own extension). Stored and applied like
    /// `setComputerUse`; takes effect from the next turn's bridge.
    func setClaudeChrome(_ on: Bool) {
        UserDefaults.standard.set(on, forKey: Self.claudeChromeKey)
        runtimes.forEach { $0.settingsChanged() }
    }

    /// Claude's own auto memory (Settings). Stored and applied like `setClaudeChrome`.
    func setClaudeAutoMemory(_ on: Bool) {
        UserDefaults.standard.set(on, forKey: Self.claudeAutoMemoryKey)
        runtimes.forEach { $0.settingsChanged() }
    }

    /// Settings switch. Stored for the next sessions and applied to the open ones.
    func setComputerUse(_ on: Bool) {
        UserDefaults.standard.set(on, forKey: Self.computerUseKey)
        runtimes.forEach { $0.settingsChanged() }
    }

    /// The approval message for a plan — the text lives in Rust.
    static let planApprovedPrompt = string(from: chorus_plan_approved_prompt())


    // MARK: agents, sessions, one-click handoff

    struct ModelChoice: Codable, Hashable {
        let id: String
        let label: String
        let is_default: Bool
    }

    struct AgentInfo: Codable, Identifiable, Hashable {
        let id: String
        let label: String
        let models: [ModelChoice]
        let auth: String        // "ok" | "needs_login" | "missing_cli"
        let hint: String        // the exact command that fixes it
        let detail: String
        /// "npm" or "brew" when that has to be installed before the CLI; `hint` installs it.
        let missing_tool: String?

        var ready: Bool { auth == "ok" }
        var defaultModel: String { models.first(where: { $0.is_default })?.id ?? models.first?.id ?? id }
    }

    struct SessionSummary: Codable, Identifiable, Hashable {
        let id: Int64
        let title: String
        let cwd: String
        let started_ms: Int64
        let last_ms: Int64
        let events: Int64
        let agents: [String]
        let goal: String
        let forked_from: Int64?
        let cost_usd: Double?
        /// Works in its own copy of the project (`cwd` is that copy).
        var copy: Bool? = nil
    }

    private struct AgentsResult: Codable { let ok: Bool?; let agents: [AgentInfo]? }
    private struct SessionsResult: Codable { let ok: Bool?; let sessions: [SessionSummary]? }
    private struct SubagentsResult: Codable { let ok: Bool?; let subagents: [SubagentInfo]? }

    struct SubagentInfo: Codable, Identifiable, Hashable {
        let id: Int64
        let parent_sess: Int64?
        let child_sess: Int64?
        let kind: String
        let role: String
        let task: String
        let worktree: String?
        let status: String
        let summary: String?
        let diff_stat: String?
        let files_touched: [String]
        let created_ms: Int64
        let updated_ms: Int64
        let model: String?
    }

    @Published var agents: [AgentInfo] = []
    @Published var sessions: [SessionSummary] = []
    /// Sessions per project database, so the sidebar can list several
    /// projects at once instead of only the open one.
    @Published var sessionsByDB: [String: [SessionSummary]] = [:]
    /// Subagents per project database and per parent session.
    @Published var subagentsByDB: [String: [SubagentInfo]] = [:]

    /// Which agents can actually run here. Cheap enough to call on every
    /// appearance and after the user comes back from logging in.
    struct SkillInfo: Codable, Identifiable, Hashable {
        let name: String
        let description: String
        let path: String
        let source: String      // "chorus" | "project" | "agents" | "user" (Claude) | "codex" | "gemini"
        /// From the script scan in Rust (G4): nil when the skill has no scripts.
        var badge: String? = nil
        var findings: [SkillFinding]? = nil
        var id: String { source + path }
    }
    struct SkillFinding: Codable, Hashable {
        let file: String
        let line: Int
        let label: String
        let text: String
    }
    @Published var skills: [SkillInfo] = []

    func loadSkills(cwd: String) {
        ioQueue.async { [weak self] in
            let json = cwd.withCString { Self.string(from: chorus_list_skills($0)) }
            struct R: Codable { let skills: [SkillInfo]? }
            let r = Self.decode(R.self, json)
            DispatchQueue.main.async { self?.update(\.skills, r?.skills ?? []) }
        }
    }

    @Published var refreshingModels = false
    private var modelsRefreshed = false

    /// Re-ask each ready agent for its model list. The cache it reads is
    /// otherwise only filled by `chorus models`, so a list from weeks ago
    /// (missing Sonnet 1M, Fable…) was what the picker kept showing.
    /// Spawns each bridge once, in a scratch dir, off every other queue.
    func refreshModels(force: Bool = false) {
        guard force || !modelsRefreshed, !refreshingModels else { return }
        modelsRefreshed = true
        let ids = agents.filter(\.ready).map(\.id)
        guard !ids.isEmpty else { return }
        refreshingModels = true
        let dir = (NSTemporaryDirectory() as NSString).appendingPathComponent("chorus-model-probe")
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        ioQueue.async { [weak self] in
            for id in ids {
                _ = id.withCString { a in dir.withCString { d in Self.string(from: chorus_refresh_models(a, d)) } }
            }
            DispatchQueue.main.async {
                self?.refreshingModels = false
                self?.loadAgents()
            }
        }
    }

    // MARK: accounts & usage

    struct UsageWindow: Codable, Hashable {
        let used_percent: Double
        let window_minutes: Int64?
        let resets_at: Int64?
        let resets_label: String?
    }
    struct ModelQuotaGroup: Codable, Hashable, Identifiable {
        var id: String { name }
        let name: String
        let description: String?
        let weekly: UsageWindow?
        let five_hour: UsageWindow?
    }
    struct RateLimits: Codable, Hashable {
        let primary: UsageWindow?
        let secondary: UsageWindow?
        let groups: [ModelQuotaGroup]?
    }
    struct LimitHit: Codable, Hashable { let at_ms: Int64; let resets: String? }
    struct Account: Codable, Identifiable, Hashable {
        let name: String        // what goes in a relay chain: codex, claude@work
        let agent: String
        let account: String     // "" = the CLI's own login
        let dir: String
        let ready: Bool
        let login: String
        let rate_limits: RateLimits?
        let hit: LimitHit?
        /// "ไม่ทราบ" text from Rust when the quota cannot be known right now.
        let quota_note: String?
        /// The user's own name / icon (`sf:<symbol>`, nil = the provider's mark) / `#RRGGBB`.
        let label: String?
        let icon: String?
        let color: String?
        /// Which provider account this login is, as its CLI reported it.
        let email: String?
        var id: String { name }
        var title: String { label ?? (account.isEmpty ? "ค่าเริ่มต้น" : account) }
        /// Limited right now, as far as we know.
        var limited: Bool {
            if let hit, Date().timeIntervalSince1970 * 1000 - Double(hit.at_ms) < 5 * 3600 * 1000 { return true }
            return (rate_limits?.primary?.used_percent ?? 0) >= 100 || (rate_limits?.secondary?.used_percent ?? 0) >= 100
        }
        /// The fullest window, 0…1, for a one-bar summary.
        var worst: Double? {
            let v = [rate_limits?.primary?.used_percent, rate_limits?.secondary?.used_percent].compactMap { $0 }.max()
            return v.map { min($0 / 100, 1) } ?? (limited ? 1 : nil)
        }
    }
    @Published var accounts: [Account] = []

    var memoryAccounts: [String] {
        ["claude", "codex", "gemini"].flatMap { id -> [String] in
            let matches = accounts.filter { $0.agent == id }
            if matches.isEmpty { return agents.contains { $0.id == id && $0.ready } ? [id] : [] }
            return matches.filter { $0.ready && !$0.limited }.map(\.name).sorted()
        }
    }

    func loadUsage() {
        ioQueue.async { [weak self] in
            let json = Self.string(from: chorus_usage_report())
            struct R: Codable { let accounts: [Account]? }
            let r = Self.decode(R.self, json)
            DispatchQueue.main.async { if let a = r?.accounts { self?.update(\.accounts, a) } }
        }
    }

    /// Create an account dir, then start its login.
    func addAccount(agent: String, name: String) {
        ioQueue.async { [weak self] in
            let json = agent.withCString { a in name.withCString { Self.string(from: chorus_add_account(a, $0)) } }
            struct R: Codable { let ok: Bool?; let error: String? }
            let r = Self.decode(R.self, json)
            DispatchQueue.main.async {
                guard let self else { return }
                if r?.ok == true { self.startLogin(agent: agent, account: name) }
                else { self.lastError = "เพิ่มบัญชีไม่ได้: \(r?.error ?? "unknown")" }
                self.loadUsage()
            }
        }
    }

    /// New account from a look: Rust derives a unique folder name (from
    /// `slug`, else the label), saves the look, then its login starts.
    func createAccount(agent: String, label: String, slug: String?, icon: String?, color: String?) {
        var spec: [String: String] = ["label": label]
        if let slug { spec["slug"] = slug }
        if let icon { spec["icon"] = icon }
        if let color { spec["color"] = color }
        guard let data = try? JSONSerialization.data(withJSONObject: spec),
              let json = String(data: data, encoding: .utf8) else { return }
        ioQueue.async { [weak self] in
            let reply = agent.withCString { a in json.withCString { Self.string(from: chorus_create_account(a, $0)) } }
            struct R: Codable { let ok: Bool?; let name: String?; let error: String? }
            let r = Self.decode(R.self, reply)
            DispatchQueue.main.async {
                guard let self else { return }
                if let name = r?.name, r?.ok == true { self.startLogin(agent: agent, account: name) }
                else { self.lastError = "เพิ่มบัญชีไม่ได้: \(r?.error ?? "unknown")" }
                self.loadUsage()
            }
        }
    }

    /// Rename / re-icon an account. `name` is the folder name, "" for the CLI's own login.
    func setAccountLook(agent: String, name: String, label: String, icon: String?, color: String?) {
        var look: [String: String] = [:]
        if !label.isEmpty { look["label"] = label }
        if let icon { look["icon"] = icon }
        if let color { look["color"] = color }
        guard let data = try? JSONSerialization.data(withJSONObject: look),
              let json = String(data: data, encoding: .utf8) else { return }
        ioQueue.async { [weak self] in
            _ = agent.withCString { a in name.withCString { n in json.withCString { Self.string(from: chorus_set_account_look(a, n, $0)) } } }
            DispatchQueue.main.async { self?.loadUsage() }
        }
    }

    func removeAccount(agent: String, name: String) {
        ioQueue.async { [weak self] in
            _ = agent.withCString { a in name.withCString { Self.string(from: chorus_remove_account(a, $0)) } }
            DispatchQueue.main.async { self?.loadUsage() }
        }
    }

    struct ProviderVersions: Codable, Hashable {
        let id: String
        let cli_version: String?
        let cli_latest: String?
        let cli_update_available: Bool
        let cli_update_command: String
        let bridge_version: String?
        let bridge_latest: String?
        let bridge_update_available: Bool
    }
    private struct ProviderVersionsResult: Decodable { let ok: Bool; let providers: [ProviderVersions]? }
    private struct BridgeUpdateResult: Decodable { let ok: Bool; let error: String? }

    /// CLI and bridge versions per provider id, for the providers page.
    @Published var providerVersions: [String: ProviderVersions] = [:]
    @Published var updatingBridge: Set<String> = []

    /// Asks npm and Homebrew, so it runs off the main thread.
    func loadProviderVersions() {
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let json = Self.string(from: chorus_provider_versions_json())
            let rows = Self.decode(ProviderVersionsResult.self, json)?.providers ?? []
            DispatchQueue.main.async {
                self?.providerVersions = Dictionary(rows.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
            }
        }
    }

    /// The CLI updates itself in Terminal: a global install may ask for the
    /// user's password, which the app must never see.
    func updateProviderCLI(_ id: String) {
        guard let v = providerVersions[id] else { return }
        runLoginCommand(v.cli_update_command)
    }

    func updateBridge(_ id: String) {
        updatingBridge.insert(id)
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let json = id.withCString { Self.string(from: chorus_bridge_update_json($0)) }
            let r = Self.decode(BridgeUpdateResult.self, json)
            DispatchQueue.main.async {
                self?.updatingBridge.remove(id)
                if r?.ok != true { self?.current.lastError = r?.error ?? "อัปเดต bridge ไม่สำเร็จ" }
                self?.loadProviderVersions()
            }
        }
    }

    func loadAgents() {
        ioQueue.async { [weak self] in
            let json = Self.string(from: chorus_list_agents())
            let r = Self.decode(AgentsResult.self, json)
            DispatchQueue.main.async { self?.update(\.agents, r?.agents ?? []) }
        }
    }

    /// Every past session in this project's store, newest activity first.
    func loadSessions(db: String) {
        loadSubagents(db: db)
        ioQueue.async { [weak self] in
            let json = db.withCString { Self.string(from: chorus_list_sessions($0)) }
            let r = Self.decode(SessionsResult.self, json)
            DispatchQueue.main.async {
                let list = r?.sessions ?? []
                self?.update(\.sessions, list)
                guard self?.sessionsByDB[db] != list else { return }
                self?.sessionsByDB[db] = list
                for s in list {
                    SpotlightIndexer.shared.indexSession(id: s.id, title: s.title, goal: s.goal, cwd: s.cwd)
                }
            }
        }
    }

    /// Load every subagent in a project's store.
    func loadSubagents(db: String) {
        ioQueue.async { [weak self] in
            let json = db.withCString { Self.string(from: chorus_list_subagents($0, 0)) }
            let r = Self.decode(SubagentsResult.self, json)
            DispatchQueue.main.async {
                guard let self else { return }
                let list = r?.subagents ?? []
                if self.subagentsByDB[db] != list { self.subagentsByDB[db] = list }
            }
        }
    }

    /// Cancel a running or waiting subagent.
    func cancelSubagent(db: String, id: Int64) {
        ioQueue.async { [weak self] in
            _ = db.withCString { Self.string(from: chorus_cancel_subagent($0, id)) }
            DispatchQueue.main.async {
                self?.loadSubagents(db: db)
            }
        }
    }

    /// Send a steering message to a subagent.
    func messageSubagent(db: String, id: Int64, message: String) {
        ioQueue.async { [weak self] in
            db.withCString { dbPtr in
                message.withCString { msgPtr in
                    _ = Self.string(from: chorus_message_subagent(dbPtr, id, msgPtr))
                }
            }
            DispatchQueue.main.async {
                self?.loadSubagents(db: db)
            }
        }
    }

    /// Resume a waiting child subagent (e.g. paused at a cap).
    func resumeSubagent(db: String, id: Int64) {
        ioQueue.async { [weak self] in
            _ = db.withCString { Self.string(from: chorus_resume_subagent($0, id)) }
            DispatchQueue.main.async {
                self?.loadSubagents(db: db)
            }
        }
    }

    /// Cancel all children of an orchestration.
    func cancelOrchestration(db: String, parentSess: Int64) {
        ioQueue.async { [weak self] in
            _ = db.withCString { Self.string(from: chorus_cancel_orchestration($0, parentSess)) }
            DispatchQueue.main.async {
                self?.loadSubagents(db: db)
            }
        }
    }

    /// Logins being done from the app, by account name (`claude@work`).
    @Published var logins: [String: LoginAttempt] = [:]

    /// Open Terminal on a command: installing a CLI, or logging in when the
    /// login the app starts does not work.
    func runLoginCommand(_ command: String) {
        // Account logins carry a quoted path (CODEX_HOME="…"); escape it for
        // the AppleScript string it is embedded in.
        let escaped = command.replacingOccurrences(of: "\\", with: "\\\\")
            .replacingOccurrences(of: "\"", with: "\\\"")
        let script = "tell application \"Terminal\"\nactivate\ndo script \"\(escaped)\"\nend tell"
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/usr/bin/osascript")
        p.arguments = ["-e", script]
        do { try p.run() } catch { current.lastError = "เปิด Terminal ไม่ได้: \(error.localizedDescription)" }
    }
    @Published var showMemoryCenter = false

    func scanMemory(t3Path: String, completion: @escaping (MemoryScanReply) -> Void) {
        ioQueue.async {
            let json = t3Path.withCString { Self.string(from: chorus_memory_scan(t3Path.isEmpty ? nil : $0)) }
            let reply = Self.decode(MemoryScanReply.self, json)
                ?? MemoryScanReply(scan: nil, error: "อ่านผลจากแหล่งข้อมูลไม่ได้")
            DispatchQueue.main.async { completion(reply) }
        }
    }

    // ---- Phase 2-5: Workbench File Tree, Diff, Review, Worktrees, Search ----

    struct FileNode: Codable, Identifiable, Hashable {
        let name: String
        let rel_path: String
        let is_dir: Bool
        let icon: String?
        let size: Int64
        let git_status: String?
        let is_focus: Bool
        let children: [FileNode]
        var id: String { rel_path }
    }

    struct FileTreeResult: Codable {
        let root_path: String
        let total_files: Int
        let nodes: [FileNode]
    }

    private struct FileTreeResponse: Codable {
        let ok: Bool
        let tree: FileTreeResult?
        let error: String?
    }

    func fetchFileTree(cwd: String, focusFile: String? = nil, maxDepth: Int = 6, completion: @escaping (FileTreeResult?) -> Void) {
        guard !cwd.isEmpty else { completion(nil); return }
        DispatchQueue.global(qos: .utility).async {
            let json = cwd.withCString { cPath in
                if let focus = focusFile {
                    return focus.withCString { cFocus in
                        Self.string(from: chorus_file_tree_json(cPath, cFocus, Int32(maxDepth)))
                    }
                } else {
                    return Self.string(from: chorus_file_tree_json(cPath, nil, Int32(maxDepth)))
                }
            }
            let res = Self.decode(FileTreeResponse.self, json)
            DispatchQueue.main.async {
                completion(res?.tree)
            }
        }
    }

    struct DiffLine: Codable, Hashable {
        let line_num: Int
        let text: String
        let kind: String
    }

    struct AlignedLinePair: Codable, Identifiable, Hashable {
        let left: DiffLine?
        let right: DiffLine?
        var id: String { "\(left?.line_num ?? 0)_\(right?.line_num ?? 0)_\(left?.kind ?? "")_\(right?.kind ?? "")" }
    }

    struct AlignedHunk: Codable, Identifiable, Hashable {
        let header: String
        let old_start: Int
        let new_start: Int
        let pairs: [AlignedLinePair]
        var id: String { header }
    }

    struct AlignedFileDiff: Codable, Identifiable, Hashable {
        let path: String
        let status: String
        let additions: Int
        let deletions: Int
        let hunks: [AlignedHunk]
        var id: String { path }
    }

    private struct AlignedDiffResponse: Codable {
        let ok: Bool
        let diff: AlignedFileDiff?
        let error: String?
    }

    func fetchAlignedDiff(oldText: String, newText: String, path: String, completion: @escaping (AlignedFileDiff?) -> Void) {
        queue.async {
            let json = oldText.withCString { cOld in
                newText.withCString { cNew in
                    path.withCString { cPath in
                        Self.string(from: chorus_aligned_diff_json(cOld, cNew, cPath))
                    }
                }
            }
            let res = Self.decode(AlignedDiffResponse.self, json)
            DispatchQueue.main.async {
                completion(res?.diff)
            }
        }
    }

    struct ReviewComment: Codable, Identifiable, Hashable {
        let id: Int64
        let session_id: Int64
        let file_path: String
        let line_number: Int
        let comment_text: String
        let code_snippet: String?
        let created_ms: Int64
        let status: String
    }

    struct PendingCommentsResponse: Codable {
        let ok: Bool
        let comments: [ReviewComment]?
    }

    struct SteeringPromptResponse: Codable {
        let ok: Bool
        let prompt: String?
    }

    struct WorktreeInfo: Codable, Identifiable, Hashable {
        let id: String
        let branch: String
        let path: String
        let role: String
        let allocated_port: Int
        let status: String
    }

    private struct WorktreesResponse: Codable {
        let ok: Bool
        let worktrees: [WorktreeInfo]?
    }

    func fetchWorktrees(cwd: String, completion: @escaping ([WorktreeInfo]) -> Void) {
        guard !cwd.isEmpty else { completion([]); return }
        queue.async {
            let json = cwd.withCString { cPath in
                Self.string(from: chorus_list_worktrees(cPath))
            }
            let res = Self.decode(WorktreesResponse.self, json)
            DispatchQueue.main.async {
                completion(res?.worktrees ?? [])
            }
        }
    }

    func createWorktree(cwd: String, role: String, completion: @escaping (WorktreeInfo?) -> Void) {
        guard !cwd.isEmpty else { completion(nil); return }
        queue.async {
            let json = cwd.withCString { cCwd in
                role.withCString { cRole in
                    Self.string(from: chorus_create_worktree(cCwd, cRole))
                }
            }
            struct CreateRes: Codable { let ok: Bool; let worktree: WorktreeInfo? }
            let res = Self.decode(CreateRes.self, json)
            DispatchQueue.main.async {
                completion(res?.worktree)
            }
        }
    }

    func mergeWorktree(cwd: String, branch: String, completion: @escaping (Bool, String) -> Void) {
        guard !cwd.isEmpty, !branch.isEmpty else { completion(false, "Invalid args"); return }
        queue.async {
            let json = cwd.withCString { cCwd in
                branch.withCString { cBranch in
                    Self.string(from: chorus_merge_worktree(cCwd, cBranch))
                }
            }
            struct MergeOutcome: Codable {
                let success: Bool
                let fast_forward: Bool
                let has_conflicts: Bool
                let message: String
            }
            struct MergeRes: Codable {
                let ok: Bool
                let outcome: MergeOutcome?
            }
            let res = Self.decode(MergeRes.self, json)
            DispatchQueue.main.async {
                completion(res?.outcome?.success ?? false, res?.outcome?.message ?? "Error")
            }
        }
    }

    func discardWorktree(cwd: String, branch: String, completion: @escaping (Bool) -> Void) {
        guard !cwd.isEmpty, !branch.isEmpty else { completion(false); return }
        queue.async {
            let json = cwd.withCString { cCwd in
                branch.withCString { cBranch in
                    Self.string(from: chorus_remove_worktree(cCwd, cBranch))
                }
            }
            struct DiscardRes: Codable { let ok: Bool }
            let res = Self.decode(DiscardRes.self, json)
            DispatchQueue.main.async {
                completion(res?.ok ?? false)
            }
        }
    }

    // MARK: - Agent Roles & AI Role Synthesis

    struct AgentRole: Identifiable, Codable, Equatable {
        var id: String { name }
        var name: String
        var description: String
        var system_prompt: String
        var tools: [String]
        var model: String?

        var isBuiltin: Bool {
            let n = name.lowercased()
            return n == "orchestrator" || n == "investigator" || n == "builder" || n == "reviewer"
        }

        var iconName: String {
            switch name.lowercased() {
            case "orchestrator": return "brain.head.profile"
            case "investigator": return "magnifyingglass"
            case "builder": return "hammer.fill"
            case "reviewer": return "checklist.checked"
            case let n where n.contains("database") || n.contains("sql"): return "cylinder.split.1x2"
            case let n where n.contains("security") || n.contains("audit"): return "lock.shield.fill"
            case let n where n.contains("test") || n.contains("spec"): return "testtube.2"
            case let n where n.contains("ui") || n.contains("frontend"): return "paintpalette"
            case let n where n.contains("doc"): return "doc.text"
            case let n where n.contains("bug") || n.contains("fix"): return "ladybug.fill"
            default: return "person.badge.shield.checkmark"
            }
        }
    }

    private struct RolesResponse: Codable {
        let ok: Bool
        let roles: [AgentRole]?
    }

    func fetchRoles(cwd: String, completion: @escaping ([AgentRole]) -> Void) {
        queue.async {
            let json = cwd.withCString { cPath in
                Self.string(from: chorus_list_roles(cPath))
            }
            let res = Self.decode(RolesResponse.self, json)
            DispatchQueue.main.async {
                completion(res?.roles ?? [])
            }
        }
    }

    func saveRole(cwd: String, role: AgentRole, completion: @escaping (Bool, String?) -> Void) {
        guard !cwd.isEmpty else { completion(false, "ต้องเลือกโฟลเดอร์โปรเจกต์ก่อน"); return }
        guard let data = try? JSONEncoder().encode(role),
              let jsonStr = String(data: data, encoding: .utf8) else {
            completion(false, "แปลงข้อมูล Role ไม่สำเร็จ")
            return
        }
        queue.async {
            let json = cwd.withCString { cPath in
                jsonStr.withCString { cJson in
                    Self.string(from: chorus_save_role(cPath, cJson))
                }
            }
            struct Res: Codable { let ok: Bool; let error: String? }
            let res = Self.decode(Res.self, json)
            DispatchQueue.main.async {
                completion(res?.ok == true, res?.error)
            }
        }
    }

    func deleteRole(cwd: String, name: String, completion: @escaping (Bool, String?) -> Void) {
        guard !cwd.isEmpty else { completion(false, "ต้องเลือกโฟลเดอร์โปรเจกต์ก่อน"); return }
        queue.async {
            let json = cwd.withCString { cPath in
                name.withCString { cName in
                    Self.string(from: chorus_delete_role(cPath, cName))
                }
            }
            struct Res: Codable { let ok: Bool; let error: String? }
            let res = Self.decode(Res.self, json)
            DispatchQueue.main.async {
                completion(res?.ok == true, res?.error)
            }
        }
    }

    func synthesizeRole(task: String, writeMode: Bool, nameHint: String?, completion: @escaping (AgentRole?) -> Void) {
        queue.async {
            let json = task.withCString { cTask in
                (nameHint ?? "").withCString { cHint in
                    Self.string(from: chorus_synthesize_role(cTask, writeMode, cHint))
                }
            }
            struct Res: Codable { let ok: Bool; let role: AgentRole? }
            let res = Self.decode(Res.self, json)
            DispatchQueue.main.async {
                completion(res?.role)
            }
        }
    }

    struct SearchHit: Codable, Identifiable, Hashable {
        let session_id: Int64
        let session_title: String
        let seq: Int64
        let actor: String
        let snippet: String
        /// Messages in the session that contain the words; this is the newest.
        let matches: Int
        var id: String { "\(session_id)_\(seq)" }
    }

    private struct SearchResponse: Codable {
        let ok: Bool
        let hits: [SearchHit]?
    }

    struct PlainError: Decodable { let text: String; let detail: String?; let retry: Bool }
    private static let explained = RenderCache<PlainError>(limit: 16)

    /// A raw error in words for the person (Rust: `plain_error`).
    static func explain(_ raw: String) -> PlainError {
        explained.value(for: raw) {
            decode(PlainError.self, raw.withCString { string(from: chorus_explain_error($0)) })
                ?? PlainError(text: raw, detail: nil, retry: false)
        }
    }

    func searchSessions(dbPath: String, query: String, completion: @escaping ([SearchHit]) -> Void) {
        guard !dbPath.isEmpty else { completion([]); return }
        queue.async {
            let json = dbPath.withCString { cDb in
                query.withCString { cQ in
                    Self.string(from: chorus_search_sessions_json(cDb, cQ))
                }
            }
            let res = Self.decode(SearchResponse.self, json)
            DispatchQueue.main.async {
                completion(res?.hits ?? [])
            }
        }
    }

    // MARK: - Sessions from other tools (Claude Code, Codex, Gemini CLI)

    struct ExternalSession: Codable, Identifiable {
        let provider: String
        let account: String?
        let id: String
        let path: String
        let cwd: String?
        let title: String
        let updated_ms: Int64
        let size_bytes: UInt64
        let snippet: String?
        /// The agent name the import records replies under (`claude@work`).
        var agentName: String { account.map { "\(provider)@\($0)" } ?? provider }
    }

    private struct ExternalSessionsResponse: Codable {
        let ok: Bool
        let sessions: [ExternalSession]?
        let error: String?
    }

    struct ExternalImportResult: Codable {
        let ok: Bool
        let session_id: Int64?
        let events: Int?
        let reused: Bool?
        let not_appended: Int?
        let error: String?
    }

    /// Scans the other tools' transcript folders — file IO only, so it runs
    /// off the engine queue and never waits behind a turn.
    func externalSessions(query: String, limit: Int32 = 100, completion: @escaping ([ExternalSession], String?) -> Void) {
        ioQueue.async {
            let json = query.withCString { cQ in
                Self.string(from: chorus_external_sessions_json(cQ, limit))
            }
            let res = Self.decode(ExternalSessionsResponse.self, json)
            DispatchQueue.main.async {
                completion(res?.sessions ?? [], res?.ok == true ? nil : (res?.error ?? "อ่านรายการ session ไม่สำเร็จ"))
            }
        }
    }

    /// Imports one into the ledger, then opens it so the next message
    /// continues that conversation here.
    func importExternal(_ s: ExternalSession, db: String, folder: String, completion: @escaping (ExternalImportResult?) -> Void) {
        queue.async {
            let json = db.withCString { cDb in
                s.provider.withCString { cP in
                    s.path.withCString { cId in
                        Self.string(from: chorus_external_import_json(cDb, cP, cId, nil))
                    }
                }
            }
            let res = Self.decode(ExternalImportResult.self, json)
            DispatchQueue.main.async {
                if res?.ok == true, let id = res?.session_id {
                    self.reopen(db: db, sessionID: id, folder: folder)
                }
                completion(res)
            }
        }
    }

    // MARK: - Super App & Autonomous Harness Engine Extensions

    struct RepoMapResponse: Codable {
        let ok: Bool
        let symbols_count: Int?
        let repo_map: String?
        let error: String?
    }

    /// Generate a high-density Repo Map using Personalized PageRank in Rust.
    func generateRepoMap(workspace: String, maxTokens: UInt32 = 1024, completion: @escaping (String?, Int?, String?) -> Void) {
        ioQueue.async {
            let json = workspace.withCString { cWs in
                Self.string(from: chorus_repo_map_generate_json(cWs, maxTokens))
            }
            let res = Self.decode(RepoMapResponse.self, json)
            DispatchQueue.main.async {
                if res?.ok == true {
                    completion(res?.repo_map, res?.symbols_count, nil)
                } else {
                    completion(nil, nil, res?.error ?? "สร้าง Repo Map ไม่สำเร็จ")
                }
            }
        }
    }

    struct StructuralDiffAnalysis: Codable {
        let total_lines_changed: Int
        let cosmetic_lines: Int
        let semantic_lines: Int
        let is_purely_cosmetic: Bool
    }

    private struct StructuralDiffResponse: Codable {
        let ok: Bool
        let analysis: StructuralDiffAnalysis?
        let error: String?
    }

    /// Analyze structural diff between old and new code to differentiate cosmetic vs semantic edits.
    func analyzeStructuralDiff(oldCode: String, newCode: String, completion: @escaping (StructuralDiffAnalysis?, String?) -> Void) {
        ioQueue.async {
            let json = oldCode.withCString { cOld in
                newCode.withCString { cNew in
                    Self.string(from: chorus_structural_diff_json(cOld, cNew))
                }
            }
            let res = Self.decode(StructuralDiffResponse.self, json)
            DispatchQueue.main.async {
                if res?.ok == true {
                    completion(res?.analysis, nil)
                } else {
                    completion(nil, res?.error ?? "วิเคราะห์ structural diff ไม่สำเร็จ")
                }
            }
        }
    }

    // MARK: - Time-Travel Checkpoint & Selective Rewind (Ticket 10 & 21)

    public struct CheckpointRecord: Identifiable, Codable {
        public let seq: Int64
        public let session_id: Int64
        public let commit_sha: String
        public let message: String
        public let created_ms: Int64

        public var id: Int64 { seq }

        public var shortSha: String {
            String(commit_sha.prefix(7))
        }

        public var formattedDate: String {
            let date = Date(timeIntervalSince1970: Double(created_ms) / 1000.0)
            let formatter = RelativeDateTimeFormatter()
            formatter.locale = Locale(identifier: "th")
            formatter.unitsStyle = .short
            return formatter.localizedString(for: date, relativeTo: Date())
        }
    }

    private struct CheckpointListResponse: Codable {
        let ok: Bool
        let checkpoints: [CheckpointRecord]?
        let error: String?
    }

    private struct CheckpointRewindResponse: Codable {
        let ok: Bool
        let summary: CheckpointRewindSummary?
        let error: String?
    }

    public struct CheckpointRewindSummary: Codable {
        public let session_id: Int64
        public let target_seq: Int64
        public let mode: String
        public let restored_commit: String?
        public let events_rolled_back: Int
    }

    func listCheckpoints(db: String, sessionID: Int64, completion: @escaping ([CheckpointRecord]) -> Void) {
        guard sessionID >= 0, !db.isEmpty else { return completion([]) }
        ioQueue.async {
            let json = db.withCString { cDb in
                Self.string(from: chorus_checkpoint_list_json(cDb, sessionID))
            }
            let res = Self.decode(CheckpointListResponse.self, json)
            DispatchQueue.main.async {
                completion(res?.checkpoints ?? [])
            }
        }
    }

    // MARK: - Autonomous Verification & Self-Healing Engine (Ticket 03 & 21)

    public struct DiagnosticItem: Codable, Identifiable {
        public let file: String
        public let line: Int
        public let col: Int
        public let severity: String
        public let message: String

        public var id: String { "\(file):\(line):\(col):\(message)" }
        public var tool: String { severity }
        public var column: Int? { col }
        public var rule: String? { nil }
    }

    public typealias VerifyFinding = DiagnosticItem

    public struct VerificationData: Codable {
        public let passed: Bool
        public let checker_used: String
        public let duration_ms: UInt64
        public let diagnostics: [DiagnosticItem]
        public let raw_output: String

        public var tool_used: String { checker_used }
        public var findings: [DiagnosticItem] { diagnostics }
    }

    public typealias VerificationResult = VerificationData

    struct VerifyWorkspaceResponse: Codable {
        let ok: Bool
        let verification: VerificationData?
        let error: String?
    }

    /// Syntax spans per line from the core (`chorus_highlight`): each span
    /// is `[start, len, kind]` in UTF-8 bytes within its line. Blocking —
    /// call off the main thread.
    nonisolated static func highlightSpans(path: String, text: String) -> [[[Int]]]? {
        struct Res: Decodable { let ok: Bool; let lines: [[[Int]]]? }
        let json = path.withCString { p in text.withCString { t in string(from: chorus_highlight(p, t)) } }
        return decode(Res.self, json)?.lines
    }

    /// Language-server diagnostics for `files` (relative to `ws`), computed by
    /// the Rust core under the same trust and sandbox as `verifyWorkspace`.
    func lspDiagnostics(ws: String, files: [String], completion: @escaping (VerificationData?, String?) -> Void) {
        guard !ws.isEmpty, !files.isEmpty else { completion(nil, "ไม่มีไฟล์ที่เปลี่ยนให้ตรวจ"); return }
        let filesJSON = Self.jsonArray(files)
        ioQueue.async {
            let json = ws.withCString { cWs in filesJSON.withCString { Self.string(from: chorus_lsp_diagnostics_json(cWs, $0)) } }
            let res = Self.decode(VerifyWorkspaceResponse.self, json)
            DispatchQueue.main.async {
                if res?.ok == true { completion(res?.verification, nil) }
                else { completion(nil, res?.error ?? "ตรวจด้วย language server ไม่สำเร็จ") }
            }
        }
    }

    /// "Trust this project": the Rust core runs checks and hooks only when on.
    @Published public var projectTrusted: Bool = false

    private struct TrustResponse: Codable { let ok: Bool; let trusted: Bool? }

    func loadProjectTrust(ws: String) {
        update(\.projectTrusted, isTrusted(ws: ws))
    }

    func isTrusted(ws: String) -> Bool {
        guard !ws.isEmpty else { return false }
        let json = ws.withCString { Self.string(from: chorus_project_trusted_json($0)) }
        return Self.decode(TrustResponse.self, json)?.trusted ?? false
    }

    func setProjectTrusted(ws: String, _ trusted: Bool) {
        guard !ws.isEmpty else { return }
        let json = ws.withCString { Self.string(from: chorus_set_project_trusted($0, trusted)) }
        let on = Self.decode(TrustResponse.self, json)?.trusted ?? false
        guard ws == current.folder else { return }
        projectTrusted = on
        if !on { current.lastVerification = nil }
    }

    /// "ล็อกเทสต์": the sandbox denies the agent writes to this project's test
    /// files. The rule and the store live in Rust; this only reads and sets it.
    private struct LockTestsResponse: Codable { let ok: Bool; let locked: Bool? }

    func lockTests(ws: String) -> Bool {
        guard !ws.isEmpty else { return false }
        let json = ws.withCString { Self.string(from: chorus_lock_tests_json($0)) }
        return Self.decode(LockTestsResponse.self, json)?.locked ?? false
    }

    @discardableResult
    func setLockTests(ws: String, _ locked: Bool) -> Bool {
        guard !ws.isEmpty else { return false }
        let json = ws.withCString { Self.string(from: chorus_set_lock_tests($0, locked)) }
        let res = Self.decode(LockTestsResponse.self, json)
        return res?.ok == true ? (res?.locked ?? false) : lockTests(ws: ws)
    }

    nonisolated private static let storePathLock = NSLock()
    nonisolated(unsafe) private static var storePaths: [String: String] = [:]

    /// The project's ledger path. It lives outside the project
    /// (`~/Library/Application Support/Chorus/projects/…`) and Rust decides where — and moves an old
    /// `<folder>/.chorus/store.db` there the first time it is asked.
    nonisolated static func storePath(for folder: String) -> String {
        storePathLock.lock(); defer { storePathLock.unlock() }
        if let p = storePaths[folder] { return p }
        struct R: Decodable { let ok: Bool; let path: String? }
        let json = folder.withCString { string(from: chorus_project_store_path($0)) }
        let p = decode(R.self, json)?.path
            ?? (folder as NSString).appendingPathComponent(".chorus/store.db")
        storePaths[folder] = p
        return p
    }
}

/// The running turn's streamed state, split off `Engine` (see `liveStream`).
final class LiveStream: ObservableObject {
    @Published var turn = Engine.LiveTurn()
}

final class Activity: ObservableObject {
    @Published var line = ""
}

// MARK: - Syntax grammars (Settings › ภาษา)

extension Engine {
    struct GrammarRow: Codable, Identifiable {
        let id: String
        let label: String
        let extensions: [String]
        let installed: Bool
        let source: String
    }
    private struct GrammarList: Codable { let ok: Bool; let grammars: [GrammarRow]?; let error: String? }
    private struct GrammarActionResult: Codable { let ok: Bool; let error: String? }

    func loadGrammars() {
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let list = Self.decode(GrammarList.self, Self.string(from: chorus_grammars_json()))
            DispatchQueue.main.async { self?.grammars = list?.grammars ?? [] }
        }
    }

    /// `install` downloads and compiles (seconds to a minute); `remove` deletes.
    func grammarAction(_ id: String, _ action: String) {
        grammarWorking.insert(id)
        grammarError = nil
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let json = id.withCString { i in action.withCString { a in Self.string(from: chorus_grammar_action(i, a)) } }
            let r = Self.decode(GrammarActionResult.self, json)
            DispatchQueue.main.async {
                guard let self else { return }
                self.grammarWorking.remove(id)
                if r?.ok != true { self.grammarError = r?.error ?? "ไม่สำเร็จ" }
                self.loadGrammars()
            }
        }
    }
}

// The names views use for per-session types.
extension Engine {
    typealias TurnTaint = SessionRuntime.TurnTaint
    typealias DraftInfo = SessionRuntime.DraftInfo
    typealias PermissionAsk = SessionRuntime.PermissionAsk
    typealias AgentQuestion = SessionRuntime.AgentQuestion
    typealias LiveTurn = SessionRuntime.LiveTurn
    typealias RoutePresetOption = SessionRuntime.RoutePresetOption
    typealias ChecklistItem = SessionRuntime.ChecklistItem
    typealias PreparedHandoff = SessionRuntime.PreparedHandoff
    typealias HandoffPrep = SessionRuntime.HandoffPrep
    typealias Proposal = SessionRuntime.Proposal
}
