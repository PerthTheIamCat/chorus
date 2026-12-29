import AppKit
import SwiftUI

// The state of the v0.4 window. It owns no logic of its own: every decision
// (what a turn does, what a handoff carries, what the router would pick) is
// Rust's, reached through `Engine`. This only remembers what the person is
// looking at and what they have typed (CLAUDE.md 2.3).

/// One row of the sidebar: a session inside one project folder.
struct SessionKey: Hashable {
    let folder: String
    let id: Int64
}

enum InspectorTab: String, CaseIterable, Identifiable {
    case task, changes, memory, context, rewind
    var id: String { rawValue }

    var title: String {
        switch self {
        case .task: "งาน"
        case .context: "คอนเท็กซ์"
        case .changes: "ที่แก้"
        case .memory: "ความจำ"
        case .rewind: "ย้อน"
        }
    }

    var symbol: String {
        switch self {
        case .task: "checklist"
        case .context: "gauge.with.dots.needle.33percent"
        case .changes: "plus.forwardslash.minus"
        case .memory: "brain"
        case .rewind: "clock.arrow.circlepath"
        }
    }
}

/// What fills the window between the sidebar and the inspector, chosen from
/// the toolbar's segmented control (design: สนทนา / โต๊ะงาน / Orchestra).
enum Stage: String, CaseIterable, Identifiable {
    case conversation, workbench, orchestra
    var id: String { rawValue }
    var title: String {
        switch self {
        case .conversation: "สนทนา"
        case .workbench: "โต๊ะงาน"
        case .orchestra: "Orchestra"
        }
    }
}

/// The workbench's own tabs.
enum WorkbenchTab: String, CaseIterable, Identifiable {
    case changes, files, preview
    var id: String { rawValue }
    var title: String {
        switch self {
        case .changes: "ที่แก้ไป"
        case .files: "ไฟล์"
        case .preview: "พรีวิว"
        }
    }
}

@MainActor
final class ShellModel: ObservableObject {
    let engine: Engine
    let projects = ProjectStore()

    // What is on screen.
    @Published var workspace = ""
    @Published var selection: SessionKey?
    @Published var showInspector = false
    @Published var inspectorTab: InspectorTab = .task
    @Published var stage: Stage = .conversation
    @Published var workbenchTab: WorkbenchTab = .changes
    @Published var showTerminal = false
    @Published var showHandoff = false
    @Published var showSearch = false
    @Published var query = ""
    @Published var pendingDelete: Engine.SessionSummary?
    @Published var showSettings = false
    @Published var showShip = false

    // The composer.
    @Published var text = "" {
        // The first keystroke is the earliest moment we know a turn is
        // coming: start the bridge now so the turn does not wait for npx.
        didSet { if oldValue.isEmpty && !text.isEmpty { warmUp() } }
    }
    @Published var hint: String?
    @Published private(set) var attachments: [DraftAttachment] = []
    @Published private(set) var importing = 0
    struct Queued { let send: PendingSend }
    @Published private(set) var queued: [Queued] = []
    @Published var model = ""
    @Published private var memoryChatRequest: MemoryChatRequest?
    var memoryChatTarget: MemoryChatModel? { memoryChatRequest?.target }
    private var memoryChatDraftID: UInt64?
    /// Auto route, Orchestra, or the model picked by hand. Defaults to the
    /// model picked by hand: what the picker shows is what runs, with no
    /// router round trip before the first token.
    @Published var sessionMode: SessionMode = SessionMode(
        rawValue: UserDefaults.standard.string(forKey: SettingsKey.defaultMode) ?? "manual") ?? .manual
    @Published var routeStatus: RouteStatus?
    @Published var pendingRoute: PendingRoute?
    @Published var reviewModel = ""
    @Published var routingInProgress = false
    @Published var lastPrompt = ""
    let fileIndex = FileIndex()
    // Compare.
    @Published var comparing = false
    @Published var confirmCompare = false
    @Published var compareJudge = false
    @Published var compareOrchestra = false
    @Published var compareOutput: String?
    // ⌘K.
    @Published var showPalette = false

