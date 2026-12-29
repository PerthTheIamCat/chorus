import AppKit
import SwiftUI

// Design board "Session — สนทนา": the thread on a readable measure (780 pt),
// the person's turns as quiet bubbles, each agent's turn led by its own mark,
// tool runs folded into one card, handoffs as a bar across the page with the
// new agent's echo-back, and permission/question cards inline where the agent
// asked. Built for long sessions: lazy rows, folding memoised per ledger
// length, Markdown parsed once per text, the streaming turn in its own view.

struct ConversationView: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel

    var body: some View {
        VStack(spacing: 0) {
            // One per session, kept for the last few: a reused scroll view
            // lands in the middle of a long thread, and a new one takes longer
            // to lay out than everything else in a switch.
            ZStack {
                ForEach(engine.drawn, id: \.objectID) { rt in
                    let shown = rt === engine.current
                    ThreadView(rt: rt, shown: shown, agents: engine.agents, queued: engine.isQueued(rt),
                               switching: shown && engine.switching)
                        .equatable()
                        .opacity(shown ? 1 : 0)
                        .allowsHitTesting(shown)
                        .accessibilityHidden(!shown)
                        .zIndex(shown ? 1 : 0)
                }
            }
            .environment(\.shellRef, shell)
            ComposerView()
        }
        .background(Palette.window)
    }
}

/// Width of an agent's avatar column; everything an agent did lines up past it.
enum Gutter {
    static let avatar: CGFloat = 32
    static let gap: CGFloat = 12
    static var text: CGFloat { avatar + gap }
}

private enum Item: Identifiable {
    case message(LedgerEvent)
    case handoff(LedgerEvent)
    case tools(ToolRun)
    case note(LedgerEvent)

    var id: String {
        switch self {
        case .message(let e), .handoff(let e), .note(let e): "e\(e.seq)"
        case .tools(let t): "t\(t.firstSeq)"
        }
    }
}

private extension SessionRuntime {
    var objectID: ObjectIdentifier { ObjectIdentifier(self) }
}

/// One session's thread. It takes what it draws as values and observes nothing,
/// so it cannot show another session's, and one off screen is not redrawn.
struct ThreadView: View, Equatable {
    private let rt: SessionRuntime
    private let shown: Bool
    private let agents: [Engine.AgentInfo]
    private let queued: Bool
    private let switching: Bool
    private let events: [LedgerEvent]
    private let sessionID: Int64
    private let liveAgent: String?
    private let busy: Bool
    private let waiting: Int

    init(rt: SessionRuntime, shown: Bool, agents: [Engine.AgentInfo], queued: Bool, switching: Bool) {
        self.rt = rt
        self.shown = shown
        self.agents = agents
        self.queued = queued
        self.switching = switching
        events = rt.events
        sessionID = rt.sessionID
        liveAgent = rt.liveAgent
        busy = rt.busy
        waiting = rt.waitingForYou
    }

    nonisolated static func == (a: Self, b: Self) -> Bool {
        if !a.shown && !b.shown { return true }
        // The ledger only grows, so its length and end say whether it changed.
        return a.shown == b.shown && a.sessionID == b.sessionID && a.events.count == b.events.count
            && a.events.last?.seq == b.events.last?.seq && a.liveAgent == b.liveAgent && a.busy == b.busy
            && a.waiting == b.waiting && a.queued == b.queued && a.switching == b.switching && a.agents == b.agents
    }

    /// The person is at the newest line, so new ones may move the page.
    @State private var following = true
    /// `following` when the thread left the screen. What arrived meanwhile is
    /// laid out in one go on return, which looks like scrolling up.
    @State private var resume = true
    /// The rows above the first screenful wait for the second frame: with all
    /// of them the first took twice as long, which is felt on every switch.
    @State private var settled = false
    @State private var memo = Memo()

