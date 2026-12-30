import Foundation

enum Markdown {
    enum Block {
        case text(AttributedString)
        case code(String)
    }

    static func parse(_ source: String) -> [Block] {
        var blocks: [Block] = []
        var buffer: [String] = []
        var fence: String?
        func flush() {
            let value = buffer.joined(separator: "\n")
            buffer.removeAll()
            if fence != nil { blocks.append(.code(value)); return }
            let prose = value.trimmingCharacters(in: .newlines)
            guard !prose.isEmpty else { return }
            let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
            let styled = try? AttributedString(markdown: prose, options: options)
            blocks.append(.text(styled ?? AttributedString(prose)))
        }
        for line in source.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n") {
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if let marker = fence {
                if trimmed.hasPrefix(marker), trimmed.allSatisfy({ $0 == marker.first }) {
                    flush()
                    fence = nil
                } else { buffer.append(line) }
            } else if let first = trimmed.first, first == "~" || first == "`",
                      trimmed.prefix(while: { $0 == first }).count >= 3 {
                flush()
                fence = String(trimmed.prefix(while: { $0 == first }))
            } else { buffer.append(line) }
        }
        if !buffer.isEmpty { flush() }
        return blocks
    }
}
