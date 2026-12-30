import AppKit
import SwiftUI
import WebKit

// Pages of the side panel: the session's diff hunk by hunk (keep · send back ·
// comment), a file browser, and a preview of a local web server.

// MARK: ที่แก้ไข

/// Every changed file in one column, each folded or open.
struct DiffReview: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel
    @State private var folded: Set<String> = []
    @State private var commenting: String?
    @State private var draft = ""
    @State private var confirmRevert = false

    var body: some View {
        if engine.diffFiles.isEmpty {
            ContentUnavailableView {
                Label("ยังไม่มีไฟล์ที่แก้", systemImage: "checkmark.seal")
            } description: {
                Text("เมื่อ agent แก้ไฟล์ ส่วนที่แก้จะขึ้นที่นี่ให้เลือกว่าจะเก็บหรือไม่เอา")
            }
        } else {
            VStack(spacing: 0) {
                ScrollViewReader { proxy in
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 14, pinnedViews: .sectionHeaders) {
                            ForEach(engine.diffFiles, id: \.self) { f in
                                let list = engine.diffHunks.filter { $0.file == f }
                                Section {
                                    if !folded.contains(f) {
                                        ForEach(list) { hunk($0).padding(.horizontal, 12) }
                                    }
                                } header: {
                                    header(f, list).id(f)
                                }
                            }
                        }
                        .padding(.bottom, 14)
                    }
                    .onAppear { jump(proxy) }
                    .onChange(of: shell.reviewFile) { _, _ in jump(proxy) }
                }
                Hairline()
                reviewBar
            }
            .confirmationDialog("ย้อนไฟล์ทั้งหมดกลับไปตอนเริ่ม session?", isPresented: $confirmRevert) {
                Button("ย้อนทั้งหมด", role: .destructive) { engine.current.revertToStart() }
            } message: { Text("สถานะตอนนี้ถูกเก็บไว้ก่อน กู้คืนได้จากหน้าย้อนเวลา") }
        }
    }

    /// To the file "ดู" was pressed on. The ledger may name it by full path.
    private func jump(_ proxy: ScrollViewProxy) {
        guard let want = shell.reviewFile else { return }
        shell.reviewFile = nil
        guard let f = engine.diffFiles.first(where: { $0 == want || want.hasSuffix("/" + $0) }) else { return }
        folded.remove(f)
        DispatchQueue.main.async { proxy.scrollTo(f, anchor: .top) }
    }

    private func header(_ f: String, _ list: [DiffHunk]) -> some View {
        let add = list.reduce(0) { $0 + $1.addCount }, del = list.reduce(0) { $0 + $1.delCount }
        let open = !folded.contains(f)
        return HStack(spacing: 8) {
            Button { if open { folded.insert(f) } else { folded.remove(f) } } label: {
                HStack(spacing: 8) {
                    Image(systemName: "chevron.right").font(.system(size: 9, weight: .bold)).foregroundStyle(Palette.text3)
                        .rotationEffect(.degrees(open ? 90 : 0))
                    FileTypeIcon(key: (f as NSString).pathExtension, size: 13)
                    Text(f).font(Typo.monoSmall).foregroundStyle(Palette.text).lineLimit(1).truncationMode(.head)
                    if engine.testFiles.contains(f) { Tag(text: "แก้เทสต์", tone: .warn) }
                    Spacer(minLength: 4)
                    if add > 0 { Text("+\(add)").font(Typo.monoSmall).foregroundStyle(Palette.ok) }
                    if del > 0 { Text("−\(del)").font(Typo.monoSmall).foregroundStyle(Palette.bad) }
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help(f)
            .accessibilityHint(open ? "พับไฟล์นี้" : "เปิดไฟล์นี้")
            Button {
                NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: engine.current.workdir).appendingPathComponent(f)])
            } label: { Image(systemName: "folder") }
                .buttonStyle(IconButtonStyle()).help("แสดงใน Finder").accessibilityLabel("แสดงใน Finder")
        }
        .padding(.leading, 12).padding(.trailing, 6).frame(height: 36)
        .background(Palette.window)
        .overlay(alignment: .bottom) { Hairline() }
    }

    private func hunk(_ h: DiffHunk) -> some View {
        let isKept = engine.current.notes.kept.contains(h.id)
        let comment = engine.current.notes.comments[h.id]
        return VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Text(h.header).font(Typo.monoSmall).foregroundStyle(Palette.text3).lineLimit(1)
                Spacer()
                if isKept {
                    Label("เก็บแล้ว", systemImage: "checkmark").font(Typo.caption).foregroundStyle(Palette.ok)
                    Button("เลิก") { engine.current.notes.kept.remove(h.id) }.buttonStyle(QuietButtonStyle(small: true))
                } else {
                    Button { commenting = h.id; draft = comment ?? "" } label: { Image(systemName: "text.bubble") }
                        .buttonStyle(IconButtonStyle()).help("คอมเมนต์ถึง agent").accessibilityLabel("คอมเมนต์")
                    Button("ไม่เอา") { engine.current.rejectHunks(h.patch) }.buttonStyle(QuietButtonStyle(small: true))
                        .disabled(engine.busy)
                        .help("ย้อนส่วนนี้ในไฟล์ แล้วบอก agent ว่าไม่เอา")
                    Button("เก็บ") { engine.current.notes.kept.insert(h.id) }.buttonStyle(SecondaryButtonStyle(small: true))
                        .help("ทำเครื่องหมายว่าดูแล้ว ไฟล์ไม่เปลี่ยน")
                }
            }
            .padding(.horizontal, 12).frame(height: 36)
            .background(Palette.surface)
            if !isKept {
                Hairline()
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(h.lines.enumerated()), id: \.offset) { i, l in
                        DiffLine(number: h.fileLineNumber(for: i), text: l)
                    }
                }
                .padding(.vertical, 4)
                .textSelection(.enabled)
                if commenting == h.id {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("คอมเมนต์ถึง agent").font(Typo.caption).foregroundStyle(Palette.text3)
                        TextField("เช่น ใช้ค่าจาก env แทนได้ไหม", text: $draft, axis: .vertical)
                            .textFieldStyle(.plain).font(Typo.ui).lineLimit(1...4)
                        HStack {
                            Spacer()
                            Button("ยกเลิก") { commenting = nil }.buttonStyle(QuietButtonStyle(small: true))
                            Button("เพิ่มคอมเมนต์") {
                                let t = draft.trimmingCharacters(in: .whitespacesAndNewlines)
                                engine.current.notes.comments[h.id] = t.isEmpty ? nil : t
                                commenting = nil
                            }
                            .buttonStyle(PrimaryButtonStyle(small: true))
                        }
                    }
                    .padding(12)
                    .background(Palette.surface, in: RoundedRectangle(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Palette.warn))
                    .padding(.horizontal, 12).padding(.bottom, 10).padding(.leading, 46)
                } else if let c = comment {
                    Label(c, systemImage: "text.bubble").font(Typo.caption).foregroundStyle(Palette.text2)
                        .padding(.horizontal, 12).padding(.bottom, 10).padding(.leading, 46)
                }
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(isKept ? Palette.line : Palette.line2))
        .opacity(isKept ? 0.75 : 1)
    }

    private var reviewBar: some View {
        let all = engine.diffHunks
        let kept = all.filter { engine.current.notes.kept.contains($0.id) }.count
        let noted = all.filter { engine.current.notes.comments[$0.id] != nil }.count
        return HStack(spacing: 8) {
            Text(kept == all.count ? "ดูครบแล้ว" : "ดูแล้ว \(kept) จาก \(all.count)")
                .font(Typo.caption).foregroundStyle(Palette.text2).lineLimit(1)
            Spacer(minLength: 4)
            if noted > 0 {
                Button("ส่ง \(noted) คอมเมนต์ให้ agent") { shell.sendReview() }
                    .buttonStyle(PrimaryButtonStyle(small: true)).help("⇧⌘↩")
            }
            Menu {
                Button("เก็บทั้งหมด") { engine.current.notes.kept = Set(all.map(\.id)) }.disabled(kept == all.count)
                Divider()
                Button("ย้อนไฟล์ทั้งหมด…", role: .destructive) { confirmRevert = true }.disabled(engine.busy)
            } label: {
                Image(systemName: "ellipsis").foregroundStyle(Palette.text2).frame(width: 28, height: 28).contentShape(Rectangle())
            }
            .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
            .accessibilityLabel("ทำอย่างอื่นกับไฟล์ที่แก้")
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(.horizontal, 12).frame(height: 46)
    }
}

