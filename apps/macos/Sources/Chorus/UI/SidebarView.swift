import AppKit
import SwiftUI

// Design component "แถบโปรเจกต์": ⌘K search, projects that fold, each session
// with its state on the leading edge and the agents that took part on the
// trailing edge, the agents a lead started nested underneath, sessions found in
// other apps, and "วงของคุณ" — every agent's quota, always visible.

struct SidebarView: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel
    @ObservedObject var projects: ProjectStore

    @AppStorage(ShellModel.foldedKey) private var foldedRaw = ""
    @State private var messaging: Engine.SubagentInfo?
    @State private var steer = ""
    @State private var external: [String: Int] = [:]
    @State private var showAgents = false
    @State private var newName = ""
    @State private var cleanup: (project: ChorusProject, count: Int)?

    var body: some View {
        VStack(spacing: 0) {
            searchButton
                .padding(.horizontal, 12).padding(.top, 4).padding(.bottom, 8)
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 1) {
                    let waiting = shell.waitingRows
                    if !waiting.isEmpty {
                        HStack {
                            GroupHeader("รอคุณ \(waiting.count)")
                            Spacer()
                            Kbd("⌘J")
                        }
                        .padding(.horizontal, 8).padding(.top, 4).padding(.bottom, 2)
                        ForEach(waiting) { sessionRow($0, showsFolder: true, inset: 0) }
                            .padding(.bottom, 8)
                    }
                    HStack {
                        GroupHeader("โปรเจกต์")
                        Spacer()
                        Button { shell.addProject() } label: { Image(systemName: "plus") }
                            .buttonStyle(IconButtonStyle()).controlSize(.small)
                            .help("เพิ่มโปรเจกต์").accessibilityLabel("เพิ่มโปรเจกต์")
                    }
                    .padding(.leading, 8).padding(.top, 4)

                    ForEach(projects.projects) { p in project(p) }

                    if !external.isEmpty {
                        GroupHeader("นำเข้าจากแอปอื่น").padding(.leading, 8).padding(.top, 16).padding(.bottom, 4)
                        ForEach(external.keys.sorted(), id: \.self) { provider in
                            Button { shell.showSearch = true } label: {
                                HStack(spacing: 10) {
                                    ProviderIcon(provider: Self.providerKey(provider), size: 14)
                                    Text(Self.importLabel(provider))
                                    Spacer()
                                    Text("\(external[provider] ?? 0)").font(Typo.tiny).foregroundStyle(Palette.text3)
                                }
                            }
                            .buttonStyle(RowStyle())
                        }
                    }
                }
                .padding(.horizontal, 8).padding(.bottom, 12)
            }
            .scrollIndicators(.automatic)
            footer
        }
        .background(Palette.sidebar)
        .task { loadExternal() }
        .alert("เปลี่ยนชื่อ session", isPresented: Binding(get: { shell.renaming != nil }, set: { if !$0 { shell.renaming = nil } }),
               presenting: shell.renaming) { key in
            TextField("ชื่อ", text: $newName)
            Button("บันทึก") {
                let name = newName.trimmingCharacters(in: .whitespacesAndNewlines)
                if !name.isEmpty { engine.renameSession(db: shell.dbPath(for: key.folder), id: key.id, title: name) }
            }
            Button("ยกเลิก", role: .cancel) {}
        }
        .onChange(of: shell.renaming) { _, key in
            guard let key else { return }
            newName = shell.sessions(in: key.folder).first { $0.id == key.id }.map(shell.title(of:)) ?? ""
        }
        .sheet(item: $shell.editingProject) { p in
            ProjectEditorSheet(project: p, onSave: { saved in
                projects.upsert(saved)
                if engine.sessionID >= 0, saved.folders.contains(shell.workspace) {
                    engine.current.setProjectFolders(saved.folders)
                }
            }, onDelete: {
                projects.remove(p)
                guard p.folders.contains(shell.workspace) else { return }
                // Not left on a project that is no longer in the list.
                if let next = projects.projects.first?.folders.first { shell.newSession(in: next) }
                else { shell.workspace = ""; shell.selection = nil }
            })
        }
        .alert(cleanup.map { $0.count == 0 ? "ไม่มี session ที่ว่าง" : "ลบ session ที่ว่าง \($0.count) รายการ?" } ?? "",
               isPresented: Binding(get: { cleanup != nil }, set: { if !$0 { cleanup = nil } })) {
            if let c = cleanup, c.count > 0 {
                Button("ลบ \(c.count) รายการ", role: .destructive) {
                    engine.deleteEmptySessions(dbs: c.project.folders.map(shell.dbPath(for:))) { _ in }
                    cleanup = nil
                }
                Button("ยกเลิก", role: .cancel) { cleanup = nil }
            } else {
                Button("ตกลง", role: .cancel) { cleanup = nil }
            }
        } message: {
            Text("เฉพาะ session ใน \(cleanup?.project.name ?? "") ที่ไม่มีข้อความ ไฟล์แนบ หรือ session ย่อย · session ที่เปิดอยู่ไม่ถูกลบ · ลบแล้วกู้คืนไม่ได้")
        }
        .alert("ส่งข้อความถึง agent ย่อย", isPresented: Binding(get: { messaging != nil }, set: { if !$0 { messaging = nil } }),
               presenting: messaging) { sub in
            TextField("ข้อความ", text: $steer)
            Button("ส่ง") {
                let t = steer.trimmingCharacters(in: .whitespacesAndNewlines)
                if !t.isEmpty { engine.messageSubagent(db: shell.currentDB, id: sub.id, message: t) }
                messaging = nil
            }
            Button("ยกเลิก", role: .cancel) { messaging = nil }
        } message: { sub in Text(sub.task) }
    }

    // MARK: search

    private var searchButton: some View {
        Button { shell.showPalette = true } label: {
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass").font(.system(size: 12))
                Text("ค้นหา หรือสั่งงาน").frame(maxWidth: .infinity, alignment: .leading)
                Kbd("⌘K")
            }
            .font(Typo.ui)
            .foregroundStyle(Palette.text3)
            .padding(.horizontal, 10).frame(height: 32)
            .background(Palette.surface, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Palette.line))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("ค้นหา หรือสั่งงาน")
    }

    // MARK: projects

    private var folded: Set<String> { ShellModel.folded(foldedRaw) }

    private func toggleFold(_ p: ChorusProject) {
        var f = folded
        if f.contains(p.id.uuidString) { f.remove(p.id.uuidString) } else { f.insert(p.id.uuidString) }
        foldedRaw = f.joined(separator: ",")
    }

    @ViewBuilder
    private func project(_ p: ChorusProject) -> some View {
        let open = !folded.contains(p.id.uuidString)
        let rows = shell.rows(of: p)
        HStack(spacing: 6) {
            Button { withAnimation(.snappy(duration: 0.18)) { toggleFold(p) } } label: {
                HStack(spacing: 6) {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 9, weight: .bold))
                        .foregroundStyle(Palette.text3)
                        .rotationEffect(.degrees(open ? 90 : 0))
                        .frame(width: 12)
                    Text(p.name).font(.system(size: 13, weight: .medium)).foregroundStyle(Palette.text)
                    Spacer(minLength: 4)
                    Text(open ? (p.folders.count > 1 ? "\(p.folders.count) โฟลเดอร์" : "") : "\(rows.count)")
                        .font(Typo.tiny).foregroundStyle(Palette.text3)
                }
            }
            .buttonStyle(RowStyle())
            .contextMenu {
                Button("แก้ไขโปรเจกต์…") { shell.editingProject = p }
                Button("session ใหม่") { shell.newSession(in: p.folders.first) }
                Divider()
                Button("ลบ session ที่ว่าง…") { cleanup = (p, emptyCount(p)) }
            }
            Button { shell.newSession(in: p.folders.first) } label: { Image(systemName: "square.and.pencil") }
                .buttonStyle(IconButtonStyle())
                .help("session ใหม่ใน \(p.name) (⌘N)")
                .accessibilityLabel("session ใหม่ใน \(p.name)")
                .disabled(p.folders.isEmpty)
        }
        .padding(.top, 4)

        if open {
            ForEach(drafts(of: p), id: \.draft?.id) { d in
                Button { engine.openDraft(db: d.db, cwd: d.folder) } label: {
                    HStack(spacing: 10) {
                        Image(systemName: "square.and.pencil").font(.system(size: 11)).foregroundStyle(Palette.text3).frame(width: 14)
                        Text("session ใหม่").italic()
                        Spacer()
                        Text(d.opening ? "กำลังเริ่ม" : "ยังไม่ได้ส่ง").font(Typo.tiny).foregroundStyle(Palette.text3)
                    }
                }
                .buttonStyle(RowStyle(selected: d === engine.current, height: 34))
                .padding(.leading, 18)
            }
            ForEach(rows) { r in
                sessionRow(r, showsFolder: p.folders.count > 1)
                ForEach(subagents(of: r.session, folder: r.folder)) { sub in
                    subagentRow(sub, folder: r.folder)
                }
            }
            if rows.isEmpty && drafts(of: p).isEmpty {
                Text(shell.query.isEmpty ? "ยังไม่มี session" : "ไม่เจอที่ค้น")
                    .font(Typo.caption).foregroundStyle(Palette.text3)
                    .padding(.leading, 38).padding(.vertical, 4)
            }
        }
    }

    private func sessionRow(_ r: ShellModel.SessionRow, showsFolder: Bool, inset: CGFloat = 18) -> some View {
        let selected = shell.selection == r.key
        let status = shell.status(of: r)
        // Started early for its first letter; the time would read as a message.
        let unsent = r.session.events == 0 && !status.isAttention && status != .running
        let rest = [r.session.copy == true ? "สำเนาแยก" : nil, showsFolder ? (r.folder as NSString).lastPathComponent : nil].compactMap { $0 }
        return Button { shell.open(r.key) } label: {
            HStack(spacing: 10) {
                StatusGlyph(status: status).frame(width: 14)
                VStack(alignment: .leading, spacing: 1) {
                    Text(shell.title(of: r.session)).lineLimit(1)
                        .foregroundStyle(selected ? Palette.text : Palette.text2)
                    HStack(spacing: 6) {
                      Group {
                        if status == .running, let rt = engine.runtime(shell.storeKey(r)) {
                            LiveLine(activity: rt.activity, rest: rest)
                        } else {
                            Text(([unsent ? "ยังไม่ได้ส่ง" : status.text] + rest).joined(separator: " · "))
                        }
                      }
                      .font(Typo.tiny).foregroundStyle(status.isAttention ? status.color : Palette.text3)
                      .lineLimit(1)
                      Spacer(minLength: 4)
                      if engine.renamingSessionIDs.contains(shell.storeKey(r)) { ProgressView().controlSize(.mini) }
                      // On the second line, so the title has the whole width.
                      if !r.session.agents.isEmpty { ProviderStack(providers: r.session.agents, size: 14) }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .buttonStyle(RowStyle(selected: selected, height: 42))
        .padding(.leading, inset)
        .help(r.session.goal.isEmpty ? status.text : String(r.session.goal.prefix(400)))
        .contextMenu {
            Button("เปลี่ยนชื่อ…") {
                shell.renaming = SessionKey(folder: r.folder, id: r.session.id)
            }
            Button("ตั้งชื่อด้วย AI") {
                engine.renameSessionWithAI(db: shell.dbPath(for: r.folder), id: r.session.id, sampleText: shell.title(of: r.session))
            }
            Button("เปิดโฟลเดอร์ใน Finder") {
                NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: r.session.copy == true ? r.session.cwd : r.folder)])
            }
            Divider()
            Button("ลบ session…", role: .destructive) { shell.askToDelete(r.session, in: r.folder) }
        }
    }

    private func subagentRow(_ sub: Engine.SubagentInfo, folder: String) -> some View {
        let key = sub.child_sess.map { SessionKey(folder: folder, id: $0) }
        let selected = key != nil && shell.selection == key
        return Button { if let key { shell.open(key) } } label: {
            HStack(spacing: 8) {
                Text("↳").foregroundStyle(Palette.text3)
                Text(sub.task.isEmpty ? sub.role : "\(sub.role) · \(sub.task)").lineLimit(1)
                Spacer(minLength: 4)
                switch sub.status {
                case "running": Spinner(size: 10)
                case "waiting": Text("รอ").font(Typo.tiny).foregroundStyle(Palette.warn)
                case "failed": Image(systemName: "exclamationmark.triangle.fill").font(.system(size: 10)).foregroundStyle(Palette.bad)
                default: Text("เสร็จ").font(Typo.tiny).foregroundStyle(Palette.text3)
                }
            }
            .font(Typo.small)
        }
        .buttonStyle(RowStyle(selected: selected, height: 28))
        .padding(.leading, 36)
        .help(sub.summary ?? sub.task)
        .contextMenu {
            if sub.status == "running" || sub.status == "waiting" {
                Button("ส่งข้อความถึง agent ย่อย…") { steer = ""; messaging = sub }
                Button("หยุด", role: .destructive) { engine.cancelSubagent(db: shell.dbPath(for: folder), id: sub.id) }
            }
        }
    }

    // MARK: footer — วงของคุณ

    private var footer: some View {
        VStack(alignment: .leading, spacing: 8) {
            Button { showAgents.toggle() } label: {
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        GroupHeader("agent ของคุณ")
                        Spacer()
                        if engine.agents.isEmpty {
                            ProgressView().controlSize(.mini)
                        } else {
                            // Only when a meter below needs the unit.
                            if engine.accounts.contains(where: { $0.worst != nil && !$0.limited }) {
                                Text("ใช้ไป").font(Typo.tiny).foregroundStyle(Palette.text3)
                            }
                        }
                    }
                    ForEach(engine.agents) { a in
                        QuotaRow(agent: a, accounts: engine.accounts.filter { $0.agent == a.id })
                    }
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .popover(isPresented: $showAgents, arrowEdge: .trailing) { AgentsPopover() }
            .help("บัญชีและโควตาของแต่ละเจ้า")

            HStack(spacing: 4) {
                Button { AppCommandCenter.shared.send(.systemMonitor) } label: {
                    Label("การใช้เครื่อง", systemImage: "waveform.path.ecg").labelStyle(.iconOnly)
                }
                .buttonStyle(IconButtonStyle())
                .help("การใช้เครื่อง (⌥⌘M)")
                Spacer()
                Button { RootView.openSettings() } label: { Image(systemName: "gearshape") }
                    .buttonStyle(IconButtonStyle()).help("ตั้งค่า (⌘,)").accessibilityLabel("ตั้งค่า")
            }
        }
        .padding(.horizontal, 14).padding(.top, 12).padding(.bottom, 10)
        .overlay(alignment: .top) { Hairline() }
    }

    // MARK: data

    private func subagents(of s: Engine.SessionSummary, folder: String) -> [Engine.SubagentInfo] {
        shell.subagents(in: folder).filter { $0.parent_sess == s.id && $0.child_sess != nil }
            .sorted { $0.created_ms < $1.created_ms }
    }

    /// Sessions nothing was said in (the count Rust's cleanup will remove,
    /// give or take one with only an attachment).
    private func emptyCount(_ p: ChorusProject) -> Int {
        p.folders.reduce(0) { n, f in
            n + shell.sessions(in: f).filter { $0.events == 0 && !($0.id == engine.sessionID && f == shell.workspace) }.count
        }
    }

    /// Matched by ledger: where the file sits does not name its project.
    private func drafts(of p: ChorusProject) -> [SessionRuntime] {
        let dbs = Set(p.folders.map(shell.dbPath))
        return engine.drafts.filter { dbs.contains($0.db) }
    }

    private func loadExternal() {
        engine.externalSessions(query: "", limit: 200) { sessions, _ in
            var counts: [String: Int] = [:]
            for s in sessions { counts[s.provider, default: 0] += 1 }
            external = counts
        }
    }

    /// Import rows name the app the transcripts came from, not the agent id.
    static func importLabel(_ provider: String) -> String {
        switch providerKey(provider) {
        case "claude": "Claude Code"
        case "codex": "Codex"
        case "gemini": "Gemini CLI"
        default: provider
        }
    }

    static func providerKey(_ display: String) -> String {
        let d = display.lowercased()
        if d.contains("claude") { return "claude" }
        if d.contains("codex") { return "codex" }
        if d.contains("gemini") { return "gemini" }
        return d
    }
}

