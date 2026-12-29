import SwiftUI

// What an agent did between two messages, one row per tool call: the file and
// how much of it changed, the command, and whether it went through. The ledger
// keeps each call as `kind: title`, its diffs, then `title → status` with the
// output (`render::encode_tool_result`); this pairs them up for drawing.

struct ToolStep: Identifiable, Equatable {
    enum Kind { case read, edit, run, search, web, agent, other }
    enum State { case open, running, ok, failed }
    struct Change: Equatable { let path: String; let added: Int; let removed: Int }

    let id: Int
    var kind: Kind
    var title: String
    var state: State = .open
    var exit: Int?
    var output = ""
    var changes: [Change] = []
    /// The provider's own id of a sub-agent, to match its result.
    var child: String?

    var added: Int { changes.reduce(0) { $0 + $1.added } }
    var removed: Int { changes.reduce(0) { $0 + $1.removed } }

    /// The files it touched or read, without the folder.
    var file: String? {
        let paths = changes.map(\.path).reduce(into: [String]()) { if !$0.contains($1) { $0.append($1) } }
        if let first = paths.first {
            return Self.name(first) + (paths.count > 1 ? " +\(paths.count - 1)" : "")
        }
        guard kind == .read || kind == .edit else { return nil }
        let words = title.split(separator: " ", maxSplits: 1).map(String.init)
        guard words.count == 2, Self.verbs.contains(words[0].lowercased()) else { return nil }
        return Self.name(words[1])
    }

    var verb: String {
        switch kind {
        case .read: "อ่าน"
        case .edit: "แก้"
        case .run: "รัน"
        case .search: "ค้น"
        case .web: "เว็บ"
        case .agent: "งานย่อย"
        case .other: "ใช้"
        }
    }

    var symbol: String {
        switch kind {
        case .read: "doc.text"
        case .edit: "pencil"
        case .run: "terminal"
        case .search: "magnifyingglass"
        case .web: "globe"
        case .agent: "person.2"
        case .other: "wrench.and.screwdriver"
        }
    }

    /// The one thing worth reading: the file, else the call itself.
    var label: String { file ?? title }

    private static let verbs: Set<String> = ["read", "edit", "write", "view", "อ่าน", "แก้"]

    private static func name(_ path: String) -> String {
        // "Read src/a.rs (1 - 20)": the range belongs to the name shown.
        let cut = path.range(of: " (")?.lowerBound ?? path.endIndex
        return (String(path[..<cut]) as NSString).lastPathComponent + path[cut...]
    }

    /// `kind: title`, the ledger's row; a title alone when it is live.
    init(id: Int, call body: String) {
        self.id = id
        if body.hasPrefix("{"), let o = Self.object(body) {
            kind = .agent
            switch o["event"] as? String {
            case "subagent_spawned":
                title = [o["name"], o["task"]].compactMap { $0 as? String }.first { !$0.isEmpty } ?? "agent"
                child = o["sessionId"] as? String
            case "orchestra_plan": title = "วางแผนแจกงาน"
            default: kind = .other; title = o["event"] as? String ?? "เครื่องมือ"
            }
            return
        }
        let parts = body.split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false)
        let acp = parts.count == 2 ? String(parts[0]) : ""
        let known = ["read", "edit", "delete", "move", "search", "execute", "think", "fetch", "switch_mode", "other", ""]
        let text = parts.count == 2 && known.contains(acp) ? String(parts[1]) : body
        title = Self.oneLine(text)
        switch acp {
        case "read": kind = .read
        case "edit", "delete", "move": kind = .edit
        case "search": kind = .search
        case "execute": kind = .run
        case "fetch": kind = .web
        default: kind = Self.guess(title)
        }
        // Codex reports an MCP call as `execute: server: tool`.
        if title.hasPrefix("chorus: ") { kind = .other }
    }

    private static func guess(_ title: String) -> Kind {
        switch title.split(separator: " ").first?.lowercased() {
        case "read", "view", "อ่าน": .read
        case "edit", "write", "แก้": .edit
        case "grep", "find", "glob": .search
        case "fetch", "websearch": .web
        default: .other
        }
    }

    static func oneLine(_ s: String) -> String {
        s.split(whereSeparator: \.isNewline).joined(separator: " ").trimmingCharacters(in: .whitespaces)
    }

    fileprivate static func object(_ body: String) -> [String: Any]? {
        try? JSONSerialization.jsonObject(with: Data(body.utf8)) as? [String: Any]
    }

    /// Lines an edit adds and removes. The ledger's diff lists the whole old
    /// text then the whole new text, so what both share at the ends is context.
    static func change(diff body: String) -> Change? {
        var path = "", old: [Substring] = [], new: [Substring] = []
        for line in body.split(separator: "\n", omittingEmptySubsequences: false) {
            if line.hasPrefix("+++ ") && path.isEmpty { path = String(line.dropFirst(4)) }
            else if line.hasPrefix("--- ") && path.isEmpty { continue }
            else if line.hasPrefix("+") { new.append(line.dropFirst()) }
            else if line.hasPrefix("-") { old.append(line.dropFirst()) }
        }
        guard !path.isEmpty else { return nil }
        var a = old[...], b = new[...]
        while let x = a.first, x == b.first { a.removeFirst(); b.removeFirst() }
        while let x = a.last, x == b.last { a.removeLast(); b.removeLast() }
        return Change(path: path, added: b.count, removed: a.count)
    }
}

