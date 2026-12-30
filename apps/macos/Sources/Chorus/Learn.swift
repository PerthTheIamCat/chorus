import AppKit
import CChorus
import SwiftUI

// MARK: - Learn (Settings › เรียนรู้)
//
// What the app has learned from past work, and how much it may learn without
// asking. Swift only draws and forwards taps: scoring, drafting, the
// autonomy rules and the minimum sample sizes all live in Rust
// (chorus-core `outcomes` / `skill_drafts` / `project_notes` / `learn`,
// reached through `chorus_learn_*`). CLAUDE.md 2.3.

struct LearnDraft: Codable, Identifiable, Hashable {
    let name: String
    let description: String
    let signature: String
    let steps: [String]
    let sessions: [Int64]
    let body: String
    var id: String { name }
}

struct LearnCell: Codable, Identifiable, Hashable {
    let task: String
    let task_label: String
    let agent: String
    let model: String
    let n: Int
    let passed: Int
    let lower_bound: Double
    let steers: Bool
    var id: String { "\(task)|\(agent)|\(model)" }
}

struct LearnOutcomes: Codable, Hashable {
    let cells: [LearnCell]
    let counted_turns: Int
    let min_samples: Int
    let enabled: Bool
}

struct LearnState: Codable {
    let ok: Bool
    let error: String?
    let autonomy: String?
    let drafts: [LearnDraft]?
    let outcomes: LearnOutcomes?
    let notes: String?
    let notes_enabled: Bool?
}

private struct LearnReply: Codable {
    let ok: Bool
    let error: String?
}

/// Calls into Rust for the Learn screen. Everything runs on one utility queue
/// and opens its own database connections, so it never waits behind a turn.
@MainActor
final class LearnModel: ObservableObject {
    @Published private(set) var state: LearnState?
    @Published private(set) var working = false
    @Published private(set) var message: String?

    private let queue = DispatchQueue(label: "chorus.learn", qos: .utility)

    nonisolated static func db(for workspace: String) -> String {
        Engine.storePath(for: workspace)
    }

    nonisolated private static func string(from p: UnsafeMutablePointer<CChar>?) -> String {
        guard let p else { return "" }
        defer { chorus_string_free(p) }
        return String(cString: p)
    }

    nonisolated private static func decode<T: Decodable>(_ type: T.Type, _ json: String) -> T? {
        guard let data = json.data(using: .utf8) else { return nil }
        return try? JSONDecoder().decode(T.self, from: data)
    }

    func load(workspace: String) {
        guard !workspace.isEmpty else { return }
        let db = Self.db(for: workspace)
        queue.async { [weak self] in
            let json = db.withCString { d in
                workspace.withCString { c in Self.string(from: chorus_learn_state_json(d, c)) }
            }
            let s = Self.decode(LearnState.self, json)
            DispatchQueue.main.async {
                guard let self else { return }
                if let s, s.ok {
                    self.state = s
                } else {
                    self.message = s?.error ?? "โหลดสิ่งที่เรียนรู้ไม่สำเร็จ"
                }
            }
        }
    }

    /// Run the idle pass now (scores turns, looks for recipes) and reload.
    func learnNow(workspace: String) {
        guard !workspace.isEmpty, !working else { return }
        working = true
        message = nil
        let db = Self.db(for: workspace)
        queue.async { [weak self] in
            let json = db.withCString { d in
                workspace.withCString { c in Self.string(from: chorus_learn_idle_json(d, c)) }
            }
            let r = Self.decode(LearnReply.self, json)
            DispatchQueue.main.async {
                guard let self else { return }
                self.working = false
                if r?.ok != true { self.message = r?.error ?? "เรียนรู้ไม่สำเร็จ" }
                self.load(workspace: workspace)
            }
        }
    }

    func setAutonomy(_ mode: String, workspace: String) {
        queue.async { [weak self] in
            let json = mode.withCString { Self.string(from: chorus_learn_set_autonomy($0)) }
            let r = Self.decode(LearnReply.self, json)
            DispatchQueue.main.async {
                guard let self else { return }
                if r?.ok != true { self.message = r?.error ?? "บันทึกไม่สำเร็จ" }
                self.load(workspace: workspace)
            }
        }
    }

    func decide(_ draft: LearnDraft, accept: Bool, workspace: String) {
        queue.async { [weak self] in
            let json = workspace.withCString { c in
                draft.name.withCString { n in
                    (accept ? "accept" : "reject").withCString { a in
                        Self.string(from: chorus_learn_draft_json(c, n, a))
                    }
                }
            }
            let r = Self.decode(LearnReply.self, json)
            DispatchQueue.main.async {
                guard let self else { return }
                if r?.ok != true {
                    self.message = r?.error ?? "ทำรายการไม่สำเร็จ"
                } else if accept {
                    self.message = "เก็บเป็น skill แล้ว agent ทุกตัวในโปรเจกต์นี้ใช้ได้ตั้งแต่ข้อความถัดไป"
                }
                self.load(workspace: workspace)
            }
        }
    }
}