private struct DiffLine: View {
    let number: Int
    let text: String

    var body: some View {
        let add = text.hasPrefix("+"), del = text.hasPrefix("-")
        HStack(spacing: 0) {
            Text(add || !del ? "\(number)" : "")
                .frame(width: 46, alignment: .trailing).padding(.trailing, 12)
                .foregroundStyle(add ? Palette.ok : del ? Palette.bad : Palette.text3)
            Text(text.isEmpty ? " " : text)
                .foregroundStyle(add || del ? Palette.text : Palette.text2)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .font(Typo.mono)
        .frame(minHeight: 21)
        .background(add ? Palette.addWash : del ? Palette.delWash : .clear)
    }
}

// MARK: ไฟล์

extension Engine.FileNode {
    var kids: [Engine.FileNode]? { is_dir ? children : nil }
}

struct FileBrowser: View {
    @EnvironmentObject private var engine: Engine
    let workspace: String
    @State private var tree: Engine.FileTreeResult?
    @State private var selected: String?
    @State private var query = ""

    var body: some View {
        GeometryReader { g in
            let node = selected.flatMap(find).flatMap { $0.is_dir ? nil : $0 }
            if g.size.width >= 640 {
                HStack(spacing: 0) {
                    list.frame(width: 240).background(Palette.sidebar)
                    Hairline(vertical: true)
                    Group {
                        if let node { FileViewer(root: workspace, node: node).id(node.rel_path) } else {
                            ContentUnavailableView("เลือกไฟล์ทางซ้าย", systemImage: "doc.text")
                        }
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            } else if let node {
                // Too narrow for both: the file, with a way back to the list.
                FileViewer(root: workspace, node: node, back: { selected = nil }).id(node.rel_path)
            } else {
                list
            }
        }
        .onAppear(perform: load)
        .onChange(of: workspace) { _, _ in selected = nil; tree = nil; load() }
        .onChange(of: engine.workingDiff) { _, _ in load() }
    }

    private var list: some View {
            VStack(spacing: 0) {
                TextField("ค้นไฟล์", text: $query).textFieldStyle(.roundedBorder).padding(10)
                if let tree {
                    List(selection: $selected) {
                        if query.isEmpty {
                            OutlineGroup(tree.nodes, children: \.kids) { row($0) }
                        } else {
                            ForEach(flat(tree.nodes).filter { $0.rel_path.localizedCaseInsensitiveContains(query) }.prefix(300)) { row($0) }
                        }
                    }
                    .listStyle(.sidebar)
                    .scrollContentBackground(.hidden)
                } else {
                    Spacer(); ProgressView(); Spacer()
                }
                Text("ไม่แสดงไฟล์ที่ .gitignore ไว้ · agent อ่านไฟล์ .env ไม่ได้").font(Typo.tiny).foregroundStyle(Palette.text3)
                    .padding(10).frame(maxWidth: .infinity, alignment: .leading)
            }
    }

    private func row(_ n: Engine.FileNode) -> some View {
        HStack(spacing: 6) {
            if n.is_dir { Image(systemName: "folder").foregroundStyle(Palette.text3) } else {
                FileTypeIcon(key: n.icon ?? (n.name as NSString).pathExtension, size: 13)
            }
            Text(n.name).font(Typo.small).lineLimit(1)
            Spacer(minLength: 0)
            if let g = n.git_status, !g.isEmpty {
                Text(g).font(Typo.monoSmall).foregroundStyle(g.contains("D") ? Palette.bad : g.contains("A") || g.contains("?") ? Palette.ok : Palette.warn)
            }
            if n.is_focus { Image(systemName: "eye").font(.system(size: 10)).foregroundStyle(Palette.accent).help("agent กำลังดูไฟล์นี้") }
        }
        .tag(n.rel_path)
    }

    private func flat(_ nodes: [Engine.FileNode]) -> [Engine.FileNode] { nodes.flatMap { $0.is_dir ? flat($0.children) : [$0] } }

    private func find(_ rel: String) -> Engine.FileNode? {
        func go(_ nodes: [Engine.FileNode]) -> Engine.FileNode? {
            for n in nodes { if n.rel_path == rel { return n }; if let h = go(n.children) { return h } }
            return nil
        }
        return tree.flatMap { go($0.nodes) }
    }

    private func load() { engine.fetchFileTree(cwd: workspace, focusFile: engine.agentFocusFile) { tree = $0 } }
}

private let fileViewerLimit = 400_000

private struct FileViewer: View {
    let root: String
    let node: Engine.FileNode
    var back: (() -> Void)?
    @EnvironmentObject private var shell: ShellModel
    @State private var text: String?
    @State private var note: String?
    @State private var picture: NSImage?
    /// A document reads as written until its source is asked for.
    @State private var source = false
    private var isDocument: Bool { ["md", "markdown"].contains((node.name as NSString).pathExtension.lowercased()) }

    private var url: URL { URL(fileURLWithPath: root).appendingPathComponent(node.rel_path) }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                if let back {
                    Button(action: back) { Image(systemName: "chevron.left") }
                        .buttonStyle(IconButtonStyle()).help("กลับไปรายการไฟล์").accessibilityLabel("กลับไปรายการไฟล์")
                }
                Text(node.rel_path).font(Typo.monoSmall).foregroundStyle(Palette.text2).lineLimit(1).truncationMode(.head)
                    .help(node.rel_path)
                Spacer(minLength: 4)
                if isDocument {
                    Button { source.toggle() } label: { Image(systemName: source ? "eye" : "chevron.left.forwardslash.chevron.right") }
                        .buttonStyle(IconButtonStyle(on: source)).help(source ? "ดูแบบเอกสาร" : "ดูต้นฉบับ")
                        .accessibilityLabel(source ? "ดูแบบเอกสาร" : "ดูต้นฉบับ")
                }
                Button("แนบ") { shell.text += (shell.text.isEmpty ? "" : " ") + "@\(node.rel_path) " }
                    .buttonStyle(QuietButtonStyle(small: true)).help("อ้างไฟล์นี้ในข้อความ")
                Menu {
                    Button("เปิดด้วยแอปเริ่มต้น") { NSWorkspace.shared.open(url) }
                    Button("แสดงใน Finder") { NSWorkspace.shared.activateFileViewerSelecting([url]) }
                } label: {
                    Image(systemName: "ellipsis").foregroundStyle(Palette.text2).frame(width: 26, height: 26).contentShape(Rectangle())
                }
                .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
                .accessibilityLabel("ทำอย่างอื่นกับไฟล์นี้")
            }
            .padding(.horizontal, 10).frame(height: 40)
            Hairline()
            if let picture {
                ZoomImage(image: picture)
            } else if let text, isDocument, !source {
                ScrollView { MarkdownBody(text: text).padding(18).frame(maxWidth: .infinity, alignment: .leading) }
                    .environment(\.shellRef, shell)
            } else if let text {
                ScrollView([.vertical, .horizontal]) {
                    let lines = text.split(separator: "\n", omittingEmptySubsequences: false)
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(Array(lines.enumerated()), id: \.offset) { i, l in
                            HStack(spacing: 0) {
                                Text("\(i + 1)").foregroundStyle(Palette.text3).frame(width: 46, alignment: .trailing).padding(.trailing, 12)
                                Text(l.isEmpty ? " " : String(l)).foregroundStyle(Palette.text)
                            }
                            .font(Typo.mono).frame(height: 20)
                        }
                    }
                    .padding(.vertical, 8)
                    .textSelection(.enabled)
                }
                if let note { Text(note).font(Typo.caption).foregroundStyle(Palette.text3).padding(6) }
            } else if let note {
                ContentUnavailableView(note, systemImage: "doc.questionmark")
            } else {
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .task { await read() }
    }

