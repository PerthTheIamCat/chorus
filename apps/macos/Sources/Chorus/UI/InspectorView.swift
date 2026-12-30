import SwiftUI

// The side panel. It opens on an overview that says where the work stands; a
// card opens its page, and the page's title moves to any other. ⌥⌘1–8 go
// straight to one. Everything shown is already computed by Rust.

struct SidePanel: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        VStack(spacing: 0) {
            header.padding(.leading, shell.panelTab == nil ? 16 : 8).padding(.trailing, 8).frame(height: 44)
            Hairline()
            Group {
                if shell.workspace.isEmpty {
                    ContentUnavailableView("ยังไม่ได้เลือกโปรเจกต์", systemImage: "folder.badge.questionmark")
                } else if let t = shell.panelTab {
                    page(t).transition(reduceMotion ? .opacity : .opacity.combined(with: .offset(x: 18)))
                } else {
                    PanelOverview().transition(reduceMotion ? .opacity : .opacity.combined(with: .offset(x: -18)))
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        }
        .background(Palette.window)
        .environment(\.shellRef, shell)
        .animation(.snappy(duration: 0.2), value: shell.panelTab)
    }

    @ViewBuilder
    private var header: some View {
        HStack(spacing: 2) {
            if let t = shell.panelTab {
                Button { shell.panelTab = nil } label: { Image(systemName: "chevron.left").font(.system(size: 12, weight: .semibold)) }
                    .buttonStyle(IconButtonStyle()).help("กลับไปภาพรวม").accessibilityLabel("กลับไปภาพรวม")
                Menu {
                    ForEach(PanelTab.work) { item($0) }
                    Divider()
                    ForEach(PanelTab.session) { item($0) }
                } label: {
                    HStack(spacing: 5) {
                        Text(t.title).font(.system(size: 13.5, weight: .semibold)).foregroundStyle(Palette.text)
                        Image(systemName: "chevron.up.chevron.down").font(.system(size: 8.5, weight: .semibold)).foregroundStyle(Palette.text3)
                    }
                    .padding(.horizontal, 6).frame(height: 28).contentShape(Rectangle())
                }
                .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
                .help("ไปหน้าอื่น").accessibilityLabel("\(t.title) กดเพื่อไปหน้าอื่น")
            } else {
                Text("ภาพรวม").font(.system(size: 13.5, weight: .semibold)).foregroundStyle(Palette.text)
            }
            Spacer(minLength: 0)
            Button { shell.showPanel = false } label: { Image(systemName: "xmark").font(.system(size: 11, weight: .semibold)) }
                .buttonStyle(IconButtonStyle()).help("ปิดแผง (⌥⌘I)").accessibilityLabel("ปิดแผงขวา")
        }
    }

    private func item(_ t: PanelTab) -> some View {
        Button { shell.panelTab = t } label: { Label(t.title, systemImage: t.symbol) }
    }

    @ViewBuilder
    private func page(_ t: PanelTab) -> some View {
        switch t {
        case .changes: DiffReview()
        case .files: FileBrowser(workspace: engine.current.workdir)
        case .preview: PreviewPane(model: engine.current.browser, workspace: engine.current.workdir).id(ObjectIdentifier(engine.current))
        case .subagents: SubagentsPanel()
        case .task: TaskTab()
        case .memory: MemoryTab()
        case .context: ContextTab()
        case .rewind: RewindTab()
        }
    }
}

