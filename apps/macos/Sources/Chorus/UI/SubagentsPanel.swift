import SwiftUI

/// The side panel's "งานย่อย": the lead's plan, then one card per sub-agent
/// with when it ran on a shared time axis. Times and states come from the
/// ledger via Engine; nothing is computed here beyond placing the bars.
struct SubagentsPanel: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel
    @State private var picked: Int64?
    @State private var messaging: Engine.SubagentInfo?
    @State private var steer = ""

    private func active(_ s: Engine.SubagentInfo) -> Bool { s.status == "running" || s.status == "waiting" }

    var body: some View {
        let subs = engine.current.subagents
        Group {
            if subs.isEmpty {
                ContentUnavailableView {
                    Label("ยังไม่มีงานย่อย", systemImage: "point.3.connected.trianglepath.dotted")
                } description: {
                    Text("เปลี่ยนช่องโมเดลเป็น Orchestra แล้วสั่งงาน หัวหน้าวงจะแตกงานให้ agent อื่นเมื่อคุ้ม")
                }
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        if !engine.checklist.isEmpty {
                            VStack(alignment: .leading, spacing: 8) {
                                GroupHeader("แผนของหัวหน้าวง")
                                ChecklistRows(items: engine.checklist)
                            }
                        }
                        VStack(alignment: .leading, spacing: 8) {
                            HStack {
                                GroupHeader("งานย่อย \(subs.count)")
                                Spacer()
                                if subs.contains(where: active) {
                                    Button("หยุดทั้งวง") {
                                        subs.filter(active).forEach { engine.cancelSubagent(db: shell.currentDB, id: $0.id) }
                                    }
                                    .buttonStyle(QuietButtonStyle(small: true, danger: true))
                                }
                            }
                            ForEach(subs) { card($0, among: subs) }
                        }
                        Text("งานที่เขียนไฟล์แยก worktree ของตัวเอง แล้วรวมหลังคุณดู diff")
                            .font(Typo.caption).foregroundStyle(Palette.text3)
                    }
                    .padding(16)
                }
            }
        }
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

    private func card(_ s: Engine.SubagentInfo, among subs: [Engine.SubagentInfo]) -> some View {
        let open = picked == s.id
        return VStack(alignment: .leading, spacing: 10) {
            Button { withAnimation(.snappy(duration: 0.18)) { picked = open ? nil : s.id } } label: {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 10) {
                        ProviderAvatar(provider: s.model ?? s.role, size: 26)
                        VStack(alignment: .leading, spacing: 1) {
                            Text(s.role).font(.system(size: 13, weight: .medium)).foregroundStyle(Palette.text)
                            Text(s.model ?? s.kind).font(Typo.tiny).foregroundStyle(Palette.text3).lineLimit(1)
                        }
                        Spacer(minLength: 4)
                        Tag(text: SubStatus.label(s.status), tone: SubStatus.tone(s.status))
                    }
                    Text(s.summary.flatMap { $0.isEmpty ? nil : $0 } ?? s.task)
                        .font(Typo.small).foregroundStyle(Palette.text2)
                        .lineLimit(open ? nil : 2).multilineTextAlignment(.leading)
                    timeline(s, among: subs)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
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