    struct PendingSend {
        let model: String
        let text: String
        let attachments: [Int64]
        let explicitAgent: Bool
    }
    struct PendingRoute: Identifiable {
        let id = UUID()
        let send: PendingSend
        let reason: String
    }
    struct RouterEnvelope: Decodable {
        struct Route: Decodable {
            struct Result: Decodable {
                let candidate_id: String?
                let reason: String?
                let message: String?
            }
            let status: String
            let result: Result?
        }
        let ok: Bool
        let route: Route?
        let error: String?
    }
    @Published var planNext = false

    init(engine: Engine) {
        self.engine = engine
    }

    // MARK: paths

    func dbPath(for folder: String) -> String {
        Engine.storePath(for: folder)
    }

    var currentDB: String { dbPath(for: workspace) }

    func reloadSessions() { engine.loadSessions(db: currentDB) }

    func sessions(in folder: String) -> [Engine.SessionSummary] {
        engine.sessionsByDB[dbPath(for: folder)] ?? []
    }

    /// A title the person set wins; otherwise the first thing they asked.
    func title(of s: Engine.SessionSummary) -> String {
        let t = s.title.trimmingCharacters(in: .whitespaces)
        if !t.isEmpty && t != "session" { return t }
        return s.goal.isEmpty ? "session #\(s.id)" : s.goal
    }

    // MARK: lifecycle

    /// Once, when the window first appears.
    func start() {
        if workspace.isEmpty {
            let recents = UserDefaults.standard.stringArray(forKey: "chorus.recentWorkspaces") ?? []
            if let f = projects.projects.first(where: { !$0.folders.isEmpty })?.folders.first,
               f != NSHomeDirectory() {
                workspace = f
            } else if let r = recents.first, r != NSHomeDirectory() {
                workspace = r
            }
        }
        engine.loadAgents()
        engine.registerProgress()
        engine.loadUsage()
        for p in projects.projects { loadSessions(of: p) }
        guard !workspace.isEmpty else { return }
        engine.loadProjectTrust(ws: workspace)
        engine.loadSkills(cwd: workspace)
        engine.loadSessions(db: currentDB)
        if engine.sessionID < 0 {
            if let first = sessions(in: workspace).first {
                open(SessionKey(folder: workspace, id: first.id))
            } else {
                newSession(in: workspace)
            }
        }
    }

    func loadSessions(of p: ChorusProject) {
        for f in p.folders { engine.loadSessions(db: dbPath(for: f)) }
    }

    func open(_ key: SessionKey) {
        guard !engine.busy, !engine.switching else { return }
        if key.folder != workspace {
            workspace = key.folder
            engine.loadProjectTrust(ws: key.folder)
            engine.loadSkills(cwd: key.folder)
        }
        if key.id != engine.sessionID {
            // Highlight the row now; the transcript follows a beat later.
            memoryChatRequest = nil
            memoryChatDraftID = nil
            selection = key
            engine.reopen(db: dbPath(for: key.folder), sessionID: key.id)
        }
    }

    /// A draft, not a row: the session exists once the first message is sent.
    func newSession(in folder: String? = nil) {
        guard !engine.busy, !engine.switching else { return }
        let f = folder ?? workspace
        guard !f.isEmpty else { addProject(); return }
        memoryChatRequest = nil
        memoryChatDraftID = nil
        workspace = f
        let db = dbPath(for: f)
        try? FileManager.default.createDirectory(
            atPath: (db as NSString).deletingLastPathComponent, withIntermediateDirectories: true)
        selection = nil
        engine.openDraft(db: db, cwd: f)
    }

