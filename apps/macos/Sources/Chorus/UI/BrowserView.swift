import SwiftUI
import WebKit

/// Shows the session's pages where they are, or lets go of them.
private struct StageHost: NSViewRepresentable {
    let model: BrowserModel

    final class Host: NSView {
        var stage: BrowserStage?
        override func layout() {
            super.layout()
            if let stage, stage.superview === self { stage.frame = bounds }
        }
    }

    func makeNSView(context: Context) -> Host {
        let h = Host()
        h.stage = model.stage
        model.stage.enter(h)
        return h
    }
    func updateNSView(_ h: Host, context: Context) {}
    static func dismantleNSView(_ h: Host, coordinator: ()) {
        if let s = h.stage, s.superview === h { s.hide() }
    }
}

/// The Preview page of the side panel: the session's browser, or something an
/// agent made.
struct PreviewPane: View {
    @ObservedObject var model: BrowserModel
    let workspace: String
    @EnvironmentObject private var shell: ShellModel
    @State private var showConsole = false

    var body: some View {
        Group {
            if case .artifact(let a)? = shell.previewTarget {
                ArtifactPane(artifact: a) { shell.previewTarget = nil }.id(a.source)
            } else {
                browser
            }
        }
        .onAppear {
            if case .address(let a)? = shell.previewTarget { follow(a) }
            else if model.tabs.isEmpty, let a = BrowserModel.last[workspace] { model.go(a, project: workspace) }
        }
        .onChange(of: shell.previewTarget) { _, t in if case .address(let a)? = t { follow(a) } }
    }

    /// Opened once: coming back to this page later does not load it again.
    private func follow(_ address: String) {
        model.go(address, project: workspace)
        shell.previewTarget = nil
    }

    private var browser: some View {
        VStack(spacing: 0) {
            if model.tabs.count > 1 { TabStrip(model: model) }
            if let t = model.current {
                AddressRow(model: model, tab: t, workspace: workspace, showConsole: $showConsole).id(t.id)
                Hairline()
                PageArea(model: model, tab: t, workspace: workspace)
                    // Over the page, not above it: the page must not be resized by it.
                    .overlay(alignment: .bottom) {
                        if let d = model.doing { AgentStrip(agent: d.agent, what: d.what).padding(10) }
                    }
                if showConsole { Hairline(); ConsoleDrawer(model: model, tab: t).frame(height: 190) }
            } else {
                ContentUnavailableView {
                    Label("ดูเว็บที่กำลังทำ", systemImage: "safari")
                } description: {
                    Text("เปิดเซิร์ฟเวอร์ของโปรเจกต์ในเทอร์มินัลแล้วเลือกที่อยู่ หรือให้ agent เปิดและลองเว็บให้")
                } actions: {
                    HStack {
                        ForEach(["localhost:3000", "localhost:5173", "localhost:8080"], id: \.self) { a in
                            Button(a) { model.go(a, project: workspace) }.buttonStyle(ChipStyle())
                        }
                    }
                }
            }
        }
    }
}

/// Who is working in the page, so a page that moves by itself has a reason.
private struct AgentStrip: View {
    let agent: String
    let what: String
    var body: some View {
        HStack(spacing: 7) {
            ProviderAvatar(provider: agent, size: 16)
            Text(what).font(Typo.small).foregroundStyle(Palette.text2).lineLimit(1)
        }
        .padding(.horizontal, 12).frame(height: 30)
        .background(Palette.elevated, in: Capsule())
        .overlay(Capsule().strokeBorder(Palette.line2))
        .shadow(color: .black.opacity(0.12), radius: 8, y: 2)
        .allowsHitTesting(false)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("agent กำลัง\(what)")
    }
}

private struct TabStrip: View {
    @ObservedObject var model: BrowserModel
    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 4) {
                ForEach(model.tabs) { TabChip(model: model, tab: $0) }
                Button { model.addTab() } label: { Image(systemName: "plus") }
                    .buttonStyle(IconButtonStyle()).help("แท็บใหม่").accessibilityLabel("แท็บใหม่")
            }
            .padding(.horizontal, 10)
        }
        .frame(height: 36)
    }
}

private struct TabChip: View {
    let model: BrowserModel
    @ObservedObject var tab: BrowserTab
    var body: some View {
        HStack(spacing: 2) {
            Button { model.show(tab.id) } label: { Text(tab.label).lineLimit(1).frame(maxWidth: 130, alignment: .leading) }
                .buttonStyle(RowStyle(selected: model.shownTab == tab.id, height: 26))
                .fixedSize()
            Button { model.close(tab.id) } label: { Image(systemName: "xmark").font(.system(size: 9)) }
                .buttonStyle(IconButtonStyle()).help("ปิดแท็บ").accessibilityLabel("ปิดแท็บ \(tab.label)")
        }
    }
}

private struct AddressRow: View {
    @ObservedObject var model: BrowserModel
    @ObservedObject var tab: BrowserTab
    let workspace: String
    @Binding var showConsole: Bool
    @State private var typed = ""
    @FocusState private var typing: Bool