/// Runs the idle pass in the background at most every few minutes. Called
/// after the warm-tier compaction pass, so it follows the same "user went
/// quiet" signal. It has its own queue and connections: it never holds the
/// engine's queue (CLAUDE.md 7.7).
enum LearnIdle {
    private static var lastRun: [String: Date] = [:]
    private static let queue = DispatchQueue(label: "chorus.learnIdle", qos: .background)
    private static let every: TimeInterval = 5 * 60

    @MainActor
    static func runIfDue(db: String) {
        guard !db.isEmpty else { return }
        if let last = lastRun[db], Date().timeIntervalSince(last) < every { return }
        lastRun[db] = Date()
        queue.async {
            let p = db.withCString { chorus_learn_idle_json($0, nil) }  // Rust finds the project
            if let p { chorus_string_free(p) }
        }
    }
}

/// What Chorus noticed in this project's past work. The how-much-by-itself
/// choice sits above it, in `AskingSettings`.
struct LearnSettings: View {
    let workspace: String
    @ObservedObject var model: LearnModel
    @State private var openDraft: String?

    var body: some View {
        if !workspace.isEmpty {
            draftsGroup
            outcomesGroup
            if let notes = model.state?.notes, model.state?.notes_enabled == true {
                SettingsGroup(title: "โน้ตโปรเจกต์", footer: "สรุปด้วยโมเดลในเครื่องจากคำสั่งที่เคยรัน ไม่ใช่จากบทสนทนา") {
                    Text(notes).font(.callout).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }
    }

    private var draftsGroup: some View {
        let drafts = model.state?.drafts ?? []
        return SettingsGroup(title: drafts.isEmpty ? "ร่าง skill จากงานที่ทำซ้ำ" : "ร่าง skill รอคุณดู \(drafts.count) ข้อ",
                             footer: "ร่างเมื่อทำขั้นตอนเดิมสำเร็จอย่างน้อย 3 session · เก็บแล้วทุก agent ในโปรเจกต์นี้ใช้ได้") {
            ForEach(drafts) { draftRow($0) }
            SettingsRow(title: drafts.isEmpty ? "ยังไม่มีร่าง" : "ดูจากงานล่าสุดอีกครั้ง",
                        detail: "ปกติ Chorus ทำเองตอนคุณไม่ได้ใช้งาน") {
                HStack(spacing: 8) {
                    if model.working { ProgressView().controlSize(.small) }
                    Button("ตรวจตอนนี้") { model.learnNow(workspace: workspace) }
                        .disabled(model.working)
                }
            }
        }
    }

    @ViewBuilder
    private func draftRow(_ d: LearnDraft) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline) {
                Text(d.name).font(.callout.weight(.semibold))
                Text("\(d.sessions.count) session").font(.caption).foregroundStyle(.secondary)
                Spacer()
                Button(openDraft == d.id ? "ซ่อน" : "อ่าน") { openDraft = openDraft == d.id ? nil : d.id }
                    .controlSize(.small)
                Button("ไม่เอา") { model.decide(d, accept: false, workspace: workspace) }
                    .controlSize(.small)
                Button("เก็บเป็น Skill") { model.decide(d, accept: true, workspace: workspace) }
                    .controlSize(.small).buttonStyle(.borderedProminent)
            }
            Text(d.steps.joined(separator: "  →  "))
                .font(.caption.monospaced()).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            if openDraft == d.id {
                Text(d.body)
                    .font(.caption.monospaced())
                    .textSelection(.enabled)
                    .padding(8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 6))
            }
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .contain)
    }

    private var outcomesGroup: some View {
        let o = model.state?.outcomes
        let cells = o?.enabled == false ? [] : o?.cells ?? []
        return SettingsGroup(title: "โมเดลไหนทำงานแบบไหนได้ผล",
                             footer: "ใช้ช่วยเลือกโมเดลเมื่อมีผลอย่างน้อย \(o?.min_samples ?? 5) ครั้งต่อโมเดล · นับเฉพาะงานที่รู้ผล เช่น เทสต์ผ่านหรือถูกย้อนกลับ") {
            if cells.isEmpty {
                SettingsRow(title: "ยังไม่มีข้อมูล") { EmptyView() }
            }
            ForEach(cells) { c in
                SettingsRow(title: c.task_label, detail: "\(c.agent) · \(c.model)") {
                    HStack(spacing: 8) {
                        Text("ผ่าน \(c.passed) จาก \(c.n)").monospacedDigit()
                        Text(c.steers ? "ใช้เลือกแล้ว" : "ข้อมูลยังน้อย").font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
        }
    }
}
