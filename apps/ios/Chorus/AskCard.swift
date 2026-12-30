import SwiftUI

struct AskCard: View {
    let ask: Ask
    let answer: (String) -> Void
    @State private var other = ""

    @State private var height: CGFloat = 260

    var body: some View {
        ScrollView {
            content.onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(height: min(260, height))
        .padding(12).background(.background, in: .rect(cornerRadius: 16))
        .overlay { RoundedRectangle(cornerRadius: 16).stroke(.tint.opacity(0.4)) }
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(ask.agent).font(.caption.bold()).foregroundStyle(.tint)
            if ask.kind == "secret" {
                Label("ใส่ค่าที่ Mac", systemImage: "lock").font(.headline)
            } else {
                Text(ask.title).font(.headline)
                if !ask.detail.isEmpty { Text(ask.detail).font(.callout) }
                switch ask.kind {
                case "permission":
                    Button("อนุญาตครั้งนี้") { answer("once") }.buttonStyle(.borderedProminent)
                    Button("อนุญาตตลอดเซสชัน") { answer("session") }
                    Button("ปฏิเสธ", role: .destructive) { answer("deny") }
                case "question":
                    ForEach(ask.options.indices, id: \.self) { index in
                        Button(ask.options[index]) { answer(ask.options[index]) }
                    }
                    if ask.allowOther {
                        TextField("คำตอบอื่น", text: $other).textFieldStyle(.roundedBorder).frame(minHeight: 44)
                        Button("ตอบ") { answer(other) }.disabled(other.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }
                default: Label("ตอบที่ Mac", systemImage: "desktopcomputer")
                }
            }
        }.buttonStyle(.bordered).controlSize(.large).frame(maxWidth: .infinity, alignment: .leading)
    }
}
