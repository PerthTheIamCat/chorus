import SwiftUI

// A searchable list of sections in three groups on the left, a page with a
// title and a one-line lead on the right. The rows of each page are the
// grouped Forms in Settings.swift (backed by @AppStorage or Rust via Engine).

enum SettingsSection: String, CaseIterable, Identifiable {
    case accounts, agents, routing, orchestration
    case general, asking, skills, integrations, languages
    case safety, apps
    case storage, companion, about
    var id: String { rawValue }

    var title: String {
        switch self {
        case .accounts: "บัญชีและโควตา"
        case .agents: "Agent และโมเดล"
        case .routing: "การเลือกโมเดล"
        case .orchestration: "แบ่งงานหลายตัว"
        case .general: "ทั่วไป"
        case .asking: "ความจำและการถาม"
        case .skills: "Skills"
        case .integrations: "เครื่องมือเสริม (MCP)"
        case .languages: "สีของโค้ด"
        case .safety: "ความปลอดภัย"
        case .apps: "แอปและเบราว์เซอร์"
        case .storage: "พื้นที่และโมเดลในเครื่อง"
        case .companion: "มือถือ"
        case .about: "เกี่ยวกับ"
        }
    }

    var lead: String {
        switch self {
        case .accounts: "มีได้หลายบัญชี ติดลิมิตแล้ว Chorus สลับให้เอง"
        case .agents: "agent ที่ใช้ได้บนเครื่องนี้"
        case .routing: "ใครเลือกโมเดล และทำอย่างไรเมื่อติดลิมิต"
        case .orchestration: "ตัวหนึ่งวางแผน แล้วแจกงานให้ agent ย่อย"
        case .general: "หน้าตา ตัวเลขที่แสดง และสกุลเงิน"
        case .asking: "agent จำอะไรเองได้ และถามคุณเมื่อไหร่"
        case .skills: "เขียนที่เดียว ใช้ได้กับทุก agent"
        case .integrations: "เครื่องมือที่ agent ทุกตัวเรียกใช้ได้"
        case .languages: "ภาษาที่ติดตั้งเพิ่มเพื่อให้โค้ดลงสีละเอียดขึ้น"
        case .safety: "agent แก้ได้เฉพาะในโปรเจกต์ที่เปิดอยู่"
        case .apps: "ให้ agent ใช้แอปอื่นและเบราว์เซอร์ในเครื่องนี้"
        case .storage: "ของที่ติดตั้งเพิ่มและโฟลเดอร์ข้อมูล"
        case .companion: "ดูงาน ตอบคำถาม และส่งข้อความจากมือถือ"
        case .about: ""
        }
    }

    /// Other words people look for a page by.
    private var keywords: String {
        switch self {
        case .accounts: "account login ลิมิต limit quota เปอร์เซ็นต์ ใครรับช่วงเมื่อติดลิมิต"
        case .agents: "claude codex antigravity model ติดตั้ง cli รายชื่อโมเดล ถามรายชื่อล่าสุดจาก agent ทุกตัว"
        case .routing: "auto route router preset ประหยัด เต็มกำลัง สลับ failover แบต ค่าเริ่มต้นของ session ใหม่ ใครเลือกโมเดล เลือกให้แบบไหน เมื่อติดลิมิต สลับบัญชีของเจ้าเดิมก่อน สลับไปเจ้าอื่น เมื่อ Chorus เลือกโมเดล ประหยัดแบต จำจากที่คุณเคยเลือก"
        case .orchestration: "orchestra role บทบาท ขนาน lead โมเดลหลัก ตัวที่วางแผนและแจกงาน ตัวสำรอง ขีดจำกัด ทำงานพร้อมกัน agent ย่อยต่อหนึ่งงาน เวลาสูงสุด บทบาทของ agent ย่อย"
        case .general: "ธีม theme มืด สว่าง dark light ความคิด ค่าใช้จ่าย ราคา บาท usd token cache ความเร็ว พร้อมกัน การทำงานพร้อมกัน session ที่ทำงานพร้อมกัน หน้าตา ตัวเลขใต้ช่องพิมพ์ สกุลเงิน แสดงราคาเป็น อัตราบาท"
        case .asking: "memory บทเรียน เรียนรู้ learn ถาม อัตโนมัติ skill ความจำของ Claude ให้ Claude จดความจำของตัวเองด้วย สิ่งที่ agent อยากจำ การถาม agent ถามคุณเมื่อไหร่ agent ย่อยถามใคร"
        case .skills: "skill"
        case .integrations: "mcp tool catalog homebrew การอัปเดต อัปเดตเครื่องมืออัตโนมัติ"
        case .languages: "syntax highlight ภาษา tree-sitter grammar ติดตั้งแล้ว ติดตั้งได้"
        case .safety: "secret รหัสผ่าน key .env เทสต์ test trust เชื่อถือ spotlight sandbox ความเป็นส่วนตัว โปรเจกต์ที่เชื่อถือ ล็อกเทสต์ ไม่ให้ agent แก้ไฟล์เทสต์ รหัสผ่านและ key ซ่อนไฟล์ .env และไฟล์ key จาก agent ความเป็นส่วนตัว ให้ Spotlight ค้นหา session"
        case .apps: "computer use เมาส์ คีย์บอร์ด chrome browser เบราว์เซอร์ หน้าจอ สิทธิ์ mcp แอปในเครื่องนี้ ให้ agent กดและพิมพ์ในแอป Claude in Chrome"
        case .storage: "disk router qwen ดาวน์โหลด โฟลเดอร์ โมเดลในเครื่อง (ไม่บังคับ) ข้อมูล โฟลเดอร์ข้อมูลของ Chorus ตัวช่วยเลือกโมเดล ตัวย่อบทสนทนา"
        case .companion: "iphone ipad android qr จับคู่ wifi ไวไฟ"
        case .about: "version เวอร์ชัน อัปเดต update changelog มีอะไรใหม่ license ตรวจหาอัปเดต สัญญาอนุญาต ไอคอนไฟล์"
        }
    }

