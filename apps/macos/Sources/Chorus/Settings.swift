import AppKit
import SwiftUI

/// Every key Settings owns. Each one is read somewhere outside Settings: a
/// switch that changes nothing does not belong here.
enum SettingsKey {
    // การส่งงาน
    static let defaultMode = "chorus.defaultMode"                 // "manual" | "auto" | "orchestra"
    static let lastModel = "chorus.lastModel"                     // model id used last
    static let defaultRoutePreset = SessionRuntime.defaultRoutePresetKey   // "economy" | "balanced" | "max"
    // Orchestra
    static let orchestratorModel = "chorus.orchestratorLeadModel" // "" = Claude Opus 5.5 · medium
    static let orchestratorBackup = "chorus.orchestratorBackupModel" // "" = strongest ready model elsewhere
    static let orchestraConcurrency = "chorus.orchestrationLimit"
    static let orchestraMaxChildren = "chorus.orchestraMaxChildren"
    static let orchestraMaxMinutes = "chorus.orchestraMaxMinutes"
    // ข้อมูล
    static let thbRate = "chorus.thbRate"                         // "" = not set; baht per 1 USD
}

// MARK: shared bits

/// A group of rows: a `Section` of the page's grouped `Form`.
struct SettingsGroup<Content: View>: View {
    let title: String
    var footer: String?
    @ViewBuilder var content: () -> Content

    var body: some View {
        Section {
            content()
        } header: {
            Text(title)
        } footer: {
            if let footer {
                Text(footer).multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }
}

/// One row: a label, an optional short line under it, the control on the
/// right, and the long explanation behind an "i" people can see and press.
struct SettingsRow<Trailing: View>: View {
    let title: String
    var detail: String?
    var info: String?
    @ViewBuilder var trailing: () -> Trailing
    @State private var explaining = false

    var body: some View {
        LabeledContent {
            trailing()
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 5) {
                    Text(title)
                    if let info {
                        Button { explaining = true } label: {
                            Image(systemName: "info.circle").font(.system(size: 11)).foregroundStyle(.secondary)
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("อธิบาย \(title)")
                        .popover(isPresented: $explaining, arrowEdge: .bottom) {
                            Text(info).font(.callout).fixedSize(horizontal: false, vertical: true)
                                .frame(width: 300, alignment: .leading).padding(14)
                        }
                    }
                }
                if let detail {
                    Text(detail).font(.caption).foregroundStyle(.secondary)
                }
            }
        }
    }
}

/// Rows in a grouped `Form` are already separated.
struct RowDivider: View {
    var body: some View { EmptyView() }
}

/// A usage bar: green → orange → red as it fills.
struct UsageBar: View {
    let fraction: Double
    var height: CGFloat = 6

    private var color: Color { fraction >= 0.9 ? .red : fraction >= 0.7 ? .orange : .green }

    var body: some View {
        GeometryReader { g in
            ZStack(alignment: .leading) {
                Capsule().fill(Color.primary.opacity(0.08))
                Capsule().fill(color).frame(width: max(height, g.size.width * min(max(fraction, 0), 1)))
            }
        }
        .frame(height: height)
        .animation(.easeOut, value: fraction)
    }
}

func resetText(_ unix: Int64?) -> String {
    guard let unix else { return "" }
    let d = Date(timeIntervalSince1970: TimeInterval(unix))
    let f = DateFormatter()
    f.locale = Locale(identifier: "th_TH")
    f.dateFormat = Calendar.current.isDateInToday(d) ? "HH:mm" : "EEE d MMM HH:mm"
    return "รีเซ็ต " + f.string(from: d)
}

// MARK: ทั่วไป

struct GeneralSettings: View {
    @EnvironmentObject private var engine: Engine
    /// 0 = what suits this Mac (Rust decides).
    @AppStorage(Engine.turnLimitKey) private var turnLimit = 0
    @State private var limits: Engine.TurnLimit?

    var body: some View {
        DisplaySettingsView()
        SettingsGroup(title: "การทำงานพร้อมกัน") {
            SettingsRow(title: "session ที่ทำงานพร้อมกัน", detail: "เกินจำนวนนี้จะรอคิวแล้วเริ่มเอง") {
                Picker("session ที่ทำงานพร้อมกัน", selection: $turnLimit) {
                    Text("ตามเครื่องนี้ (\(limits?.default ?? 0))").tag(0)
                    ForEach(1...10, id: \.self) { Text("\($0)").tag($0) }
                }
                .labelsHidden().fixedSize()
            }
        }
        .onAppear { limits = engine.setTurnLimit(turnLimit) }
        .onChange(of: turnLimit) { _, n in limits = engine.setTurnLimit(n) }
    }
}

// MARK: การส่งงาน

struct RoutingSettings: View {
    @EnvironmentObject private var engine: Engine
    let workspace: String
    @AppStorage(SettingsKey.defaultMode) private var defaultMode = "manual"
    @AppStorage(SettingsKey.defaultRoutePreset) private var defaultPreset = "balanced"
    @AppStorage("chorus.failoverAccounts") private var failoverAccounts = true
    @AppStorage("chorus.failoverProviders") private var failoverProviders = true
    @AppStorage("chorus.conserveBatteryOnInference") private var conserveBattery = true
    @State private var showLearnedRoutes = false

    private var modeDetail: String {
        switch defaultMode {
        case "auto": "ดูงานแล้วเลือกให้ทุกข้อความ · เปลี่ยนราย session ได้ที่ช่องพิมพ์"
        case "orchestra": "ตัวหนึ่งวางแผน แล้วแจกงานให้ agent ย่อย · เปลี่ยนราย session ได้ที่ช่องพิมพ์"
        default: "ใช้โมเดลล่าสุดที่คุณเลือก · เปลี่ยนราย session ได้ที่ช่องพิมพ์"
        }
    }

