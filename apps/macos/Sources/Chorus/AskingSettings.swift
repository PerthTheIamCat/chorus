import CChorus
import SwiftUI

// Settings › การถามและอัตโนมัติ — how often the app may interrupt with a
// question. Swift draws the screen; every rule lives in Rust
// (`chorus_core::ask_policy`, `learn::Autonomy`, CLAUDE.md 2.3).

private struct AskPolicyState: Codable {
    var ok: Bool?
    var error: String?
    var children: String?
    var lead: String?
}

@MainActor
final class AskPolicyModel: ObservableObject {
    @Published private(set) var children = "lead_first"
    @Published private(set) var lead = "when_stuck"
    @Published private(set) var message: String?

    private let queue = DispatchQueue(label: "chorus.askpolicy", qos: .utility)

    nonisolated private static func string(from p: UnsafeMutablePointer<CChar>?) -> String {
        guard let p else { return "" }
        defer { chorus_string_free(p) }
        return String(cString: p)
    }

    nonisolated private static func decode(_ json: String) -> AskPolicyState? {
        try? JSONDecoder().decode(AskPolicyState.self, from: Data(json.utf8))
    }

    func load() {
        queue.async { [weak self] in
            let s = Self.decode(Self.string(from: chorus_ask_policy_json()))
            DispatchQueue.main.async {
                guard let self, let s, s.ok == true else { return }
                self.children = s.children ?? "lead_first"
                self.lead = s.lead ?? "when_stuck"
            }
        }
    }

    func save(children: String? = nil, lead: String? = nil) {
        let c = children ?? self.children
        let l = lead ?? self.lead
        queue.async { [weak self] in
            let body = "{\"children\":\"\(c)\",\"lead\":\"\(l)\"}"
            let s = Self.decode(body.withCString { Self.string(from: chorus_set_ask_policy($0)) })
            DispatchQueue.main.async {
                guard let self else { return }
                if s?.ok == true {
                    self.children = s?.children ?? c
                    self.lead = s?.lead ?? l
                    self.message = nil
                } else {
                    self.message = s?.error ?? "บันทึกไม่สำเร็จ"
                }
            }
        }
    }
}

struct AskingSettings: View {
    let workspace: String
    @StateObject private var policy = AskPolicyModel()
    @StateObject private var learn = LearnModel()

    private var autonomy: String { learn.state?.autonomy ?? "auto" }

    private var autonomyDetail: String {
        switch autonomy {
        case "ask": "ทุกข้อรอให้คุณกดรับก่อน"
        case "auto_with_tests": "รับเองเฉพาะบทเรียนที่มีเทสต์ผ่านยืนยัน ที่เหลือรอคุณ"
        case "off": "ไม่เสนออะไรเลย"
        default: "จำเลย ลบทีหลังได้ในหน้าความจำ"
        }
    }

    var body: some View {
        SettingsGroup(title: "ความจำ",
                      footer: "ข้อที่มาจากเว็บหรือ session ที่นำเข้ารอให้คุณดูเสมอ เพราะอาจมีคำสั่งแอบแฝง") {
            SettingsRow(title: "สิ่งที่ agent อยากจำ", detail: autonomyDetail) {
                Picker("สิ่งที่ agent อยากจำ", selection: Binding(
                    get: { autonomy }, set: { learn.setAutonomy($0, workspace: workspace) })) {
                    Text("จำเลย").tag("auto")
                    Text("ถามก่อน").tag("ask")
                    Text("จำเมื่อเทสต์ผ่าน").tag("auto_with_tests")
                    Text("ปิด").tag("off")
                }
                .labelsHidden().fixedSize()
            }
            if let m = policy.message ?? learn.message {
                Label(m, systemImage: "exclamationmark.triangle").foregroundStyle(.secondary)
            }
        }
        .onAppear {
            policy.load()
            learn.load(workspace: workspace)
        }
        ClaudeMemorySettings()
        SettingsGroup(title: "การถาม",
                      footer: "เรื่องความปลอดภัยถามเสมอ เช่น ส่งของออกนอกเครื่องหลังอ่านเว็บ หรือขอรหัสผ่าน") {
            SettingsRow(title: "agent ถามคุณเมื่อไหร่",
                        detail: policy.lead == "often" ? "ถามทุกครั้งที่ข้อมูลไม่พอ" : "ตัดสินใจเองแล้วบอกว่าสมมติอะไรไว้ ถามเฉพาะเรื่องที่ย้อนยาก") {
                Picker("agent ถามคุณเมื่อไหร่", selection: Binding(
                    get: { policy.lead }, set: { policy.save(lead: $0) })) {
                    Text("เมื่อติดจริง ๆ").tag("when_stuck")
                    Text("เมื่อไม่แน่ใจ").tag("often")
                }
                .labelsHidden().fixedSize()
            }
            SettingsRow(title: "agent ย่อยถามใคร", detail: "ตอนแบ่งงานหลายตัว") {
                Picker("agent ย่อยถามใคร", selection: Binding(
                    get: { policy.children }, set: { policy.save(children: $0) })) {
                    Text("ตัวที่แจกงาน").tag("lead_first")
                    Text("ฉัน").tag("user")
                }
                .labelsHidden().fixedSize()
            }
        }
        LearnSettings(workspace: workspace, model: learn)
    }
}