    func matches(_ query: String) -> Bool {
        let q = query.trimmingCharacters(in: .whitespaces)
        return q.isEmpty || [title, lead, keywords].contains { $0.localizedCaseInsensitiveContains(q) }
    }

    var icon: String {
        switch self {
        case .accounts: "person.2"
        case .agents: "cpu"
        case .routing: "wand.and.stars"
        case .orchestration: "point.3.connected.trianglepath.dotted"
        case .general: "gearshape"
        case .asking: "brain"
        case .skills: "book.closed"
        case .integrations: "puzzlepiece.extension"
        case .languages: "chevron.left.forwardslash.chevron.right"
        case .safety: "lock.shield"
        case .apps: "macwindow.on.rectangle"
        case .storage: "internaldrive"
        case .companion: "iphone"
        case .about: "info.circle"
        }
    }

    /// The pages in the list, which are also the ones search may open.
    static var shown: [SettingsSection] { groups.flatMap(\.items) }

    static let groups: [(title: String, items: [SettingsSection])] = [
        ("Agent", [.accounts, .agents, .routing, .orchestration]),
        ("การทำงาน", [.general, .asking, .skills, .integrations, .languages]),
        ("ความปลอดภัย", [.safety, .apps]),
        ("ระบบ", [.companion, .storage, .about]),
    ]
}

