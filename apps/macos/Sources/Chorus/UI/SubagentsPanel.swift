import SwiftUI

/// The side panel's "ทีม": the stage, the lead's plan, then one card per sub-agent
/// with when it ran on a shared time axis. Times and states come from the
/// ledger via Engine; nothing is computed here beyond placing the bars.
struct SubagentsPanel: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel
    @State private var picked: Int64?
    @State private var messaging: Engine.SubagentInfo?
    @State private var steer = ""
    @State private var big = false

    private func active(_ s: Engine.SubagentInfo) -> Bool { s.status == "running" || s.status == "waiting" }

    var body: some View {
        let subs = engine.current.subagents
        Group {
            if subs.isEmpty {
                ContentUnavailableView {
                    Label("ยังไม่มีทีม", systemImage: "point.3.connected.trianglepath.dotted")
                } description: {
                    Text("เลือก Orchestra ในช่องโมเดล แล้วงานใหญ่จะถูกแบ่งให้ agent หลายตัวช่วยกันทำ")
                }
            } else {
                ScrollViewReader { list in ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        stage(subs, height: 320)
                            .overlay(alignment: .topTrailing) {
                                Button { big = true } label: { Image(systemName: "arrow.up.left.and.arrow.down.right").font(.system(size: 11)) }
                                    .buttonStyle(IconButtonStyle()).padding(6)
                                    .help("ดูเต็มหน้าต่าง").accessibilityLabel("ดูภาพทีมเต็มหน้าต่าง")
                            }
                            .background(Palette.surface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Palette.line))
                        if !engine.checklist.isEmpty {
                            VStack(alignment: .leading, spacing: 8) {
                                GroupHeader("แผน")
                                ChecklistRows(items: engine.checklist)
                            }
                        }
                        VStack(alignment: .leading, spacing: 8) {
                            HStack {
                                GroupHeader("งานย่อย \(subs.count)")
                                Spacer()
                                if subs.contains(where: active) {
                                    Button("หยุดทั้งหมด") {
                                        subs.filter(active).forEach { engine.cancelSubagent(db: shell.currentDB, id: $0.id) }
                                    }
                                    .buttonStyle(QuietButtonStyle(small: true, danger: true))
                                }
                            }
                            ForEach(subs) { card($0, among: subs).id($0.id) }
                        }
                        Text("แต่ละงานแก้ไฟล์ในสำเนาของตัวเอง แล้วรวมเข้าโปรเจกต์หลังคุณตรวจ")
                            .font(Typo.caption).foregroundStyle(Palette.text3)
                    }
                    .padding(16)
                }
                // Picked on the stage: its card opens and comes into view.
                .onChange(of: picked) { _, id in
                    if let id, id > 0, !big { withAnimation(.snappy(duration: 0.25)) { list.scrollTo(id, anchor: .bottom) } }
                } }
            }
        }
        .sheet(isPresented: $big) { fullStage }
        .onAppear { engine.loadSubagents(db: shell.currentDB) }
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

    /// The lead, then everyone it called.
    private func cast(_ subs: [Engine.SubagentInfo]) -> [StageNode] {
        let at = engine.current.busy
        let lead = (at ? engine.current.liveAgent : nil) ?? engine.current.events.last(where: \.isReply)?.actor
        return [StageNode(id: StageNode.lead, name: "หัวหน้าทีม", note: at ? "กำลังคุม" : "พัก",
                          provider: lead ?? "chorus", state: at ? .running : .resting)] + subs.map { s in
                              // Three builders side by side are told apart by their work.
                              StageNode(s, name: subs.filter { $0.role == s.role }.count > 1 ? Self.short(s) : s.role)
                          }
    }

    private static func short(_ s: Engine.SubagentInfo) -> String {
        let t = s.task.split(whereSeparator: \.isNewline).first.map(String.init) ?? s.role
        return t.count > 22 ? t.prefix(21).trimmingCharacters(in: .whitespaces) + "…" : t
    }

    /// Its part, and who does it. Nobody has picked it up in the first moment.
    private static func who(_ s: Engine.SubagentInfo) -> String {
        s.model.map { "\(s.role) · \($0)" } ?? s.role
    }

    private func stage(_ subs: [Engine.SubagentInfo], height: CGFloat?) -> some View {
        OrchestraStage(nodes: cast(subs), picked: $picked) { id in
            guard let c = subs.first(where: { $0.id == id })?.child_sess else { return }
            big = false
            shell.open(SessionKey(folder: shell.workspace, id: c))
        }
        .frame(height: height)
        .help("ลากเพื่อหมุน · หุบนิ้วเพื่อซูม · กดเพื่อเลือก · กดสองครั้งเพื่อเปิดแชท")
    }

    private var fullStage: some View {
        let subs = engine.current.subagents
        return VStack(spacing: 0) {
            SheetHeader(title: "ทีม", subtitle: "ลากเพื่อหมุน · หุบนิ้วเพื่อซูม · กดเพื่อดูงาน · กดสองครั้งเพื่อเปิดแชท") { big = false }
            stage(subs, height: nil)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .overlay(alignment: .bottomLeading) {
                    if let s = subs.first(where: { $0.id == picked }) {
                        card(s, among: subs).frame(width: 380).padding(16)
                            .transition(.opacity.combined(with: .move(edge: .bottom)))
                    }
                }
                .animation(.snappy(duration: 0.22), value: picked)
        }
        .frame(minWidth: 860, idealWidth: 1080, minHeight: 600, idealHeight: 720)
        .background(Palette.window)
    }

    private func card(_ s: Engine.SubagentInfo, among subs: [Engine.SubagentInfo]) -> some View {
        let open = picked == s.id
        return VStack(alignment: .leading, spacing: 10) {
            Button { withAnimation(.snappy(duration: 0.18)) { picked = open ? nil : s.id } } label: {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 10) {
                        ProviderAvatar(provider: s.model ?? s.role, size: 26)
                        VStack(alignment: .leading, spacing: 1) {
                            Text(s.task.isEmpty ? s.role : s.task).font(.system(size: 13, weight: .medium)).foregroundStyle(Palette.text)
                                .lineLimit(open ? nil : 1).multilineTextAlignment(.leading)
                            Text(Self.who(s)).font(Typo.tiny).foregroundStyle(Palette.text3).lineLimit(1)
                        }
                        Spacer(minLength: 4)
                        Tag(text: SubStatus.label(s.status), tone: SubStatus.tone(s.status))
                    }
                    if let said = s.summary, !said.isEmpty {
                        Text(said).font(Typo.small).foregroundStyle(Palette.text2)
                            .lineLimit(open ? nil : 2).multilineTextAlignment(.leading)
                    }
                    timeline(s, among: subs)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            if s.status == "waiting" {
                Button("ทำต่อ") { engine.resumeSubagent(db: shell.currentDB, id: s.id) }
                    .buttonStyle(PrimaryButtonStyle(small: true))
            }
            if open { detail(s) }
        }
        .padding(12)
        .background(Palette.surface, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(open ? Palette.line2 : Palette.line))
    }

    /// When it ran, against every other one.
    private func timeline(_ s: Engine.SubagentInfo, among subs: [Engine.SubagentInfo]) -> some View {
        let start = subs.map(\.created_ms).min() ?? 0
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        let end = max(subs.contains(where: active) ? now : subs.map(\.updated_ms).max() ?? now, start + 1)
        let span = Double(end - start)
        let x0 = Double(s.created_ms - start) / span
        let x1 = Double((active(s) ? now : s.updated_ms) - start) / span
        let tint = switch SubStatus.tone(s.status) {
        case .accent: Palette.accent
        case .warn: Palette.warn
        case .bad: Palette.bad
        default: Palette.text3
        }
        return GeometryReader { g in
            ZStack(alignment: .leading) {
                Capsule().fill(Palette.line)
                Capsule().fill(tint).frame(width: max(6, g.size.width * CGFloat(x1 - x0)))
                    .offset(x: min(g.size.width * CGFloat(x0), g.size.width - 6))
            }
        }
        .frame(height: 4)
        .help("\(Self.clock(s.created_ms)) – \(active(s) ? "ตอนนี้" : Self.clock(s.updated_ms))")
        .accessibilityHidden(true)
    }

    private func detail(_ s: Engine.SubagentInfo) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 4) {
                GroupHeader("ได้รับมอบหมาย")
                Text(s.task).font(Typo.small).foregroundStyle(Palette.text2).textSelection(.enabled)
            }
            Text([s.worktree == nil ? "อ่านอย่างเดียว" : "เขียนใน worktree ของตัวเอง", s.diff_stat]
                .compactMap { $0 }.joined(separator: " · "))
                .font(Typo.caption).foregroundStyle(Palette.text3)
            if !s.files_touched.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    GroupHeader("ไฟล์")
                    ForEach(s.files_touched.prefix(6), id: \.self) {
                        Text($0).font(Typo.monoSmall).foregroundStyle(Palette.text2).lineLimit(1).truncationMode(.head)
                    }
                }
            }
            HStack(spacing: 6) {
                if let c = s.child_sess {
                    Button("เปิดแชท") { shell.open(SessionKey(folder: shell.workspace, id: c)) }
                        .buttonStyle(SecondaryButtonStyle(small: true))
                }
                if let w = s.worktree {
                    Button("เปิดใน Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: w)]) }
                        .buttonStyle(SecondaryButtonStyle(small: true))
                }
                if active(s) {
                    Button("ส่งข้อความ") { steer = ""; messaging = s }.buttonStyle(SecondaryButtonStyle(small: true))
                    Button("หยุด") { engine.cancelSubagent(db: shell.currentDB, id: s.id) }
                        .buttonStyle(QuietButtonStyle(small: true, danger: true))
                }
            }
        }
    }

    private static let clockFormat: DateFormatter = {
        let f = DateFormatter()
        f.dateFormat = "HH:mm"
        return f
    }()
    private static func clock(_ ms: Int64) -> String {
        clockFormat.string(from: Date(timeIntervalSince1970: Double(ms) / 1000))
    }
}

/// The agent's own plan, one line per step.
struct ChecklistRows: View {
    let items: [Engine.ChecklistItem]
    var body: some View {
        ForEach(items) { item in
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Group {
                    if item.done {
                        Image(systemName: "checkmark").font(.system(size: 11, weight: .bold)).foregroundStyle(Palette.ok)
                    } else if item.in_progress {
                        Spinner(size: 11)
                    } else {
                        Circle().strokeBorder(Palette.text3, lineWidth: 1.5).frame(width: 11, height: 11)
                    }
                }
                .frame(width: 13)
                Text(item.text).font(Typo.ui).foregroundStyle(item.done ? Palette.text2 : Palette.text)
            }
        }
    }
}