    func openMemoryChat(_ request: MemoryChatRequest, notes: [MemoryDraft]) -> String? {
        guard !engine.busy, !engine.switching, !routingInProgress, pendingRoute == nil, queued.isEmpty else {
            return "รอให้แชตปัจจุบันทำงานเสร็จก่อน"
        }
        guard text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, attachments.isEmpty, importing == 0 else {
            return "ช่องพิมพ์มีข้อความหรือไฟล์ที่ยังไม่ได้ส่ง กรุณาจัดการก่อนเปิดแชตดึงความจำ"
        }
        guard MemoryChatModel.choices(engine.agents).contains(request.target) else {
            return "AI ที่เลือกไม่พร้อมใช้งาน กรุณาเลือกใหม่"
        }
        let folder = request.global || workspace.isEmpty ? ProjectStore.memoryChatFolder : workspace
        if folder == ProjectStore.memoryChatFolder {
            // The turn's sandbox needs a real folder, and nothing else makes it.
            do { try FileManager.default.createDirectory(atPath: folder, withIntermediateDirectories: true) }
            catch { return "สร้างโฟลเดอร์สำหรับแชตนำเข้าไม่ได้: \(error.localizedDescription)" }
        }
        newSession(in: folder)
        guard let draft = engine.draft, draft.db == dbPath(for: folder), engine.sessionID < 0 else {
            return engine.lastError ?? "เปิดแชตดึงความจำไม่ได้"
        }
        if projects.project(containing: folder) == nil {
            projects.upsert(ChorusProject(name: "นำเข้าความจำ", folders: [folder]))
        }
        stage = .conversation
        routeStatus = nil
        choose(request.target.model)
        memoryChatRequest = request
        memoryChatDraftID = draft.id
        text = request.prompt(notes: notes)
        return nil
    }

    func addProject() {
        let folders = ProjectStore.pickFolders(message: "เลือกโฟลเดอร์โปรเจกต์ให้ Chorus")
        guard let first = folders.first else { return }
        let p = projects.project(containing: first)
            ?? ChorusProject(name: (first as NSString).lastPathComponent, folders: folders)
        projects.upsert(p)
        loadSessions(of: p)
        newSession(in: first)
    }

    /// The open session changed under us (opened, or a draft just committed).
    func sessionChanged(_ id: Int64) {
        engine.metrics = nil
        guard !workspace.isEmpty else { return }
        engine.refreshMetrics(db: currentDB)
        engine.loadSessions(db: currentDB)
        guard id >= 0 else { return }
        selection = SessionKey(folder: workspace, id: id)
        if let p = projects.project(containing: workspace) {
            engine.setMemoryDB(ProjectStore.memoryPath(p), projectName: p.name)
            engine.setProjectFolders(p.folders)
        }
        engine.updateSessionCost(db: currentDB, id: id)
    }

    /// A turn started or ended.
    func busyChanged(_ busy: Bool) {
        if busy { engine.nextHint = nil }
        if !busy {
            engine.refreshMetrics(db: currentDB)
            if engine.sessionID >= 0 { engine.updateSessionCost(db: currentDB, id: engine.sessionID) }
            flushQueue()
            verifyAfterTurn()
            if UserDefaults.standard.object(forKey: "chorus.suggestNext") as? Bool ?? true {
                engine.loadNextHint(model: UserDefaults.standard.string(forKey: "chorus.routerModel") ?? "")
            }
            if engine.sessionID >= 0 && !NSApp.isActive {
                let reply = engine.events.last(where: { $0.actor != "user" && $0.kind == "msg" })
                let n = TurnNotice.content(lastError: engine.lastError, lastReply: reply?.body, agent: reply?.actor)
                TurnNotice.post(id: "turn-done-\(engine.sessionID)", title: n.title, body: n.body)
            }
        }
    }

    // MARK: models and handoff

