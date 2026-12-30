import AppKit
import SwiftUI
import WebKit

// Fenced blocks an agent writes that are better seen than read: diagrams,
// formulas, SVG, web pages, tables of data, diffs and pictures. Each keeps its
// source one press away.

/// Something made in the thread, open in the side panel.
struct Artifact: Equatable {
    enum Kind: Equatable { case html, picture(RichRenderer.Kind) }
    let kind: Kind
    let source: String
    let title: String
}

enum PreviewTarget: Equatable { case address(String), artifact(Artifact) }

enum RichBlock: Equatable {
    case picture(RichRenderer.Kind), page, data(separator: Character), diff, markdown

    /// What the fence's language asks for; `nil` is ordinary code.
    static func of(_ language: String, _ code: String) -> RichBlock? {
        let lang = language.lowercased().prefix { $0.isLetter || $0.isNumber || $0 == "-" }
        switch lang {
        case "mermaid", "mmd": return .picture(.mermaid)
        case "math", "latex", "tex", "katex": return .picture(.math)
        case "svg": return .picture(.svg)
        case "xml" where code.trimmingCharacters(in: .whitespacesAndNewlines).hasPrefix("<svg"): return .picture(.svg)
        // A fragment shown to explain a tag stays code.
        case "html", "htm": return code.localizedCaseInsensitiveContains("<html") || code.localizedCaseInsensitiveContains("<body")
            || code.localizedCaseInsensitiveContains("<!doctype") || code.localizedCaseInsensitiveContains("<style")
            || code.localizedCaseInsensitiveContains("<script") ? .page : nil
        case "csv": return .data(separator: ",")
        case "tsv": return .data(separator: "\t")
        case "diff", "patch": return .diff
        case "markdown", "md": return .markdown
        default: return nil
        }
    }

    var label: String {
        switch self {
        case .picture(.mermaid): "แผนภาพ"
        case .picture(.math): "สูตร"
        case .picture(.svg): "ภาพ SVG"
        case .page: "หน้าเว็บ"
        case .data: "ตาราง"
        case .diff: "diff"
        case .markdown: "เอกสาร"
        }
    }

    /// Rows of a CSV: quotes may hold separators and newlines.
    static func rows(_ text: String, separator: Character) -> [[String]] {
        var rows: [[String]] = [], row: [String] = [], cell = "", quoted = false
        var i = text.startIndex
        func endRow() {
            row.append(cell); cell = ""
            if row != [""] { rows.append(row) }
            row = []
        }
        while i < text.endIndex {
            let c = text[i]
            i = text.index(after: i)
            if quoted {
                if c != "\"" { cell.append(c) }
                else if i < text.endIndex, text[i] == "\"" { cell.append("\""); i = text.index(after: i) }
                else { quoted = false }
            } else if c == "\"" && cell.isEmpty { quoted = true }
            else if c == separator { row.append(cell.trimmingCharacters(in: .whitespaces)); cell = "" }
            else if c.isNewline { endRow() }
            else { cell.append(c) }
        }
        endRow()
        return rows
    }
}