    var body: some View {
        SettingsGroup(title: "ค่าเริ่มต้นของ session ใหม่") {
            SettingsRow(title: "ใครเลือกโมเดล", detail: modeDetail) {
                Picker("ใครเลือกโมเดล", selection: $defaultMode) {
                    Text("ฉันเลือกเอง").tag("manual")
                    Text("Chorus เลือก").tag("auto")
                    Text("แบ่งงานหลายตัว").tag("orchestra")
                }
                .pickerStyle(.segmented).labelsHidden().fixedSize()
            }
            SettingsRow(title: "เลือกให้แบบไหน", detail: "ใช้เมื่อให้ Chorus เลือกโมเดล") {
                Picker("เลือกให้แบบไหน", selection: $defaultPreset) {
                    Text("ประหยัด").tag("economy")
                    Text("สมดุล").tag("balanced")
                    Text("เต็มกำลัง").tag("max")
                }
                .pickerStyle(.segmented).labelsHidden().frame(width: 230)
            }
        }
        SettingsGroup(title: "เมื่อติดลิมิต", footer: "ตัวที่รับช่วงได้สรุปงานและทำต่อจากจุดเดิม") {
            SettingsRow(title: "สลับบัญชีของเจ้าเดิมก่อน", detail: "เช่น Claude งาน ไป Claude ส่วนตัว") {
                Toggle("สลับบัญชีของเจ้าเดิมก่อน", isOn: $failoverAccounts).labelsHidden().toggleStyle(.switch)
            }
            RowDivider()
            SettingsRow(title: "สลับไปเจ้าอื่น", detail: "เช่น Claude ไป Codex") {
                Toggle("สลับไปเจ้าอื่น", isOn: $failoverProviders).labelsHidden().toggleStyle(.switch)
            }
        }
        SettingsGroup(title: "เมื่อ Chorus เลือกโมเดล") {
            SettingsRow(title: "ประหยัดแบต", detail: "ใช้วิธีเลือกแบบเบาเมื่อเปิด Low Power Mode หรือเครื่องร้อน") {
                Toggle("ประหยัดแบต", isOn: $conserveBattery).labelsHidden().toggleStyle(.switch)
            }
            RowDivider()
            SettingsRow(title: "จำจากที่คุณเคยเลือก",
                        detail: engine.learnedRoutes.isEmpty ? "ยังไม่มี · จำเมื่อคุณเปลี่ยนโมเดลเอง" : "\(engine.learnedRoutes.count) รายการ") {
                Button("ดู") { showLearnedRoutes = true }
            }
        }
        .onAppear { engine.loadLearnedRoutes(workspace: workspace) }
        .sheet(isPresented: $showLearnedRoutes) {
            LearnedRoutesSheet(workspace: workspace).environmentObject(engine)
        }
    }
}

// MARK: สิทธิ์และความปลอดภัย

/// Secrets: what is hidden and what Chorus remembers. Detection, masking and
/// the Keychain live in chorus-core/src/secrets.rs; this lists names only.
struct SecretsSettings: View {
    @EnvironmentObject var engine: Engine
    @AppStorage(Engine.hideSecretFilesKey) private var hideFiles = true
    @State private var entries: [Engine.SecretEntry] = []

    var body: some View {
        SettingsGroup(title: "รหัสผ่านและ key",
                      footer: "key หรือรหัสผ่านที่อยู่ในข้อความจะถูกแทนด้วยชื่อก่อนส่งให้ agent และก่อนบันทึก · ค่าจริงอยู่ใน Keychain ของเครื่องนี้") {
            SettingsRow(title: "ซ่อนไฟล์ .env และไฟล์ key จาก agent",
                        detail: "agent ยังใช้ค่าในนั้นได้ แต่เปิดอ่านไฟล์ไม่ได้",
                        info: "agent เปิดอ่าน .env, .env.local, *.pem, *.key ในโปรเจกต์ไม่ได้ (ยังเห็นชื่อไฟล์และเขียนได้) — Chorus อ่าน .env เองแล้วส่งตัวแปรให้ agent แทน · .env.example อ่านได้ปกติ · framework ที่อ่าน .env จากไฟล์เองอาจต้องใช้ตัวแปร environment แทน") {
                Toggle("ซ่อนไฟล์ secret", isOn: Binding(
                    get: { hideFiles },
                    set: { hideFiles = $0; engine.setHideSecretFiles($0) }))
                    .labelsHidden().toggleStyle(.switch)
            }
            ForEach(entries) { e in
                RowDivider()
                SettingsRow(title: "$\(e.name)", detail: e.kind) {
                    Button("ลืม") {
                        engine.forgetSecret(e.name)
                        entries = engine.secrets()
                    }
                }
            }
        }
        .onAppear { entries = engine.secrets() }
    }
}

/// Each provider's own browser integration, where one works from Chorus.
/// What is possible per provider is decided in chorus-cli
/// (`provider_browser_env`); this only shows it and holds the switch.
struct ProviderBrowserSettings: View {
    @EnvironmentObject var engine: Engine
    @AppStorage(Engine.claudeChromeKey) private var claudeChrome = false

    var body: some View {
        SettingsGroup(title: "เบราว์เซอร์",
                      footer: "ข้อความบนเว็บอาจหลอก agent ได้ และ agent ทำแทนคุณได้ทุกอย่างในเว็บที่ login ค้างไว้") {
            SettingsRow(title: "Claude in Chrome",
                        detail: "ใช้ Chrome ของคุณผ่าน extension ของ Claude",
                        info: "ต้องมีแพ็กเกจ Pro/Max/Team/Enterprise · login Claude Code แบบ /login (ไม่ใช่ API key) · ติดตั้ง extension \"Claude\" จาก Chrome Web Store · ครั้งแรกให้รัน claude --chrome ใน Terminal หนึ่งครั้งเพื่อให้ Chrome รู้จัก Claude Code (Chorus ไม่ให้ agent เขียนไฟล์นี้เอง เพราะ Chrome รันมันนอก sandbox)") {
                Toggle("Claude in Chrome", isOn: Binding(
                    get: { claudeChrome },
                    set: { claudeChrome = $0; engine.setClaudeChrome($0) }))
                    .labelsHidden().toggleStyle(.switch)
            }
            RowDivider()
            SettingsRow(title: "Codex",
                        detail: "ใช้เบราว์เซอร์ได้เฉพาะในแอป Codex เอง") { Text("ยังไม่รองรับ").foregroundStyle(.secondary) }
            RowDivider()
            SettingsRow(title: "Antigravity",
                        detail: "มีเบราว์เซอร์แยกของตัวเอง ยังไม่ได้ทดสอบกับ Chorus") { Text("มีในตัว").foregroundStyle(.secondary) }
        }
    }
}

/// Claude Code keeps notes of its own (auto memory) that no other agent sees.
/// Chorus turns it off for Claude's turns so memory has one source; this is the
/// way back. The environment variable is set in chorus-cli (`provider_memory_env`).
struct ClaudeMemorySettings: View {
    @EnvironmentObject var engine: Engine
    @AppStorage(Engine.claudeAutoMemoryKey) private var allowAutoMemory = false

    var body: some View {
        SettingsGroup(title: "ความจำของ Claude",
                      footer: "ปิดไว้ = ทุกอย่างที่ควรจำอยู่ในความจำของ Chorus ที่ agent ทุกตัวเห็นเหมือนกัน") {
            SettingsRow(title: "ให้ Claude จดความจำของตัวเองด้วย", detail: "agent ตัวอื่นจะไม่เห็นสิ่งที่ Claude จดเอง") {
                Toggle("ให้ Claude จดความจำของตัวเองด้วย", isOn: Binding(
                    get: { allowAutoMemory },
                    set: { allowAutoMemory = $0; engine.setClaudeAutoMemory($0) }))
                    .labelsHidden().toggleStyle(.switch)
            }
        }
    }
}

/// Computer use: the switch, what it means, and the two macOS permissions it
/// needs. The rules themselves (read-only turns only look, any other turn asks for
/// every action, a cap per turn) live in chorus-core/src/computer.rs.
struct ComputerUseSettings: View {
    @EnvironmentObject var engine: Engine
    @AppStorage(Engine.computerUseKey) private var enabled = false
    @State private var confirming = false
    @State private var perms: Engine.ComputerPermissions?
    @ObservedObject private var outside = OutsideAgents.shared