    private func read() async {
        let target = url
        if ["png", "jpg", "jpeg", "gif", "webp", "heic", "svg", "pdf", "icns", "tiff"].contains(target.pathExtension.lowercased()),
           let made = await Task.detached(operation: { NSImage(contentsOf: target) }).value, made.isValid {
            picture = made
            return
        }
        let r: (String?, String?) = await Task.detached(priority: .userInitiated) {
            guard let h = try? FileHandle(forReadingFrom: target) else { return (nil, "เปิดไฟล์ไม่ได้") }
            defer { try? h.close() }
            let data = (try? h.read(upToCount: fileViewerLimit + 1)) ?? Data()
            guard let s = String(data: data.prefix(fileViewerLimit), encoding: .utf8) else {
                return (nil, "ไฟล์นี้ไม่ใช่ข้อความ เปิดด้วยแอปเริ่มต้นแทน")
            }
            return (s, data.count > fileViewerLimit ? "แสดงแค่ส่วนต้นของไฟล์" : nil)
        }.value
        text = r.0; note = r.1
    }
}

// MARK: terminal drawer

/// Tabs of shells under the conversation (⌃`).
struct TerminalDrawer: View {
    @EnvironmentObject private var shell: ShellModel
    @ObservedObject private var store = TerminalStore.shared
    let workspace: String