    var body: some View {
        let items = memo.items(events, session: sessionID)
        ScrollViewReader { proxy in
            GeometryReader { viewport in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 22) {
                        ForEach(settled ? items[...] : Self.lastScreen(of: items, height: viewport.size.height)) { row($0) }
                        LiveTurnView(stream: rt.liveStream, shown: shown, agent: liveAgent, busy: busy, queued: queued)
                        // Asks the session on screen.
                        if shown { PromptStack() }
                        Color.clear.frame(height: 1).id("end")
                    }
                    .padding(.horizontal, 32).padding(.top, 24).padding(.bottom, 12)
                    .frame(maxWidth: 780 + 64)
                    .frame(maxWidth: .infinity)
                    .background {
                        GeometryReader { content in
                            let f = content.frame(in: .named("thread"))
                            Color.clear.onChange(of: Place(top: f.minY, below: f.maxY - viewport.size.height)) { old, new in
                                guard shown else { return }
                                follow(from: old, to: new)
                                // A reply growing.
                                if settled, following, new.below >= 1 { proxy.scrollTo("end", anchor: .bottom) }
                            }
                        }
                    }
                }
                .coordinateSpace(.named("thread"))
                .defaultScrollAnchor(.bottom)
                // The composer took room (a queued message, a second line).
                .onChange(of: viewport.size.height) { _, _ in if shown, settled, following { toEnd(proxy) } }
            }
            // Row heights are estimates until laid out: the first jump lays out
            // the last rows, the second lands on their real end.
            .task {
                // Past the frame that shows the last rows.
                try? await Task.sleep(for: .milliseconds(20))
                settled = true
                proxy.scrollTo("end", anchor: .bottom)
                try? await Task.sleep(for: .milliseconds(80))
                guard !Task.isCancelled else { return }
                proxy.scrollTo("end", anchor: .bottom)
            }
            .transition(.identity)
            .opacity(switching ? 0.55 : 1)
            .animation(.easeOut(duration: 0.15), value: switching)
            // Sending always goes to the new message; an agent's rows only
            // while the person is reading along.
            .onChange(of: events.count) { _, _ in
                let sent = events.last.map { $0.kind == "msg" && $0.actor == "user" } ?? false
                if sent || following { toEnd(proxy) }
            }
            .onChange(of: shown) { _, on in
                if !on { resume = following } else if resume { toEnd(proxy) }
            }
            // An agent is blocked on the card: bring it into view, wherever the
            // person had scrolled to.
            .onChange(of: waiting) { old, new in
                if new > old { toEnd(proxy) }
            }
            .overlay { if shown && items.isEmpty && !busy { EmptySession() } }
            .overlay(alignment: .bottom) {
                if !following && !items.isEmpty {
                    Button { withAnimation(.snappy) { toEnd(proxy) } } label: {
                        Label("ไปล่าสุด", systemImage: "arrow.down").font(Typo.caption)
                            .padding(.horizontal, 12).frame(height: 28)
                            .background(Palette.elevated, in: Capsule())
                            .overlay(Capsule().strokeBorder(Palette.line2))
                            .shadow(color: .black.opacity(0.18), radius: 8, y: 2)
                            .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                    .padding(.bottom, 10)
                }
            }
        }
    }

    /// Enough rows from the end to fill the window, judged by their text.
    private static func lastScreen(of items: [Item], height: CGFloat) -> ArraySlice<Item> {
        var left = height
        let first = items.lastIndex { item in
            switch item {
            // 22 pt lines of ~70 characters; the name, the spacing and the gaps.
            case .message(let e): left -= 80 + 22 * CGFloat(e.body.utf8.count) / 100
            case .handoff, .tools, .note: left -= 60
            }
            return left <= 0
        }
        return items[(first ?? 0)...]
    }

    /// Where the page is: its top edge, and how much of it is below the window.
    private struct Place: Equatable { let top: CGFloat; let below: CGFloat }

    /// Scrolling up moves the page down; new rows only make it longer.
    private func follow(from old: Place, to new: Place) {
        if new.below < 24 {
            if !following { following = true }
        } else if following, new.top > old.top + 0.5, new.below > 60 {
            following = false
        }
    }

    private func toEnd(_ proxy: ScrollViewProxy) {
        following = true
        proxy.scrollTo("end", anchor: .bottom)
        // Again once the new rows have their real height.
        DispatchQueue.main.async { proxy.scrollTo("end", anchor: .bottom) }
    }

    @ViewBuilder
    private func row(_ item: Item) -> some View {
        switch item {
        case .message(let e):
            if e.actor == "user" { UserBubble(event: e) } else {
                let provider = ProviderTint.provider(of: e.actor)
                AgentTurn(event: e, provider: provider,
                          label: agents.first { $0.id == provider }?.label ?? provider.capitalized,
                          review: memo.review(e, in: events), canReview: !busy && !switching)
            }
        case .handoff(let e): HandoffBar(json: e.body)
        case .tools(let run): ToolRunCard(run: run)
        case .note(let e):
            Text(e.body).font(Typo.caption).foregroundStyle(Palette.text3).textSelection(.enabled)
                .padding(.leading, Gutter.text)
        }
    }

    // The engine publishes many times a turn (status, metrics, quota) while the
    // ledger only grows; fold again only when it did.
    private final class Memo {
        private var last: (key: String, items: [Item])?

        func items(_ events: [LedgerEvent], session: Int64) -> [Item] {
            let key = "\(session):\(events.count):\(events.last?.seq ?? -1)"
            if let last, last.key == key { return last.items }
            let items = ThreadView.fold(events)
            last = (key, items)
            return items
        }

        private var reviews: [Int64: MemoryChatReview?] = [:]

        /// The memories an agent proposed in this message, when it was asked
        /// to. Remembered: searching every message again was felt on a switch.
        func review(_ e: LedgerEvent, in events: [LedgerEvent]) -> MemoryChatReview? {
            if let known = reviews[e.seq] { return known }
            var found: MemoryChatReview?
            if e.body.contains("chorus_memory"),
               let request = events.first(where: { $0.kind == "msg" && $0.actor == "user" }) {
                found = MemoryChatReview(event: e, request: request.body)
            }
            reviews[e.seq] = .some(found)
            return found
        }
    }

    fileprivate static func fold(_ events: [LedgerEvent]) -> [Item] {
        var out: [Item] = []
        var run: ToolRun?
        func flush() { if let r = run, !r.steps.isEmpty { out.append(.tools(r)) }; run = nil }
        for e in events {
            switch e.kind {
            case "tool_call", "tool_result", "diff":
                if run == nil { run = ToolRun(firstSeq: e.seq) }
                run?.add(kind: e.kind, body: e.body)
            case "msg": flush(); out.append(.message(e))
            case "handoff": flush(); out.append(.handoff(e))
            // Chorus's own bookkeeping (`chorus:intent {…}`), not something said.
            case "decision" where e.body.hasPrefix("chorus:"): continue
            default:
                flush()
                if !e.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { out.append(.note(e)) }
            }
        }
        flush()
        return out
    }
}