    /// Agents outside Chorus need the same two macOS permissions.
    private var needed: Bool { enabled || !outside.agents.isEmpty }

    var body: some View {
        SettingsGroup(title: "แอปในเครื่องนี้",
                      footer: "Chorus ถามก่อนใช้แต่ละแอป และถามทุกครั้งที่ต้องใช้เมาส์จริงของคุณ · แอปรหัสผ่าน, System Settings, Terminal, โปรแกรมเขียนโค้ด และแอป AI อื่นใช้ไม่ได้ · ใช้ได้กับ Claude และ Codex") {
            SettingsRow(title: "ให้ agent กดและพิมพ์ในแอป",
                        info: "agent จะคลิก พิมพ์ และเปิดแอปได้เหมือนคุณ ข้อความบนหน้าเว็บหรือในแอปอาจหลอกให้ agent ทำสิ่งที่คุณไม่ได้สั่ง — อย่าเปิดหน้าที่มีรหัสผ่านหรือข้อมูลการเงินไว้ระหว่างที่ agent ทำงาน") {
                Toggle("ให้ agent ควบคุมคอมพิวเตอร์", isOn: Binding(
                    get: { enabled },
                    set: { on in
                        if on { confirming = true } else { enabled = false; engine.setComputerUse(false) }
                    }))
                    .labelsHidden().toggleStyle(.switch)
            }
            if needed, let p = perms, p.supported {
                RowDivider()
                permissionRow("บันทึกหน้าจอ (Screen Recording)", granted: p.screen_recording,
                              pane: "Privacy_ScreenCapture") {
                    perms = engine.computerPermissions(request: true)
                }
                RowDivider()
                permissionRow("การช่วยการเข้าถึง (Accessibility)", granted: p.accessibility,
                              pane: "Privacy_Accessibility", request: nil)
            } else if needed, perms?.supported == false {
                RowDivider()
                SettingsRow(title: "ใช้ได้เฉพาะบน macOS") { EmptyView() }
            }
        }
        .onAppear { perms = engine.computerPermissions() }
        .confirmationDialog("ให้ agent ควบคุมคอมพิวเตอร์?", isPresented: $confirming) {
            Button("เปิดใช้", role: .destructive) {
                enabled = true
                engine.setComputerUse(true)
                perms = engine.computerPermissions()
            }
        } message: {
            Text("agent จะเห็นหน้าจอและคลิก/พิมพ์ได้ทั้งเครื่อง ไม่ใช่แค่ในโปรเจกต์ ใช้กับงานที่คุณนั่งดูอยู่ และปิดแอปที่มีข้อมูลสำคัญก่อน Chorus จะถามก่อนใช้แต่ละแอป และทุกครั้งที่จะใช้เมาส์จริง")
        }
    }

    @ViewBuilder
    private func permissionRow(_ title: String, granted: Bool, pane: String,
                               request: (() -> Void)?) -> some View {
        SettingsRow(title: title, detail: granted ? "ได้รับสิทธิ์แล้ว" : "ยังไม่ได้รับสิทธิ์ — เปิดสวิตช์ของ Chorus แล้วเปิด Chorus ใหม่") {
            if granted {
                Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
            } else {
                HStack(spacing: 6) {
                    if let request { Button("ขอสิทธิ์", action: request).controlSize(.small) }
                    Button("เปิด System Settings") {
                        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(pane)") {
                            NSWorkspace.shared.open(url)
                        }
                    }
                    .controlSize(.small)
                    Button { perms = engine.computerPermissions() } label: { Image(systemName: "arrow.clockwise") }
                        .buttonStyle(.borderless)
                        .help("ตรวจอีกครั้ง")
                }
            }
        }
    }
}

/// "ล็อกเทสต์": agents cannot write test files in this project. The rule is
/// the sandbox's (crates/chorus-acp/src/sandbox.rs); this is only the switch.
struct TestLockSettings: View {
    @EnvironmentObject var engine: Engine
    let workspace: String
    @State private var locked = false

    var body: some View {
        SettingsGroup(title: "ล็อกเทสต์",
                      footer: "กัน agent แก้เทสต์ให้ผ่านแทนที่จะแก้โค้ด") {
            SettingsRow(title: "ไม่ให้ agent แก้ไฟล์เทสต์",
                        detail: workspace.isEmpty ? "เปิดโปรเจกต์ก่อน" : "เฉพาะ \(URL(fileURLWithPath: workspace).lastPathComponent)",
                        info: "ดูจากชื่อไฟล์และโฟลเดอร์ เช่น tests/, *_test.go, *.spec.ts, test_*.py · ถ้าอยากให้ agent เขียนเทสต์ใหม่ ให้ปิดชั่วคราว") {
                Toggle("ล็อกเทสต์", isOn: Binding(
                    get: { locked },
                    set: { locked = engine.setLockTests(ws: workspace, $0) }))
                    .labelsHidden().toggleStyle(.switch)
                    .disabled(workspace.isEmpty)
            }
        }
        .onAppear { locked = engine.lockTests(ws: workspace) }
    }
}

/// Agents using this Mac's apps and the browser, inside Chorus or not.
struct AppUseSettings: View {
    var body: some View {
        ComputerUseSettings()
        OutsideAgentSettings()
        ProviderBrowserSettings()
    }
}

struct SafetySettings: View {
    let workspace: String
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel
    @AppStorage(SpotlightIndexer.settingKey) private var spotlightIndexing = false
    /// What the core says; only a trusted project's checks and hooks run.
    @State private var trusted: Set<String> = []

    private var projects: [String] {
        var seen = Set<String>()
        return ([workspace] + shell.projects.projects.flatMap(\.folders)).filter { !$0.isEmpty && seen.insert($0).inserted }
    }

    var body: some View {
        SettingsGroup(title: "โปรเจกต์ที่เชื่อถือ",
                      footer: "เปิดแล้ว Chorus รันการตรวจของโปรเจกต์ (เช่น cargo check, linter, .chorus/hooks) ให้หลัง agent ทำงานเสร็จ · เปิดเฉพาะโค้ดที่คุณไว้ใจ") {
            if projects.isEmpty {
                SettingsRow(title: "ยังไม่มีโปรเจกต์") { EmptyView() }
            }
            ForEach(projects, id: \.self) { path in
                let name = URL(fileURLWithPath: path).lastPathComponent
                SettingsRow(title: name, detail: (path as NSString).abbreviatingWithTildeInPath) {
                    Toggle("เชื่อถือ \(name)", isOn: Binding(get: { trusted.contains(path) }, set: { on in
                        engine.setProjectTrusted(ws: path, on)
                        load()
                    }))
                    .labelsHidden().toggleStyle(.switch)
                }
            }
        }
        .onAppear(perform: load)
        TestLockSettings(workspace: workspace)
        SecretsSettings()
        SettingsGroup(title: "ความเป็นส่วนตัว") {
            SettingsRow(title: "ให้ Spotlight ค้นหา session", detail: "ชื่อและเป้าหมายของ session จะไปอยู่ในการค้นหาของ macOS") {
                Toggle("ให้ Spotlight ค้นหา session", isOn: $spotlightIndexing).labelsHidden().toggleStyle(.switch)
                    .onChange(of: spotlightIndexing) { _, on in
                        if !on { SpotlightIndexer.shared.clearAll() }
                    }
            }
        }
    }