/// "รัน cargo test" under a session at work. Its own view, so a new tool call
/// redraws this line and not the whole sidebar.
private struct LiveLine: View {
    @ObservedObject var activity: Activity
    let rest: [String]
    var body: some View {
        Text(([activity.line.isEmpty ? "กำลังทำ" : activity.line] + rest).joined(separator: " · "))
    }
}

enum SessionStatus: Equatable {
    case running, queued, waiting, failed
    case idle(Date)

    /// Said in words under the title, not only by the glyph.
    var isAttention: Bool { self == .waiting || self == .failed || self == .queued }

    var text: String {
        switch self {
        case .running: "กำลังทำ"
        case .queued: "รอคิว"
        case .waiting: "รอคุณ"
        case .failed: "ติด"
        case .idle(let d) where -d.timeIntervalSinceNow < 60: "เมื่อกี้"
        case .idle(let d): Self.relative.localizedString(for: d, relativeTo: Date())
        }
    }

    var color: Color {
        switch self {
        case .running: Palette.accent
        case .queued: Palette.text3
        case .waiting: Palette.warn
        case .failed: Palette.bad
        case .idle: Palette.text3
        }
    }

    private static let relative: RelativeDateTimeFormatter = {
        let f = RelativeDateTimeFormatter()
        f.locale = Locale(identifier: "th")
        f.unitsStyle = .short
        return f
    }()
}