/// Where the work stands, one card per page. What has something to say comes
/// first and says it; the rest are small.
private struct PanelOverview: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel

    var body: some View {
        let changed = engine.diffFiles
        let subs = engine.current.subagents
        let list = engine.checklist
        let goal = TaskSection.parse(engine.taskState).first { $0.kind == .goal }?.items.first
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                if goal != nil || !list.isEmpty {
                    OverviewCard(tab: .task, note: list.isEmpty ? nil : "\(list.filter(\.done).count) / \(list.count)") {
                        if let goal {
                            Text(TaskSection.plain(goal)).font(Typo.ui).foregroundStyle(Palette.text).lineLimit(3)
                        }
                        if !list.isEmpty {
                            ProgressBar(value: Double(list.filter(\.done).count) / Double(list.count))
                            if let now = list.first(where: \.in_progress) {
                                HStack(spacing: 7) { Spinner(size: 11); Text(now.text).font(Typo.small).foregroundStyle(Palette.text2).lineLimit(1) }
                            }
                        }
                    }
                }
                if !subs.isEmpty {
                    let running = subs.filter { $0.status == "running" }.count, waiting = subs.filter { $0.status == "waiting" }.count
                    OverviewCard(tab: .subagents, note: running > 0 ? "กำลังทำ \(running)" : waiting > 0 ? "รอ \(waiting)" : "เสร็จแล้ว") {
                        ForEach(subs.sorted { rank($0) < rank($1) }.prefix(4)) { s in
                            HStack(spacing: 8) {
                                ProviderAvatar(provider: s.model ?? s.role, size: 20)
                                Text(s.task.isEmpty ? s.role : s.task).font(Typo.small).foregroundStyle(Palette.text).lineLimit(1)
                                Spacer(minLength: 6)
                                Tag(text: SubStatus.label(s.status), tone: SubStatus.tone(s.status))
                            }
                        }
                        if subs.count > 4 { Text("อีก \(subs.count - 4)").font(Typo.caption).foregroundStyle(Palette.text3) }
                    }
                }
                if !changed.isEmpty {
                    OverviewCard(tab: .changes, note: "\(changed.count) ไฟล์") {
                        ForEach(changed.prefix(4), id: \.self) { f in
                            HStack(spacing: 6) {
                                Text((f as NSString).lastPathComponent).font(Typo.monoSmall).foregroundStyle(Palette.text).lineLimit(1)
                                Text((f as NSString).deletingLastPathComponent).font(Typo.caption).foregroundStyle(Palette.text3)
                                    .lineLimit(1).truncationMode(.head)
                            }
                        }
                        if changed.count > 4 { Text("อีก \(changed.count - 4) ไฟล์").font(Typo.caption).foregroundStyle(Palette.text3) }
                    }
                }
                if !engine.pending.isEmpty {
                    OverviewCard(tab: .memory, note: "รอคุณดู \(engine.pending.count)", urgent: true) {
                        Text("agent เสนอให้จำ และรอคุณตอบว่ารับหรือไม่").font(Typo.small).foregroundStyle(Palette.text2)
                    }
                }
                let rest = PanelTab.allCases.filter { t in
                    switch t {
                    case .changes: changed.isEmpty
                    case .subagents: subs.isEmpty
                    case .task: goal == nil && list.isEmpty
                    case .memory: engine.pending.isEmpty
                    default: true
                    }
                }
                VStack(spacing: 0) {
                    ForEach(Array(rest.enumerated()), id: \.element) { i, t in
                        if i > 0 { Hairline().padding(.leading, 44) }
                        OverviewRow(tab: t, note: note(t))
                    }
                }
                .background(Palette.surface, in: RoundedRectangle(cornerRadius: 11, style: .continuous))
                .clipShape(RoundedRectangle(cornerRadius: 11, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 11, style: .continuous).strokeBorder(Palette.line))
            }
            .padding(14)
        }
    }

    private func rank(_ s: Engine.SubagentInfo) -> Int { ["waiting": 0, "running": 1, "failed": 2][s.status] ?? 3 }

    private func note(_ t: PanelTab) -> String {
        switch t {
        case .changes: "ยังไม่มีไฟล์ที่แก้"
        case .files: "ดูและแนบไฟล์ในโปรเจกต์"
        case .preview:
            switch shell.previewTarget {
            case .artifact(let a)?: a.title
            case .address(let a)?: a
            case nil: engine.current.browser.current?.label ?? "เว็บที่รันในเครื่อง และงานที่ agent ทำให้ดู"
            }
        case .subagents: "ยังไม่มี agent ย่อย"
        case .task: "ขึ้นหลังข้อความแรก"
        case .memory: "สิ่งที่ agent ทุกตัวรู้เหมือนกัน"
        case .context: "สิ่งที่ส่งให้ agent และขนาด"
        case .rewind: "กลับไปก่อนข้อความใดก็ได้"
        }
    }
}