    private func load() { trusted = Set(projects.filter(engine.isTrusted)) }
}

// MARK: พื้นที่และประสิทธิภาพ

struct StorageSettings: View {
    @EnvironmentObject private var engine: Engine

    var body: some View {
        let totalRamGB = Int(round(Double(ProcessInfo.processInfo.physicalMemory) / (1024 * 1024 * 1024)))
        let isCompactRam = totalRamGB <= 16
        SettingsGroup(title: "โมเดลในเครื่อง (ไม่บังคับ)", footer: "รันบน Mac เครื่องนี้ ไม่ใช้โควตา ไม่ส่งข้อมูลออก") {
            SettingsRow(title: "หน่วยความจำ \(totalRamGB) GB",
                        detail: isCompactRam ? "ใช้ตัวช่วยเลือกโมเดลได้ ส่วนตัวย่ออาจทำให้เครื่องช้า" : "พอสำหรับทุกตัวข้างล่าง") {
                EmptyView()
            }
            RowDivider()
            routerRow
            if let err = engine.localModelError {
                RowDivider()
                SettingsRow(title: "ข้อผิดพลาด", detail: err) { EmptyView() }
            }
            RowDivider()
            compactorRow(isCompactRam: isCompactRam)
        }
        SettingsGroup(title: "ข้อมูล") {
            SettingsRow(title: "โฟลเดอร์ข้อมูลของ Chorus", detail: "~/.chorus") {
                Button("เปิด") {
                    let u = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".chorus")
                    try? FileManager.default.createDirectory(at: u, withIntermediateDirectories: true)
                    NSWorkspace.shared.open(u)
                }
            }
        }
        .onAppear { engine.loadLocalModels() }
    }

    @ViewBuilder private var routerRow: some View {
        if let rm = engine.localModels.first(where: { $0.id.contains("openthai") }) {
            if engine.isDownloadingLocalModel {
                SettingsRow(title: "กำลังดาวน์โหลดตัวช่วยเลือกโมเดล", detail: engine.localModelDownloadStatusText) {
                    HStack(spacing: 8) {
                        ProgressView(value: engine.localModelDownloadProgress)
                            .progressViewStyle(.linear).frame(width: 120)
                        Button("ยกเลิก") { engine.cancelLocalModelDownload() }
                            .disabled(!engine.canCancelLocalModelDownload)
                    }
                }
            } else if rm.isInstalled {
                SettingsRow(title: "ตัวช่วยเลือกโมเดล (OpenThai 0.8B)",
                            detail: rm.size_bytes.map { String(format: "%.0f MB · ติดตั้งแล้ว", Double($0) / (1024 * 1024)) } ?? "ติดตั้งแล้ว") {
                    Button("ลบ") { engine.deleteLocalModel(modelId: rm.id) }
                }
            } else {
                SettingsRow(title: "ตัวช่วยเลือกโมเดล (OpenThai 0.8B)",
                            detail: "เข้าใจงานละเอียดกว่าวิธีเลือกแบบเร็วที่มีอยู่แล้ว") {
                    Button("ดาวน์โหลด 529 MB") { engine.downloadLocalModel(rm.spec) }
                        }
            }
        } else {
            SettingsRow(title: "ตัวช่วยเลือกโมเดล", detail: "กำลังตรวจ…") {
                Button("ตรวจใหม่") { engine.loadLocalModels() }
            }
        }
    }

    @ViewBuilder private func compactorRow(isCompactRam: Bool) -> some View {
        if let cm = engine.localModels.first(where: { $0.id.contains("qwen2.5-coder") }) {
            if cm.isInstalled {
                SettingsRow(title: "ตัวย่อบทสนทนา (Qwen 2.5 Coder)", detail: "ติดตั้งแล้ว") {
                    Button("ลบ") { engine.deleteLocalModel(modelId: cm.id) }
                }
            } else {
                SettingsRow(title: "ตัวย่อบทสนทนา (Qwen 2.5 Coder)",
                            detail: "สรุปข้อความเก่าละเอียดกว่าวิธีย่อแบบเร็วที่มีอยู่แล้ว") {
                    Button("ดาวน์โหลด 893 MB") { engine.downloadLocalModel(cm.spec) }
                        .disabled(engine.isDownloadingLocalModel)
                }
            }
        }
    }
}

// MARK: เกี่ยวกับ

struct AboutSettings: View {
    @ObservedObject private var updater = Updater.shared

    var body: some View {
        SettingsGroup(title: "Chorus") {
            SettingsRow(title: "เวอร์ชัน") {
                Text(Updater.appVersion == "dev" ? "dev build" : "v\(Updater.appVersion)")
                    .font(.callout.monospaced()).foregroundStyle(.secondary)
                    .textSelection(.enabled)
            }
            RowDivider()
            SettingsRow(title: "ตรวจหาอัปเดต",
                        detail: updater.lastCheck.map { "ตรวจล่าสุด " + $0.formatted(.relative(presentation: .named).locale(Locale(identifier: "th"))) }) {
                Button("ตรวจตอนนี้") { updater.checkForUpdates() }
                    .disabled(!updater.canCheck)
            }
        }
        SettingsGroup(title: "สัญญาอนุญาต") {
            SettingsRow(title: "ไอคอนไฟล์",
                        detail: "Catppuccin Icons for VS Code v1.26.0 · MIT",
                        info: "© 2023 Catppuccin, © 2023 thang-nm") {
                Link(destination: URL(string: "https://github.com/catppuccin/vscode-icons")!) {
                    Image(systemName: "arrow.up.forward.square")
                }
                .help("github.com/catppuccin/vscode-icons")
                .accessibilityLabel("เปิดหน้า Catppuccin Icons")
            }
        }
        SettingsGroup(title: "มีอะไรใหม่") { ChangelogSettings() }
    }
}

// MARK: accounts & usage

struct AccountsSettings: View {
    @EnvironmentObject var engine: Engine
    @State private var editor: AccountEditorTarget?
    @State private var removing: Engine.Account?