/// Leading glyph of a session row: spinner, hand, triangle, or a quiet ring.
struct StatusGlyph: View {
    let status: SessionStatus
    var body: some View {
        switch status {
        case .running: Spinner(size: 12)
        case .queued: Image(systemName: "clock").font(.system(size: 11)).foregroundStyle(Palette.text3)
            .accessibilityLabel("รอคิว")
        case .waiting: Image(systemName: "exclamationmark.triangle").font(.system(size: 11, weight: .semibold)).foregroundStyle(Palette.warn)
            .accessibilityLabel("รอคุณ")
        case .failed: Image(systemName: "xmark.octagon").font(.system(size: 11, weight: .semibold)).foregroundStyle(Palette.bad)
            .accessibilityLabel("ติด")
        case .idle: Circle().strokeBorder(Palette.text3.opacity(0.6), lineWidth: 1.5).frame(width: 8, height: 8)
            .accessibilityHidden(true)
        }
    }
}

/// One line of "วงของคุณ".
struct QuotaRow: View {
    let agent: Engine.AgentInfo
    let accounts: [Engine.Account]

    var body: some View {
        HStack(spacing: 8) {
            ProviderIcon(provider: agent.id, size: 13).opacity(agent.ready ? 1 : 0.45)
            Text(agent.label).lineLimit(1).frame(width: 74, alignment: .leading)
                .foregroundStyle(agent.ready ? Palette.text : Palette.text3)
            if !agent.ready {
                Spacer(minLength: 0)
                Text(agent.stateText).foregroundStyle(Palette.text3)
            } else if limited {
                Spacer(minLength: 0)
                Text("ติดลิมิต" + (resets.map { "ถึง \($0)" } ?? "")).foregroundStyle(Palette.warn).lineLimit(1)
            } else if let used = best {
                Meter(value: used, tint: used > 0.8 ? Palette.warn : Palette.text2)
                Text("\(Int((used * 100).rounded()))%").monospacedDigit()
                    .foregroundStyle(Palette.text3)
                    .frame(width: 40, alignment: .trailing)
            } else {
                Spacer(minLength: 0)
                Text("พร้อม").foregroundStyle(Palette.text3)
            }
        }
        .font(Typo.caption)
        .accessibilityElement(children: .combine)
    }