struct SettingsRoot: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel
    @AppStorage("chorus.autoCatalogUpdates") private var autoCatalogUpdates = true
    @State private var section: SettingsSection = .accounts
    @State private var query = ""

    var body: some View {
        HStack(spacing: 0) {
            nav.frame(width: 236)
            Hairline(vertical: true)
            VStack(alignment: .leading, spacing: 0) {
                VStack(alignment: .leading, spacing: 6) {
                    Text(section.title).font(Typo.title)
                    if !section.lead.isEmpty {
                        Text(section.lead).font(.system(size: 13.5)).foregroundStyle(Palette.text2)
                    }
                }
                .padding(.horizontal, 40).padding(.top, 32).padding(.bottom, 4)
                .frame(maxWidth: .infinity, alignment: .leading)
                // The grouped Form owns scrolling: nesting it in a ScrollView
                // crashes SwiftUI's section layout (NestedSections, macOS 14+).
                Form { pane(section) }
                    .formStyle(.grouped)
                    .scrollContentBackground(.hidden)
            }
            .background(Palette.window)
        }
        .frame(minWidth: 960, minHeight: 780)
        .tint(Palette.accent)
        .navigationTitle("ตั้งค่า")
        .onAppear {
            engine.loadAgents()
            engine.loadUsage()
            engine.loadSkills(cwd: shell.workspace)
            engine.loadCatalog(project: shell.workspace, automaticUpdates: autoCatalogUpdates)
        }
    }

    private var nav: some View {
        VStack(alignment: .leading, spacing: 2) {
            TextField("ค้นตั้งค่า", text: $query).textFieldStyle(.roundedBorder).padding(.bottom, 6)
            ScrollView {
                VStack(alignment: .leading, spacing: 2) {
                    ForEach(SettingsSection.groups, id: \.title) { g in
                        let items = g.items.filter { $0.matches(query) }
                        if !items.isEmpty {
                            GroupHeader(g.title).padding(.leading, 8).padding(.top, 12).padding(.bottom, 2)
                            ForEach(items) { s in
                                Button { section = s } label: {
                                    Label(s.title, systemImage: s.icon).labelStyle(SettingsNavLabel())
                                }
                                .buttonStyle(RowStyle(selected: section == s))
                            }
                        }
                    }
                    if !SettingsSection.shown.contains(where: { $0.matches(query) }) {
                        Text("ไม่เจอ “\(query)”").font(Typo.caption).foregroundStyle(Palette.text3).padding(8)
                    }
                }
            }
        }
        // One page left: show it without another click.
        .onChange(of: query) { _, q in
            let hits = SettingsSection.shown.filter { $0.matches(q) }
            if !q.isEmpty, let first = hits.first, !hits.contains(section) { section = first }
        }
        .padding(12)
        .background(Palette.sidebar)
    }

    @ViewBuilder
    private func pane(_ s: SettingsSection) -> some View {
        let workspace = shell.workspace
        switch s {
        case .general: GeneralSettings()
        case .accounts: AccountsSettings()
        case .routing: RoutingSettings(workspace: workspace)
        case .orchestration: OrchestrationSettings(workspace: workspace)
        case .asking: AskingSettings(workspace: workspace)
        case .agents: AgentsSettings()
        case .safety: SafetySettings(workspace: workspace)
        case .apps: AppUseSettings()
        case .integrations: integrations(workspace)
        case .skills: SkillsSettings(workspace: workspace)
        case .storage: StorageSettings()
        case .languages: LanguagesSettings()
        case .companion: RemotePairingView()
        case .about: AboutSettings()
        }
    }

    @ViewBuilder
    private func integrations(_ workspace: String) -> some View {
        CatalogView(projectName: workspace.isEmpty ? "" : URL(fileURLWithPath: workspace).lastPathComponent,
                    entries: engine.catalog,
                    automaticUpdates: autoCatalogUpdates,
                    backgroundStatus: engine.catalogBackgroundStatus,
                    actionResult: engine.catalogActionResult,
                    progress: engine.catalogProgress,
                    requestedInstall: engine.requestedInstall,
                    onRequestHandled: { engine.requestedInstall = nil },
                    onLoadPlan: { id, action, done in engine.loadCatalogPlan(project: workspace, id: id, action: action, completion: done) },
                    onAutomaticUpdatesChanged: { value in
                        autoCatalogUpdates = value
                        if value { engine.loadCatalog(project: workspace, automaticUpdates: true) }
                    },
                    onInstall: { engine.catalogAction(project: workspace, id: $0, action: workspace.isEmpty ? "install" : "install_enable") },
                    onUpdate: { engine.catalogAction(project: workspace, id: $0, action: "update") },
                    onRemove: { engine.catalogAction(project: workspace, id: $0, action: "remove") },
                    onProjectEnableChanged: { id, enabled in
                        engine.catalogAction(project: workspace, id: id, action: enabled ? "enable" : "disable")
                    })
        if let error = engine.catalogActionError ?? engine.catalogError {
            Text(error).font(Typo.caption).foregroundStyle(Palette.bad)
        }
    }
}

private struct SettingsNavLabel: LabelStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 8) {
            configuration.icon.font(.system(size: 12)).frame(width: 16)
            configuration.title
        }
    }
}

/// Who takes over when an agent hits its limit, left to right.
struct RelayOrder: View {
    let agents: [Engine.AgentInfo]

    var body: some View {
        HStack(spacing: 8) {
            ForEach(Array(agents.enumerated()), id: \.element.id) { i, a in
                if i > 0 { Image(systemName: "arrow.right").font(.system(size: 10)).foregroundStyle(Palette.text3) }
                HStack(spacing: 8) {
                    ProviderIcon(provider: a.id, size: 13)
                    Text(a.label)
                }
                .font(Typo.small).padding(.horizontal, 12).frame(height: 34)
                .background(Palette.surface, in: RoundedRectangle(cornerRadius: 9))
                .overlay(RoundedRectangle(cornerRadius: 9).strokeBorder(Palette.line2))
            }
            Spacer(minLength: 0)
        }
        .padding(12)
    }
}