    var body: some View {
        SettingsGroup(title: "ใครรับช่วงเมื่อติดลิมิต") {
            RelayOrder(agents: engine.agents.filter(\.ready))
        }
        ForEach(engine.agents) { agent in
            let rows = engine.accounts.filter { $0.agent == agent.id }
            SettingsGroup(title: agent.label,
                          footer: agent.id == "claude"
                              ? "Claude ไม่บอกว่าใช้ไปกี่ % Chorus จึงรู้ตอนที่ติดลิมิตแล้วเท่านั้น"
                              : agent.id == "antigravity"
                              ? "โควตามาจาก AIUsageBar ถ้าไม่ได้เปิดไว้จะขึ้นว่าไม่ทราบ"
                              : "อัปเดตทุกครั้งที่บัญชีนั้นตอบ") {
                // One view per row: a ForEach row that is sometimes one view and
                // sometimes two crashes the grouped Form's section layout.
                ForEach(rows) { acc in
                    AccountRow(account: acc, several: rows.count > 1, onEdit: { editor = .edit(acc) }, onRemove: { removing = acc })
                }
                Button { editor = .create(agent: agent.id) } label: {
                    Label("เพิ่มบัญชี \(agent.label)", systemImage: "plus")
                }
                .buttonStyle(.borderless)
            }
        }
        HStack {
            Spacer()
            Button { engine.loadUsage(); engine.loadAgents() } label: { Label("ตรวจใหม่", systemImage: "arrow.clockwise") }
        }
        .sheet(item: $editor) { target in
            AccountEditorSheet(target: target)
        }
        .confirmationDialog("ลบบัญชี \(removing?.title ?? "")?",
                            isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
                            titleVisibility: .visible) {
            Button("ลบบัญชีและ login ของมัน", role: .destructive) {
                if let r = removing { engine.removeAccount(agent: r.agent, name: r.account) }
                removing = nil
            }
            Button("ยกเลิก", role: .cancel) { removing = nil }
        } message: {
            Text("ลบโฟลเดอร์ \(removing?.dir ?? "") ถ้าจะใช้อีกต้อง login ใหม่")
        }
    }
}

struct AccountRow: View {
    @EnvironmentObject var engine: Engine
    let account: Engine.Account
    let onEdit: () -> Void
    let onRemove: () -> Void
    /// Which goes first is only a question when there are two.
    let several: Bool
    @AppStorage private var preferred: String

    private var isFirst: Bool { preferred == account.name || (preferred.isEmpty && account.account.isEmpty) }
    private var installed: Bool { engine.agents.first { $0.id == account.agent }?.auth != "missing_cli" }

    init(account: Engine.Account, several: Bool, onEdit: @escaping () -> Void, onRemove: @escaping () -> Void) {
        self.account = account
        self.several = several
        self.onEdit = onEdit
        self.onRemove = onRemove
        _preferred = AppStorage(wrappedValue: "", "chorus.preferred.\(account.agent)")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                AccountAvatar(agent: account.agent, icon: account.icon, color: account.color, size: 26)
                    .overlay(alignment: .bottomTrailing) {
                        Circle().fill(!account.ready ? Color.orange : account.limited ? .red : .green)
                            .frame(width: 8, height: 8)
                            .overlay(Circle().strokeBorder(Color(nsColor: .windowBackgroundColor), lineWidth: 1.5))
                            .offset(x: 2, y: 2)
                    }
                    .help(!account.ready ? "ยังไม่ได้ login" : account.limited ? "ติดลิมิต" : "พร้อมใช้")
                VStack(alignment: .leading, spacing: 0) {
                    Text(account.title).fontWeight(.medium)
                    // Two Claude (or Codex) logins look alike until you see whose they are.
                    if let email = account.email {
                        Text(email).font(.caption2).foregroundStyle(.secondary)
                            .lineLimit(1).truncationMode(.middle).textSelection(.enabled)
                    } else if account.label != nil, !account.account.isEmpty {
                        Text(account.name).font(.caption2).foregroundStyle(.secondary)
                    }
                }
                if several, isFirst {
                    Text("ใช้ก่อน").font(.caption2.weight(.semibold)).foregroundStyle(Color.accentColor)
                        .padding(.horizontal, 6).padding(.vertical, 1)
                        .background(Color.accentColor.opacity(0.15), in: Capsule())
                }
                Spacer()
                if !installed {
                    EmptyView()
                } else if !account.ready || engine.logins[account.name] != nil {
                    LoginControl(agent: account.agent, account: account.account, terminal: account.login)
                } else if several, !isFirst {
                    Button("ใช้บัญชีนี้ก่อน") { preferred = account.name }
                        .buttonStyle(.link).font(.caption)
                }
                Menu {
                    Button("เปลี่ยนชื่อและไอคอน…", action: onEdit)
                    if account.ready, engine.logins[account.name] == nil {
                        Button("login ใหม่หรือเปลี่ยนบัญชี…") { engine.startLogin(agent: account.agent, account: account.account) }
                    }
                    if !account.account.isEmpty {
                        Divider()
                        Button("ลบบัญชีนี้…", role: .destructive, action: onRemove)
                    }
                } label: { Image(systemName: "ellipsis") }
                    .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                    .accessibilityLabel("ตัวเลือกของ \(account.title)")
            }
            if let rl = account.rate_limits {
                if let groups = rl.groups, !groups.isEmpty {
                    VStack(alignment: .leading, spacing: 10) {
                        ForEach(groups) { group in
                            VStack(alignment: .leading, spacing: 6) {
                                HStack(spacing: 5) {
                                    Text(group.name)
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(.primary)
                                    if let desc = group.description, !desc.isEmpty {
                                        Image(systemName: "info.circle")
                                            .font(.system(size: 10))
                                            .foregroundStyle(.secondary)
                                            .help(desc)
                                    }
                                }
                                if let p = group.five_hour {
                                    window("5 ชั่วโมง", p)
                                }
                                if let s = group.weekly {
                                    window("สัปดาห์", s)
                                }
                            }
                        }
                    }
                } else {
                    if let p = rl.primary { window("5 ชั่วโมง", p) }
                    if let s = rl.secondary { window("สัปดาห์", s) }
                }
            } else if let note = account.quota_note {
                HStack(spacing: 6) {
                    Image(systemName: "questionmark.circle").foregroundStyle(.secondary)
                    Text(note).font(.caption).foregroundStyle(.secondary)
                }

            } else if let hit = account.hit, account.limited {
                HStack(spacing: 6) {
                    Image(systemName: "hourglass").foregroundStyle(.red)
                    Text("ติดลิมิต" + (hit.resets.map { " · รีเซ็ต \($0)" } ?? "")).font(.caption)
                }
            } else if account.ready {
                Text("ยังไม่ติดลิมิต").font(.caption).foregroundStyle(.secondary)
            } else {
                Text(installed ? "ยังไม่ได้ login" : "ยังไม่ได้ติดตั้ง ดูที่หน้า Agent และโมเดล").font(.caption).foregroundStyle(.secondary)
            }
        }
        .padding(.vertical, 4)
    }

    private func window(_ label: String, _ w: Engine.UsageWindow) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack {
                Text(label).font(.caption)
                Spacer()
                Text("\(Int(w.used_percent))%").font(.caption.monospacedDigit().weight(.semibold))
                Text(resetLabelText(w)).font(.caption2).foregroundStyle(.secondary)
            }
            UsageBar(fraction: w.used_percent / 100)
        }
    }

    private func resetLabelText(_ w: Engine.UsageWindow) -> String {
        if let unix = w.resets_at {
            return resetText(unix)
        }
        if let raw = w.resets_label, !raw.isEmpty {
            if let idx = raw.range(of: "fully refresh in ") {
                return "รีเซ็ตใน " + String(raw[idx.upperBound...])
            }
            return raw.hasPrefix("รีเซ็ต") ? raw : ("รีเซ็ต " + raw)
        }
        return ""
    }
}