/// Everything between two messages, one card.
struct ToolRun {
    let firstSeq: Int64
    private(set) var steps: [ToolStep] = []

    init(firstSeq: Int64) { self.firstSeq = firstSeq }

    mutating func add(kind: String, body: String) {
        switch kind {
        case "tool_call": steps.append(ToolStep(id: steps.count, call: body))
        case "diff":
            guard let c = ToolStep.change(diff: body) else { return }
            let i = steps.lastIndex { $0.state == .open && $0.kind == .edit } ?? steps.lastIndex { $0.state == .open }
            if let i {
                steps[i].kind = .edit
                steps[i].changes.append(c)
            } else {
                var s = ToolStep(id: steps.count, call: "edit: Edit \(c.path)")
                s.changes = [c]
                s.state = .ok
                steps.append(s)
            }
        default: finish(body)
        }
    }

    private mutating func finish(_ body: String) {
        if body.hasPrefix("{"), let o = ToolStep.object(body) {
            guard let child = o["sessionId"] as? String, let i = steps.lastIndex(where: { $0.child == child }) else { return }
            steps[i].state = (o["state"] as? String) == "completed" ? .ok : .failed
            steps[i].output = o["message"] as? String ?? ""
            return
        }
        var lines = body.split(separator: "\n", omittingEmptySubsequences: false)
        let head = String(lines.removeFirst())
        guard let arrow = head.range(of: " → ", options: .backwards) else { return }
        let title = ToolStep.oneLine(String(head[..<arrow.lowerBound]))
        let status = head[arrow.upperBound...].trimmingCharacters(in: .whitespaces)
        var exit: Int?
        if let l = lines.first, l.hasPrefix("[exit "), l.hasSuffix("]"), let n = Int(l.dropFirst(6).dropLast()) {
            exit = n
            lines.removeFirst()
        }
        let i: Int
        if let found = steps.firstIndex(where: { $0.state == .open && $0.title == title })
            ?? steps.firstIndex(where: { $0.state == .open }) {
            i = found
        } else {
            i = steps.count
            steps.append(ToolStep(id: i, call: title))
        }
        steps[i].exit = exit
        steps[i].output = lines.joined(separator: "\n").trimmingCharacters(in: .newlines)
        steps[i].state = ["completed", "success", "ok"].contains(status) && (exit ?? 0) == 0 ? .ok : .failed
    }

    var failed: Int { steps.filter { $0.state == .failed }.count }

    /// "อ่าน 4 · แก้ 2 ไฟล์ +10 −3 · รัน 3 · ล้ม 1"
    var summary: String {
        func n(_ k: ToolStep.Kind) -> Int { steps.filter { $0.kind == k }.count }
        var parts: [String] = []
        let looked = n(.read) + n(.search)
        if looked > 0 { parts.append("อ่านและค้น \(looked)") }
        let edits = steps.filter { $0.kind == .edit }
        if !edits.isEmpty {
            let files = Set(edits.flatMap { s in s.changes.isEmpty ? [s.label] : s.changes.map(\.path) }).count
            let add = edits.reduce(0) { $0 + $1.added }, del = edits.reduce(0) { $0 + $1.removed }
            parts.append("แก้ \(files) ไฟล์" + (add > 0 ? " +\(add)" : "") + (del > 0 ? " −\(del)" : ""))
        }
        if n(.run) > 0 { parts.append("รัน \(n(.run)) คำสั่ง") }
        if n(.web) > 0 { parts.append("เว็บ \(n(.web))") }
        if n(.agent) > 0 { parts.append("งานย่อย \(n(.agent))") }
        if n(.other) > 0 { parts.append("เครื่องมืออื่น \(n(.other))") }
        if failed > 0 { parts.append("ล้ม \(failed)") }
        return parts.joined(separator: " · ")
    }