/// The frame around a block that can be seen or read.
struct RichBlockView: View {
    let block: RichBlock
    let language: String
    let code: String
    @State private var reading = false
    @Environment(\.shellRef) private var shell

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 4) {
                Text(block.label).font(Typo.tiny).foregroundStyle(Palette.text3)
                Spacer()
                Button { withAnimation(.snappy(duration: 0.18)) { reading.toggle() } } label: {
                    Image(systemName: reading ? "eye" : "chevron.left.forwardslash.chevron.right").font(.system(size: 11))
                }
                .buttonStyle(IconButtonStyle())
                .help(reading ? "ดูผลลัพธ์" : "ดูโค้ด").accessibilityLabel(reading ? "ดูผลลัพธ์" : "ดูโค้ด")
                if let artifact {
                    Button { shell?.preview(.artifact(artifact)) } label: {
                        Image(systemName: "arrow.up.left.and.arrow.down.right").font(.system(size: 11))
                    }
                    .buttonStyle(IconButtonStyle()).help("เปิดในแผงขวา").accessibilityLabel("เปิดในแผงขวา")
                }
                CopyButton(text: code)
            }
            .padding(.leading, 12).padding(.trailing, 4).frame(height: 30)
            Hairline()
            if reading { CodeText(language: language, code: code) } else { result }
        }
        .background(Palette.surface, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Palette.line))
    }

    private var artifact: Artifact? {
        switch block {
        case .picture(let k): Artifact(kind: .picture(k), source: code, title: block.label)
        case .page: Artifact(kind: .html, source: code, title: Self.pageTitle(code) ?? block.label)
        default: nil
        }
    }

    private static func pageTitle(_ html: String) -> String? {
        guard let m = html.firstMatch(of: #/(?i)<title>\s*([^<]{1,80}?)\s*</title>/#) else { return nil }
        return String(m.1)
    }

    @ViewBuilder
    private var result: some View {
        switch block {
        case .picture(let kind): RichPicture(kind: kind, source: code) { shell?.preview(.artifact(artifact!)) }
        case .page: PageCard(title: Self.pageTitle(code) ?? "หน้าเว็บ", source: code) { shell?.preview(.artifact(artifact!)) }
        case .data(let sep): DataTable(rows: RichBlock.rows(code, separator: sep))
        case .diff: DiffText(text: code)
        case .markdown: MarkdownBody(text: code).padding(14)
        }
    }
}

/// A diagram or formula, drawn once and kept as a picture.
private struct RichPicture: View {
    let kind: RichRenderer.Kind
    let source: String
    let open: () -> Void
    @Environment(\.colorScheme) private var scheme
    @State private var image: NSImage?
    @State private var problem: String?

    var body: some View {
        let shown = image ?? RichRenderer.shared.cached(kind, source, dark: scheme == .dark)
        Group {
            if let shown {
                Button(action: open) {
                    Image(nsImage: shown).resizable().scaledToFit()
                        .frame(maxWidth: shown.size.width, maxHeight: min(shown.size.height, 460))
                        .frame(maxWidth: .infinity).padding(12).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help("เปิดดูใหญ่ในแผงขวา")
                .accessibilityLabel("\(RichBlock.picture(kind).label) กดเพื่อดูใหญ่")
            } else if let problem {
                VStack(alignment: .leading, spacing: 0) {
                    Label("วาดไม่ได้: \(problem)", systemImage: "exclamationmark.triangle").font(Typo.caption)
                        .foregroundStyle(Palette.warn).textSelection(.enabled).padding(12)
                    Hairline()
                    CodeText(language: kind.rawValue, code: source)
                }
            } else {
                HStack(spacing: 8) { Spinner(size: 12); Text("กำลังวาด").font(Typo.caption).foregroundStyle(Palette.text3) }
                    .frame(maxWidth: .infinity).frame(height: 90)
            }
        }
        .task(id: "\(scheme)|\(source.hashValue)") {
            do {
                image = try await RichRenderer.shared.image(kind, source, dark: scheme == .dark)
                problem = nil
            } catch {
                image = nil
                problem = error.localizedDescription
            }
        }
    }
}

/// A page is run only when asked, and then in the side panel.
private struct PageCard: View {
    let title: String
    let source: String
    let open: () -> Void
    @State private var hover = false

    var body: some View {
        Button(action: open) {
            HStack(spacing: 12) {
                Image(systemName: "macwindow").font(.system(size: 20)).foregroundStyle(Palette.accent)
                    .frame(width: 44, height: 44).background(Palette.accentWash, in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(.system(size: 13.5, weight: .medium)).foregroundStyle(Palette.text).lineLimit(1)
                    Text("กดเพื่อเปิดหน้านี้ในแผงขวา · ต่อเน็ตและอ่านไฟล์ไม่ได้").font(Typo.caption).foregroundStyle(Palette.text3)
                }
                Spacer()
                Image(systemName: "play.fill").font(.system(size: 12)).foregroundStyle(hover ? Palette.accent : Palette.text3)
            }
            .padding(12).background(hover ? Palette.hover : .clear).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .accessibilityElement(children: .combine)
    }
}

private struct DataTable: View {
    let rows: [[String]]
    private static let most = 200

