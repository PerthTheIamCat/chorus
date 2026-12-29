import SwiftUI

// The side panel: what the work produced, as tabs (ที่แก้ไข · ไฟล์ · พรีวิว ·
// งานย่อย), and the session's own pages (goal, memory, context, rewind) behind
// "…". ⌥⌘1–8 open them. Everything shown is already computed by Rust.

struct SidePanel: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 2) {
                ForEach(PanelTab.work) { tab($0) }
                // Whichever page behind "…" is open shows where it is.
                if PanelTab.session.contains(shell.panelTab) { tab(shell.panelTab) }
                Spacer(minLength: 0)
                Menu {
                    ForEach(PanelTab.session) { t in
                        Button { shell.panelTab = t } label: { Label(t.title + (badge(t).map { " · \($0)" } ?? ""), systemImage: t.symbol) }
                    }
                } label: {
                    Image(systemName: "ellipsis").font(.system(size: 13)).foregroundStyle(Palette.text2)
                        .frame(width: 28, height: 28).contentShape(Rectangle())
                        .overlay(alignment: .topTrailing) {
                            if !engine.pending.isEmpty { Circle().fill(Palette.warn).frame(width: 6, height: 6).offset(x: -3, y: 4) }
                        }
                }
                .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
                .help("เป้าหมาย · ความจำ · คอนเท็กซ์ · ย้อนเวลา")
                .accessibilityLabel("หน้าอื่นของ session")
            }
            .padding(.horizontal, 8).frame(height: 44)
            Hairline()
            Group {
                if shell.workspace.isEmpty {
                    ContentUnavailableView("ยังไม่ได้เลือกโปรเจกต์", systemImage: "folder.badge.questionmark")
                } else {
                    switch shell.panelTab {
                    case .changes: DiffReview()
                    case .files: FileBrowser(workspace: engine.current.workdir)
                    case .preview: PreviewPane()
                    case .subagents: SubagentsPanel()
                    case .task: TaskTab()
                    case .memory: MemoryTab()
                    case .context: ContextTab()
                    case .rewind: RewindTab()
                    }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        }
        .background(Palette.window)
    }

    private func tab(_ t: PanelTab) -> some View {
        let on = shell.panelTab == t
        return Button { shell.panelTab = t } label: {
            HStack(spacing: 5) {
                Text(t.title).lineLimit(1)
                if let n = badge(t) { Text("\(n)").font(Typo.tiny.monospacedDigit()).foregroundStyle(Palette.text3) }
            }
            .font(.system(size: 12.5, weight: on ? .medium : .regular))
            .foregroundStyle(on ? Palette.text : Palette.text2)
            .padding(.horizontal, 9).frame(height: 28)
            .background(on ? Palette.selected : .clear, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .fixedSize()
        .accessibilityAddTraits(on ? .isSelected : [])
    }

    private func badge(_ t: PanelTab) -> Int? {
        let n = switch t {
        case .changes: engine.diffFiles.count
        case .memory: engine.pending.count
        case .subagents: engine.current.subagents.count
        default: 0
        }
        return n > 0 ? n : nil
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
                                Text(item).font(Typo.ui).foregroundStyle(s.kind == .done ? Palette.text2 : Palette.text)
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
        let msgs = engine.events.filter { $0.kind == "msg" && $0.actor != "user" }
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
                        Text("\(n) เทิร์น").font(Typo.tiny.monospacedDigit()).foregroundStyle(Palette.text3)
                            .frame(width: 54, alignment: .trailing)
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
                    Label("จัดการและนำเข้าความจำ", systemImage: "brain")
                }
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
                Text("ส่งให้ agent ทุกตัวในข้อความอัตโนมัติ\(engine.memoryScope.map { " · โปรเจกต์ \($0)" } ?? "")")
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
                        Text("ตัวเลขด้านล่างคือ context เต็ม ใช้เมื่อเปิด agent ใหม่หรือเปลี่ยนตัว")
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
                    Text("บทสนทนา \(c.turns_total) เทิร์น · เต็ม \(c.at_l0) · ย่อ \(c.at_l1) · บรรทัดเดียว \(c.at_l2)")
                        .font(Typo.caption).foregroundStyle(Palette.text2)
                        .padding(.horizontal, 12).padding(.vertical, 10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Palette.hover, in: RoundedRectangle(cornerRadius: 8))
                    Button("ดูสิ่งที่ agent เห็นจริง ๆ") { showRaw = true }
                        .buttonStyle(SecondaryButtonStyle()).frame(maxWidth: .infinity)
                } else {
                    Text(engine.sessionID < 0 ? "เปิดงานแล้วจะเห็นตรงนี้" : "กำลังคำนวณ…")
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
            Slice(title: "สถานะงาน · ไม่มีวันตัด", tokens: sum(["System", "TaskState"]), color: Palette.text),
            Slice(title: "ความจำ", tokens: sum(["Memory"]), color: Palette.text2),
            Slice(title: "บทสนทนา", tokens: sum(["Conversation"]), color: Palette.accent),
            Slice(title: "โค้ด · repo map + diff", tokens: sum(["Code"]), color: Palette.text3),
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
            GroupHeader("เทิร์นล่าสุด")
            if let v = m?.ttft_ms { row("รอคำแรก", String(format: "%.1f วิ", Double(v) / 1000)) }
            if let v = m?.tok_per_s { row("ความเร็ว", "\(m?.tok_per_s_estimated == true ? "≈" : "")\(Int(v.rounded())) tok/s") }
            row("token", "\(engine.sessionTokensIn.formatted()) เข้า · \(engine.sessionTokensOut.formatted()) ออก")
            if let v = m?.cache_hit_pct { row("cache", "\(Int(v.rounded()))%") }
            if let v = m?.cost_usd {
                row("ค่าใช้จ่าย", Money.format(usd: v, currency: currency, thbRate: Money.rate(thbRate),
                                               usdDecimals: v < 1 ? 4 : 2, thbDecimals: 2))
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
    @Environment(\.dismiss) private var dismiss

    private var shown: String {
        let full = inspection?.text ?? ""
        guard let live = inspection?.live else { return full }
        let new = live.text.isEmpty ? "(ไม่มีอะไรใหม่ ส่งแค่สิ่งที่พิมพ์)" : live.text
        return "── ส่งในข้อความถัดไป ──\n\(new)\n\n── context เต็ม ใช้เมื่อเปิด agent ใหม่ ──\n\(full)"
    }

    var body: some View {
        VStack(spacing: 0) {
            SheetHeader(title: "สิ่งที่ agent จะเห็นในเทิร์นถัดไป",
                        subtitle: inspection?.live == nil
                            ? "ประกอบใหม่จาก ledger · ไม่เขียนกลับลงดิสก์"
                            : "agent ตัวเดิมยังเปิดอยู่ จึงส่งเฉพาะของใหม่ · context เต็มอยู่ด้านล่าง") { dismiss() }
            Hairline()
            HStack(spacing: 0) {
                VStack(alignment: .leading, spacing: 10) {
                    if let r = inspection?.report {
                        Text(r.total_tokens.formatted()).font(.system(size: 28, weight: .medium, design: .monospaced))
                        Text("/ \(r.budget.formatted())").font(Typo.caption).foregroundStyle(Palette.text3)
                        ForEach(r.tiers) { t in
                            VStack(alignment: .leading, spacing: 2) {
                                HStack { Text(t.tier).font(Typo.ui); Spacer(); Text(t.tokens.formatted()).font(Typo.monoSmall) }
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
                    Text("ทุกเทิร์นที่แก้ไฟล์จะมี snapshot ให้ย้อน").font(Typo.caption).foregroundStyle(Palette.text3)
                }
                .frame(maxWidth: .infinity).padding(.top, 40)
                Spacer()
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(items.reversed()) { c in
                            Button { picked = c } label: {
                                HStack(alignment: .top, spacing: 12) {
                                    VStack(spacing: 4) {
                                        Image(systemName: "circle.fill").font(.system(size: 7))
                                            .foregroundStyle(picked?.id == c.id ? Palette.accent : Palette.text3)
                                            .padding(.top, 5)
                                        Rectangle().fill(Palette.line2).frame(width: 1)
                                    }
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(c.message.isEmpty ? "เทิร์น #\(c.seq)" : c.message).lineLimit(2)
                                            .foregroundStyle(Palette.text)
                                        Text("\(c.shortSha) · \(c.formattedDate)").font(Typo.monoSmall).foregroundStyle(Palette.text3)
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
                if let p = picked {
                    Hairline()
                    VStack(alignment: .leading, spacing: 10) {
                        GroupHeader("ย้อนไปก่อน #\(p.seq)")
                        Toggle("แชท — แยกเป็น session ใหม่ ของเดิมยังอยู่", isOn: $chat)
                        Toggle("ไฟล์ — เก็บ snapshot ปัจจุบันไว้ก่อนเสมอ", isOn: $files)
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