    var body: some View {
        let tabs = store.tabs(for: workspace)
        let current = store.current(for: workspace)
        VStack(spacing: 0) {
            HStack(spacing: 4) {
                ForEach(tabs) { t in
                    Button(t.title) { store.selected = t.id }
                        .buttonStyle(RowStyle(selected: current?.id == t.id, height: 24))
                        .fixedSize()
                        .contextMenu { Button("ปิด") { store.close(t) } }
                }
                Button { store.open(cwd: workspace, project: workspace, title: nil, sandboxed: false) } label: { Image(systemName: "plus") }
                    .buttonStyle(IconButtonStyle()).help("เทอร์มินัลใหม่").accessibilityLabel("เทอร์มินัลใหม่")
                Button { store.open(cwd: workspace, project: workspace, title: "จำกัดสิทธิ์", sandboxed: true) } label: {
                    Image(systemName: "lock.shield")
                }
                .buttonStyle(IconButtonStyle()).help("เทอร์มินัลใหม่ที่เขียนได้เฉพาะในโปรเจกต์นี้ เหมือน agent")
                .accessibilityLabel("เทอร์มินัลใหม่แบบจำกัดสิทธิ์")
                Spacer()
                if let t = current {
                    Button { t.clear() } label: { Image(systemName: "eraser") }.buttonStyle(IconButtonStyle())
                        .help("ล้างหน้าจอ").accessibilityLabel("ล้างหน้าจอ")
                    if tabs.count > 1 {
                        Button { store.close(t) } label: { Image(systemName: "xmark") }.buttonStyle(IconButtonStyle())
                            .help("ปิดแท็บนี้").accessibilityLabel("ปิดแท็บนี้")
                    }
                }
                Button { withAnimation(.snappy) { shell.showTerminal = false } } label: { Image(systemName: "chevron.down") }
                    .buttonStyle(IconButtonStyle()).help("ซ่อนเทอร์มินัล (⌃`)").accessibilityLabel("ซ่อนเทอร์มินัล")
            }
            .padding(.horizontal, 10).frame(height: 34)
            if let t = current {
                if let n = t.sandboxNote {
                    Label(n, systemImage: "exclamationmark.triangle").font(Typo.caption).foregroundStyle(Palette.warn)
                        .padding(.horizontal, 10).frame(maxWidth: .infinity, alignment: .leading)
                }
                TerminalHost(tab: t).id(t.id)
            } else {
                Spacer()
            }
        }
        .background(Palette.sidebar)
        .onAppear { if tabs.isEmpty { store.open(cwd: workspace, project: workspace, title: nil, sandboxed: false) } }
    }
}