private struct EmptySession: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel

    var body: some View {
        VStack(spacing: 12) {
            ProviderStack(providers: engine.agents.filter(\.ready).map(\.id), size: 34)
            Text(shell.memoryChatTarget != nil ? "ตรวจคำขอแล้วกดส่ง" : shell.workspace.isEmpty ? "เลือกโปรเจกต์ทางซ้าย" : "เริ่มงานใน \((shell.workspace as NSString).lastPathComponent)")
                .font(.system(size: 15, weight: .semibold)).foregroundStyle(Palette.text)
            if shell.memoryChatTarget != nil {
                Text("AI จะเสนอความจำกลับมาให้ตรวจ ยังไม่บันทึกจนกว่าคุณจะยืนยัน")
                    .font(Typo.small).foregroundStyle(Palette.text3)
            } else {
                Text("\(engine.agents.filter(\.ready).count) agent พร้อม · ความจำ \(engine.facts.count) ข้อจะติดไปทุกเทิร์น")
                    .font(Typo.small).foregroundStyle(Palette.text3)
                HStack(spacing: 6) {
                    ForEach(["อธิบาย repo นี้", "แก้เทสต์ที่ล้ม", "ทำต่อจาก session ล่าสุด"], id: \.self) { s in
                        Button(s) { shell.text = s }.buttonStyle(ChipStyle())
                    }
                }
            }
        }
        .padding(24)
    }
}

// MARK: messages

private struct UserBubble: View {
    let event: LedgerEvent
    @State private var hover = false

