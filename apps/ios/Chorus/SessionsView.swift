import SwiftUI

struct SessionsView: View {
    @Environment(Connection.self) private var mac
    @State private var search = ""
    @State private var settings = false
    let unpair: () -> Void

    private var groups: [[Session]] {
        let filtered = mac.sessions.filter { session in
            search.isEmpty || [session.project, session.title, session.agent, session.preview]
                .contains { $0.localizedStandardContains(search) }
        }
        return Dictionary(grouping: filtered, by: \.project).values
            .map { $0.sorted(by: Session.first) }
            .sorted { Session.first($0[0], $1[0]) }
    }

    var body: some View {
        NavigationStack {
            let projects = groups
            List {
                ForEach(projects, id: \.[0].project) { project in
                    Section(project[0].project) {
                        ForEach(project) { session in
                            NavigationLink(value: session.id) { SessionRow(session: session) }
                        }
                    }
                }
            }
            .overlay {
                if projects.isEmpty {
                    if !search.isEmpty {
                        ContentUnavailableView("ไม่พบเซสชัน", systemImage: "magnifyingglass")
                    } else if mac.machine.isEmpty && !mac.offline {
                        ProgressView("กำลังโหลดเซสชัน")
                    } else {
                        ContentUnavailableView("ยังไม่มีเซสชัน", systemImage: "bubble.left.and.bubble.right",
                            description: Text("เริ่มการสนทนาใน Chorus บน Mac"))
                    }
                }
            }
            .navigationDestination(for: String.self) { id in ThreadView(id: id) }
            .navigationTitle("เซสชัน")
            .toolbar {
                Button("ตั้งค่า", systemImage: "gearshape") { settings = true }
            }
            .sheet(isPresented: $settings) { SettingsView(unpair: unpair) }
            .searchable(text: $search, prompt: "ค้นหาเซสชันหรือโปรเจกต์")
            .refreshable { await mac.refresh() }
            .safeAreaInset(edge: .top) { OfflineBanner() }
        }
    }
}

struct OfflineBanner: View {
    @Environment(Connection.self) private var mac

    var body: some View {
        if mac.offline {
            HStack {
                Label("ติดต่อ Mac ไม่ได้", systemImage: "wifi.exclamationmark")
                Spacer()
                Button("ลองอีกครั้ง") {
                    mac.streamID = UUID()
                    Task { await mac.refresh() }
                }.frame(minHeight: 44)
            }.padding(.horizontal).background(.regularMaterial)
        }
    }
}

private struct SessionRow: View {
    let session: Session
    @Environment(\.dynamicTypeSize) private var type

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(session.title).font(.headline).lineLimit(type.isAccessibilitySize ? nil : 2)
            if !session.preview.isEmpty {
                Text(session.preview).foregroundStyle(.secondary).lineLimit(2)
            }
            let layout = type.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading)) : AnyLayout(HStackLayout())
            layout {
                Text(session.agent)
                switch session.status {
                case "waiting":
                    Label("รอตอบ", systemImage: "hand.raised.fill").foregroundStyle(.tint)
                        .padding(.horizontal, 8).padding(.vertical, 4)
                        .background(.tint.opacity(0.13), in: Capsule())
                case "running": Label("กำลังทำงาน", systemImage: "waveform").foregroundStyle(.tint)
                case "idle": Label("ว่าง", systemImage: "pause.circle")
                default: Text(session.status)
                }
                if !type.isAccessibilitySize { Spacer() }
                Text(Date(timeIntervalSince1970: Double(session.updatedAt)/1000), style: .relative)
            }.font(.caption).foregroundStyle(.secondary)
        }.padding(.vertical, 6).accessibilityElement(children: .combine)
    }
}

private struct SettingsView: View {
    @Environment(Connection.self) private var mac
    @Environment(\.dismiss) private var dismiss
    @State private var confirm = false
    let unpair: () -> Void

    var body: some View {
        NavigationStack {
            Form {
                Section("เครื่องที่เชื่อมต่อ") {
                    Label(mac.machine.isEmpty ? mac.api.endpoint.host ?? "Mac" : mac.machine, systemImage: "desktopcomputer")
                    LabeledContent("สถานะ", value: mac.online && !mac.offline ? "เชื่อมต่อแล้ว" : "ไม่ได้เชื่อมต่อ")
                }
                Button("เลิกจับคู่", role: .destructive) { confirm = true }
                    .confirmationDialog("เลิกจับคู่กับ Mac เครื่องนี้หรือไม่", isPresented: $confirm, titleVisibility: .visible) {
                        Button("เลิกจับคู่", role: .destructive) { unpair() }
                        Button("ยกเลิก", role: .cancel) {}
                    }
            }
            .navigationTitle("ตั้งค่า")
            .toolbar { Button("เสร็จสิ้น") { dismiss() } }
        }
    }
}