private struct ProgressBar: View {
    let value: Double
    var body: some View {
        GeometryReader { g in
            ZStack(alignment: .leading) {
                Capsule().fill(Palette.line2)
                Capsule().fill(Palette.accent).frame(width: g.size.width * value)
            }
        }
        .frame(height: 4).accessibilityHidden(true)
    }
}

private struct OverviewCard<Content: View>: View {
    let tab: PanelTab
    let note: String?
    var urgent = false
    @ViewBuilder let content: Content
    @EnvironmentObject private var shell: ShellModel
    @State private var hover = false

    var body: some View {
        Button { shell.panelTab = tab } label: {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    Image(systemName: tab.symbol).font(.system(size: 12, weight: .medium)).foregroundStyle(urgent ? Palette.warn : Palette.accent)
                        .frame(width: 18)
                    Text(tab.title).font(.system(size: 13, weight: .semibold)).foregroundStyle(Palette.text)
                    Spacer(minLength: 6)
                    if let note { Text(note).font(Typo.caption.monospacedDigit()).foregroundStyle(urgent ? Palette.warn : Palette.text3) }
                    Image(systemName: "chevron.right").font(.system(size: 9.5, weight: .semibold)).foregroundStyle(Palette.text3)
                }
                VStack(alignment: .leading, spacing: 7) { content }.frame(maxWidth: .infinity, alignment: .leading)
            }
            .multilineTextAlignment(.leading)
            .padding(13)
            .background(hover ? Palette.hover : .clear)
            .background(Palette.surface)
            .clipShape(RoundedRectangle(cornerRadius: 11, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 11, style: .continuous).strokeBorder(hover ? Palette.line2 : Palette.line))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .accessibilityElement(children: .combine)
    }
}

private struct OverviewRow: View {
    let tab: PanelTab
    let note: String
    @EnvironmentObject private var shell: ShellModel
    @State private var hover = false

    var body: some View {
        Button { shell.panelTab = tab } label: {
            HStack(spacing: 10) {
                Image(systemName: tab.symbol).font(.system(size: 13)).foregroundStyle(Palette.text2).frame(width: 22)
                VStack(alignment: .leading, spacing: 1) {
                    Text(tab.title).font(.system(size: 13, weight: .medium)).foregroundStyle(Palette.text)
                    Text(note).font(Typo.caption).foregroundStyle(Palette.text3).lineLimit(1)
                }
                Spacer(minLength: 4)
                Image(systemName: "chevron.right").font(.system(size: 9.5, weight: .semibold)).foregroundStyle(Palette.text3)
            }
            .padding(.horizontal, 12).frame(height: 50)
            .background(hover ? Palette.hover : .clear).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .accessibilityElement(children: .combine)
    }
}

/// "เป้าหมาย", "ความคืบหน้า · 3 / 5" — the section label of the inspector.
private struct SectionTitle: View {
    let text: String
    init(_ text: String) { self.text = text }
    var body: some View { GroupHeader(text) }
}

// MARK: งาน

private struct TaskTab: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 22) {
                let sections = TaskSection.parse(engine.taskState)
                if sections.isEmpty && engine.checklist.isEmpty {
                    VStack(spacing: 8) {
                        Image(systemName: "checklist").font(.system(size: 22)).foregroundStyle(Palette.text3)
                        Text("ยังไม่มีงาน").font(Typo.headline)
                        Text("เป้าหมายและสิ่งที่ค้างจะขึ้นหลังข้อความแรก").font(Typo.caption).foregroundStyle(Palette.text3)
                    }
                    .frame(maxWidth: .infinity).padding(.top, 40)
                }
                ForEach(Array(sections.enumerated()), id: \.offset) { _, s in
                    VStack(alignment: .leading, spacing: 8) {
                        SectionTitle(s.title)
                        ForEach(Array(s.items.enumerated()), id: \.offset) { _, item in
                            HStack(alignment: .firstTextBaseline, spacing: 8) {
                                if s.kind != .plain {
                                    Image(systemName: s.symbol).font(.system(size: 11, weight: .semibold)).foregroundStyle(s.tint)
                                }
                                Text(TaskSection.plain(item)).font(Typo.ui).foregroundStyle(s.kind == .done ? Palette.text2 : Palette.text)
                                    .lineSpacing(2).textSelection(.enabled)
                            }
                        }
                    }
                }
                if !engine.checklist.isEmpty {
                    let done = engine.checklist.filter(\.done).count
                    VStack(alignment: .leading, spacing: 8) {
                        SectionTitle("ความคืบหน้า · \(done) / \(engine.checklist.count)")
                        ChecklistRows(items: engine.checklist)
                    }
                }
                participants
            }
            .padding(16)
        }
    }

    @ViewBuilder
    private var participants: some View {
        let msgs = engine.events.filter(\.isReply)
        let agents = ProviderStack.unique(msgs.map(\.actor))
        if !agents.isEmpty {
            let max = agents.map { a in msgs.filter { ProviderTint.provider(of: $0.actor) == a }.count }.max() ?? 1
            VStack(alignment: .leading, spacing: 10) {
                SectionTitle("ใครทำอะไร")
                ForEach(agents, id: \.self) { a in
                    let n = msgs.filter { ProviderTint.provider(of: $0.actor) == a }.count
                    HStack(spacing: 10) {
                        ProviderAvatar(provider: a, size: 20)
                        Text(shell.agentLabel(a)).font(Typo.ui).frame(width: 70, alignment: .leading)
                        Meter(value: Double(n) / Double(Swift.max(max, 1)), tint: Palette.accent)
                        Text("\(n) ข้อความ").font(Typo.tiny.monospacedDigit()).foregroundStyle(Palette.text3)
                            .frame(width: 64, alignment: .trailing)
                    }
                }
            }
        }
    }

}