// MARK: agents & models

struct AgentsSettings: View {
    @EnvironmentObject var engine: Engine

    var body: some View {
        ForEach(engine.agents) { a in
            SettingsGroup(title: a.label) {
                SettingsRow(title: a.stateText, detail: a.ready ? nil : a.detail) {
                    if a.auth == "needs_login" || engine.logins[a.id] != nil {
                        LoginControl(agent: a.id, terminal: a.hint)
                    } else if !a.ready {
                        // A fresh Mac: Node.js or Homebrew comes first, then the CLI.
                        Button(a.missing_tool == "npm" ? "ติดตั้ง Node.js ก่อน"
                               : a.missing_tool == "brew" ? "ติดตั้ง Homebrew ก่อน" : "เริ่มติดตั้ง") {
                            engine.runLoginCommand(a.hint)
                        }
                        .help("เปิด Terminal พร้อมคำสั่ง \(a.hint)")
                    }
                }
                SettingsRow(title: "โมเดล", detail: a.baseModels.map(\.label).joined(separator: " · ")) { EmptyView() }
                if let v = engine.providerVersions[a.id] {
                    if let have = v.cli_version {
                        SettingsRow(title: "โปรแกรม \(a.label)",
                                    detail: v.cli_update_available ? "\(have) · มีเวอร์ชันใหม่ \(v.cli_latest ?? "")" : have) {
                            if v.cli_update_available {
                                Button("อัปเดต") { engine.updateProviderCLI(a.id) }
                                    .help("เปิด Terminal พร้อมคำสั่ง \(v.cli_update_command)")
                            }
                        }
                    }
                    if let have = v.bridge_version {
                        SettingsRow(title: "ตัวเชื่อม ACP",
                                    detail: v.bridge_update_available ? "\(have) · มีเวอร์ชันใหม่ \(v.bridge_latest ?? "")" : have) {
                            if engine.updatingBridge.contains(a.id) {
                                ProgressView().controlSize(.small)
                            } else if v.bridge_update_available {
                                Button("อัปเดต") { engine.updateBridge(a.id) }
                            }
                        }
                    }
                }
            }
        }
        .onAppear { engine.loadProviderVersions() }
        SettingsGroup(title: "รายชื่อโมเดล") {
            SettingsRow(title: "ถามรายชื่อล่าสุดจาก agent ทุกตัว") {
                HStack(spacing: 8) {
                    if engine.refreshingModels { ProgressView().controlSize(.small) }
                    Button("ตรวจใหม่") { engine.refreshModels(force: true) }.disabled(engine.refreshingModels)
                }
            }
        }
    }
}

// MARK: skills

struct SkillsSettings: View {
    @EnvironmentObject var engine: Engine
    let workspace: String
    @State private var query = ""

    /// The description, then the script badge and the first findings (the
    /// scan itself is Rust's: crates/chorus-core/src/skill_scan.rs).
    private func skillDetail(_ sk: Engine.SkillInfo) -> String {
        guard let badge = sk.badge else { return sk.description }
        var lines = [sk.description, "⚠︎ \(badge)"]
        for f in (sk.findings ?? []).prefix(3) {
            lines.append("\(f.label): \(f.file):\(f.line) — \(f.text)")
        }
        if let n = sk.findings?.count, n > 3 { lines.append("…และอีก \(n - 3) จุด · เปิดไฟล์เพื่อดูทั้งหมด") }
        return lines.joined(separator: "\n")
    }

    private func openSkillsFolder() {
        let dir = URL(fileURLWithPath: workspace).appendingPathComponent(".chorus/skills", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        NSWorkspace.shared.open(dir)
    }

    var body: some View {
        let q = query.trimmingCharacters(in: .whitespaces)
        let shown = engine.skills.filter {
            q.isEmpty || $0.name.localizedCaseInsensitiveContains(q) || $0.description.localizedCaseInsensitiveContains(q)
        }
        let titles = [
            "chorus": "ใช้ได้กับทุก agent",
            "project": "โปรเจกต์นี้",
            "agents": "ของเครื่องนี้ ใช้ร่วมกัน",
            "user": "เฉพาะ Claude",
            "codex": "เฉพาะ Codex",
            "gemini": "เฉพาะ Antigravity",
        ]
        if engine.skills.count > 5 {
            TextField("ค้นหา", text: $query, prompt: Text("ค้นหา skill")).labelsHidden().textFieldStyle(.roundedBorder)
        }
        ForEach(["chorus", "project", "agents", "user", "codex", "gemini"], id: \.self) { src in
            let group = shown.filter { $0.source == src }
            if !group.isEmpty {
                SettingsGroup(title: titles[src] ?? src) {
                    ForEach(group) { sk in
                        SettingsRow(title: sk.name, detail: skillDetail(sk)) {
                            Button { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: sk.path)]) } label: {
                                Image(systemName: "folder")
                            }
                            .buttonStyle(.borderless)
                            .help("แสดงใน Finder")
                            .accessibilityLabel("แสดง \(sk.name) ใน Finder")
                        }
                    }
                }
            }
        }
        if shown.isEmpty {
            SettingsRow(title: q.isEmpty ? "ยังไม่มี skill" : "ไม่เจอ “\(q)”",
                        detail: q.isEmpty ? "วางไว้ที่ .chorus/skills/<ชื่อ>/SKILL.md ในโปรเจกต์ แล้วทุก agent จะใช้ร่วมกัน" : nil) {
                if q.isEmpty, !workspace.isEmpty { Button("เปิดโฟลเดอร์") { openSkillsFolder() } }
            }
        }
    }
}

// MARK: Orchestra

/// Which model leads, and the caps Rust enforces.
struct OrchestrationSettings: View {
    let workspace: String
    @EnvironmentObject var engine: Engine

    @AppStorage(SettingsKey.orchestratorModel) private var orchestrator = ""
    @AppStorage(SettingsKey.orchestratorBackup) private var backup = ""
    @AppStorage(SettingsKey.orchestraConcurrency) private var concurrency = 3
    @AppStorage(SettingsKey.orchestraMaxChildren) private var maxChildren = 10
    @AppStorage(SettingsKey.orchestraMaxMinutes) private var maxMinutes = 30
    @State private var showRoles = false

    var body: some View {
        SettingsGroup(title: "โมเดลหลัก") {
            SettingsRow(title: "ตัวที่วางแผนและแจกงาน", detail: "ไม่แก้ไฟล์เอง") {
                modelPicker("ตัวที่วางแผนและแจกงาน", selection: $orchestrator, automatic: "อัตโนมัติ (Claude Opus 5.5)")
            }
            RowDivider()
            SettingsRow(title: "ตัวสำรอง", detail: "ใช้เมื่อตัวแรกติดลิมิต") {
                modelPicker("ตัวสำรอง", selection: $backup, automatic: "อัตโนมัติ (ตัวเก่งสุดของเจ้าอื่น)")
            }
        }
        SettingsGroup(title: "ขีดจำกัด") {
            SettingsRow(title: "ทำงานพร้อมกัน") {
                Stepper("\(concurrency) ตัว", value: $concurrency, in: 1...8)
            }
            RowDivider()
            SettingsRow(title: "agent ย่อยต่อหนึ่งงาน") {
                Stepper("\(maxChildren) ตัว", value: $maxChildren, in: 1...50)
            }
            RowDivider()
            SettingsRow(title: "เวลาสูงสุด", detail: "ครบแล้วหยุดถามคุณก่อน งานไม่หาย") {
                Stepper("\(maxMinutes) นาที", value: $maxMinutes, in: 5...240, step: 5)
            }
        }
        SettingsGroup(title: "บทบาทของ agent ย่อย") {
            if !workspace.isEmpty {
                RoleLibrary(workspace: workspace)
            } else {
                Text("เปิดโปรเจกต์ก่อน แล้วค่อยจัดการบทบาท").font(.caption).foregroundStyle(.secondary)
            }
        }
    }

