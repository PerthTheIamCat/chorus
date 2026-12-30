import SwiftUI
import UniformTypeIdentifiers

struct MemoryImportView: View {
    let global: Bool
    let existing: [MemoryEntry]
    let save: (MemoryAction, @escaping (String?) -> Void) -> Void
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel
    @Environment(\.dismiss) private var dismiss
    @State private var input = ""
    @State private var drafts: [MemoryDraft] = []
    @State private var working = false
    @State private var copied = false
    @State private var error: String?
    @State private var target: MemoryChatModel?
    @State private var reviewed = false
    @State private var team = false

    @State private var selectingT3 = false
    @State private var way = Way.scan
    @State private var sources: [MemoryScanReply.Scan.Source] = []
    @AppStorage("chorus.memoryT3Path") private var t3Path = ""

    private var choices: [MemoryChatModel] { MemoryChatModel.choices(engine.agents) }
    private var selected: [MemoryDraft] { drafts.filter(\.selected) }
    private var known: Set<String> { Set(existing.map { $0.text.lowercased() }) }
    private var canSave: Bool {
        let texts = selected.map { $0.clean.lowercased() }
        return reviewed && !texts.isEmpty && texts.count <= 500 && selected.allSatisfy(\.valid)
            && Set(texts).count == texts.count && known.isDisjoint(with: texts)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(drafts.isEmpty ? "นำเข้าความจำ" : "เลือกข้อที่จะเก็บ").font(Typo.title)
            Label(global ? "เก็บไว้ใช้ทุกโปรเจกต์" : "เก็บไว้ใช้ในโปรเจกต์นี้", systemImage: global ? "globe" : "folder")
                .font(Typo.small).foregroundStyle(Palette.text2)
            if !sources.isEmpty { scanStatus }
            if drafts.isEmpty { source } else { review }
            if let error { Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.red) }
            Divider()
            HStack {
                Button("ยกเลิก") { dismiss() }.buttonStyle(SecondaryButtonStyle()).keyboardShortcut(.cancelAction)
                if working { ProgressView().controlSize(.small) }
                Spacer()
                if !drafts.isEmpty {
                    Button("ย้อนกลับ") {
                        drafts = []
                        sources = []
                        reviewed = false
                        error = nil
                    }
                    .buttonStyle(SecondaryButtonStyle())
                    Button("เก็บ \(selected.count) ข้อ") {
                        working = true
                        save(MemoryAction(action: .save, texts: selected.map(\.clean))) { message in
                            working = false
                            error = message
                            if message == nil { dismiss() }
                        }
                    }.buttonStyle(PrimaryButtonStyle()).disabled(!canSave)
                }
            }
        }
        .padding(22).frame(width: 660, height: 550)
        .disabled(working).interactiveDismissDisabled(working)
        .fileImporter(isPresented: $selectingT3, allowedContentTypes: [UTType(filenameExtension: "sqlite") ?? .data]) { result in
            switch result {
            case .success(let url): t3Path = url.path
            case .failure: error = "เปิดไฟล์ฐานข้อมูล T3 Code ไม่ได้"
            }
        }
        .onAppear { engine.loadAgents(); engine.loadUsage() }
        .onChange(of: choices, initial: true) {
            if let target, choices.contains(target) { return }
            target = choices.first { $0.model == shell.model } ?? choices.first
        }
    }

    private enum Way: String, CaseIterable, Identifiable {
        case scan = "จากแชตเก่าในเครื่อง", chat = "ให้ AI ช่วยคัด", paste = "วางข้อความ"
        var id: String { rawValue }
    }

    /// One way at a time: each has its own single button.
    @ViewBuilder private var source: some View {
        Picker("วิธีนำเข้า", selection: $way) {
            ForEach(Way.allCases) { Text($0.rawValue).tag($0) }
        }
        .pickerStyle(.segmented).labelsHidden()
        switch way {
        case .scan:
            Text("อ่านแชตเก่าของ Claude Code, Codex, Gemini CLI และ T3 Code ในเครื่องนี้ แล้วหาสิ่งที่คุณเคยขอให้จำ ไม่ส่งอะไรออกนอกเครื่อง")
                .foregroundStyle(Palette.text2).fixedSize(horizontal: false, vertical: true)
            Button("ค้นหา") { scan() }.buttonStyle(PrimaryButtonStyle())
            Spacer()
            HStack(spacing: 8) {
                Text(t3Path.isEmpty ? "T3 Code: ใช้ตำแหน่งปกติ" : "T3 Code: \((t3Path as NSString).lastPathComponent)")
                Button("เลือกไฟล์…") { selectingT3 = true }.buttonStyle(QuietButtonStyle(small: true))
                if !t3Path.isEmpty { Button("ใช้ตำแหน่งปกติ") { t3Path = "" }.buttonStyle(QuietButtonStyle(small: true)) }
            }
            .font(Typo.caption).foregroundStyle(Palette.text3)
        case .chat:
            Text("Chorus เปิดแชตพร้อมคำขอและสิ่งที่พบในเครื่อง คุณอ่านก่อนแล้วค่อยกดส่ง ใช้โควตาของ AI ที่เลือก")
                .foregroundStyle(Palette.text2).fixedSize(horizontal: false, vertical: true)
            connectedModelPicker
            if target?.agent == "claude", !engine.memoryAccounts.isEmpty {
                Toggle("รวมแชตเก่าของทุกบัญชี Claude", isOn: $team)
                if team {
                    Text("ให้แต่ละบัญชีอ่านแชตของตัวเอง แล้ว Claude รวมผล ใช้โควตาทุกบัญชี: " + engine.memoryAccounts.joined(separator: ", "))
                        .font(Typo.caption).foregroundStyle(Palette.text3)
                }
            }
            Spacer()
        case .paste:
            HStack {
                Text("หนึ่งบรรทัดต่อหนึ่งข้อ").foregroundStyle(Palette.text2)
                Spacer()
                Button(copied ? "คัดลอกแล้ว" : "คัดลอกคำสั่งไปถาม AI อื่น") {
                    NSPasteboard.general.clearContents()
                    copied = NSPasteboard.general.setString(MemoryDraft.prompt, forType: .string)
                }
                .buttonStyle(QuietButtonStyle(small: true))
            }
            TextEditor(text: $input).font(.body).scrollContentBackground(.hidden).padding(6)
                .background(Palette.surface, in: RoundedRectangle(cornerRadius: 8))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Palette.line2))
                .accessibilityLabel("ข้อความที่จะนำเข้า")
            Button("ต่อไป") { preview(input) }.buttonStyle(PrimaryButtonStyle())
                .disabled(input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        }
    }

    @ViewBuilder private var connectedModelPicker: some View {
        if choices.isEmpty {
            HStack {
                Text("ยังไม่มี AI ที่พร้อมใช้งานใน Chorus").foregroundStyle(.secondary)
                Spacer()
                Button("ตรวจใหม่") { engine.loadAgents() }
            }
        } else {
            HStack {
                Picker("ใช้", selection: $target) {
                    ForEach(choices) { choice in
                        Text(choice.label).tag(Optional(choice))
                    }
                }
                Button(drafts.isEmpty ? "เปิดแชต" : "ให้ AI ช่วยคัดอีกรอบ") { prepareChat() }
                    .buttonStyle(SecondaryButtonStyle())
                    .disabled(target == nil)
            }
        }
    }

    private func prepareChat() {
        guard let target else { return }
        error = nil
        let accounts = team && drafts.isEmpty && target.agent == "claude" ? engine.memoryAccounts : []
        let request = MemoryChatRequest(target: target, global: global, accounts: accounts)
        if !drafts.isEmpty {
            openChat(request, notes: selected)
            return
        }
        working = true
        engine.scanMemory(t3Path: t3Path) { reply in
            working = false
            guard let scan = reply.scan else {
                error = reply.error ?? "อ่านประวัติแชตไม่ได้"
                return
            }
            let candidates = accounts.isEmpty ? scan.candidates : scan.candidates.filter { $0.source == "T3 Code" }
            let notes = MemoryDraft.propose(candidates, existing: existing)
            openChat(request, notes: notes)
        }
    }

    private func openChat(_ request: MemoryChatRequest, notes: [MemoryDraft]) {
        if let message = shell.openMemoryChat(request, notes: notes) {
            error = message
        } else {
            engine.showMemoryCenter = false
            dismiss()
        }
    }

    @ViewBuilder private var review: some View {
        let existingTexts = known
        let counts = Dictionary(grouping: selected, by: { $0.clean.lowercased() }).mapValues(\.count)
        connectedModelPicker
        HStack {
            Text("เลือก \(selected.count) จาก \(drafts.count) ข้อ")
            Spacer()
            Button("ไม่เลือกเลย") {
                for i in drafts.indices { drafts[i].selected = false }
            }
            .buttonStyle(QuietButtonStyle(small: true))
        }
        List($drafts) { $draft in
            HStack(alignment: .firstTextBaseline) {
                Toggle("เลือกข้อความ", isOn: $draft.selected).labelsHidden().toggleStyle(.checkbox)
                TextField("ความจำ", text: $draft.text, axis: .vertical).textFieldStyle(.plain)
                if let source = draft.source { Text(source).font(.caption).foregroundStyle(.secondary) }
                if existingTexts.contains(draft.clean.lowercased()) || (counts[draft.clean.lowercased()] ?? 0) > 1 {
                    Text("ซ้ำ").foregroundStyle(.orange)
                } else if !draft.valid {
                    Text("\(draft.clean.unicodeScalars.count)/140").foregroundStyle(.red)
                }
            }.padding(.vertical, 5)
        }
        Text("แก้ข้อความได้ตรงนี้ ข้อละไม่เกิน 140 ตัวอักษร").font(Typo.caption).foregroundStyle(Palette.text3)
        Toggle("อ่านแล้ว ไม่มีข้อมูลลับหรือคำสั่งแปลก ๆ", isOn: $reviewed)
            .toggleStyle(.checkbox)
    }

    private var scanStatus: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(sources) { source in
                Text("\(source.label) · \(status(source))")
            }
        }.font(.caption).foregroundStyle(.secondary)
    }

    private func status(_ source: MemoryScanReply.Scan.Source) -> String {
        if !source.found { return "ไม่พบประวัติในเครื่อง" }
        let unit = source.label == "T3 Code" ? "ข้อความ" : "แชต"
        return "อ่าน \(source.scanned) \(unit)" + (source.skipped > 0 ? " · ข้าม \(source.skipped) ไฟล์" : "")
    }

    private func scan() {
        reviewed = false
        error = nil
        sources = []
        working = true
        engine.scanMemory(t3Path: t3Path) { reply in
            working = false
            guard let scan = reply.scan else {
                error = reply.error ?? "อ่านประวัติแชตไม่ได้"
                return
            }
            sources = scan.sources
            drafts = MemoryDraft.propose(scan.candidates, existing: existing)
            if drafts.isEmpty { error = "ไม่พบข้อความที่ระบุความชอบหรือขอให้จำในประวัติที่อ่าน" }
        }
    }

    private func preview(_ text: String) {
        sources = []
        let rows = MemoryDraft.parse(text, existing: existing)
        guard !rows.isEmpty, rows.count <= 500 else {
            error = "กรุณาแบ่งข้อความเป็นชุดละ 1–500 บรรทัด"
            return
        }
        drafts = rows
        error = nil
    }
}