    func agent(for modelID: String) -> Engine.AgentInfo? {
        let base = ModelID(modelID).base
        return engine.agents.first { a in
            a.id == modelID || a.id == base || a.models.contains { ModelID($0.id).base == base || $0.id == modelID }
        }
    }

    /// Keep the choice pointed at something that exists, preferring an agent
    /// that can answer a turn right now.
    func syncModel() {
        let known = engine.agents.flatMap { $0.models.map(\.id) }
        guard !known.isEmpty else { return }
        if !known.contains(model) {
            // The model used last, if its agent can still answer; else the
            // first ready agent's default.
            let last = UserDefaults.standard.string(forKey: SettingsKey.lastModel) ?? ""
            if known.contains(last), agent(for: last)?.ready == true {
                model = last
            } else {
                model = engine.agents.first(where: \.ready)?.defaultModel ?? engine.agents[0].defaultModel
            }
        }
        applyModel()
    }

    func applyModel() {
        guard let a = agent(for: model) else { return }
        engine.setModel(agent: a.id, model: model)
        UserDefaults.standard.set(model, forKey: SettingsKey.lastModel)
        warmUp()
    }

    /// Start the bridge the next turn will use, in the background. Plan and
    /// Orchestra turns run with other modes, so they start cold as before.
    func warmUp() {
        guard !planNext, memoryChatRequest == nil, sessionMode != .orchestra,
              engine.sessionID >= 0 || engine.draft != nil,
              let a = agent(for: model), a.ready,
              let name = chain(for: a.id).first else { return }
        engine.prewarm(agent: name)
    }

    /// The person picked a model. Another provider's model prepares the
    /// handoff in the background (the next message carries it); the same
    /// provider's, or going back to whoever is working, cancels it.
    func choose(_ modelID: String) {
        sessionMode = .manual
        // The Auto card describes a pick the person just overrode.
        routeStatus = nil
        model = modelID
        applyModel()
        guard engine.sessionID >= 0, let last = engine.lastAnsweringAgent,
              let target = agent(for: modelID)?.id, !target.isEmpty else { return }
        if target == last { engine.cancelHandoffPrep() } else { engine.prepareHandoff(to: target) }
    }

    /// ⇧⌘E: the next thinking level of the current model, wrapping round.
    func cycleEffort() {
        let id = ModelID(model)
        let levels = agent(for: model)?.efforts(for: id.base) ?? []
        guard !levels.isEmpty else { return }
        let current = id.effort ?? levels.first
        let i = current.flatMap { levels.firstIndex(of: $0) } ?? 0
        choose(ModelID.compose(id.base, levels[(i + 1) % levels.count]))
    }

    // MARK: sending

    /// `@codex fix the test` sends that turn to Codex without touching the
    /// picker. Returns the model to use and the text with the tag removed.
    func route(_ text: String) -> (model: String, text: String, explicit: Bool) {
        guard text.hasPrefix("@") else { return (model, text, false) }
        let parts = text.dropFirst().split(separator: " ", maxSplits: 1, omittingEmptySubsequences: true)
        guard let tag = parts.first?.lowercased(),
              let a = engine.agents.first(where: {
                  $0.ready && ($0.id.lowercased() == tag || $0.label.lowercased() == tag
                               || ($0.id == "antigravity" && tag == "agy"))
              })
        else { return (model, text, false) }
        return (a.defaultModel, parts.count > 1 ? String(parts[1]) : "", true)
    }