    var body: some View {
        HStack(alignment: .bottom, spacing: 6) {
            Spacer(minLength: 120)
            // Always laid out: appearing on hover, it re-wrapped the text.
            CopyButton(text: event.body).opacity(hover ? 1 : 0)
            Text(event.body)
                .font(Typo.body).lineSpacing(3)
                .foregroundStyle(Palette.text)
                .textSelection(.enabled)
                .padding(.horizontal, 14).padding(.vertical, 10)
                .background(Palette.surface, in: UnevenRoundedRectangle(topLeadingRadius: 14, bottomLeadingRadius: 14,
                                                                        bottomTrailingRadius: 4, topTrailingRadius: 14,
                                                                        style: .continuous))
                .overlay(UnevenRoundedRectangle(topLeadingRadius: 14, bottomLeadingRadius: 14, bottomTrailingRadius: 4,
                                                topTrailingRadius: 14, style: .continuous).strokeBorder(Palette.line))
        }
        .onHover { hover = $0 }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("คุณ: \(event.body)")
    }
}

private struct AgentTurn: View {
    let event: LedgerEvent
    let provider: String
    let label: String
    let review: MemoryChatReview?
    let canReview: Bool
    @State private var memoryReview: MemoryChatReview?
    @State private var hover = false

    var body: some View {
        HStack(alignment: .top, spacing: Gutter.gap) {
            ProviderAvatar(provider: provider, size: Gutter.avatar)
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    Text(label).font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.text)
                    Text(meta).font(Typo.caption).foregroundStyle(Palette.text3)
                    Spacer(minLength: 0)
                    // Always laid out: appearing on hover, it re-wrapped the text.
                    CopyButton(text: event.body).opacity(hover ? 1 : 0)
                }
                .frame(minHeight: Gutter.avatar)
                MarkdownBody(text: event.body)
                if let review {
                    Button("ตรวจทานข้อเสนอความจำ", systemImage: "brain") { memoryReview = review }
                        .buttonStyle(.bordered)
                        .disabled(!canReview)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .contentShape(Rectangle())
        .onHover { hover = $0 }
        .sheet(item: $memoryReview) { reply in
            MemoryChatReviewView(review: reply, provider: label)
        }
    }

    private var meta: String {
        var parts: [String] = []
        if let m = event.model_id { parts.append(ModelID(m).base) }
        if let c = event.cost_usd { parts.append(String(format: "$%.4f", c)) }
        return parts.joined(separator: " · ")
    }
}

struct CopyButton: View {
    let text: String
    @State private var copied = false
    var body: some View {
        Button {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(text, forType: .string)
            copied = true
            DispatchQueue.main.asyncAfter(deadline: .now() + 1.4) { copied = false }
        } label: {
            Image(systemName: copied ? "checkmark" : "doc.on.doc").font(.system(size: 11))
        }
        .buttonStyle(IconButtonStyle())
        .help(copied ? "คัดลอกแล้ว" : "คัดลอก")
        .accessibilityLabel("คัดลอกข้อความ")
    }
}

/// The bar across the thread when work changes hands, plus the brief summary.
private struct HandoffBar: View {
    let json: String

