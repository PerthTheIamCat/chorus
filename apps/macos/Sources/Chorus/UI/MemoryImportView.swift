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
            Text(drafts.isEmpty ? "นำเข้าความจำจาก AI" : "ตรวจทานก่อนบันทึก").font(.title2.bold())
            Label(global ? "ทุกโปรเจกต์ · AI ทุกค่ายที่ใช้ใน Chorus" : "เฉพาะที่นี่ · AI ทุกค่ายที่คุยในโปรเจกต์นี้",
                  systemImage: global ? "globe" : "folder")
            if !sources.isEmpty { scanStatus }
            if drafts.isEmpty { source } else { review }
            if let error { Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.red) }
            Divider()
            HStack {
                Button("ยกเลิก") { dismiss() }.keyboardShortcut(.cancelAction)
                if working { ProgressView().controlSize(.small) }
                Spacer()
                if drafts.isEmpty {
                    Button("แยกตามบรรทัด") { preview(input) }
                        .buttonStyle(.borderedProminent)
                        .disabled(input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                } else {
                    Button("กลับไปเลือกแหล่งข้อมูล") {
                        drafts = []
                        sources = []
                        reviewed = false
                        error = nil
                    }
                    Button("บันทึก \(selected.count) รายการ") {
                        working = true
                        save(MemoryAction(action: .save, texts: selected.map(\.clean))) { message in
                            working = false
                            error = message
                            if message == nil { dismiss() }
                        }
                    }.buttonStyle(.borderedProminent).disabled(!canSave)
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

    @ViewBuilder private var source: some View {
        HStack {
            Button("ดึงจากทุกแอปที่รองรับ", systemImage: "arrow.clockwise") { scan() }
                .buttonStyle(.borderedProminent)
            Spacer()
            Menu("T3 Code") {
                Button("เลือกไฟล์ฐานข้อมูล…") { selectingT3 = true }
                if !t3Path.isEmpty {
                    Button("กลับไปใช้ตำแหน่งมาตรฐาน") { t3Path = "" }
                }
            }.fixedSize()
        }
        Text("อ่านเฉพาะในเครื่อง · Codex, Claude Code, Gemini CLI และ T3 Code · เก็บเฉพาะข้อที่คุณยืนยัน")
            .font(.callout).foregroundStyle(.secondary)
        Divider()
        connectedModelPicker
        if target?.agent == "claude", !engine.memoryAccounts.isEmpty {
            Toggle("ให้ Claude รวมผลจากแชตเก่าของแต่ละบัญชี", isOn: $team)
            if team {
                Text("ส่งข้อความสั้นที่ผ่านกฎให้บัญชีเจ้าของแชต แล้วส่งข้อเสนอให้ Claude · ใช้โควตาแต่ละบัญชี · " + engine.memoryAccounts.joined(separator: ", "))
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        Text("เลือกโมเดลก่อนเปิดแชต Chorus จะคัดข้อเสนอจากประวัติในเครื่องและกรอกคำขอให้คุณตรวจแล้วกดส่ง")
            .font(.caption).foregroundStyle(.secondary)
        Divider()
        HStack {
            Text("หรือวางข้อเสนอความจำที่มีอยู่")
            Spacer()
            Button(copied ? "คัดลอกแล้ว" : "คัดลอกคำสั่งเดิม", systemImage: "doc.on.doc") {
                NSPasteboard.general.clearContents()
                copied = NSPasteboard.general.setString(MemoryDraft.prompt, forType: .string)
            }
        }
        TextEditor(text: $input).font(.body).padding(6)
            .overlay(RoundedRectangle(cornerRadius: 7).stroke(.secondary.opacity(0.35)))
            .accessibilityLabel("วางข้อเสนอความจำ")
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
                Picker("AI ที่จะดึงความจำ", selection: $target) {
                    ForEach(choices) { choice in
                        Text(choice.label).tag(Optional(choice))
                    }
                }
                Button("เปิดแชตพร้อมคำขอ", systemImage: "bubble.left") { prepareChat() }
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
        if !sources.isEmpty {
            Label("คัดด้วยกฎของ Chorus", systemImage: "line.3.horizontal.decrease")
        }
        connectedModelPicker
        HStack {
            Text("เลือก \(selected.count) จาก \(drafts.count) · สูงสุด 500 ข้อ")
            Spacer()
            Button("ยกเลิกการเลือกทั้งหมด") {
                for i in drafts.indices { drafts[i].selected = false }
            }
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
        Text("แก้ไขได้ทีละบรรทัด · ไม่เกิน 140 ตัวอักษร · ข้ามข้อซ้ำกับรายการที่ใช้งานหรือในคลัง")
            .font(.callout).foregroundStyle(.secondary)
        Toggle("ตรวจแล้วว่าไม่มีข้อมูลลับหรือคำสั่งที่ไม่ต้องการ และยืนยันขอบเขตนี้", isOn: $reviewed)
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
