import SwiftUI

struct MemoryCenterView: View {
    @EnvironmentObject private var engine: Engine
    @Environment(\.dismiss) private var dismiss
    @State private var global = false
    @State private var archived = false
    @State private var query = ""
    @State private var entries: [MemoryEntry] = []
    @State private var undoBatch: [MemoryEntry] = []
    @State private var editor: MemoryEntry?
    @State private var importing = false
    @State private var loading = false
    @State private var failure: String?
    @State private var notice: String?

    private var filtered: [MemoryEntry] {
        entries.filter { $0.archived == archived && (query.isEmpty || $0.text.localizedCaseInsensitiveContains(query)) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Label("ความจำ", systemImage: "brain").font(.title2.bold())
                Spacer()
                Button("เพิ่มเอง", systemImage: "plus") {
                    editor = MemoryEntry(id: 0, text: "", archived: false)
                }
                Button("นำเข้าจาก AI", systemImage: "square.and.arrow.down") { importing = true }
                    .buttonStyle(.borderedProminent)
            }
            Picker("ขอบเขต", selection: $global) {
                if engine.sessionID >= 0 {
                    Text(engine.memoryScope ?? "โฟลเดอร์นี้").tag(false)
                }
                Text("ทุกโปรเจกต์").tag(true)
            }
            .pickerStyle(.segmented).labelsHidden()
            Text(global
                ? "Chorus จะเลือกได้ถึง 6 ข้อต่อครั้งให้ AI ทุกค่ายในทุกโปรเจกต์บน Mac เครื่องนี้"
                : "ใช้เฉพาะที่นี่ · ส่งให้ AI ทุกค่ายที่คุยในโปรเจกต์นี้")
                .font(.callout).foregroundStyle(.secondary)
            HStack {
                TextField("ค้นหาความจำ", text: $query, prompt: Text("ค้นหาความจำ")).textFieldStyle(.roundedBorder)
                Picker("สถานะ", selection: $archived) {
                    Text("ใช้งาน").tag(false)
                    Text("เก็บเข้าคลัง").tag(true)
                }.labelsHidden().frame(width: 130)
                Button("โหลดใหม่", systemImage: "arrow.clockwise") { run(MemoryAction(action: .list)) }
                    .labelStyle(.iconOnly)
            }
            if let failure {
                Label(failure, systemImage: "exclamationmark.triangle").foregroundStyle(.red)
            }
            if let notice {
                HStack {
                    Text(notice)
                    Spacer()
                    if !undoBatch.isEmpty {
                        Button("ย้อนการนำเข้า") { run(MemoryAction(action: .archive, entries: undoBatch)) }
                    }
                }
            }
            if filtered.isEmpty {
                ContentUnavailableView(query.isEmpty ? (archived ? "คลังว่าง" : "ยังไม่มีความจำ") : "ไม่พบความจำ",
                                       systemImage: archived ? "archivebox" : "brain",
                                       description: Text(archived ? "ข้อความก่อนแก้ไขและรายการที่เก็บจะอยู่ที่นี่" : "เพิ่มข้อความสั้น ๆ หรือนำเข้าจาก AI แล้วตรวจทานก่อนบันทึก"))
            } else {
                List(filtered) { entry in
                    HStack(spacing: 12) {
                        Text(entry.text).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                        if archived {
                            Button("กู้คืน") { run(MemoryAction(action: .restore, entry: entry)) }
                        } else {
                            Button("แก้ไข", systemImage: "pencil") { editor = entry }
                                .labelStyle(.iconOnly).help("แก้ไขและเก็บข้อความเดิม")
                            Button("เก็บเข้าคลัง", systemImage: "archivebox") {
                                run(MemoryAction(action: .archive, entries: [entry]))
                            }.labelStyle(.iconOnly).help("หยุดใช้และเก็บเข้าคลัง")
                        }
                    }.buttonStyle(.borderless).padding(.vertical, 6)
                }.listStyle(.inset)
            }
            Divider()
            HStack {
                Text("\(filtered.count) รายการ").foregroundStyle(.secondary)
                if loading { ProgressView().controlSize(.small) }
                Spacer()
                Button("เสร็จสิ้น") { dismiss() }.keyboardShortcut(.cancelAction)
            }
        }
        .padding(22).frame(width: 690, height: 550)
        .disabled(loading)
        .interactiveDismissDisabled(loading)
        .onAppear {
            if engine.sessionID < 0 { global = true }
            else { run(MemoryAction(action: .list)) }
        }
        .onChange(of: global) {
            entries = []
            query = ""
            archived = false
            run(MemoryAction(action: .list))
        }
        .sheet(isPresented: $importing) {
            MemoryImportView(global: global, existing: entries) { action, completion in
                run(action, completion: completion)
            }
        }
        .sheet(item: $editor) { entry in
            MemoryEditor(entry: entry, global: global) { action, completion in
                run(action, completion: completion)
            }
        }
    }

    private func run(_ request: MemoryAction, completion: ((String?) -> Void)? = nil) {
        loading = true
        failure = nil
        engine.manageMemory(request, global: global) { reply in
            loading = false
            guard reply.ok == true, let rows = reply.entries else {
                let message = reply.error ?? "บันทึกไม่ได้ กรุณาลองใหม่"
                if let completion { completion(message) } else { failure = message }
                return
            }
            entries = rows
            undoBatch = []
            notice = nil
            switch request.action {
            case .save, .edit:
                archived = false
                query = ""
                undoBatch = request.action == .save ? reply.added ?? [] : []
                if request.action == .edit {
                    notice = "เก็บข้อความเดิมไว้ในคลังแล้ว"
                } else if undoBatch.isEmpty {
                    notice = "รายการที่เลือกมีอยู่แล้ว"
                } else {
                    notice = "บันทึก \(undoBatch.count) รายการ"
                }
            case .archive: notice = "เก็บเข้าคลังแล้ว · กู้คืนได้จากคลัง"
            case .restore: notice = "กู้คืนแล้ว · ดูได้ในรายการที่ใช้งาน"
            case .list: break
            }
            completion?(nil)
        }
    }
}