    /// `/plan` alone or `/plan <task>`: the task ("" when alone), else nil.
    nonisolated static func planTask(in raw: String) -> String? {
        guard raw.hasPrefix("/plan") else { return nil }
        let rest = raw.dropFirst("/plan".count)
        guard rest.isEmpty || rest.first?.isWhitespace == true else { return nil }
        return rest.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    func send() {
        let raw = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !raw.isEmpty || !attachments.isEmpty else { return }
        guard importing == 0 else { hint = "รอแนบไฟล์ให้เสร็จก่อนส่ง"; return }
        guard attachments.allSatisfy(\.agentReadable) else {
            hint = "มีไฟล์ที่ agent ยังอ่านไม่ได้ ลบไฟล์นั้นก่อนส่ง"
            return
        }
        guard engine.sessionID >= 0 || engine.draft != nil else {
            hint = "เปิดโปรเจกต์ก่อนส่งข้อความ"
            return
        }
        // A command typed in full runs; it is not a message for the agent.
        if let task = Self.planTask(in: raw) {
            planNext = true
            text = task
            if task.isEmpty { return }
            return send()
        }
        if let command = suggestions(for: Self.completionToken(in: raw)).first(where: { $0.title == raw }),
           let action = command.action {
            text = ""
            return action()
        }
        if let request = memoryChatRequest, engine.draft?.id == memoryChatDraftID {
            let target = request.target
            guard MemoryChatModel.choices(engine.agents).contains(target) else {
                hint = "โมเดลที่เลือกไม่พร้อมใช้งาน"
                return
            }
            guard request.accounts.isEmpty || (request.accounts == engine.memoryAccounts && raw.contains(request.teamLine)) else {
                hint = "รายชื่อบัญชีเปลี่ยนไป กรุณาเปิดคำขอใหม่"
                return
            }
            guard attachments.isEmpty else {
                hint = "แชตดึงความจำส่งได้เฉพาะข้อความ กรุณานำไฟล์แนบออก"
                return
            }
            guard MemoryChatRequest.scope(in: raw) == request.global else {
                hint = "กรุณาคงบรรทัดแรกของคำขอไว้ เพื่อให้ Chorus เปิดผลตรวจทานได้"
                return
            }
            engine.commitDraft(title: "นำเข้าความจำ") { [weak self] in
                guard let self else { return }
                self.text = ""
                self.hint = nil
                self.memoryChatRequest = nil
                self.memoryChatDraftID = nil
                self.engine.setModel(agent: target.agent, model: target.model)
                self.engine.sendRelay(raw, agents: target.agent, level: 1, memoryReview: true, memoryAccounts: request.accounts)
            }
            return
        }
        let routed = route(raw)
        if routed.text.isEmpty && attachments.isEmpty {
            hint = "พิมพ์ข้อความต่อจาก \(raw) ด้วย"
            return
        }
        let send = PendingSend(model: routed.model,
                               text: routed.text.isEmpty ? "ช่วยดูไฟล์ที่แนบมา" : routed.text,
                               attachments: attachments.map(\.id),
                               explicitAgent: routed.explicit)
        hint = nil
        text = ""
        attachments = []
        if engine.sessionID < 0 && engine.draft != nil {
            // First message: the draft becomes a session now; pin the model
            // (picked while there was no engine to tell) before sending.
            engine.commitDraft { [weak self] in
                self?.applyModel()
                self?.routeOrDispatch(send)
            }
            return
        }
        if engine.busy || routingInProgress || pendingRoute != nil { queued.append(Queued(send: send)); return }
        routeOrDispatch(send)
    }

    // MARK: attachments

    /// A file or image needs a live session to be stored in; a draft has none.
    func attach(urls: [URL]) {
        guard engine.sessionID >= 0 else { hint = "ส่งข้อความแรกก่อน แล้วค่อยแนบไฟล์"; return }
        for url in urls {
            importing += 1
            engine.importFile(url) { [weak self] item, error in
                guard let self else { return }
                self.importing -= 1
                if let item { self.attachments.append(item) } else { self.hint = "\(url.lastPathComponent): \(error ?? "แนบไม่สำเร็จ")" }
            }
        }
    }

    func attach(image data: Data, mime: String) {
        guard engine.sessionID >= 0 else { hint = "ส่งข้อความแรกก่อน แล้วค่อยแนบรูป"; return }
        importing += 1
        engine.importImage(data, mime: mime) { [weak self] item, error in
            guard let self else { return }
            self.importing -= 1
            if let item { self.attachments.append(item) } else { self.hint = error ?? "แนบรูปไม่สำเร็จ" }
        }
    }

    func removeAttachment(_ id: Int64) {
        attachments.removeAll { $0.id == id }
        engine.deleteAttachment(id)
    }

    func flushQueue() {
        guard !engine.busy, !routingInProgress, pendingRoute == nil, !queued.isEmpty,
              engine.lastError == nil else { return }
        routeOrDispatch(queued.removeFirst().send)
    }

    func stop() {
        engine.cancel()
        queued.removeAll()
    }

    func dismissQueued(at i: Int) {
        guard queued.indices.contains(i) else { return }
        queued.remove(at: i)
    }

    /// The relay chain for a turn as agent names (with accounts), never model
    /// ids: the engine picks the bridge from the name. The chosen agent's
    /// usable accounts first, then every other ready agent's.
    func chain(for agentID: String) -> [String] {
        let d = UserDefaults.standard
        let usable = engine.accounts.filter { $0.ready && !$0.limited }
        func names(_ agent: String) -> [String] {
            let own = usable.filter { $0.agent == agent }.map(\.name)
            return own.isEmpty ? [agent] : own
        }
        let chosenReady = engine.agents.first { $0.id == agentID }?.ready ?? true
        var out = chosenReady ? names(agentID) : []
        if let pick = d.string(forKey: "chorus.preferred.\(agentID)"), let i = out.firstIndex(of: pick) {
            out.insert(out.remove(at: i), at: 0)
        }
        if (d.object(forKey: "chorus.failoverAccounts") as? Bool ?? true) == false { out = Array(out.prefix(1)) }
        if d.object(forKey: "chorus.failoverProviders") as? Bool ?? true {
            for a in engine.agents where a.ready && a.id != agentID { out += names(a.id) }
        }
        return out
    }

    func dispatch(_ target: String, _ prompt: String, attachments: [Int64] = [], agentOverride: String? = nil) {
        lastPrompt = prompt
        let agentID = agentOverride ?? agent(for: target)?.id ?? target
        // `@codex …` and Auto route pick a model other than the picker's.
        if target != model {
            model = target
            engine.setModel(agent: agentID, model: target)
        }
        UserDefaults.standard.set(target, forKey: SettingsKey.lastModel)
        engine.liveAgent = agentID
        engine.consumeHandoffPrep(for: agentID)
        var names = chain(for: agentID)
        var notice: String?
        if names.first.map({ $0.split(separator: "@").first.map(String.init) ?? $0 }) != agentID {
            let label = agent(for: target)?.label ?? agentID
            if let next = names.first {
                notice = "\(label) ยังไม่ได้ login หรือติดลิมิตทุกบัญชี ส่งให้ \(next) แทน"
            } else {
                notice = "\(label) ยังไม่ได้ login ไปที่ ตั้งค่า แล้วกด Login"
                names = [agentID]
            }
        }
        defer { if let notice { engine.lastError = notice } }
        if planNext {
            planNext = false
            engine.sendPlan(prompt, agents: names.joined(separator: ","), attachments: attachments)
        } else {
            engine.sendAuto(prompt, agents: names.joined(separator: ","), attachments: attachments)
        }
    }

    func approvePlan(agents: String) {
        let go = engine.planApprovedPrompt
        guard !go.isEmpty else { return }
        engine.pendingPlanAgents = nil
        engine.sendAuto(go, agents: agents)
    }

    // MARK: waiting on the person

    func agentLabel(_ name: String) -> String {
        let parts = name.split(separator: "@", maxSplits: 1).map(String.init)
        let id = parts.first ?? name
        let label = engine.agents.first { $0.id == id }?.label ?? id
        return parts.count > 1 ? "\(label) (\(parts[1]))" : label
    }
}