    /// Shown while a long run is folded: what changed and what failed.
    var highlights: [ToolStep] {
        Array(steps.filter { $0.kind == .edit || $0.state == .failed }.suffix(Self.short))
    }

    /// Runs this short are shown whole.
    static let short = 4
}

// MARK: drawing

struct ToolRunCard: View {
    let run: ToolRun
    @State private var open = false

    var body: some View {
        let long = run.steps.count > ToolRun.short
        let shown = long && !open ? run.highlights : run.steps
        VStack(alignment: .leading, spacing: 0) {
            if long {
                Button { withAnimation(.snappy(duration: 0.18)) { open.toggle() } } label: {
                    HStack(spacing: 8) {
                        Image(systemName: "chevron.right").font(.system(size: 9, weight: .bold))
                            .rotationEffect(.degrees(open ? 90 : 0))
                        Text(run.summary).font(Typo.small).lineLimit(1)
                        Spacer(minLength: 0)
                    }
                    .foregroundStyle(Palette.text2)
                    .padding(.horizontal, 10).frame(height: 32)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityHint(open ? "ซ่อนรายการ" : "ดูทุกขั้น")
                if !shown.isEmpty { Hairline() }
            }
            ForEach(shown) { ToolStepRow(step: $0) }
        }
        .padding(.vertical, long ? 0 : 3)
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Palette.line))
        .padding(.leading, Gutter.text)
    }
}

extension EnvironmentValues {
    @Entry var shellRef: ShellModel?
}

/// One call. A row with output opens it; an edit opens the file's diff.
struct ToolStepRow: View {
    // Not observed: a thread has hundreds of rows and the shell changes with
    // every key typed.
    @Environment(\.shellRef) private var shell
    let step: ToolStep
    @State private var open = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button(action: act) {
                HStack(spacing: 8) {
                    Image(systemName: step.symbol).font(.system(size: 11)).foregroundStyle(Palette.text3).frame(width: 14)
                    Text(step.verb).font(Typo.caption).foregroundStyle(Palette.text3)
                    Text(step.label).font(Typo.monoSmall).foregroundStyle(Palette.text2).lineLimit(1).truncationMode(.tail)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if step.added > 0 { Text("+\(step.added)").font(Typo.monoSmall).foregroundStyle(Palette.ok) }
                    if step.removed > 0 { Text("−\(step.removed)").font(Typo.monoSmall).foregroundStyle(Palette.bad) }
                    outcome
                }
                .padding(.horizontal, 10).frame(height: 28)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help(step.title)
            .accessibilityElement(children: .combine)
            if open {
                ScrollView {
                    Text(step.output).font(Typo.monoSmall).foregroundStyle(Palette.text2).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading).padding(10)
                }
                .frame(maxHeight: 220)
                .fixedSize(horizontal: false, vertical: true)
                .background(Palette.hover)
            }
        }
    }

    @ViewBuilder
    private var outcome: some View {
        switch step.state {
        case .running: Spinner(size: 11)
        case .ok:
            Image(systemName: "checkmark").font(.system(size: 10, weight: .bold)).foregroundStyle(Palette.ok)
                .accessibilityLabel("ผ่าน")
        case .failed:
            HStack(spacing: 4) {
                Image(systemName: "xmark").font(.system(size: 10, weight: .bold))
                Text(step.exit.map { "ล้ม · exit \($0)" } ?? "ล้ม").font(Typo.caption)
            }
            .foregroundStyle(Palette.bad)
        case .open: EmptyView()
        }
    }

    private func act() {
        if let path = step.changes.first?.path, step.state != .failed {
            shell?.review(file: path)
        } else if !step.output.isEmpty {
            withAnimation(.snappy(duration: 0.18)) { open.toggle() }
        }
    }
}