    var body: some View {
        let width = rows.map(\.count).max() ?? 0
        ScrollView([.horizontal, .vertical]) {
            Grid(alignment: .topLeading, horizontalSpacing: 0, verticalSpacing: 0) {
                ForEach(Array(rows.prefix(Self.most).enumerated()), id: \.offset) { i, r in
                    if i > 0 { Hairline().gridCellUnsizedAxes(.horizontal) }
                    GridRow {
                        ForEach(0..<width, id: \.self) { c in
                            Text(c < r.count ? r[c] : "").font(.system(size: 12.5, weight: i == 0 ? .semibold : .regular).monospacedDigit())
                                .foregroundStyle(Palette.text).lineLimit(3)
                                .padding(.horizontal, 10).padding(.vertical, 6)
                                .frame(maxWidth: 320, maxHeight: .infinity, alignment: .leading)
                        }
                    }
                }
            }
            .textSelection(.enabled)
        }
        .frame(maxHeight: 360)
        .fixedSize(horizontal: false, vertical: true)
        if rows.count > Self.most {
            Text("แสดง \(Self.most) จาก \(rows.count) แถว").font(Typo.caption).foregroundStyle(Palette.text3).padding(10)
        }
    }
}

private struct DiffText: View {
    let text: String
    var body: some View {
        ScrollView(.horizontal) {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(text.split(separator: "\n", omittingEmptySubsequences: false).enumerated()), id: \.offset) { _, l in
                    let head = l.hasPrefix("+++") || l.hasPrefix("---") || l.hasPrefix("@@") || l.hasPrefix("diff ")
                    let add = !head && l.hasPrefix("+"), del = !head && l.hasPrefix("-")
                    Text(l.isEmpty ? " " : String(l)).font(Typo.mono)
                        .foregroundStyle(head ? Palette.text3 : add ? Palette.ok : del ? Palette.bad : Palette.text)
                        .padding(.horizontal, 12).frame(height: 20)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(add ? Palette.addWash : del ? Palette.delWash : .clear)
                }
            }
            .padding(.vertical, 8).fixedSize(horizontal: true, vertical: false)
        }
    }
}

/// Code, coloured by the core's highlighter once it is known.
struct CodeText: View {
    let language: String
    let code: String
    /// Off while the reply is still being written.
    var settled = true
    @State private var coloured: AttributedString?

    private static let cache = NSCache<NSString, Box>()
    private final class Box { let text: AttributedString; init(_ t: AttributedString) { text = t } }

    var body: some View {
        ScrollView(.horizontal) {
            Group {
                if let c = settled ? coloured ?? Self.cache.object(forKey: "\(language)|\(code)" as NSString)?.text : nil { Text(c) } else { Text(code) }
            }
            .font(Typo.mono).foregroundStyle(Palette.text).lineSpacing(3)
            .padding(12).fixedSize(horizontal: true, vertical: false)
        }
        .task(id: settled ? code.count : -1) {
            guard settled, !language.isEmpty, code.utf8.count < 60_000 else { return }
            let (l, c) = (language, code)
            let key = "\(l)|\(c)" as NSString
            if Self.cache.object(forKey: key) != nil { return }
            let made = await Task.detached(priority: .utility) { Self.colour(c, language: l) }.value
            if let made { Self.cache.setObject(Box(made), forKey: key); coloured = made }
        }
    }

    /// The core picks a language by file name.
    nonisolated static func fileName(_ language: String) -> String {
        let l = language.lowercased().prefix { !$0.isWhitespace && $0 != "{" && $0 != ":" }
        let ext = ["javascript": "js", "typescript": "ts", "python": "py", "rust": "rs", "bash": "sh", "shell": "sh", "zsh": "sh",
                   "ruby": "rb", "kotlin": "kt", "csharp": "cs", "c++": "cpp", "golang": "go", "yml": "yaml", "markdown": "md",
                   "objective-c": "m", "console": "sh"][String(l)] ?? String(l)
        return ext == "dockerfile" ? "Dockerfile" : ext == "makefile" ? "Makefile" : "a.\(ext)"
    }