    var body: some View {
        let h = Self.parse(json)
        VStack(spacing: 10) {
            HStack(spacing: 10) {
                Hairline()
                HStack(spacing: 8) {
                    ProviderIcon(provider: h.from, size: 13)
                    Image(systemName: "arrow.right").font(.system(size: 10)).foregroundStyle(Palette.text3)
                    ProviderIcon(provider: h.to, size: 13)
                    Text(h.auto ? "ส่งไม้อัตโนมัติ" : "ส่งไม้").font(Typo.caption).foregroundStyle(Palette.text)
                    if let r = h.reason { Text("· \(r)").font(Typo.caption).foregroundStyle(Palette.text3) }
                }
                .padding(.horizontal, 12).frame(height: 28)
                .background(Palette.surface, in: Capsule())
                .overlay(Capsule().strokeBorder(Palette.line2))
                .fixedSize()
                Hairline()
            }
            if let goal = h.goal {
                HStack(alignment: .top, spacing: 12) {
                    (Text("\(h.to.capitalized) รับงาน: ").fontWeight(.medium).foregroundColor(Palette.text)
                     + Text(goal) + Text(h.pending > 0 ? " · ค้าง \(h.pending) ข้อ" : ""))
                        .font(Typo.small).foregroundStyle(Palette.text2).lineSpacing(2)
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 14).padding(.vertical, 10)
                .background(Palette.hover, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                .padding(.horizontal, Gutter.text)
            }
        }
        .accessibilityElement(children: .combine)
    }

    private struct Parsed { let from: String; let to: String; let reason: String?; let auto: Bool; let goal: String?; let pending: Int }
    private static let cache = RenderCache<Parsed>(limit: 64)

    private static func parse(_ json: String) -> Parsed {
        cache.value(for: json) {
            guard let d = json.data(using: .utf8),
                  let o = try? JSONSerialization.jsonObject(with: d) as? [String: Any] else {
                return Parsed(from: "?", to: "?", reason: nil, auto: false, goal: nil, pending: 0)
            }
            let h = (o["handoff"] as? [String: Any]) ?? o
            let reason = h["reason"] as? String
            let label: String? = switch reason {
            case "rate_limit": "ติดลิมิตชั่วคราว"
            case "quota", "quota_exhausted": "โควตาหมด"
            case "context_exhausted": "context เต็ม"
            case "user", "manual", nil: nil
            case .some(let s): s
            }
            let goal = (o["goal"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            return Parsed(from: (h["from"] as? String).map(ProviderTint.provider(of:)) ?? "?",
                          to: (h["to"] as? String).map(ProviderTint.provider(of:)) ?? "?",
                          reason: label, auto: reason != nil && reason != "user" && reason != "manual",
                          goal: goal, pending: (o["pending"] as? [Any])?.count ?? 0)
        }
    }
}

// MARK: streaming

/// The reply being written; follows the stream so a token re-renders only
/// this, and only while its session is on screen.
private struct LiveTurnView: View {
    let stream: LiveStream
    let shown: Bool
    @State private var turn: Engine.LiveTurn
    let agent: String?
    let busy: Bool
    let queued: Bool

    init(stream: LiveStream, shown: Bool, agent: String?, busy: Bool, queued: Bool) {
        self.stream = stream
        self.shown = shown
        self.agent = agent
        self.busy = busy
        self.queued = queued
        _turn = State(initialValue: stream.turn)
    }

    var body: some View {
        content
            .onReceive(stream.$turn) { if shown { turn = $0 } }
            .onChange(of: shown) { _, on in if on { turn = stream.turn } }
    }

    @ViewBuilder
    private var content: some View {
        if busy || !turn.isEmpty {
            let provider = agent.map(ProviderTint.provider(of:)) ?? ""
            HStack(alignment: .top, spacing: Gutter.gap) {
                ProviderAvatar(provider: provider, size: Gutter.avatar)
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 8) {
                        Text(provider.isEmpty ? "agent" : provider.capitalized)
                            .font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.text)
                        if busy { Tag(text: queued ? "รอคิว" : "กำลังทำ", tone: .accent).fixedSize() }
                    }
                    .frame(minHeight: Gutter.avatar)
                    if !turn.tools.isEmpty {
                        VStack(alignment: .leading, spacing: 0) {
                            ForEach(turn.tools.suffix(4)) { ToolStepRow(step: $0.step) }
                        }
                        .padding(.vertical, 3)
                        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Palette.line))
                    }
                    if !turn.thoughts.isEmpty {
                        ThinkingBox(text: turn.thoughts, streaming: turn.message.isEmpty)
                    }
                    if !turn.message.isEmpty { LiveMarkdown(text: turn.message) }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

private struct ThinkingBox: View {
    let text: String
    let streaming: Bool
    @AppStorage("chorus.thinkingOpen") private var openByDefault = false
    @State private var open: Bool?

    var body: some View {
        DisclosureGroup(isExpanded: Binding(get: { open ?? openByDefault }, set: { open = $0 })) {
            ScrollView {
                Text(text).font(Typo.small).foregroundStyle(Palette.text3).textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(maxHeight: 200)
        } label: {
            Label(streaming ? "กำลังคิด…" : "ความคิดของ agent", systemImage: "brain")
                .font(Typo.caption).foregroundStyle(Palette.text3)
        }
    }
}