enum SubStatus {
    static func label(_ s: String) -> String {
        switch s {
        case "running": "กำลังทำ"
        case "waiting": "รอ"
        case "failed": "ล้มเหลว"
        case "cancelled": "ยกเลิก"
        default: "เสร็จ"
        }
    }
    static func tone(_ s: String) -> Tag.Tone {
        switch s {
        case "running": .accent
        case "waiting": .warn
        case "failed": .bad
        case "cancelled": .neutral
        default: .ok
        }
    }
}

/// Splits the task-state text Rust renders into labelled lists.
/// Handles `done: a | b` and a `done:` header followed by `- item` lines.
struct TaskSection {
    enum Kind { case goal, done, pending, constraints, plain }
    let title: String
    let kind: Kind
    var items: [String]

    var symbol: String {
        switch kind {
        case .goal: "target"
        case .done: "checkmark"
        case .pending: "circle"
        case .constraints: "exclamationmark.shield"
        case .plain: "circle"
        }
    }
    var tint: Color {
        switch kind {
        case .goal: Palette.accent
        case .done: Palette.ok
        case .pending: Palette.text3
        case .constraints: Palette.warn
        case .plain: Palette.text3
        }
    }

    /// "edited 2: a, b" is written for the agents that read it.
    static func plain(_ item: String) -> String {
        if let m = item.wholeMatch(of: #/check the tests edited alongside code last turn \((.+)\): .+/#) {
            return "ตรวจเทสต์ที่ถูกแก้พร้อมโค้ด (\(m.1)) ว่าไม่ได้แก้เพื่อให้ผ่านเฉย ๆ"
        }
        guard let m = item.wholeMatch(of: #/edited (\d+): (.+)/#) else { return item }
        return "แก้ \(m.1) ไฟล์: \(m.2)"
    }

    static func parse(_ text: String) -> [TaskSection] {
        var out: [TaskSection] = []
        func items(_ s: Substring) -> [String] {
            s.split(separator: "|").map { $0.trimmingCharacters(in: .whitespaces) }
                .map { $0.hasPrefix("- ") ? String($0.dropFirst(2)) : $0 }.filter { !$0.isEmpty }
        }
        for raw in text.split(whereSeparator: \.isNewline) {
            let line = raw.trimmingCharacters(in: .whitespaces)
            if line.isEmpty { continue }
            if line.hasPrefix("- ") || line.hasPrefix("• ") {
                if out.isEmpty { out.append(section("")) }
                out[out.count - 1].items.append(String(line.dropFirst(2)).trimmingCharacters(in: .whitespaces))
                continue
            }
            let known = ["goal", "done", "pending", "constraints"]
            if let colon = line.firstIndex(of: ":"),
               !line[..<colon].contains(" ") || known.contains(line[..<colon].lowercased()) {
                var s = section(line[..<colon].lowercased())
                s.items = items(line[line.index(after: colon)...])
                out.append(s)
            } else {
                if out.isEmpty { out.append(section("")) }
                out[out.count - 1].items.append(line)
            }
        }
        return out.filter { !$0.items.isEmpty }
    }

    private static func section(_ key: String) -> TaskSection {
        switch key {
        case "goal": TaskSection(title: "เป้าหมาย", kind: .goal, items: [])
        case "done": TaskSection(title: "เสร็จแล้ว", kind: .done, items: [])
        case "pending": TaskSection(title: "ค้างอยู่", kind: .pending, items: [])
        case "constraints": TaskSection(title: "ข้อจำกัด", kind: .constraints, items: [])
        default: TaskSection(title: key, kind: .plain, items: [])
        }
    }
}

// MARK: ความจำ

private struct MemoryTab: View {
    @EnvironmentObject private var engine: Engine

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                Button { engine.showMemoryCenter = true } label: {
                    Label("จัดการและนำเข้าความจำ…", systemImage: "brain").frame(maxWidth: .infinity)
                }
                .buttonStyle(SecondaryButtonStyle())
                .disabled(engine.switching)
                if !engine.pending.isEmpty {
                    SectionTitle("agent เสนอให้จำ · \(engine.pending.count)")
                    ForEach(engine.pending) { p in
                        VStack(alignment: .leading, spacing: 8) {
                            Text(p.text).font(Typo.ui).textSelection(.enabled)
                            if p.replaces != nil { Tag(text: "แทนข้อเดิม", tone: .warn) }
                            if p.suspicious == true {
                                Label("มาจากของภายนอก ตรวจก่อนรับ", systemImage: "exclamationmark.shield")
                                    .font(Typo.caption).foregroundStyle(Palette.warn)
                            }
                            if let e = p.evidence, !e.isEmpty {
                                Text(e).font(Typo.caption).foregroundStyle(Palette.text3).lineLimit(3)
                            }
                            HStack {
                                Spacer()
                                Button("ทิ้ง") { engine.current.review(p.id, approve: false) }.buttonStyle(QuietButtonStyle(small: true))
                                Button(p.kind == "retire" ? "เลิกจำ" : "จำ") { engine.current.review(p.id, approve: true) }
                                    .buttonStyle(PrimaryButtonStyle(small: true))
                            }
                        }
                        .padding(12)
                        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Palette.line2))
                    }
                }
                SectionTitle("จำไว้แล้ว · \(engine.facts.count)")
                if engine.facts.isEmpty {
                    Text("ยังไม่มี agent จะเสนอสิ่งที่ควรจำเมื่อเจอ").font(Typo.caption).foregroundStyle(Palette.text3)
                }
                ForEach(Array(engine.facts.enumerated()), id: \.offset) { _, f in
                    Text(f).font(Typo.ui).foregroundStyle(Palette.text2).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                Text("agent ทุกตัวในโปรเจกต์นี้รู้เรื่องเหล่านี้")
                    .font(Typo.tiny).foregroundStyle(Palette.text3)
            }
            .padding(16)
        }
        .onAppear { engine.current.refreshMemory() }
    }
}

