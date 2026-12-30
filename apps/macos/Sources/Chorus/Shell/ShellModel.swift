import AppKit
import Combine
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

/// The pages of the side panel: the work itself, then what is about the session.
enum PanelTab: String, CaseIterable, Identifiable {
    case changes, files, preview, subagents, task, memory, context, rewind
    var id: String { rawValue }

    static let work: [PanelTab] = [.changes, .files, .preview, .subagents]
    static let session: [PanelTab] = [.task, .memory, .context, .rewind]

    var title: String {
        switch self {
        case .changes: "ที่แก้ไข"
        case .files: "ไฟล์"
        case .preview: "พรีวิว"
        case .subagents: "ทีม"
        case .task: "เป้าหมายและแผน"
        case .memory: "ความจำ"
        case .context: "คอนเท็กซ์"
        case .rewind: "ย้อนเวลา"
        }
    }

    var symbol: String {
        switch self {
        case .changes: "plus.forwardslash.minus"
        case .files: "folder"
        case .preview: "safari"
        case .subagents: "point.3.connected.trianglepath.dotted"
        case .task: "checklist"
        case .memory: "brain"
        case .context: "gauge.with.dots.needle.33percent"
        case .rewind: "clock.arrow.circlepath"
        }
    }
}

///
/// `shell.text`, `shell.queued` and the rest read the composer of the session
/// on screen (`Composer`). A function that finishes later takes the session it
/// works for (`rt`): another may be on screen by then.
@MainActor
@dynamicMemberLookup
final class ShellModel: ObservableObject {
    let engine: Engine
    let projects = ProjectStore()

    // What is on screen.
    @Published var workspace = ""
    @Published var selection: SessionKey?
    @Published var showPanel = false
    /// The page of the side panel; `nil` is its overview.
    @Published var panelTab: PanelTab?
    /// The file "ดู" was pressed on; the review opens and scrolls to it.
    @Published var reviewFile: String?
    @Published var showTerminal = false
    @Published var showHandoff = false
    /// The session being renamed, and the project being edited (sidebar, ⌘K).
    @Published var renaming: SessionKey?
    @Published var editingProject: ChorusProject?
    @Published var showSearch = false
    @Published var query = ""
    @Published var pendingDelete: PendingDelete?
    struct PendingDelete: Identifiable {
        let session: Engine.SessionSummary
        let folder: String
        /// What happens to files, in words.
        let loss: String
        var id: String { "\(folder)#\(session.id)" }
    }

    /// Ask before deleting, saying which work would go with the session.
    func askToDelete(_ s: Engine.SessionSummary, in folder: String) {
        guard s.copy == true else {
            pendingDelete = .init(session: s, folder: folder, loss: "ไฟล์ในโฟลเดอร์ไม่ถูกแตะ")
            return
        }
        Task {
            let files = await engine.unmergedFiles(db: dbPath(for: folder), id: s.id)
            pendingDelete = .init(session: s, folder: folder, loss: Self.copyLoss(files))
        }
    }

    static func copyLoss(_ files: [String]?) -> String {
        guard let files else { return "ตรวจสำเนาแยกไม่ได้ งานที่ยังไม่ได้รวมเข้าโปรเจกต์จะหายไปด้วย" }
        guard !files.isEmpty else { return "ไฟล์ในโปรเจกต์ไม่ถูกแตะ" }
        let shown = files.prefix(5).joined(separator: ", ")
        let more = files.count > 5 ? " และอีก \(files.count - 5) ไฟล์" : ""
        return "งานในสำเนาแยกที่ยังไม่ได้รวมเข้าโปรเจกต์จะหายด้วย \(files.count) ไฟล์: \(shown)\(more)"
    }
    @Published var showSettings = false
    @Published var showShip = false

    var memoryChatTarget: MemoryChatModel? { composer.memoryChatRequest?.target }
    let fileIndex = FileIndex()
    // Compare.
    @Published var confirmCompare = false
    @Published var compareJudge = false
    @Published var compareOrchestra = false
    // ⌘K.
    @Published var showPalette = false

