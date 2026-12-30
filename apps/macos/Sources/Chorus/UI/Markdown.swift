import SwiftUI

/// A reply being written, in two parts: what is finished, which SwiftUI leaves
/// alone while its text stays the same, and the paragraph still growing. As
/// one view every token laid out the whole reply again.
struct LiveMarkdown: View {
    let text: String

    var body: some View {
        let cut = Self.cut(text)
        VStack(alignment: .leading, spacing: 10) {
            if cut > text.startIndex { MarkdownBody(text: String(text[..<cut])) }
            MarkdownBody(text: String(text[cut...]), cached: false, first: cut == text.startIndex)
        }
    }

    /// Where the last block that nothing before it can still join begins: past
    /// a blank line, outside a fence, and not the next item of a list. Reads
    /// bytes, not characters: this runs on the whole reply, many times a second.
    static func cut(_ text: String) -> String.Index {
        var cut = 0, fenced = false, afterBlank = false
        var copy = text
        copy.withUTF8 { u in
            var i = 0
            while i < u.count {
                var end = i
                while end < u.count, u[end] != 10 { end += 1 }
                var c = i
                while c < end, u[c] == 32 || u[c] == 9 || u[c] == 13 { c += 1 }
                let blank = c == end
                if !blank {
                    let fence = c + 2 < end && u[c] == 96 && u[c + 1] == 96 && u[c + 2] == 96
                    if afterBlank, !fenced, c == i, !mayBeItem(u, c, end) { cut = i }
                    if fence { fenced.toggle() }
                }
                afterBlank = blank
                i = end + 1
            }
        }
        return text.utf8.index(text.startIndex, offsetBy: cut)
    }

    /// `- x`, `2. x`, or the first character of one that is still arriving.
    private static func mayBeItem(_ u: UnsafeBufferPointer<UInt8>, _ c: Int, _ end: Int) -> Bool {
        if (48...57).contains(u[c]) { return true }
        return [45, 42, 43].contains(u[c]) && (c + 1 == end || u[c + 1] == 32)
    }
}

/// An agent's reply: paragraphs, headings, lists, tables, quotes and fenced
/// code, each parsed once per text. Inline marks go through Foundation's
/// Markdown; the block structure is read here because `Text` draws none of it.
struct MarkdownBody: View {
    let text: String
    var cached = true
    /// Starts the reply (a heading there needs no room above it).
    var first = true

    private static let blockCache = RenderCache<[Block]>(limit: 400)
    fileprivate static let proseCache = RenderCache<AttributedString?>(limit: 1200)