// MARK: คอนเท็กซ์

private struct ContextTab: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel
    @State private var inspection: ContextInspection?
    @State private var showRaw = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                if let live = inspection?.live {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("\(shell.agentLabel(live.agent)) ยังเปิดอยู่และจำบทสนทนาได้")
                            .font(Typo.ui).foregroundStyle(Palette.text)
                        Text(live.tokens > 0
                             ? "ข้อความถัดไปส่งเฉพาะของใหม่ \(live.tokens.formatted()) token รวมกับที่พิมพ์"
                             : "ข้อความถัดไปส่งแค่สิ่งที่พิมพ์")
                            .font(Typo.caption).foregroundStyle(Palette.text2)
                        Text("ตัวเลขด้านล่างคือทั้งหมดที่ส่งเมื่อเปลี่ยน agent")
                            .font(Typo.caption).foregroundStyle(Palette.text3)
                    }
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Palette.hover, in: RoundedRectangle(cornerRadius: 8))
                }
                if let r = inspection?.report {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(r.total_tokens.formatted()).font(.system(size: 22, weight: .medium, design: .monospaced))
                        Text("/ \(compact(r.budget)) token ที่ agent จะเห็น").font(Typo.caption).foregroundStyle(Palette.text3)
                    }
                    let slices = Self.slices(r)
                    GeometryReader { g in
                        HStack(spacing: 2) {
                            ForEach(slices.filter { $0.tokens > 0 }, id: \.title) { s in
                                s.color.frame(width: max(2, g.size.width * CGFloat(s.tokens) / CGFloat(max(r.budget, 1))))
                            }
                            Spacer(minLength: 0)
                        }
                        .background(Palette.line2)
                        .clipShape(RoundedRectangle(cornerRadius: 5))
                    }
                    .frame(height: 10)
                    VStack(spacing: 8) {
                        ForEach(slices, id: \.title) { s in
                            HStack(spacing: 8) {
                                RoundedRectangle(cornerRadius: 2).fill(s.color).frame(width: 9, height: 9)
                                Text(s.title).font(Typo.small).foregroundStyle(Palette.text2)
                                Spacer()
                                Text(s.tokens.formatted()).font(Typo.monoSmall).foregroundStyle(Palette.text2)
                            }
                        }
                    }
                    let c = r.conversation
                    Text("บทสนทนา \(c.turns_total) ส่วน · ส่งเต็ม \(c.at_l0) · ย่อ \(c.at_l1) · ย่อเหลือบรรทัดเดียว \(c.at_l2)")
                        .font(Typo.caption).foregroundStyle(Palette.text2)
                        .padding(.horizontal, 12).padding(.vertical, 10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Palette.hover, in: RoundedRectangle(cornerRadius: 8))
                    Button("ดูสิ่งที่ agent เห็นจริง ๆ") { showRaw = true }
                        .buttonStyle(SecondaryButtonStyle()).frame(maxWidth: .infinity)
                } else {
                    Text(engine.sessionID < 0 ? "ส่งข้อความแรกแล้วจะเห็นตรงนี้" : "กำลังคำนวณ…")
                        .font(Typo.caption).foregroundStyle(Palette.text3)
                }
                TurnFacts()
            }
            .padding(16)
        }
        .onAppear(perform: reload)
        .onChange(of: engine.sessionID) { _, _ in inspection = nil; reload() }
        .onChange(of: engine.busy) { _, busy in if !busy { reload() } }
        .sheet(isPresented: $showRaw) { ContextRawSheet(inspection: inspection) }
    }

    struct Slice { let title: String; let tokens: Int64; let color: Color }

    static func slices(_ r: ContextReportData) -> [Slice] {
        func sum(_ n: [String]) -> Int64 { r.tiers.filter { n.contains($0.tier) }.reduce(0) { $0 + $1.tokens } }
        return [
            Slice(title: "เป้าหมายและสิ่งที่ค้าง", tokens: sum(["System", "TaskState"]), color: Palette.text),
            Slice(title: "ความจำ", tokens: sum(["Memory"]), color: Palette.text2),
            Slice(title: "บทสนทนา", tokens: sum(["Conversation"]), color: Palette.accent),
            Slice(title: "โค้ดในโปรเจกต์", tokens: sum(["Code"]), color: Palette.text3),
        ]
    }

    private func compact(_ n: Int64) -> String { n >= 1000 ? "\(n / 1000)k" : "\(n)" }

    private func reload() {
        guard engine.sessionID >= 0 else { inspection = nil; return }
        engine.current.contextInspection { result in inspection = result ?? inspection }
    }
}