    struct PendingSend {
        let model: String
        let text: String
        let attachments: [Int64]
        let explicitAgent: Bool
        /// From a paired phone: nobody is here to choose when the router cannot.
        var remote = false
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

    private var composerChanges: AnyCancellable?

    init(engine: Engine) {
        self.engine = engine
        engine.onOpened = { [weak self] in self?.opened($0) }
        engine.onShown = { [weak self] in self?.shown($0) }
        engine.onBusyChanged = { [weak self] in self?.busyChanged($0) }
        followComposer()
    }

    // MARK: the composer on screen

    var composer: Composer { engine.current.composer }

    subscript<T>(dynamicMember path: ReferenceWritableKeyPath<Composer, T>) -> T {
        get { composer[keyPath: path] }
        set { composer[keyPath: path] = newValue }
    }

    private func followComposer() {
        let rt = engine.current
        composerChanges = rt.composer.objectWillChange.sink { [weak self] in self?.objectWillChange.send() }
        rt.composer.onFirstKeystroke = { [weak self, weak rt] in rt.map { self?.warmUp($0) } }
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
        // The list was read before the first message landed: ask the open session.
        let goal = s.goal.isEmpty
            ? engine.runtimes.first { $0.sessionID == s.id && $0.workdir == s.cwd }?.composer.lastPrompt ?? "" : s.goal
        let short = Self.shortTitle(goal)
        // Same name as the draft it was a moment ago (`startEarly`).
        if short.isEmpty, engine.runtimes.contains(where: { $0.isAbandoned && $0.sessionID == s.id && $0.workdir == s.cwd }) {
            return "session ใหม่"
        }
        return short.isEmpty ? "session #\(s.id)" : short
    }

    // MARK: the side panel

    func openPanel(_ tab: PanelTab) {
        panelTab = tab
        showPanel = true
    }

    /// Show something made in the thread, or a local address.
    func preview(_ target: PreviewTarget) {
        composer.previewTarget = target
        openPanel(.preview)
    }

    /// A shortcut pressed again closes what it opened.
    func togglePanel(_ tab: PanelTab) {
        if showPanel && panelTab == tab { showPanel = false } else { openPanel(tab) }
    }

    func review(file: String) {
        reviewFile = file
        openPanel(.changes)
    }

    /// Something to look at appeared in the session on screen. Once per
    /// session, and only for work asked for here: closing it stays closed,
    /// and opening an old session does not rearrange the window.
    func offerPanel(_ tab: PanelTab) {
        let c = composer
        guard !showPanel, !c.panelOffered, !c.lastPrompt.isEmpty,
              (NSApp.mainWindow?.frame.width ?? 0) >= 1180 else { return }
        c.panelOffered = true
        openPanel(tab)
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
        engine.setTurnLimit(UserDefaults.standard.integer(forKey: Engine.turnLimitKey))
        engine.loadAgents()
        engine.registerProgress()
        Phones.shared.start(self)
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

    /// Works while agents do: the one left keeps going off screen.
    func open(_ key: SessionKey) {
        // Highlight the row now; a session not open yet follows a beat later.
        selection = key
        engine.reopen(db: dbPath(for: key.folder), sessionID: key.id, folder: key.folder)
    }

    /// A draft, not a row: the session exists once the first message is sent.
    func newSession(in folder: String? = nil) {
        let f = folder ?? workspace
        guard !f.isEmpty else { addProject(); return }
        let db = dbPath(for: f)
        try? FileManager.default.createDirectory(
            atPath: (db as NSString).deletingLastPathComponent, withIntermediateDirectories: true)
        engine.openDraft(db: db, cwd: f)
    }

    func openMemoryChat(_ request: MemoryChatRequest, notes: [MemoryDraft]) -> String? {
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
        guard composer.isEmpty else {
            return "ช่องพิมพ์ของ session ใหม่มีข้อความที่ยังไม่ได้ส่ง กรุณาจัดการก่อนเปิดแชตดึงความจำ"
        }
        if projects.project(containing: folder) == nil {
            projects.upsert(ChorusProject(name: "นำเข้าความจำ", folders: [folder]))
        }
        composer.routeStatus = nil
        choose(request.target.model)
        composer.memoryChatRequest = request
        composer.memoryChatDraftID = draft.id
        composer.text = request.prompt(notes: notes)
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

    /// A session got its handle, on screen or not.
    private func opened(_ rt: SessionRuntime) {
        if let p = projects.project(containing: rt.folder) {
            rt.setMemoryDB(ProjectStore.memoryPath(p), projectName: p.name)
            rt.setProjectFolders(p.folders)
        }
        applyModel(rt)
        engine.loadSessions(db: rt.db)
        rt.refreshMetrics(db: rt.db)
        rt.updateSessionCost(db: rt.db, id: rt.sessionID)
        if rt === engine.current { select(rt) }
    }

    /// Another session is on screen.
    private func shown(_ rt: SessionRuntime) {
        followComposer()
        objectWillChange.send()
        select(rt)
        syncModel()
        rt.refreshMetrics(db: rt.db)
        // Not for a session only passed on the way to another.
        DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self, weak rt] in
            guard let self, let rt, rt === self.engine.current, !rt.busy else { return }
            self.warmUp(rt)
        }
    }

