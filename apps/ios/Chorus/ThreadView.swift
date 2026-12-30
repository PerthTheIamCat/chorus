import SwiftUI

struct ThreadView: View {
    let id: String
    @Environment(Connection.self) private var mac
    @State private var error: String?
    @State private var loading = false
    @State private var following = true
    @State private var draft = ""
    @State private var pending: (String, UUID)?
    @State private var busy = false
    @State private var queued = false
    @FocusState private var editing: Bool

    private var thread: Conversation { mac.threads[id] ?? Conversation() }
    private var session: Session? { mac.sessions.first { $0.id == id } }
    private var running: Bool { session?.status == "running" }

    var body: some View {
        timeline
            .navigationTitle(session?.title ?? "การสนทนา")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                NavigationLink { ChangesView(id: id) } label: {
                    Label("ไฟล์ที่เปลี่ยน", systemImage: "doc.text.magnifyingglass")
                }
            }
            .safeAreaInset(edge: .top) { OfflineBanner() }
            .safeAreaInset(edge: .bottom, spacing: 0) {
                VStack(spacing: 6) {
                    if let error {
                        HStack {
                            Text(error).foregroundStyle(.red)
                            Button("โหลดใหม่") { Task { await load() } }.frame(minHeight: 44)
                        }.font(.callout)
                    }
                    if let ask = thread.ask {
                        AskCard(ask: ask) { answer in
                            perform {
                                try await mac.api.answer(ask.id, text: answer)
                                if thread.ask?.id == ask.id { mac.threads[id]?.update(nil) }
                            }
                        }.id(ask.id).disabled(busy)
                    }
                    if thread.ask?.kind != "secret" { composer }
                }.padding(.horizontal).padding(.vertical, 6).background(.bar)
            }
            .task(id: mac.refreshID) { await load() }
            .onChange(of: thread.messages.last { $0.kind == "user" }?.seq) { _, _ in queued = false }
            .onChange(of: thread.ask?.id) { _, _ in editing = false }
    }

    private var timeline: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 16) {
                    if thread.more {
                        Button("โหลดข้อความก่อนหน้า") {
                            following = false
                            Task { await load(older: true) }
                        }.frame(maxWidth: .infinity, minHeight: 44).disabled(loading)
                    }
                    if loading { ProgressView("กำลังโหลด").frame(maxWidth: .infinity) }
                    ForEach(thread.rows, id: \.[0].seq) { row in
                        MessageRow(row: row, agent: session?.agent ?? "ผู้ช่วย")
                    }
                    if let live = thread.live {
                        VStack(alignment: .leading, spacing: 8) {
                            Label("\(live.agent) กำลังตอบ", systemImage: "waveform")
                                .font(.caption.bold()).foregroundStyle(.tint)
                            MarkdownView(text: live.text)
                        }
                    }
                    Color.clear.frame(height: 1).id("bottom")
                        .onGeometryChange(for: Bool.self) { geometry in
                            guard let bounds = geometry.bounds(of: .scrollView) else { return false }
                            return bounds.maxY >= 0
                        } action: { visible in
                            if visible { following = true }
                        }
                }.padding()
            }
            .defaultScrollAnchor(.bottom)
            .scrollDismissesKeyboard(.interactively)
            .simultaneousGesture(DragGesture().onChanged { value in
                if value.translation.height > 8 { following = false }
            })
            .overlay(alignment: .bottomTrailing) {
                if !following {
                    Button("ไปข้อความล่าสุด", systemImage: "arrow.down") {
                        following = true
                        proxy.scrollTo("bottom", anchor: .bottom)
                    }.labelStyle(.iconOnly).buttonStyle(.borderedProminent).controlSize(.large)
                        .buttonBorderShape(.circle).padding()
                }
            }
            .onChange(of: thread.messages.last?.seq) { _, _ in
                if following { proxy.scrollTo("bottom", anchor: .bottom) }
            }
            .onChange(of: thread.live?.text) { _, _ in
                if following { proxy.scrollTo("bottom", anchor: .bottom) }
            }
            .onChange(of: editing) { _, active in
                if following && active { proxy.scrollTo("bottom", anchor: .bottom) }
            }
        }
    }

    private var composer: some View {
        VStack(alignment: .leading) {
            if queued { Text("เข้าคิวแล้ว จะส่งเมื่องานนี้จบ").font(.caption).foregroundStyle(.secondary) }
            HStack(alignment: .bottom) {
                TextField("ข้อความ", text: $draft, axis: .vertical)
                    .focused($editing).lineLimit(1...5).padding(.horizontal, 12).frame(minHeight: 44)
                    .background(.background, in: .rect(cornerRadius: 20))
                if running {
                    Button(role: .destructive) {
                        perform {
                            let unsent = try await mac.api.stop(id)
                            draft = [draft, unsent].filter { !$0.isEmpty }.joined(separator: "\n\n")
                            queued = false
                        }
                    } label: {
                        Label("หยุดการทำงาน", systemImage: "stop.circle.fill").frame(width: 44, height: 44)
                    }.disabled(busy)
                }
                Button(action: send) {
                    Label("ส่งข้อความ", systemImage: "arrow.up.circle.fill").frame(width: 44, height: 44)
                }.disabled(busy || draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }.labelStyle(.iconOnly).imageScale(.large)
        }
    }

    private func send() {
        let text = draft
        let client = pending?.0 == text ? pending?.1 ?? UUID() : UUID()
        pending = (text, client)
        following = true
        perform {
            let receipt = try await mac.api.send(text, to: id, client: client)
            if draft == text { draft = "" }
            pending = nil
            queued = receipt.queued
        }
    }

    private func perform(_ action: @escaping @MainActor () async throws -> Void) {
        guard !busy else { return }
        busy = true
        error = nil
        Task {
            defer { busy = false }
            do {
                try await action()
                if !mac.online { await load() }
            } catch { self.error = mac.problem(error) }
        }
    }

    private func load(older: Bool = false) async {
        loading = true
        error = nil
        defer { loading = false }
        do { try await mac.load(id, older: older) }
        catch { if !Task.isCancelled { self.error = mac.problem(error) } }
    }
}

private struct MessageRow: View {
    let row: [Message]
    let agent: String

    var body: some View {
        let item = row[0]
        switch item.kind {
        case "tool":
            DisclosureGroup("ทำ \(row.count) ขั้นตอน") {
                ForEach(row) { step in
                    VStack(alignment: .leading) {
                        Text(step.text)
                        if let status = step.status { Text(status == "completed" ? "เสร็จแล้ว" : status).font(.caption) }
                    }.frame(maxWidth: .infinity, alignment: .leading).padding(.vertical, 4)
                }
            }.font(.callout).frame(minHeight: 44).padding(.horizontal, 12).background(.quaternary, in: .rect(cornerRadius: 14))
        case "user":
            Text(item.text).textSelection(.enabled).padding(12)
                .background(.tint.opacity(0.14), in: .rect(cornerRadius: 18))
                .accessibilityLabel("คุณ \(item.text)").padding(.leading, 32)
                .frame(maxWidth: .infinity, alignment: .trailing)
        case "agent":
            VStack(alignment: .leading, spacing: 6) {
                Text(item.agent ?? agent).font(.caption.bold()).foregroundStyle(.tint)
                MarkdownView(text: item.text)
            }
        default:
            Text(item.kind == "note" ? item.text : "\(item.kind) · \(item.text)")
                .font(.callout).foregroundStyle(.secondary).frame(maxWidth: .infinity)
        }
    }
}