/// Speed, tokens, cache and cost of the last turn.
private struct TurnFacts: View {
    @EnvironmentObject private var engine: Engine
    @AppStorage(DisplayKey.currency) private var currency = "auto"
    @AppStorage(SettingsKey.thbRate) private var thbRate = ""

    var body: some View {
        let m = engine.metrics
        VStack(alignment: .leading, spacing: 6) {
            GroupHeader("คำตอบล่าสุด")
            if let v = m?.ttft_ms { row("รอคำแรก", String(format: "%.1f วิ", Double(v) / 1000)) }
            if let v = m?.tok_per_s { row("ความเร็ว", "\(m?.tok_per_s_estimated == true ? "≈" : "")\(Int(v.rounded())) tok/s") }
            row("token ทั้ง session", "\(engine.sessionTokensIn.formatted()) เข้า · \(engine.sessionTokensOut.formatted()) ออก")
            if let v = m?.cache_hit_pct { row("ใช้ของเดิมซ้ำ (cache)", "\(Int(v.rounded()))%") }
            if let v = m?.cost_usd {
                row("ค่าใช้จ่าย", Money.format(usd: v, currency: currency, thbRate: Money.rate(thbRate),
                                               usdDecimals: v < 0.01 ? 4 : 2, thbDecimals: 2))
            }
        }
    }

