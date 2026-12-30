import SwiftUI

struct ChangesView: View {
    let id: String
    @Environment(Connection.self) private var mac

    var body: some View {
        RemoteContent(fetch: { try await mac.api.changes(id) }) { files in
            if files.isEmpty {
                ContentUnavailableView("ไม่มีไฟล์ที่เปลี่ยน", systemImage: "doc")
            } else {
                List(files) { file in
                    NavigationLink {
                        RemoteContent(fetch: { try await mac.api.diff(id, path: file.path) }) { diff in
                            DiffView(diff: diff)
                        }.navigationTitle(file.path)
                    } label: {
                        VStack(alignment: .leading, spacing: 6) {
                            Text(file.path).font(.headline)
                            HStack {
                                Text(["added": "เพิ่ม", "modified": "แก้ไข", "deleted": "ลบ"][file.status] ?? file.status)
                                Text("+\(file.added)").foregroundStyle(.green).accessibilityLabel("เพิ่ม \(file.added) บรรทัด")
                                Text("−\(file.removed)").foregroundStyle(.red).accessibilityLabel("ลบ \(file.removed) บรรทัด")
                            }.font(.callout)
                        }.accessibilityElement(children: .combine)
                    }
                }
            }
        }.navigationTitle("ไฟล์ที่เปลี่ยน")
    }
}

private struct RemoteContent<Value: Sendable, Content: View>: View {
    let fetch: @MainActor () async throws -> Value
    @ViewBuilder let content: (Value) -> Content
    @Environment(Connection.self) private var mac
    @State private var value: Value?
    @State private var error: String?

    var body: some View {
        Group {
            if let error {
                ContentUnavailableView {
                    Label(error, systemImage: "exclamationmark.triangle")
                } actions: {
                    Button("ลองอีกครั้ง") { Task { await load() } }.controlSize(.large).buttonStyle(.bordered)
                }
            } else if let value { content(value) }
            else { ProgressView("กำลังโหลด") }
        }.task(id: mac.refreshID) { await load() }
    }

    private func load() async {
        error = nil
        do { value = try await fetch() }
        catch { if !Task.isCancelled { self.error = mac.problem(error) } }
    }
}

private struct DiffView: View {
    let diff: String
    var body: some View {
        ScrollView([.vertical, .horizontal]) {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(diff.components(separatedBy: "\n").enumerated()), id: \.offset) { index, line in
                    let color: Color = line.hasPrefix("+") ? .green : line.hasPrefix("-") ? .red :
                        line.hasPrefix("@@") ? .accentColor : .clear
                    Text(verbatim: line).fixedSize().padding(4)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(color.opacity(0.17))
                }
            }.font(.system(.callout, design: .monospaced)).textSelection(.enabled).padding()
        }
    }
}