    nonisolated private static func colour(_ code: String, language: String) -> AttributedString? {
        guard let lines = Engine.highlightSpans(path: fileName(language), text: code), lines.contains(where: { !$0.isEmpty }) else { return nil }
        var out = AttributedString()
        for (i, line) in code.split(separator: "\n", omittingEmptySubsequences: false).enumerated() {
            if i > 0 { out += AttributedString("\n") }
            let bytes = Array(line.utf8)
            var at = 0
            func add(_ end: Int, _ colour: Color?) {
                guard end > at, end <= bytes.count else { return }
                var s = AttributedString(String(decoding: bytes[at..<end], as: UTF8.self))
                if let colour { s.foregroundColor = colour }
                out += s
                at = end
            }
            for span in i < lines.count ? lines[i] : [] where span.count == 3 && span[0] >= at {
                add(span[0], nil)
                add(span[0] + span[1], Palette.syntax(span[2]))
            }
            add(bytes.count, nil)
        }
        return out
    }
}

/// `![alt](path)`: a picture in the project. One on the web is a link, since
/// loading it would tell its server that this was read.
struct ImageBlock: View {
    let alt: String
    let target: String
    @Environment(\.shellRef) private var shell
    @State private var image: NSImage?
    @State private var missing = false

    var body: some View {
        Group {
            if let image {
                Button { if let file { NSWorkspace.shared.open(file) } } label: {
                    Image(nsImage: image).resizable().scaledToFit()
                        .frame(maxWidth: min(image.size.width, 640), maxHeight: min(image.size.height, 460), alignment: .leading)
                        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Palette.line))
                }
                .buttonStyle(.plain).help(alt.isEmpty ? target : alt).accessibilityLabel(alt.isEmpty ? "ภาพ" : alt)
            } else if let web = URL(string: target), ["http", "https"].contains(web.scheme ?? "") {
                Link(destination: web) { Label(alt.isEmpty ? target : alt, systemImage: "photo") }.font(Typo.body)
            } else {
                Label(missing ? "ไม่พบภาพ \(target)" : alt, systemImage: "photo").font(Typo.small).foregroundStyle(Palette.text3)
            }
        }
        .task(id: target) {
            guard let file else { missing = true; return }
            image = await Task.detached { NSImage(contentsOf: file) }.value
            missing = image == nil
        }
    }

    private var file: URL? {
        guard !target.contains("://") || target.hasPrefix("file://") else { return nil }
        let path = target.hasPrefix("file://") ? URL(string: target)?.path ?? "" : target.removingPercentEncoding ?? target
        if path.hasPrefix("/") { return URL(fileURLWithPath: path) }
        guard let root = shell?.engine.current.workdir, !root.isEmpty else { return nil }
        return URL(fileURLWithPath: root).appendingPathComponent(path)
    }
}

/// Pinch or ⌘-scroll to zoom, drag to move.
struct ZoomImage: NSViewRepresentable {
    let image: NSImage

    func makeNSView(context: Context) -> NSScrollView {
        let v = NSScrollView()
        v.allowsMagnification = true
        v.minMagnification = 0.2
        v.maxMagnification = 6
        v.hasVerticalScroller = true
        v.hasHorizontalScroller = true
        v.autohidesScrollers = true
        v.drawsBackground = false
        v.contentView = Centered()
        v.documentView = NSImageView()
        return v
    }

    func updateNSView(_ v: NSScrollView, context: Context) {
        guard let doc = v.documentView as? NSImageView, doc.image !== image else { return }
        doc.image = image
        doc.frame = NSRect(origin: .zero, size: NSSize(width: image.size.width + 32, height: image.size.height + 32))
        DispatchQueue.main.async {
            guard v.bounds.width > 0 else { return }
            v.magnification = min(2, min(v.bounds.width / doc.frame.width, v.bounds.height / doc.frame.height))
        }
    }