    private func row(_ k: String, _ v: String) -> some View {
        HStack {
            Text(k).font(Typo.caption).foregroundStyle(Palette.text3)
            Spacer()
            Text(v).font(Typo.monoSmall).foregroundStyle(Palette.text2)
        }
    }
}

/// Design board "สิ่งที่ agent เห็นจริง": tiers on the left, the raw text on the right.
struct ContextRawSheet: View {
    let inspection: ContextInspection?

    private static func tierName(_ t: String) -> String {
        switch t {
        case "System": "คำแนะนำของ Chorus"
        case "TaskState": "เป้าหมายและสิ่งที่ค้าง"
        case "Memory": "ความจำ"
        case "Conversation": "บทสนทนา"
        case "Code": "โค้ดในโปรเจกต์"
        case "Reserve": "เผื่อไว้ให้คำตอบ"
        default: t
        }
    }

    @Environment(\.dismiss) private var dismiss

    private var shown: String {
        let full = inspection?.text ?? ""
        guard let live = inspection?.live else { return full }
        let new = live.text.isEmpty ? "(ไม่มีอะไรใหม่ ส่งแค่สิ่งที่พิมพ์)" : live.text
        return "── ส่งในข้อความถัดไป ──\n\(new)\n\n── ทั้งหมด ส่งเมื่อเปลี่ยน agent ──\n\(full)"
    }

    var body: some View {
        VStack(spacing: 0) {
            SheetHeader(title: "สิ่งที่ agent จะเห็นในข้อความถัดไป",
                        subtitle: inspection?.live == nil
                            ? "ประกอบใหม่ทุกครั้งจากประวัติของ session"
                            : "agent ตัวเดิมยังเปิดอยู่ จึงส่งเฉพาะของใหม่ · ทั้งหมดอยู่ด้านล่าง") { dismiss() }
            Hairline()
            HStack(spacing: 0) {
                VStack(alignment: .leading, spacing: 10) {
                    if let r = inspection?.report {
                        Text(r.total_tokens.formatted()).font(.system(size: 28, weight: .medium, design: .monospaced))
                        Text("/ \(r.budget.formatted())").font(Typo.caption).foregroundStyle(Palette.text3)
                        ForEach(r.tiers) { t in
                            VStack(alignment: .leading, spacing: 2) {
                                HStack { Text(Self.tierName(t.tier)).font(Typo.ui); Spacer(); Text(t.tokens.formatted()).font(Typo.monoSmall) }
                                if !t.note.isEmpty { Text(t.note).font(Typo.caption).foregroundStyle(Palette.text3) }
                            }
                            .padding(10)
                            .background(Palette.hover, in: RoundedRectangle(cornerRadius: 8))
                        }
                    }
                    Spacer()
                    Button("คัดลอกทั้งหมด") {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(shown, forType: .string)
                    }
                    .buttonStyle(SecondaryButtonStyle())
                }
                .padding(18)
                .frame(width: 300)
                .background(Palette.sidebar)
                Hairline(vertical: true)
                ScrollView {
                    Text(shown).font(Typo.mono).foregroundStyle(Palette.text).lineSpacing(3)
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding(20)
                }
            }
        }
        // A sheet takes its content's ideal size; long unbroken lines (paths)
        // would make it wider than the window without an upper bound.
        .frame(minWidth: 900, idealWidth: 960, maxWidth: 1100, minHeight: 600, idealHeight: 680)
        .background(Palette.window)
    }
}

// MARK: ย้อน