    var body: some View {
        let blocks = cached ? Self.blockCache.value(for: text) { Self.blocks(text) } : Self.blocks(text)
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { i, b in
                // A streaming reply re-parses only its last block.
                let settled = cached || i < blocks.count - 1
                switch b {
                case .prose(let s): Prose(text: s, cached: settled)
                case .heading(let level, let s):
                    Prose(text: s, cached: settled, font: .system(size: level == 1 ? 18 : level == 2 ? 16 : 14, weight: .semibold))
                        .padding(.top, i == 0 && first ? 0 : 6)
                case .list(let items): ListBlock(items: items, cached: settled)
                case .quote(let s): QuoteBlock(text: s, cached: settled)
                case .image(let alt, let target): ImageBlock(alt: alt, target: target)
                case .table(let t): TableBlock(table: t, cached: settled)
                case .rule: Hairline().padding(.vertical, 4)
                case .code(let lang, let s):
                    // Drawn once it is whole: half a diagram is an error.
                    if settled, let rich = RichBlock.of(lang, s) {
                        RichBlockView(block: rich, language: lang, code: s)
                    } else {
                        CodeBlock(language: lang, code: s, settled: settled)
                    }
                }
            }
        }
        .textSelection(.enabled)
    }

    // MARK: blocks

    struct Item: Equatable {
        var depth: Int
        var marker: String
        var text: String
        /// `- [x]`: a task, done or not.
        var done: Bool?
    }

    struct Table: Equatable {
        var header: [String]
        var alignment: [HorizontalAlignment]
        var rows: [[String]]
    }

    enum Block: Equatable {
        case prose(String), heading(Int, String), list([Item]), quote(String), table(Table), rule, code(String, String)
        case image(alt: String, target: String)
    }

    static func blocks(_ text: String) -> [Block] {
        var out: [Block] = []
        var prose: [String] = [], quote: [String] = [], items: [Item] = [], indents: [Int] = []
        var code: [Substring] = []
        var lang = "", inCode = false

        // One block per paragraph: while a reply streams, every finished one
        // is parsed once and only the last is parsed again per token.
        func flush() {
            if !prose.isEmpty { out.append(.prose(prose.joined(separator: "\n"))); prose = [] }
            if !quote.isEmpty { out.append(.quote(quote.joined(separator: "\n"))); quote = [] }
            if !items.isEmpty { out.append(.list(items)); items = []; indents = [] }
        }

        let lines = text.split(separator: "\n", omittingEmptySubsequences: false)
        var i = 0
        while i < lines.count {
            let line = lines[i]
            i += 1
            let t = line.trimmingCharacters(in: .whitespaces)
            if t.hasPrefix("```") {
                if inCode {
                    out.append(.code(lang, code.joined(separator: "\n"))); code = []; inCode = false
                } else {
                    flush()
                    lang = String(t.dropFirst(3)); inCode = true
                }
                continue
            }
            if inCode { code.append(line); continue }
            // A formula on lines of its own: `$$ … $$` or `\[ … \]`.
            if let close = t.hasPrefix("$$") ? "$$" : t.hasPrefix("\\[") ? "\\]" : nil {
                var body = String(t.dropFirst(2)), whole = body.hasSuffix(close), j = i
                while !whole, j < lines.count, j - i < 200 {
                    body += "\n" + lines[j]
                    whole = lines[j].trimmingCharacters(in: .whitespaces).hasSuffix(close)
                    j += 1
                }
                if whole {
                    flush()
                    body = body.trimmingCharacters(in: .whitespacesAndNewlines)
                    out.append(.code("math", String(body.dropLast(2)).trimmingCharacters(in: .whitespacesAndNewlines)))
                    i = j
                    continue
                }
            }
            if t.hasPrefix("!["), let m = t.wholeMatch(of: #/!\[([^\]]*)\]\(\s*<?([^)>\s]+)>?(?:\s+"[^"]*")?\s*\)/#) {
                flush()
                out.append(.image(alt: String(m.1), target: String(m.2)))
                continue
            }
            if t.isEmpty {
                // A list goes on over blank lines while the next line is still part of it.
                let next = lines[i...].first { !$0.trimmingCharacters(in: .whitespaces).isEmpty }
                if !items.isEmpty, let next, item(next) != nil || next.hasPrefix("  ") { continue }
                flush()
                continue
            }
            if let (indent, parsed) = item(line) {
                if items.isEmpty { flush() }
                while let last = indents.last, indent < last { indents.removeLast() }
                if indents.last.map({ indent > $0 }) ?? true { indents.append(indent) }
                var it = parsed
                it.depth = min(indents.count - 1, 5)
                items.append(it)
                continue
            }
            if !items.isEmpty {
                if line.hasPrefix(" ") || (heading(t) == nil && !t.hasPrefix(">") && !t.hasPrefix("|") && !lines[i - 2].allSatisfy(\.isWhitespace)) {
                    items[items.count - 1].text += "\n" + t
                    continue
                }
                flush()
            }
            if t.hasPrefix("|") || t.contains(" | "), i < lines.count, let align = separator(lines[i]) {
                let head = cells(t)
                if head.count == align.count {
                    flush()
                    var rows: [[String]] = []
                    i += 1
                    while i < lines.count {
                        let r = lines[i].trimmingCharacters(in: .whitespaces)
                        guard !r.isEmpty, r.contains("|") else { break }
                        let c = cells(r)
                        rows.append((0..<head.count).map { $0 < c.count ? c[$0] : "" })
                        i += 1
                    }
                    out.append(.table(Table(header: head, alignment: align, rows: rows)))
                    continue
                }
            }
            if let (level, s) = heading(t) { flush(); out.append(.heading(level, s)); continue }
            if t.count >= 3, Set(t).count == 1, "-*_".contains(t.first!) { flush(); out.append(.rule); continue }
            if t.hasPrefix(">") {
                if !prose.isEmpty { flush() }
                quote.append(t.dropFirst().trimmingCharacters(in: .whitespaces))
                continue
            }
            if !quote.isEmpty { flush() }
            prose.append(String(line))
        }
        if inCode { out.append(.code(lang, code.joined(separator: "\n"))) }
        flush()
        return out
    }

    private static func heading(_ t: String) -> (Int, String)? {
        let level = t.prefix { $0 == "#" }.count
        guard (1...6).contains(level), t.dropFirst(level).first == " " else { return nil }
        return (level, t.dropFirst(level).trimmingCharacters(in: .whitespaces))
    }

    /// `  - text`, `2. text`: how far in it starts, and the item.
    private static func item(_ line: Substring) -> (Int, Item)? {
        let indent = line.prefix { $0 == " " || $0 == "\t" }.reduce(0) { $0 + ($1 == "\t" ? 4 : 1) }
        let t = line.drop { $0 == " " || $0 == "\t" }
        var marker = "•", rest: Substring
        if let c = t.first, "-*+".contains(c), t.dropFirst().first == " " {
            rest = t.dropFirst(2)
        } else {
            let digits = t.prefix { $0.isASCII && $0.isNumber }
            let after = t.dropFirst(digits.count)
            guard (1...3).contains(digits.count), let dot = after.first, dot == "." || dot == ")",
                  after.dropFirst().first == " " else { return nil }
            marker = "\(digits)."
            rest = after.dropFirst(2)
        }
        var done: Bool?
        for (box, value) in [("[ ] ", false), ("[x] ", true), ("[X] ", true)] where rest.hasPrefix(box) {
            done = value
            rest = rest.dropFirst(4)
        }
        return (indent, Item(depth: 0, marker: marker, text: rest.trimmingCharacters(in: .whitespaces), done: done))
    }

    /// `|---|:-:|--:|` under a table's header.
    private static func separator(_ line: Substring) -> [HorizontalAlignment]? {
        guard line.contains("-"), line.contains("|"), line.allSatisfy({ "|-: \t".contains($0) }) else { return nil }
        let c = cells(line.trimmingCharacters(in: .whitespaces))
        guard !c.isEmpty, c.allSatisfy({ $0.contains("-") }) else { return nil }
        return c.map { $0.hasSuffix(":") ? ($0.hasPrefix(":") ? .center : .trailing) : .leading }
    }

    private static func cells(_ row: String) -> [String] {
        var out = [""], escaped = false, code = false
        var body = Substring(row)
        if body.hasPrefix("|") { body = body.dropFirst() }
        if body.hasSuffix("|") && !body.hasSuffix("\\|") { body = body.dropLast() }
        for ch in body {
            if escaped {
                if ch != "|" { out[out.count - 1].append("\\") }
                out[out.count - 1].append(ch)
                escaped = false
            } else if ch == "\\" { escaped = true }
            else if ch == "|" && !code { out.append("") }
            else {
                if ch == "`" { code.toggle() }
                out[out.count - 1].append(ch)
            }
        }
        return out.map { $0.trimmingCharacters(in: .whitespaces) }
    }

    // MARK: drawing

    private struct Prose: View {
        let text: String
        var cached = true
        var font = Typo.body
        var color = Palette.text
        private static func parse(_ text: String) -> AttributedString? {
            try? AttributedString(markdown: text, options: .init(allowsExtendedAttributes: true,
                                                                  interpretedSyntax: .inlineOnlyPreservingWhitespace))
        }
        var body: some View {
            let parsed = cached ? MarkdownBody.proseCache.value(for: text) { Self.parse(text) } : Self.parse(text)
            Group {
                if let a = parsed { Text(a) } else { Text(text) }
            }
            .font(font).lineSpacing(4)
            .foregroundStyle(color)
            .fixedSize(horizontal: false, vertical: true)
        }
    }

    private struct ListBlock: View {
        let items: [Item]
        let cached: Bool
        var body: some View {
            VStack(alignment: .leading, spacing: 5) {
                ForEach(Array(items.enumerated()), id: \.offset) { i, item in
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Group {
                            if let done = item.done {
                                Image(systemName: done ? "checkmark.square.fill" : "square")
                                    .font(.system(size: 12)).foregroundStyle(done ? Palette.ok : Palette.text3)
                                    .accessibilityLabel(done ? "เสร็จแล้ว" : "ยังไม่เสร็จ")
                            } else {
                                Text(item.marker).font(Typo.body.monospacedDigit()).foregroundStyle(Palette.text3)
                            }
                        }
                        .frame(minWidth: item.marker == "•" ? 12 : 20, alignment: .trailing)
                        Prose(text: item.text, cached: cached || i < items.count - 1)
                    }
                    .padding(.leading, CGFloat(item.depth) * 20)
                }
            }
        }
    }

    private struct TableBlock: View {
        let table: Table
        let cached: Bool

        var body: some View {
            Group {
                // Many columns squeezed into the thread read as confetti.
                if table.header.count > 5 {
                    ScrollView(.horizontal) { grid.fixedSize(horizontal: true, vertical: false) }
                } else {
                    grid
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Palette.line))
        }

        private var grid: some View {
            Grid(alignment: .topLeading, horizontalSpacing: 0, verticalSpacing: 0) {
                GridRow { row(table.header, weight: .semibold, cached: cached, fill: Palette.surface) }
                ForEach(Array(table.rows.enumerated()), id: \.offset) { i, r in
                    Hairline().gridCellUnsizedAxes(.horizontal)
                    GridRow { row(r, weight: .regular, cached: cached || i < table.rows.count - 1) }
                }
            }
        }

        private func row(_ cells: [String], weight: Font.Weight, cached: Bool, fill: Color = .clear) -> some View {
            ForEach(Array(cells.enumerated()), id: \.offset) { i, c in
                Prose(text: c, cached: cached, font: .system(size: 13, weight: weight))
                    .multilineTextAlignment(table.alignment[i] == .trailing ? .trailing : table.alignment[i] == .center ? .center : .leading)
                    .padding(.horizontal, 10).padding(.vertical, 7)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: Alignment(horizontal: table.alignment[i], vertical: .top))
                    .background(fill)
                    .gridColumnAlignment(table.alignment[i])
            }
        }
    }

    /// A quote, or a note when it opens with `[!NOTE]` and the like.
    private struct QuoteBlock: View {
        let text: String
        let cached: Bool

        var body: some View {
            let lines = text.split(separator: "\n", maxSplits: 1, omittingEmptySubsequences: false).map(String.init)
            if let (label, symbol, tint) = Self.note(lines[0]) {
                VStack(alignment: .leading, spacing: 5) {
                    Label(label, systemImage: symbol).font(.system(size: 12.5, weight: .semibold)).foregroundStyle(tint)
                    if lines.count > 1 { Prose(text: lines[1], cached: cached) }
                }
                .padding(.horizontal, 12).padding(.vertical, 10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(tint.opacity(0.09), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            } else {
                Prose(text: text, cached: cached, color: Palette.text2)
                    .padding(.leading, 12)
                    .overlay(alignment: .leading) { Rectangle().fill(Palette.line2).frame(width: 3) }
            }
        }

        private static func note(_ line: String) -> (String, String, Color)? {
            switch line.trimmingCharacters(in: .whitespaces).uppercased() {
            case "[!NOTE]": ("หมายเหตุ", "info.circle.fill", Palette.accent)
            case "[!TIP]": ("เคล็ดลับ", "lightbulb.fill", Palette.ok)
            case "[!IMPORTANT]": ("สำคัญ", "exclamationmark.bubble.fill", Palette.accent)
            case "[!WARNING]": ("ระวัง", "exclamationmark.triangle.fill", Palette.warn)
            case "[!CAUTION]": ("อันตราย", "exclamationmark.octagon.fill", Palette.bad)
            default: nil
            }
        }
    }

    private struct CodeBlock: View {
        let language: String
        let code: String
        var settled = true
        var body: some View {
            VStack(alignment: .leading, spacing: 0) {
                HStack {
                    Text(language.isEmpty ? "code" : language).font(Typo.tiny).foregroundStyle(Palette.text3)
                    Spacer()
                    CopyButton(text: code)
                }
                .padding(.leading, 12).padding(.trailing, 4).frame(height: 30)
                Hairline()
                CodeText(language: language, code: code, settled: settled)
            }
            .background(Palette.surface, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Palette.line))
        }
    }
}