    private final class Centered: NSClipView {
        override func constrainBoundsRect(_ proposed: NSRect) -> NSRect {
            var r = super.constrainBoundsRect(proposed)
            guard let d = documentView else { return r }
            if r.width > d.frame.width { r.origin.x = (d.frame.width - r.width) / 2 }
            if r.height > d.frame.height { r.origin.y = (d.frame.height - r.height) / 2 }
            return r
        }
    }
}

/// The side panel's view of something made in the thread.
struct ArtifactPane: View {
    let artifact: Artifact
    let close: () -> Void
    @Environment(\.colorScheme) private var scheme
    @State private var image: NSImage?
    @State private var problem: String?
    @State private var reading = false

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 4) {
                Button(action: close) { Image(systemName: "xmark") }.buttonStyle(IconButtonStyle())
                    .help("ปิด แล้วกลับไปหน้าเว็บ").accessibilityLabel("ปิด")
                Text(artifact.title).font(.system(size: 13, weight: .medium)).foregroundStyle(Palette.text).lineLimit(1)
                Spacer()
                Button { reading.toggle() } label: { Image(systemName: reading ? "eye" : "chevron.left.forwardslash.chevron.right") }
                    .buttonStyle(IconButtonStyle(on: reading)).help(reading ? "ดูผลลัพธ์" : "ดูโค้ด").accessibilityLabel(reading ? "ดูผลลัพธ์" : "ดูโค้ด")
                Button(action: save) { Image(systemName: "square.and.arrow.down") }
                    .buttonStyle(IconButtonStyle()).help("บันทึกเป็นไฟล์").accessibilityLabel("บันทึกเป็นไฟล์")
                CopyButton(text: artifact.source)
            }
            .padding(.horizontal, 10).frame(height: 40)
            Hairline()
            if reading {
                ScrollView { CodeText(language: artifact.kind == .html ? "html" : "", code: artifact.source).frame(maxWidth: .infinity, alignment: .leading) }
            } else if artifact.kind == .html {
                ArtifactWeb(html: artifact.source).id(artifact.source)
            } else if let image {
                ZoomImage(image: image)
            } else if let problem {
                ContentUnavailableView("วาดไม่ได้", systemImage: "exclamationmark.triangle", description: Text(problem))
            } else {
                Spinner(size: 18).frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .task(id: "\(scheme)|\(artifact.source.hashValue)") {
            guard case .picture(let kind) = artifact.kind else { return }
            do { image = try await RichRenderer.shared.image(kind, artifact.source, dark: scheme == .dark); problem = nil }
            catch { image = nil; problem = error.localizedDescription }
        }
    }

    private func save() {
        let panel = NSSavePanel()
        let pdf: Data? = image.flatMap { $0.representations.compactMap { ($0 as? NSPDFImageRep)?.pdfRepresentation }.first }
        panel.nameFieldStringValue = artifact.kind == .html ? "\(artifact.title).html" : artifact.kind == .picture(.svg) ? "image.svg" : "diagram.pdf"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        let data = artifact.kind == .html || artifact.kind == .picture(.svg) ? Data(artifact.source.utf8) : pdf ?? Data(artifact.source.utf8)
        do { try data.write(to: url) } catch { NSAlert(error: error).runModal() }
    }
}

/// A generated page, running with no network, no files and no cookies.
private struct ArtifactWeb: NSViewRepresentable {
    let html: String

    func makeCoordinator() -> Guard { Guard() }

    func makeNSView(context: Context) -> WKWebView {
        let v = ArtifactPreviewSecurity.makeWebView()
        v.navigationDelegate = context.coordinator
        v.loadHTMLString(ArtifactPreviewSecurity.sandboxedHTML(html), baseURL: nil)
        return v
    }

    func updateNSView(_ v: WKWebView, context: Context) {}

    final class Guard: NSObject, WKNavigationDelegate {
        func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                     decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void) {
            decisionHandler(ArtifactPreviewSecurity.allowsNavigation(action.request.url, artifact: true) ? .allow : .cancel)
        }
    }
}