    private func modelPicker(_ label: String, selection: Binding<String>, automatic: String) -> some View {
        Picker(label, selection: selection) {
            Text(automatic).tag("")
            ForEach(engine.knownBaseModels(keeping: selection.wrappedValue), id: \.id) { m in
                Text(m.label).tag(m.id)
            }
        }
        .labelsHidden()
        .frame(maxWidth: 250)
    }
}

// MARK: - Learned Routes Sheet

struct LearnedRoutesSheet: View {
    @EnvironmentObject var engine: Engine
    @Environment(\.dismiss) private var dismiss
    let workspace: String

    @State private var search = ""
    @State private var filterAgent = "all"
    @State private var showClearConfirm = false
    @State private var copiedId: Int64? = nil

    private var filteredRoutes: [Engine.LearnedRoute] {
        var list = engine.learnedRoutes
        if filterAgent != "all" {
            list = list.filter { $0.chosen_agent.lowercased() == filterAgent.lowercased() }
        }
        let q = search.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if !q.isEmpty {
            list = list.filter {
                $0.prompt.lowercased().contains(q) ||
                $0.chosen_model.lowercased().contains(q) ||
                $0.chosen_agent.lowercased().contains(q) ||
                $0.reason.lowercased().contains(q)
            }
        }
        return list
    }

    private func agentColor(_ agent: String) -> Color {
        switch agent.lowercased() {
        case "claude": return .orange
        case "codex": return .green
        case "antigravity": return .blue
        case "gemini": return .purple
        default: return .secondary
        }
    }

    private func formatDate(_ ms: Int64) -> String {
        guard ms > 0 else { return "เมื่อสักครู่" }
        let d = Date(timeIntervalSince1970: TimeInterval(ms) / 1000.0)
        let f = DateFormatter()
        f.locale = Locale(identifier: "th_TH")
        if Calendar.current.isDateInToday(d) {
            f.dateFormat = "วันนี้ HH:mm"
        } else if Calendar.current.isDateInYesterday(d) {
            f.dateFormat = "เมื่อวาน HH:mm"
        } else {
            f.dateFormat = "d MMM yyyy HH:mm"
        }
        return f.string(from: d)
    }

    var body: some View {
        VStack(spacing: 0) {
            // Header
            HStack(alignment: .top, spacing: 14) {
                ZStack {
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .fill(Color.purple.opacity(0.15))
                        .frame(width: 44, height: 44)
                    Image(systemName: "brain.head.profile")
                        .font(.system(size: 22, weight: .semibold))
                        .foregroundStyle(.purple)
                }
                VStack(alignment: .leading, spacing: 3) {
                    Text("จำจากที่คุณเคยเลือก")
                        .font(.headline)
                    Text("งานแบบเดียวกันครั้งหน้า Chorus จะเลือกตามนี้")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 12)
                Button("เสร็จ") { dismiss() }
                    .keyboardShortcut(.defaultAction)
            }
            .padding(18)
            .background(Color.primary.opacity(0.02))

            Divider()

            // Filter bar
            HStack(spacing: 12) {
                HStack(spacing: 6) {
                    Image(systemName: "magnifyingglass")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    TextField("ค้นหาจากข้อความงาน, โมเดล, หรือเหตุผล...", text: $search)
                        .textFieldStyle(.plain)
                        .font(.callout)
                    if !search.isEmpty {
                        Button {
                            search = ""
                        } label: {
                            Image(systemName: "xmark.circle.fill")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        .buttonStyle(.borderless)
                    }
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 8, style: .continuous))

                Picker("", selection: $filterAgent) {
                    Text("agent ทั้งหมด").tag("all")
                    Text("Claude").tag("claude")
                    Text("Codex").tag("codex")
                    Text("Antigravity").tag("antigravity")
                }
                .labelsHidden()
                .frame(width: 140)

                Spacer(minLength: 4)

                if !engine.learnedRoutes.isEmpty {
                    Button {
                        exportLearnedRoutes()
                    } label: {
                        Label("ส่งออก JSON", systemImage: "square.and.arrow.up")
                            .font(.caption)
                    }
                    .buttonStyle(.bordered)

                    Button(role: .destructive) {
                        showClearConfirm = true
                    } label: {
                        Label("ล้างทั้งหมด", systemImage: "trash")
                            .font(.caption)
                    }
                    .buttonStyle(.bordered)
                    .tint(.red)
                }
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 10)
            .background(Color.primary.opacity(0.01))

            Divider()

            // List of items or empty state
            if engine.isLoadingLearnedRoutes {
                VStack(spacing: 12) {
                    ProgressView()
                    Text("กำลังโหลดประวัติการเรียนรู้...").font(.caption).foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if filteredRoutes.isEmpty {
                VStack(spacing: 14) {
                    Image(systemName: search.isEmpty ? "sparkles" : "magnifyingglass")
                        .font(.system(size: 38))
                        .foregroundStyle(.tertiary)
                    Text(search.isEmpty ? "ยังไม่มี" : "ไม่พบรายการที่ตรงกับ \"\(search)\"")
                        .font(.callout.weight(.medium))
                    Text(search.isEmpty
                         ? "เมื่อคุณเปลี่ยนโมเดลที่ Chorus เลือกให้ จะจำไว้ตรงนี้"
                         : "ลองเปลี่ยนคำค้นหาหรือเลือกดู agent ทั้งหมด")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                        .frame(maxWidth: 380)
                }
                .padding(32)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollView {
                    LazyVStack(spacing: 10) {
                        HStack {
                            Text("พบ \(filteredRoutes.count) รายการ")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(.secondary)
                            Spacer()
                        }
                        .padding(.horizontal, 4)

                        ForEach(filteredRoutes) { route in
                            LearnedRouteCard(route: route,
                                             agentColor: agentColor(route.chosen_agent),
                                             formattedDate: formatDate(route.created_ms),
                                             isCopied: copiedId == route.id) {
                                NSPasteboard.general.clearContents()
                                NSPasteboard.general.setString(route.prompt, forType: .string)
                                copiedId = route.id
                                DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) {
                                    if copiedId == route.id { copiedId = nil }
                                }
                            }
                        }
                    }
                    .padding(18)
                }
            }
        }
        .frame(minWidth: 640, idealWidth: 700, minHeight: 480, idealHeight: 540)
        .confirmationDialog(
            "ล้างที่จำไว้ทั้งหมด?",
            isPresented: $showClearConfirm,
            titleVisibility: .visible
        ) {
            Button("ล้างประวัติทั้งหมด", role: .destructive) {
                engine.clearLearnedRoutes(workspace: workspace)
            }
            Button("ยกเลิก", role: .cancel) {}
        } message: {
            Text("Chorus จะเริ่มจำใหม่จากครั้งถัดไป กู้คืนไม่ได้")
        }
    }

    private func exportLearnedRoutes() {
        let panel = NSSavePanel()
        panel.title = "ส่งออกประวัติการเรียนรู้ Auto Router"
        let dateStr = ISO8601DateFormatter().string(from: Date()).prefix(10)
        panel.nameFieldStringValue = "router-overrides-\(dateStr).json"
        panel.allowedContentTypes = [.json]
        panel.canCreateDirectories = true
        panel.begin { response in
            guard response == .OK, let url = panel.url else { return }
            struct ExportPayload: Encodable {
                struct EvalCase: Encodable {
                    let language: String
                    let text: String
                    let kind: String
                    let level: String
                    let expected: String
                    let reason: String
                }
                let exported_at: String
                let workspace: String
                let total_records: Int
                let records: [Engine.LearnedRoute]
                let eval_cases: [EvalCase]
            }

            let evalCases: [ExportPayload.EvalCase] = engine.learnedRoutes.map { r in
                let isThai = r.prompt.unicodeScalars.contains { $0.value >= 0x0E00 && $0.value <= 0x0E7F }
                return ExportPayload.EvalCase(
                    language: isThai ? "th" : "en",
                    text: r.prompt,
                    kind: r.prompt.count > 200 ? "think" : "do",
                    level: "moderate",
                    expected: "\(r.chosen_agent):\(r.chosen_model)",
                    reason: r.reason
                )
            }

            let payload = ExportPayload(
                exported_at: ISO8601DateFormatter().string(from: Date()),
                workspace: workspace,
                total_records: engine.learnedRoutes.count,
                records: engine.learnedRoutes,
                eval_cases: evalCases
            )

            let encoder = JSONEncoder()
            encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
            if let data = try? encoder.encode(payload) {
                try? data.write(to: url, options: .atomic)
            }
        }
    }
}

struct LearnedRouteCard: View {
    let route: Engine.LearnedRoute
    let agentColor: Color
    let formattedDate: String
    let isCopied: Bool
    let onCopy: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                // Agent badge
                HStack(spacing: 4) {
                    Circle().fill(agentColor).frame(width: 7, height: 7)
                    Text(route.chosen_agent.capitalized)
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(agentColor)
                }
                .padding(.horizontal, 7).padding(.vertical, 3)
                .background(agentColor.opacity(0.12), in: Capsule())

