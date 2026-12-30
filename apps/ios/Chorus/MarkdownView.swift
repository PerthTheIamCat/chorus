import SwiftUI

struct MarkdownView: View {
    let text: String

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            ForEach(Array(Markdown.parse(text).enumerated()), id: \.offset) { _, block in
                switch block {
                case .text(let prose): Text(prose)
                case .code(let code):
                    ScrollView(.horizontal) {
                        Text(verbatim: code).font(.system(.callout, design: .monospaced))
                            .fixedSize().padding(12)
                    }
                    .background(.quaternary, in: .rect(cornerRadius: 10))
                    .accessibilityLabel("โค้ด")
                }
            }
        }.textSelection(.enabled)
    }
}