/// Design board "ย้อนเวลา", compact: one row per checkpoint, the point picked
/// opens what will be undone and what to undo (chat, files, both).
private struct RewindTab: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel
    @State private var items: [Engine.CheckpointRecord] = []
    @State private var picked: Engine.CheckpointRecord?
    @State private var status: String?
    @State private var chat = true
    @State private var files = true

    var body: some View {
        VStack(spacing: 0) {
            if engine.sessionID < 0 || items.isEmpty {
                VStack(spacing: 8) {
                    Image(systemName: "clock.arrow.circlepath").font(.system(size: 22)).foregroundStyle(Palette.text3)
                    Text(engine.sessionID < 0 ? "เปิด session ก่อน" : "ยังไม่มีจุดบันทึก").font(Typo.headline)
                    Text("ทุกครั้งที่ agent แก้ไฟล์ จะมีจุดให้ย้อนกลับ").font(Typo.caption).foregroundStyle(Palette.text3)
                }
                .frame(maxWidth: .infinity).padding(.top, 40)
                Spacer()
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(items.reversed()) { c in
                            Button { picked = c; status = nil } label: {
                                HStack(alignment: .top, spacing: 12) {
                                    VStack(spacing: 4) {
                                        Image(systemName: "circle.fill").font(.system(size: 7))
                                            .foregroundStyle(picked?.id == c.id ? Palette.accent : Palette.text3)
                                            .padding(.top, 5)
                                        Rectangle().fill(Palette.line2).frame(width: 1)
                                    }
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(c.message.isEmpty ? "จุดที่ \(c.seq)" : c.message).lineLimit(2)
                                            .foregroundStyle(Palette.text)
                                        Text(c.formattedDate).font(Typo.caption).foregroundStyle(Palette.text3)
                                    }
                                    .padding(.bottom, 10)
                                    Spacer(minLength: 0)
                                }
                            }
                            .buttonStyle(RowStyle(selected: picked?.id == c.id, height: nil))
                        }
                    }
                    .padding(10)
                }
                if picked == nil {
                    Text(status ?? "เลือกข้อความที่อยากย้อนไปก่อนหน้า")
                        .font(Typo.caption).foregroundStyle(Palette.text3)
                        .frame(maxWidth: .infinity, alignment: .leading).padding(16)
                }
                if let p = picked {
                    Hairline()
                    VStack(alignment: .leading, spacing: 10) {
                        GroupHeader("ย้อนไปก่อนข้อความนี้")
                        Toggle("แชต: เปิดเป็น session ใหม่ ของเดิมยังอยู่", isOn: $chat)
                        Toggle("ไฟล์: สถานะตอนนี้ถูกเก็บไว้ก่อน", isOn: $files)
                        if let status { Text(status).font(Typo.caption).foregroundStyle(Palette.text3) }
                        HStack {
                            Button("ยกเลิก") { picked = nil }.buttonStyle(SecondaryButtonStyle())
                            Spacer()
                            Button("ย้อนไปจุดนี้") { rewind(p) }
                                .buttonStyle(PrimaryButtonStyle())
                                .disabled(engine.busy || (!chat && !files))
                        }
                    }
                    .toggleStyle(.checkbox)
                    .font(Typo.small)
                    .padding(16)
                }
            }
        }
        .onAppear(perform: load)
        .onChange(of: engine.sessionID) { _, _ in picked = nil; load() }
        // A turn that ends while this is open adds a point.
        .onChange(of: engine.busy) { _, busy in if !busy { load() } }
    }

    private func load() {
        guard engine.sessionID >= 0 else { items = []; return }
        engine.listCheckpoints(db: shell.currentDB, sessionID: engine.sessionID) { items = $0 }
    }

    private func rewind(_ c: Engine.CheckpointRecord) {
        let mode = chat && files ? "code_and_ledger" : (files ? "code_only" : "ledger_only")
        status = "กำลังย้อน…"
        engine.current.rewindCheckpoint(db: shell.currentDB, ws: engine.current.workdir, sessionID: engine.sessionID,
                                targetSeq: c.seq, mode: mode) { ok, err in
            status = ok ? "ย้อนแล้ว" : "ย้อนไม่สำเร็จ: \(err ?? "เกิดข้อผิดพลาด")"
            if ok { picked = nil }
            load()
        }
    }
}