                // Model badge
                HStack(spacing: 3) {
                    Image(systemName: "cpu")
                        .font(.system(size: 9))
                    Text(route.chosen_model)
                        .font(.caption.monospaced())
                }
                .foregroundStyle(.secondary)
                .padding(.horizontal, 7).padding(.vertical, 3)
                .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 5, style: .continuous))

                Spacer()

                Text(formattedDate)
                    .font(.caption2)
                    .foregroundStyle(.tertiary)

                Button {
                    onCopy()
                } label: {
                    Image(systemName: isCopied ? "checkmark" : "doc.on.doc")
                        .font(.caption)
                        .foregroundStyle(isCopied ? .green : .secondary)
                }
                .buttonStyle(.borderless)
                .help("คัดลอกข้อความ")
            }

            // Prompt preview
            VStack(alignment: .leading, spacing: 3) {
                Text(route.prompt)
                    .font(.callout)
                    .foregroundStyle(.primary)
                    .lineLimit(4)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(10)
            .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 6, style: .continuous))

            // Reason
            if !route.reason.isEmpty {
                HStack(alignment: .top, spacing: 6) {
                    Image(systemName: "lightbulb.fill")
                        .font(.caption)
                        .foregroundStyle(.yellow)
                        .padding(.top, 1)
                    Text(route.reason)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
        }
        .padding(12)
        .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .stroke(Color.primary.opacity(0.08), lineWidth: 1)
        )
    }
}


/// Installable tree-sitter grammars. Drawing only: what a grammar is, where
/// it comes from and how it installs all live in `grammars.rs`.
struct LanguagesSettings: View {
    @EnvironmentObject private var engine: Engine
    @State private var query = ""

    var body: some View {
        let shown = engine.grammars.filter {
            query.isEmpty || $0.label.localizedCaseInsensitiveContains(query) || $0.extensions.contains(query.lowercased())
        }
        let installed = shown.filter(\.installed)
        let available = shown.filter { !$0.installed }
        TextField("ค้นหาภาษา", text: $query, prompt: Text("ค้นหาภาษาหรือนามสกุลไฟล์")).labelsHidden().textFieldStyle(.roundedBorder)
        if let e = engine.grammarError {
            Label(e, systemImage: "exclamationmark.triangle.fill")
                .font(.callout).foregroundStyle(.orange)
                .textSelection(.enabled)
        }
        SettingsGroup(title: "ติดตั้งแล้ว (\(installed.count))",
                      footer: "ภาษาที่ไม่ได้ติดตั้งยังมีสีแบบพื้นฐาน") {
            if installed.isEmpty {
                SettingsRow(title: "ยังไม่มี", detail: "กดติดตั้งจากรายการด้านล่าง") { EmptyView() }
            }
            ForEach(Array(installed.enumerated()), id: \.element.id) { i, g in
                if i > 0 { RowDivider() }
                row(g)
            }
        }
        SettingsGroup(title: "ติดตั้งได้ (\(available.count))",
                      footer: "ดาวน์โหลดจาก GitHub แล้วสร้างในเครื่องนี้ · ต้องมี Command Line Tools ของ Apple") {
            ForEach(Array(available.enumerated()), id: \.element.id) { i, g in
                if i > 0 { RowDivider() }
                row(g)
            }
        }
        .onAppear { engine.loadGrammars() }
    }

    private func row(_ g: Engine.GrammarRow) -> some View {
        SettingsRow(title: g.label, detail: g.extensions.map { ".\($0)" }.joined(separator: " ")) {
            HStack(spacing: 8) {
                Link(destination: URL(string: g.source)!) {
                    Image(systemName: "arrow.up.right.square")
                }
                .help("เปิดหน้าโครงการบน GitHub")
                .accessibilityLabel("เปิดหน้าโครงการของ \(g.label)")
                if engine.grammarWorking.contains(g.id) {
                    ProgressView().controlSize(.small)
                    Text(g.installed ? "กำลังลบ…" : "กำลังติดตั้ง…").font(.caption).foregroundStyle(.secondary)
                } else if g.installed {
                    Button("ลบ", role: .destructive) { engine.grammarAction(g.id, "remove") }
                } else {
                    Button("ติดตั้ง") { engine.grammarAction(g.id, "install") }
                }
            }
        }
    }
}
