import SwiftUI

struct MemoryEditor: View {
    let entry: MemoryEntry
    let global: Bool
    let save: (MemoryAction, @escaping (String?) -> Void) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var draft = MemoryDraft(text: "", selected: true)
    @State private var saving = false
    @State private var error: String?
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(entry.id == 0 ? "เพิ่มความจำ" : "แก้ไขความจำ").font(.title2.bold())
            Text(global ? "ใช้ร่วมกันทุกโปรเจกต์และทุกค่าย AI บน Mac เครื่องนี้" : "ใช้เฉพาะโปรเจกต์หรือโฟลเดอร์นี้")
            TextField("เช่น ชอบคำตอบสั้น ๆ เป็นภาษาไทย", text: $draft.text, axis: .vertical)
                .lineLimit(2...5).textFieldStyle(.roundedBorder).focused($focused)
            HStack {
                if entry.id != 0 { Text("เก็บข้อความเดิมไว้ในคลังให้กู้คืนได้") }
                Spacer()
                Text("\(draft.clean.unicodeScalars.count)/140")
            }.font(.callout).foregroundStyle(.secondary)
            if let error { Text(error).foregroundStyle(.red) }
            HStack {
                Spacer()
                Button("ยกเลิก") { dismiss() }.keyboardShortcut(.cancelAction)
                Button("บันทึก") {
                    saving = true
                    let request = entry.id == 0 ? MemoryAction(action: .save, texts: [draft.clean])
                        : MemoryAction(action: .edit, entry: entry, text: draft.clean)
                    save(request) { message in
                        saving = false
                        error = message
                        if message == nil { dismiss() }
                    }
                }
                .keyboardShortcut(.defaultAction)
                .disabled(!draft.valid || draft.clean == entry.text)
            }
        }
        .padding(22).frame(width: 460).disabled(saving).interactiveDismissDisabled(saving)
        .onAppear { draft.text = entry.text; focused = true }
    }
}
