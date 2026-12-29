import SwiftUI

struct MemoryChatReviewView: View {
    let review: MemoryChatReview
    let provider: String
    @EnvironmentObject private var engine: Engine
    @Environment(\.dismiss) private var dismiss
    @State private var existing: Set<String> = []
    @State private var drafts: [MemoryDraft] = []
    @State private var loading = true
    @State private var saving = false
    @State private var reviewed = false
    @State private var error: String?

    private var selected: [MemoryDraft] { drafts.filter(\.selected) }
    private var canSave: Bool {
        let texts = selected.map { $0.clean.lowercased() }
        return reviewed && !loading && !saving && !texts.isEmpty && selected.allSatisfy(\.valid)
            && Set(texts).count == texts.count && existing.isDisjoint(with: texts)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("ตรวจทานก่อนบันทึก").font(.title2.bold())
            Text(review.model.map { "\(provider) · \($0)" }
                ?? review.requestedModel.map { "โมเดลที่เลือก · \($0)" } ?? provider)
                .foregroundStyle(.secondary)
            Label(review.global ? "ทุกโปรเจกต์" : engine.memoryScope ?? "โฟลเดอร์นี้",
                  systemImage: review.global ? "globe" : "folder")
            if let limits = review.limitations, !limits.isEmpty {
                Text(limits).font(.callout).foregroundStyle(.secondary).lineLimit(3).textSelection(.enabled)
            }
            if loading {
                ProgressView()
            } else if drafts.isEmpty {
                ContentUnavailableView("ไม่มีข้อเสนอความจำ", systemImage: "brain")
            } else {
                List($drafts) { $draft in
                    HStack {
                        Toggle("เลือกข้อความ", isOn: $draft.selected).labelsHidden().toggleStyle(.checkbox)
                        TextField("ความจำ", text: $draft.text, axis: .vertical).textFieldStyle(.plain)
                        if existing.contains(draft.clean.lowercased()) {
                            Text("ซ้ำ").foregroundStyle(.orange)
                        } else if !draft.valid {
                            Text("ใช้หนึ่งบรรทัด · ไม่เกิน 140 ตัวอักษร").font(.caption).foregroundStyle(.red)
                        }
                    }
                }
                Toggle("ตรวจแล้วและยืนยันขอบเขตนี้", isOn: $reviewed).toggleStyle(.checkbox)
            }
            if let error { Text(error).foregroundStyle(.red) }
            HStack {
                Button("ยกเลิก") { dismiss() }.keyboardShortcut(.cancelAction)
                Spacer()
                Button("บันทึก \(selected.count) รายการ") { save() }
                    .buttonStyle(.borderedProminent).disabled(!canSave)
            }
        }
        .padding(22).frame(width: 640, height: 480)
        .disabled(saving).interactiveDismissDisabled(saving)
        .onAppear(perform: load)
    }

    private func load() {
        engine.current.manageMemory(MemoryAction(action: .list), global: review.global) { reply in
            loading = false
            guard reply.ok == true, let entries = reply.entries else {
                error = reply.error ?? "โหลดความจำเดิมไม่ได้"
                return
            }
            existing = Set(entries.map { $0.text.lowercased() })
            var seen = existing
            drafts = review.drafts.map { item in
                var draft = item
                draft.selected = draft.valid && seen.insert(draft.clean.lowercased()).inserted
                return draft
            }
        }
    }

    private func save() {
        saving = true
        engine.current.manageMemory(MemoryAction(action: .save, texts: selected.map(\.clean)), global: review.global) { reply in
            saving = false
            if reply.ok == true { dismiss() }
            else { error = reply.error ?? "บันทึกความจำไม่ได้" }
        }
    }
}