    private var limited: Bool { !accounts.isEmpty && accounts.allSatisfy(\.limited) }
    /// The best-off account decides: relay moves to it before leaving the provider.
    private var best: Double? { accounts.compactMap(\.worst).min() }

    /// The time the provider gave, on a 24-hour clock.
    private var resets: String? {
        accounts.lazy.compactMap { $0.rate_limits?.primary?.resets_label ?? $0.hit?.resets }.compactMap(Self.clock).first
    }

    /// "resets 9:50pm (Asia/Bangkok)" → "21:50"; nil when no time is in it.
    static func clock(_ raw: String) -> String? {
        guard let m = raw.lowercased().firstMatch(of: #/(\d{1,2})(?::(\d{2}))?\s*(am|pm)?/#),
              m.2 != nil || m.3 != nil, var h = Int(m.1), h < 24 else { return nil }
        if m.3 == "pm", h < 12 { h += 12 }
        if m.3 == "am", h == 12 { h = 0 }
        return String(format: "%02d:%@", h, String(m.2 ?? "00"))
    }
}

/// Every agent and account, opened from "วงของคุณ".
struct AgentsPopover: View {
    @EnvironmentObject private var engine: Engine

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("agent และบัญชี").font(Typo.headline)
            ForEach(engine.agents) { a in
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 8) {
                        ProviderAvatar(provider: a.id, size: 22)
                        Text(a.label).font(.system(size: 13, weight: .medium))
                        Spacer()
                        Tag(text: a.stateText,
                            tone: a.ready ? .ok : .warn)
                    }
                    ForEach(engine.accounts.filter { $0.agent == a.id }) { acc in
                        HStack {
                            Text(acc.title).font(Typo.caption).foregroundStyle(Palette.text2)
                            Spacer()
                            if acc.limited {
                                Text("ติดลิมิต").font(Typo.caption).foregroundStyle(Palette.warn)
                            } else if let used = acc.rate_limits?.primary?.used_percent {
                                Text("ใช้ไป \(Int(used))%").font(Typo.caption.monospacedDigit()).foregroundStyle(Palette.text3)
                            }
                        }
                        .padding(.leading, 30)
                    }
                    if a.auth == "needs_login" || engine.logins[a.id] != nil {
                        LoginControl(agent: a.id, terminal: a.hint).buttonStyle(SecondaryButtonStyle(small: true))
                            .padding(.leading, 30)
                    } else if !a.ready, !a.hint.isEmpty {
                        Text(a.hint).font(Typo.monoSmall).foregroundStyle(Palette.text3).textSelection(.enabled)
                            .padding(.leading, 30)
                    }
                }
            }
            Button("จัดการบัญชี…") { RootView.openSettings() }.buttonStyle(QuietButtonStyle(small: true))
        }
        .padding(16)
        .frame(width: 300)
    }
}