    private static let sizes: [(name: String, size: CGSize)] = [
        ("เต็มแผง", .zero), ("คอมพิวเตอร์ 1280", CGSize(width: 1280, height: 800)),
        ("แท็บเล็ต 820", CGSize(width: 820, height: 1180)), ("มือถือ 390", CGSize(width: 390, height: 844)),
    ]

    var body: some View {
        HStack(spacing: 6) {
            Button { tab.web.goBack() } label: { Image(systemName: "chevron.left") }
                .buttonStyle(IconButtonStyle()).disabled(!tab.canGoBack).help("ย้อนกลับ").accessibilityLabel("ย้อนกลับ")
            if tab.canGoForward {
                Button { tab.web.goForward() } label: { Image(systemName: "chevron.right") }
                    .buttonStyle(IconButtonStyle()).help("ไปข้างหน้า").accessibilityLabel("ไปข้างหน้า")
            }
            Button { model.go(tab.address, project: workspace) } label: { Image(systemName: "arrow.clockwise") }
                .buttonStyle(IconButtonStyle()).disabled(tab.address.isEmpty).help("โหลดใหม่").accessibilityLabel("โหลดใหม่")
            HStack(spacing: 8) {
                TextField("localhost:5173", text: $typed).textFieldStyle(.plain).font(Typo.mono).focused($typing)
                    .onSubmit { typing = false; model.go(typed, project: workspace) }
                    .accessibilityLabel("ที่อยู่เว็บ")
                if tab.loading { ProgressView().controlSize(.mini) }
            }
            .padding(.horizontal, 10).frame(height: 30)
            .background(Palette.surface, in: RoundedRectangle(cornerRadius: 8))
            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Palette.line))
            Menu {
                ForEach(Self.sizes, id: \.name) { s in
                    Toggle(s.name, isOn: Binding(get: { model.size == s.size }, set: { _ in model.size = s.size }))
                }
                if !Self.sizes.contains(where: { $0.size == model.size }) {
                    Toggle("\(Int(model.size.width))×\(Int(model.size.height)) (agent ตั้ง)", isOn: .constant(true)).disabled(true)
                }
                Divider()
                Button("แท็บใหม่") { model.addTab() }
                Toggle("Console และ network", isOn: $showConsole)
                Button("เปิดในเบราว์เซอร์") { if let u = tab.web.url { NSWorkspace.shared.open(u) } }.disabled(tab.web.url == nil)
                Button("ปิดแท็บนี้") { model.close(tab.id) }
            } label: { Image(systemName: "ellipsis.circle") }
                .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                .help("ขนาดหน้าและเครื่องมือ").accessibilityLabel("ขนาดหน้าและเครื่องมือ")
        }
        .padding(.horizontal, 12).frame(height: 46)
        .onAppear { typed = tab.address; if tab.address.isEmpty { typing = true } }
        .onChange(of: tab.address) { old, a in if !typing || typed == old { typed = a } }
    }
}

private struct PageArea: View {
    let model: BrowserModel
    @ObservedObject var tab: BrowserTab
    let workspace: String
    var body: some View {
        // Kept in place under an error: the agent's next page comes in it.
        StageHost(model: model)
            .background(Palette.sidebar)
            .overlay {
                if let e = tab.error {
                    ContentUnavailableView {
                        Label("เปิดหน้าเว็บไม่ได้", systemImage: "network.slash")
                    } description: { Text(e) } actions: {
                        Button("โหลดใหม่") { model.go(tab.address, project: workspace) }.buttonStyle(SecondaryButtonStyle())
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(Palette.window)
                }
            }
            .clipped()
    }
}

private struct ConsoleDrawer: View {
    @ObservedObject var model: BrowserModel
    let tab: BrowserTab
    @State private var net = false

    private struct Line: Identifiable { let id: Int; let text: String; let bad: Bool; let quiet: Bool }

    private var lines: [Line] {
        (net ? tab.requests : tab.logs).enumerated().map { i, e in
            let t = { (k: String) in e[k] as? String ?? "" }
            if net {
                let s = e["status"] as? Int ?? 0
                return Line(id: i, text: "\(s == 0 ? "ล้มเหลว" : "\(s)")  \(t("method"))  \(t("url"))", bad: s == 0 || s >= 400, quiet: false)
            }
            return Line(id: i, text: t("text"), bad: t("level") == "error", quiet: t("level") == "page")
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Picker("แสดง", selection: $net) { Text("Console").tag(false); Text("Network").tag(true) }
                    .pickerStyle(.segmented).labelsHidden().fixedSize()
                Spacer()
                Button("ล้าง") { model.clearLogs(tab) }.buttonStyle(QuietButtonStyle())
            }
            .padding(.horizontal, 12).frame(height: 36)
            let all = lines
            if all.isEmpty {
                Text(net ? "ยังไม่มี request" : "ยังไม่มีข้อความ").font(Typo.small).foregroundStyle(Palette.text3).frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 3) {
                        ForEach(all) { l in
                            Text(l.text).font(Typo.monoSmall).lineLimit(6)
                                .foregroundStyle(l.bad ? Palette.bad : l.quiet ? Palette.text3 : Palette.text)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }
                    .padding(.horizontal, 12).padding(.bottom, 8)
                    .textSelection(.enabled)
                }
                .defaultScrollAnchor(.bottom)
            }
        }
        .background(Palette.surface)
    }
}