    private func select(_ rt: SessionRuntime) {
        selection = rt.sessionID >= 0 ? SessionKey(folder: rt.folder, id: rt.sessionID) : nil
        guard !rt.folder.isEmpty, rt.folder != workspace else { return }
        workspace = rt.folder
        engine.loadProjectTrust(ws: rt.folder)
        engine.loadSkills(cwd: rt.folder)
    }

    /// A turn started or ended, on screen or not.
    private func busyChanged(_ rt: SessionRuntime) {
        if rt.busy { rt.nextHint = nil; return }
        Phones.shared.turnEnded(rt)
        rt.refreshMetrics(db: rt.db)
        rt.updateSessionCost(db: rt.db, id: rt.sessionID)
        // The row's name and agents come from the turn that just ended.
        engine.loadSessions(db: rt.db)
        flushQueue(rt)
        verifyAfterTurn(rt)
        if rt === engine.current, UserDefaults.standard.object(forKey: "chorus.suggestNext") as? Bool ?? true {
            rt.loadNextHint(model: UserDefaults.standard.string(forKey: "chorus.routerModel") ?? "")
        }
        if rt.sessionID >= 0 && !NSApp.isActive {
            let reply = rt.events.last(where: { $0.actor != "user" && $0.kind == "msg" })
            let n = TurnNotice.content(lastError: rt.lastError.map { Engine.explain($0).text }, lastReply: reply?.body, agent: reply?.actor)
            TurnNotice.post(id: "turn-done-\(rt.db)-\(rt.sessionID)", title: n.title, body: n.body, session: rt)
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
        let c = composer
        if !known.contains(c.model) {
            // The model used last, if its agent can still answer; else the
            // first ready agent's default.
            let last = UserDefaults.standard.string(forKey: SettingsKey.lastModel) ?? ""
            if known.contains(last), agent(for: last)?.ready == true {
                c.model = last
            } else {
                c.model = engine.agents.first(where: \.ready)?.defaultModel ?? engine.agents[0].defaultModel
            }
        }
        applyModel()
    }

    func applyModel(_ session: SessionRuntime? = nil) {
        let rt = session ?? engine.current
        let model = rt.composer.model
        guard let a = agent(for: model) else { return }
        rt.setModel(agent: a.id, model: model)
        if rt === engine.current { UserDefaults.standard.set(model, forKey: SettingsKey.lastModel) }
    }

    /// Start the bridge the next turn will use, in the background. Plan and
    /// Orchestra turns run with other modes, so they start cold as before.
    func warmUp(_ rt: SessionRuntime) {
        let c = rt.composer
        if rt.draft != nil { return startEarly(rt) }
        guard !c.planNext, c.memoryChatRequest == nil, c.sessionMode != .orchestra, rt.isOpen,
              let a = agent(for: c.model), a.ready,
              let name = chain(for: a.id).first else { return }
        rt.prewarm(agent: name)
    }

    /// An agent is started for a session, and a draft is not one yet. Typing in
    /// it means a message is coming, so create the session now; `Engine` deletes
    /// it if it is left without one. Not while another session writes here:
    /// whether this one needs its own copy is decided when it is created.
    private func startEarly(_ rt: SessionRuntime) {
        let c = rt.composer
        guard !rt.opening, !c.text.isEmpty, c.memoryChatRequest == nil,
              !engine.runtimes.contains(where: { $0.busy && $0.folder == rt.folder }) else { return }
        rt.startedEarly = true
        c.sendWhenOpen = nil
        rt.commitDraft { [weak self] in
            guard let self else { return }
            if let thenNew = c.sendWhenOpen, rt === self.engine.current {
                c.sendWhenOpen = nil
                self.send(thenNew: thenNew)
            } else {
                self.warmUp(rt)
            }
        }
    }

    /// The person picked a model. Another provider's model prepares the
    /// handoff in the background (the next message carries it); the same
    /// provider's, or going back to whoever is working, cancels it.
    func choose(_ modelID: String) {
        let rt = engine.current
        rt.composer.sessionMode = .manual
        // The Auto card describes a pick the person just overrode.
        rt.composer.routeStatus = nil
        rt.composer.model = modelID
        applyModel(rt)
        warmUp(rt)
        guard rt.sessionID >= 0, let last = rt.lastAnsweringAgent,
              let target = agent(for: modelID)?.id, !target.isEmpty else { return }
        if target == last { rt.cancelHandoffPrep() } else { rt.prepareHandoff(to: target) }
    }

    /// ⇧⌘E: the next thinking level of the current model, wrapping round.
    func cycleEffort() {
        let id = ModelID(composer.model)
        let levels = agent(for: composer.model)?.efforts(for: id.base) ?? []
        guard !levels.isEmpty else { return }
        let current = id.effort ?? levels.first
        let i = current.flatMap { levels.firstIndex(of: $0) } ?? 0
        choose(ModelID.compose(id.base, levels[(i + 1) % levels.count]))
    }

    // MARK: sending

    /// `@codex fix the test` sends that turn to Codex without touching the
    /// picker. Returns the model to use and the text with the tag removed.
    func route(_ text: String, model: String? = nil) -> (model: String, text: String, explicit: Bool) {
        let model = model ?? composer.model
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

    /// `thenNew`: ⌘↩, leave this one working and start the next.
    func send(thenNew: Bool = false) {
        let rt = engine.current, c = rt.composer
        // The sidebar already shows the next session: this text is not for it.
        guard !engine.switching else { return }
        guard !rt.opening else {
            if rt.startedEarly { c.sendWhenOpen = thenNew }
            return
        }
        let raw = c.text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !raw.isEmpty || !c.attachments.isEmpty else { return }
        guard c.importing == 0 else { c.hint = "รอแนบไฟล์ให้เสร็จก่อนส่ง"; return }
        guard c.attachments.allSatisfy(\.agentReadable) else {
            c.hint = "มีไฟล์ที่ agent ยังอ่านไม่ได้ ลบไฟล์นั้นก่อนส่ง"
            return
        }
        guard rt.sessionID >= 0 || rt.draft != nil else {
            c.hint = "เปิดโปรเจกต์ก่อนส่งข้อความ"
            return
        }
        // A command typed in full runs; it is not a message for the agent.
        if let task = Self.planTask(in: raw) {
            c.planNext = true
            c.text = task
            if task.isEmpty { return }
            return send(thenNew: thenNew)
        }
        if let command = suggestions(for: Self.completionToken(in: raw)).first(where: { $0.title == raw }),
           let action = command.action {
            c.text = ""
            return action()
        }
        if let request = c.memoryChatRequest, rt.draft?.id == c.memoryChatDraftID {
            let target = request.target
            guard MemoryChatModel.choices(engine.agents).contains(target) else {
                c.hint = "โมเดลที่เลือกไม่พร้อมใช้งาน"
                return
            }
            guard request.accounts.isEmpty || (request.accounts == engine.memoryAccounts && raw.contains(request.teamLine)) else {
                c.hint = "รายชื่อบัญชีเปลี่ยนไป กรุณาเปิดคำขอใหม่"
                return
            }
            guard c.attachments.isEmpty else {
                c.hint = "แชตดึงความจำส่งได้เฉพาะข้อความ กรุณานำไฟล์แนบออก"
                return
            }
            guard MemoryChatRequest.scope(in: raw) == request.global else {
                c.hint = "กรุณาคงบรรทัดแรกของคำขอไว้ เพื่อให้ Chorus เปิดผลตรวจทานได้"
                return
            }
            rt.commitDraft(title: "นำเข้าความจำ") {
                c.text = ""
                c.hint = nil
                c.memoryChatRequest = nil
                c.memoryChatDraftID = nil
                rt.setModel(agent: target.agent, model: target.model)
                rt.sendRelay(raw, agents: target.agent, level: 1, memoryReview: true, memoryAccounts: request.accounts)
            }
            return
        }
        let routed = route(raw)
        if routed.text.isEmpty && c.attachments.isEmpty {
            c.hint = "พิมพ์ข้อความต่อจาก \(raw) ด้วย"
            return
        }
        let send = PendingSend(model: routed.model,
                               text: routed.text.isEmpty ? "ช่วยดูไฟล์ที่แนบมา" : routed.text,
                               attachments: c.attachments.map(\.id),
                               explicitAgent: routed.explicit)
        c.hint = nil
        c.text = ""
        c.attachments = []
        if rt.sessionID < 0 && rt.draft != nil {
            // First message: the draft becomes a session now (`opened` pins the
            // model picked while there was no handle to tell).
            rt.commitDraft { [weak self] in
                self?.routeOrDispatch(send, rt)
                // Not before: Rust hands an uncommitted draft back as "the new one".
                if thenNew, rt === self?.engine.current { self?.newSession(in: rt.folder) }
            }
            return
        }
        if rt.busy || c.routingInProgress || c.pendingRoute != nil {
            c.queued.append(.init(send: send))
        } else {
            routeOrDispatch(send, rt)
        }
        if thenNew { newSession(in: rt.folder) }
    }

    // MARK: attachments

    /// A file or image needs a live session to be stored in: a draft becomes
    /// one now, and is deleted if it is left without a message (`isAbandoned`).
    private func whenOpen(_ rt: SessionRuntime, _ then: @escaping () -> Void) {
        let c = rt.composer
        if rt.sessionID >= 0 { return then() }
        guard rt.draft != nil else { c.hint = "เปิดโปรเจกต์ก่อนแนบไฟล์"; return }
        guard !rt.opening else { c.hint = "กำลังเริ่ม session ลองแนบอีกครั้ง"; return }
        rt.startedEarly = true
        rt.commitDraft { [weak self] in
            then()
            self?.warmUp(rt)
        }
    }

    func attach(urls: [URL]) {
        let rt = engine.current, c = rt.composer
        whenOpen(rt) {
            for url in urls {
                c.importing += 1
                rt.importFile(url) { item, error in
                    c.importing -= 1
                    if let item { c.attachments.append(item) } else { c.hint = "\(url.lastPathComponent): \(error ?? "แนบไม่สำเร็จ")" }
                }
            }
        }
    }

    func attach(image data: Data, mime: String) {
        let rt = engine.current, c = rt.composer
        whenOpen(rt) {
            c.importing += 1
            rt.importImage(data, mime: mime) { item, error in
                c.importing -= 1
                if let item { c.attachments.append(item) } else { c.hint = error ?? "แนบรูปไม่สำเร็จ" }
            }
        }
    }

    func removeAttachment(_ id: Int64) {
        composer.attachments.removeAll { $0.id == id }
        engine.current.deleteAttachment(id)
    }

    func flushQueue(_ rt: SessionRuntime) {
        let c = rt.composer
        guard !rt.busy, !c.routingInProgress, c.pendingRoute == nil, !c.queued.isEmpty,
              rt.lastError == nil else { return }
        routeOrDispatch(c.queued.removeFirst().send, rt)
    }

    /// Send the last message again after it failed.
    func retry() {
        let rt = engine.current
        guard !rt.busy, !rt.composer.lastPrompt.isEmpty else { return }
        dispatch(rt.composer.model, rt.composer.lastPrompt, in: rt)
    }

    /// The session on screen only; the others keep working.
    func stop() { stop(engine.current) }

    func stop(_ rt: SessionRuntime) {
        rt.cancel()
        // Not sent after all, but the person wrote it: back where they typed.
        let c = rt.composer
        c.text = ([c.text] + c.queued.map(\.send.text)).filter { !$0.isEmpty }.joined(separator: "\n\n")
        c.queued.removeAll()
    }

    func dismissQueued(at i: Int) {
        guard composer.queued.indices.contains(i) else { return }
        composer.queued.remove(at: i)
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

    func dispatch(_ target: String, _ prompt: String, in rt: SessionRuntime, attachments: [Int64] = [], agentOverride: String? = nil) {
        let c = rt.composer
        c.lastPrompt = prompt
        let agentID = agentOverride ?? agent(for: target)?.id ?? target
        // `@codex …` and Auto route pick a model other than the picker's.
        if target != c.model {
            c.model = target
            rt.setModel(agent: agentID, model: target)
        }
        UserDefaults.standard.set(target, forKey: SettingsKey.lastModel)
        rt.liveAgent = agentID
        rt.consumeHandoffPrep(for: agentID)
        var names = chain(for: agentID)
        var notice: String?
        if names.first.map({ $0.split(separator: "@").first.map(String.init) ?? $0 }) != agentID {
            let label = agent(for: target)?.label ?? agentID
            if let next = names.first {
                notice = "\(label) ยังไม่ได้ login หรือติดลิมิตทุกบัญชี ส่งให้ \(next) แทน"
            } else {
                notice = "\(label) ยังไม่ได้ login กด Login แล้วส่งใหม่อีกครั้ง"
                names = [agentID]
            }
        }
        defer { if let notice { rt.lastError = notice } }
        if c.planNext {
            c.planNext = false
            rt.sendPlan(prompt, agents: names.joined(separator: ","), attachments: attachments)
        } else {
            rt.sendAuto(prompt, agents: names.joined(separator: ","), attachments: attachments)
        }
    }

    /// Settle a conflicting merge inside the session's copy, by its own agent.
    func settleConflicts() {
        let rt = engine.current
        rt.takeConflicts { [weak self] prompt in
            self?.dispatch(rt.composer.model, prompt, in: rt)
        }
    }

    /// Comments on the diff become the next message, so they are in the ledger.
    /// What the person was typing stays in the field.
    /// The comments written on the changes, as the next message.
    func sendReview() {
        let rt = engine.current, c = rt.composer
        let notes = rt.diffHunks.compactMap { h in
            rt.notes.comments[h.id].map { "- \(h.file) \(h.header.split(separator: "@").first.map(String.init) ?? ""): \($0)" }
        }
        rt.notes.comments = [:]
        guard !notes.isEmpty, rt.sessionID >= 0 else { return }
        c.queued.append(.init(send: .init(model: c.model, text: "รีวิว diff:\n" + notes.joined(separator: "\n"),
                                          attachments: [], explicitAgent: true)))
        flushQueue(rt)
    }

    func approvePlan(agents: String) {
        let rt = engine.current
        let go = Engine.planApprovedPrompt
        guard !go.isEmpty else { return }
        rt.pendingPlanAgents = nil
        rt.sendAuto(go, agents: agents)
    }

    // MARK: waiting on the person

    func agentLabel(_ name: String) -> String {
        let parts = name.split(separator: "@", maxSplits: 1).map(String.init)
        let id = parts.first ?? name
        let label = engine.agents.first { $0.id == id }?.label ?? id
        return parts.count > 1 ? "\(label) (\(parts[1]))" : label
    }
}