/// Name and folders of a project.
struct ProjectEditorSheet: View {
    @State var project: ChorusProject
    let onSave: (ChorusProject) -> Void
    let onDelete: () -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(spacing: 0) {
            SheetHeader(title: "โปรเจกต์", subtitle: "หลายโฟลเดอร์เป็นโปรเจกต์เดียวได้ agent อ่านและแก้ได้ทุกโฟลเดอร์") { dismiss() }
            Form {
                TextField("ชื่อ", text: $project.name, prompt: Text("เช่น Chorus, งานลูกค้า A"))
                Section {
                    ForEach(project.folders, id: \.self) { f in
                        HStack {
                            Image(systemName: "folder").foregroundStyle(Palette.text3)
                            VStack(alignment: .leading) {
                                Text((f as NSString).lastPathComponent)
                                Text(f).font(Typo.caption).foregroundStyle(Palette.text3).lineLimit(1).truncationMode(.middle)
                            }
                            Spacer()
                            Button { project.folders.removeAll { $0 == f } } label: { Image(systemName: "minus.circle") }
                                .buttonStyle(.borderless).help("เอาออกจากโปรเจกต์ (ไม่ลบไฟล์)")
                                .accessibilityLabel("เอาโฟลเดอร์นี้ออก")
                        }
                    }
                } header: {
                    HStack {
                        Text("โฟลเดอร์")
                        Spacer()
                        Button("เพิ่มโฟลเดอร์…") {
                            for f in ProjectStore.pickFolders(message: "เลือกโฟลเดอร์ของ \(project.name)")
                            where !project.folders.contains(f) { project.folders.append(f) }
                            if project.name.isEmpty, let f = project.folders.first { project.name = (f as NSString).lastPathComponent }
                        }
                    }
                }
            }
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)
            Hairline()
            HStack {
                Button("เอาออกจากรายการ") { onDelete(); dismiss() }.buttonStyle(SecondaryButtonStyle())
                Text("ไฟล์และ session ยังอยู่ครบ").font(Typo.caption).foregroundStyle(Palette.text3)
                Spacer()
                Button("ยกเลิก") { dismiss() }.buttonStyle(SecondaryButtonStyle())
                Button("บันทึก") { onSave(project); dismiss() }
                    .buttonStyle(PrimaryButtonStyle())
                    .keyboardShortcut(.defaultAction)
                    .disabled(project.name.trimmingCharacters(in: .whitespaces).isEmpty)
            }
            .padding(14)
        }
        .frame(width: 520, height: 460)
        .background(Palette.elevated)
    }
}
