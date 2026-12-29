import CChorus
import Foundation
import SwiftUI

// Agents that run outside Chorus and were paired in Settings to use apps on
// this Mac. Who is let in, and for how long, is decided in
// chorus-core/src/outside.rs; this shows it and carries the person's answers.

@MainActor
final class OutsideAgents: ObservableObject {
    static let shared = OutsideAgents()

    struct Agent: Codable, Identifiable, Equatable { let id: String; let name: String }
    /// What to paste into one agent's config. Holds its token: never stored or logged.
    struct Setup: Codable, Identifiable, Equatable {
        let label: String
        let text: String
        var id: String { label }
    }
    struct Reply: Codable {
        let ok: Bool
        var error: String?
        var problem: String?
        var agents: [Agent]?
        var setup: [Setup]?
    }

    @Published private(set) var agents: [Agent] = []
    /// Why outside agents cannot connect right now.
    @Published private(set) var problem: String?
    @Published private(set) var ask: Engine.PermissionAsk?

    private nonisolated let gate = DispatchSemaphore(value: 0)
    private var allowed = false
    private var started = false
    /// An unanswered question must not hold up the agents inside Chorus.
    private nonisolated static let patience: DispatchTimeInterval = .seconds(120)

    func start() {
        guard !started else { return }
        started = true
        let cb: @convention(c) (UnsafeMutableRawPointer?, UnsafePointer<CChar>?) -> Int32 = { _, json in
            guard let json else { return 0 }
            return OutsideAgents.shared.askBlocking(String(cString: json)) ? 1 : 0
        }
        take(chorus_outside_start(cb, nil))
    }

    /// Off the main thread; Rust asks one question at a time.
    private nonisolated func askBlocking(_ json: String) -> Bool {
        struct Raw: Decodable { let agent: String; let detail: String }
        guard let raw = try? JSONDecoder().decode(Raw.self, from: Data(json.utf8)) else { return false }
        DispatchQueue.main.async {
            self.allowed = false
            self.ask = Engine.PermissionAsk(agent: raw.agent, tool: "computer", kind: "computer", detail: raw.detail)
        }
        let answered = gate.wait(timeout: .now() + Self.patience) == .success
        return DispatchQueue.main.sync {
            if !answered, self.ask == nil {
                // Answered in the instant it timed out: use up that signal.
                self.gate.wait()
            }
            self.ask = nil
            return self.allowed
        }
    }

    func answer(_ yes: Bool) {
        guard ask != nil else { return }
        allowed = yes
        ask = nil
        gate.signal()
    }

    func stop() {
        call("stop")
        answer(false)
    }

    /// The setup texts to show once, or nil with `problem` set.
    func pair(_ name: String) -> [Setup]? { call("pair", name)?.setup }
    func remove(_ id: String) { call("remove", id) }

    @discardableResult
    private func call(_ op: String, _ arg: String = "") -> Reply? {
        op.withCString { o in arg.withCString { a in take(chorus_outside_json(o, a)) } }
    }

    @discardableResult
    private func take(_ raw: UnsafeMutablePointer<CChar>?) -> Reply? {
        guard let raw else { return nil }
        defer { chorus_string_free(raw) }
        guard let r = try? JSONDecoder().decode(Reply.self, from: Data(String(cString: raw).utf8)) else { return nil }
        problem = r.error ?? r.problem
        if let a = r.agents { agents = a }
        return r
    }
}

struct OutsideAgentSettings: View {
    @ObservedObject private var outside = OutsideAgents.shared
    @State private var name = ""
    @State private var setup: [OutsideAgents.Setup]?
    @State private var removing: OutsideAgents.Agent?

    var body: some View {
        SettingsGroup(title: "agent นอก Chorus",
                      footer: "ให้ Claude Code, Codex, Cursor หรือ agent อื่นที่รองรับ MCP ใช้แอปในเครื่องนี้ผ่าน Chorus · ต้องเปิด Chorus ไว้ · ทุก agent ต้องถามคุณก่อนใช้แต่ละแอป สิทธิ์หมดเองเมื่อไม่ได้ใช้ 5 นาที · ใช้เมาส์จริงของคุณไม่ได้") {
            ForEach(outside.agents) { a in
                SettingsRow(title: a.name) {
                    Button("ถอน") { removing = a }.controlSize(.small)
                }
            }
            HStack {
                TextField("ชื่อ agent", text: $name, prompt: Text("เช่น Claude Code"))
                    .labelsHidden()
                    .onSubmit(pair)
                Button("จับคู่", action: pair)
                    .disabled(name.trimmingCharacters(in: .whitespaces).isEmpty)
            }
            if let p = outside.problem {
                Label("เชื่อมต่อไม่ได้: \(p)", systemImage: "exclamationmark.triangle")
                    .font(.caption).foregroundStyle(.orange)
            }
        }
        .sheet(isPresented: Binding(get: { setup != nil }, set: { if !$0 { setup = nil } })) {
            OutsideSetupSheet(setup: setup ?? [])
        }
        .confirmationDialog("ถอน \(removing?.name ?? "agent")?",
                            isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } })) {
            Button("ถอน", role: .destructive) {
                if let a = removing { outside.remove(a.id) }
            }
        } message: {
            Text("agent นี้จะใช้แอปผ่าน Chorus ไม่ได้อีก ถ้าจะใช้ใหม่ต้องจับคู่ใหม่")
        }
    }

    private func pair() {
        let n = name.trimmingCharacters(in: .whitespaces)
        guard !n.isEmpty, let s = outside.pair(n) else { return }
        name = ""
        setup = s
    }
}

private struct OutsideSetupSheet: View {
    let setup: [OutsideAgents.Setup]
    @Environment(\.dismiss) private var dismiss
    @State private var pick = ""
    @State private var copied = false

    private var current: OutsideAgents.Setup? { setup.first { $0.label == pick } ?? setup.first }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("ต่อ agent เข้ากับ Chorus").font(.headline)
            Picker("agent", selection: Binding(get: { current?.label ?? "" }, set: { pick = $0; copied = false })) {
                ForEach(setup) { Text($0.label).tag($0.label) }
            }
            .pickerStyle(.segmented).labelsHidden()
            Text(hint).font(.callout).foregroundStyle(.secondary)
            Text(current?.text ?? "")
                .font(.system(size: 12, design: .monospaced)).textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(10)
                .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 8))
            Label("มี token อยู่ในนี้ แสดงครั้งเดียว อย่าแชร์หรือ commit", systemImage: "key")
                .font(.caption).foregroundStyle(.secondary)
            HStack {
                Spacer()
                Button(copied ? "คัดลอกแล้ว" : "คัดลอก") {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(current?.text ?? "", forType: .string)
                    copied = true
                }
                Button("เสร็จ") { dismiss() }.keyboardShortcut(.defaultAction)
            }
        }
        .padding(20)
        .frame(width: 560)
    }

    private var hint: String {
        switch current?.label {
        case "Claude Code": return "รันใน Terminal แล้วเปิด Claude Code ใหม่"
        case "Codex": return "วางต่อท้ายไฟล์ ~/.codex/config.toml แล้วเปิด Codex ใหม่"
        default: return "วางในไฟล์ตั้งค่า MCP ของ agent (Cursor: ~/.cursor/mcp.json)"
        }
    }
}
