import AppKit
import SwiftUI

// Design board "Session — สนทนา": the thread on a readable measure (780 pt),
// the person's turns as quiet bubbles, each agent's turn led by its own mark,
// tool runs folded into one card, handoffs as a bar across the page with the
// new agent's echo-back, and permission/question cards inline where the agent
// asked. Built for long sessions: only the latest rows, folding memoised per ledger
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

/// Who is about to speak: once per turn, not once per message.
struct TurnHead { let seq: Int64; let actor: String; var model: String? }

enum ThreadItem: Identifiable {
    case head(TurnHead)
    case message(LedgerEvent)
    case handoff(LedgerEvent)
    case tools(ToolRun)
    case asked(Int64, [AskedRecord])
    case note(LedgerEvent)

    var id: String {
        switch self {
        case .head(let h): "h\(h.seq)"
        case .message(let e), .handoff(let e), .note(let e): "e\(e.seq)"
        case .tools(let t): "t\(t.firstSeq)"
        case .asked(let seq, _): "a\(seq)"
        }
    }
}

private extension SessionRuntime {
    var objectID: ObjectIdentifier { ObjectIdentifier(self) }
}

/// Scrolling to the end can itself change the page's height (a scroll bar
/// appears and the text wraps anew), which asks to scroll again. When the two
/// heights alternate that never ends, inside one frame: the window froze. A
/// reply that grows never comes back to a height it just had, so that is the
/// sign to stop.
final class TailGuard {
    private var recent: [CGFloat] = []

    func mayScroll(height: CGFloat) -> Bool {
        guard !recent.contains(where: { abs($0 - height) < 0.5 }) else { return false }
        recent.append(height)
        if recent.count > 6 { recent.removeFirst() }
        return true
    }

    func reset() { recent = [] }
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
    /// How many rows from the end are drawn; the rest are a press away.
    @State private var latest = Self.page
    private static let page = 60
    @State private var memo = Memo()
    @State private var tail = TailGuard()

    var body: some View {
        let items = memo.items(events, session: sessionID, busy: busy)
        ScrollViewReader { proxy in
            GeometryReader { viewport in
                ScrollView {
                    // Not a LazyVStack: it guesses the height of rows it has not
                    // drawn and corrects the scroll position as it learns them.
                    // With the page following a reply those corrections chased
                    // each other inside one frame and the window froze.
                    VStack(alignment: .leading, spacing: 16) {
                        let rows = settled ? items.suffix(latest) : Self.lastScreen(of: items, height: viewport.size.height)
                        if settled, rows.count < items.count {
                            Button("ดูข้อความก่อนหน้า") {
                                let top = rows.first?.id
                                following = false
                                latest += Self.page
                                // Stay at the row that was the first one.
                                DispatchQueue.main.async { if let top { proxy.scrollTo(top, anchor: .top) } }
                            }
                            .buttonStyle(ChipStyle())
                            .frame(maxWidth: .infinity)
                        }
                        ForEach(rows) { row($0) }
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
                                if settled, following, new.below >= 1, tail.mayScroll(height: content.size.height) {
                                    proxy.scrollTo("end", anchor: .bottom)
                                }
                            }
                        }
                    }
                }
                .coordinateSpace(.named("thread"))
                .defaultScrollAnchor(.bottom)
                // The composer took room (a queued message, a second line).
                .onChange(of: viewport.size.height) { _, _ in if shown, settled, following { toEnd(proxy) } }
            }
            // The first jump follows the rows above coming in, the second lands
            // once their text has its real height.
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
            // A turn the person started without a message: handing work over.
            .onChange(of: busy) { _, on in if on, shown { toEnd(proxy) } }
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
    private static func lastScreen(of items: [ThreadItem], height: CGFloat) -> ArraySlice<ThreadItem> {
        var left = height
        let first = items.lastIndex { item in
            switch item {
            // 22 pt lines of ~70 characters, the spacing and the gaps.
            case .message(let e): left -= 50 + 22 * CGFloat(e.body.utf8.count) / 100
            case .head, .handoff, .tools, .asked, .note: left -= 48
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
        tail.reset()
        proxy.scrollTo("end", anchor: .bottom)
        // Again once the new rows have their real height.
        DispatchQueue.main.async { proxy.scrollTo("end", anchor: .bottom) }
    }

    @ViewBuilder
    private func row(_ item: ThreadItem) -> some View {
        switch item {
        case .head(let h):
            let provider = ProviderTint.provider(of: h.actor)
            let agent = agents.first { $0.id == provider }
            TurnHeader(provider: provider, label: agent?.label ?? provider.capitalized, model: agent?.modelName(h.model))
        case .message(let e):
            if e.actor == "user" { UserBubble(event: e).padding(.top, 6) } else {
                let provider = ProviderTint.provider(of: e.actor)
                AgentMessage(event: e, label: agents.first { $0.id == provider }?.label ?? provider.capitalized,
                          review: memo.review(e, in: events), canReview: !busy && !switching)
            }
        case .handoff(let e): HandoffBar(json: e.body)
        case .tools(let run): ToolRunCard(run: run)
        case .asked(_, let records): AskedCard(records: records)
        case .note(let e):
            Text(e.body).font(Typo.caption).foregroundStyle(Palette.text3).textSelection(.enabled)
                .padding(.leading, Gutter.text)
        }
    }

    // The engine publishes many times a turn (status, metrics, quota) while the
    // ledger only grows; fold again only when it did.
    private final class Memo {
        private var last: (key: String, items: [ThreadItem])?

        func items(_ events: [LedgerEvent], session: Int64, busy: Bool) -> [ThreadItem] {
            let key = "\(session):\(busy):\(events.count):\(events.last?.seq ?? -1)"
            if let last, last.key == key { return last.items }
            let items = ThreadView.fold(events, busy: busy)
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

    /// The message that approves a plan, as Rust writes it.
    private static let approval = Engine.planApprovedPrompt

    static func fold(_ events: [LedgerEvent], busy: Bool) -> [ThreadItem] {
        var out: [ThreadItem] = []
        var run: ToolRun?
        var head: Int?
        // Answers are written the moment they are given, ahead of the rows of
        // the turn they belong to: they wait here for the call they are about.
        var asked: [(seq: Int64, record: AskedRecord)] = []
        var hidden: [String] = []
        var turn = 0
        /// The turn's header, before the first thing the agent did in it.
        func begin(_ e: LedgerEvent) {
            if let i = head, case .head(var h) = out[i], h.actor == e.actor {
                if h.model == nil, let m = e.model_id { h.model = m; out[i] = .head(h) }
            } else {
                flush()
                head = out.count
                out.append(.head(TurnHead(seq: e.seq, actor: e.actor, model: e.model_id)))
            }
        }
        func flush() { if let r = run, !r.steps.isEmpty { out.append(.tools(r)) }; run = nil }
        func answer(_ i: Int) {
            let a = asked.remove(at: i)
            flush()
            if case .asked(let seq, let before)? = out.last { out[out.count - 1] = .asked(seq, before + [a.record]) } else {
                out.append(.asked(a.seq, [a.record]))
            }
        }
        /// Answers no call claimed go under the turn's header.
        func end() {
            flush()
            if let first = asked.first {
                var at = min(turn, out.count)
                if at < out.count, case .head = out[at] { at += 1 }
                out.insert(.asked(first.seq, asked.map(\.record)), at: at)
            }
            asked = []
            hidden = []
            head = nil
        }
        for e in events {
            switch e.kind {
            case "tool_call":
                begin(e)
                let step = ToolStep(id: 0, call: e.body)
                if let kind = AskedRecord.kind(ofTool: step.chorusTool), let i = asked.firstIndex(where: { $0.record.kind == kind }) {
                    answer(i)
                    hidden.append(step.title)
                    continue
                }
                if let i = asked.firstIndex(where: { $0.record.isAbout(step) }) { answer(i) }
                if run == nil { run = ToolRun(firstSeq: e.seq) }
                run?.add(kind: e.kind, body: e.body)
            case "tool_result", "diff":
                if e.kind == "tool_result", let i = hidden.firstIndex(where: { e.body.hasPrefix($0 + " → ") }) {
                    hidden.remove(at: i)
                    continue
                }
                begin(e)
                if run == nil { run = ToolRun(firstSeq: e.seq) }
                run?.add(kind: e.kind, body: e.body)
            // Chorus speaking for itself: "คุณหยุดเทิร์นนี้", the loop guard.
            case "msg" where e.actor == "chorus": flush(); head = nil; out.append(.note(e))
            case "msg" where e.actor == "user":
                end()
                if e.body == approval {
                    out.append(.asked(e.seq, [AskedRecord(kind: "plan", agent: "", title: "แผนของ agent", answer: "yes", sent: e.body)]))
                } else {
                    out.append(.message(e))
                }
                turn = out.count
            case "msg": flush(); begin(e); out.append(.message(e))
            case "handoff": end(); out.append(.handoff(e)); turn = out.count
            case "decision" where e.body.hasPrefix(AskedRecord.marker):
                if let r = AskedRecord(ledger: e.body) { asked.append((e.seq, r)) }
            // Chorus's own bookkeeping (`chorus:intent {…}`), not something said.
            case "decision" where e.body.hasPrefix("chorus:"): continue
            default:
                flush()
                if !e.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { out.append(.note(e)) }
            }
        }
        // While the turn runs its answers are drawn with it (`LiveTurn`).
        if busy { flush() } else { end() }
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
                Text("\(engine.agents.filter(\.ready).count) agent พร้อมใช้"
                     + (engine.facts.isEmpty ? "" : " · จำเรื่องของโปรเจกต์นี้ไว้ \(engine.facts.count) ข้อ"))
                    .font(Typo.small).foregroundStyle(Palette.text3)
                HStack(spacing: 6) {
                    ForEach(starters, id: \.self) { s in
                        Button(s) { shell.text = s }.buttonStyle(ChipStyle())
                    }
                }
            }
        }
        .padding(24)
    }

    /// Only what can be done here: a new project has no earlier session.
    private var starters: [String] {
        ["อธิบายโปรเจกต์นี้", "หาบั๊กที่ควรแก้ก่อน"]
            + (shell.sessions(in: shell.workspace).contains { $0.events > 0 } ? ["ทำต่อจาก session ล่าสุด"] : [])
    }
}

// MARK: messages

/// Who is speaking, above everything they say and do until the next person.
struct TurnHeader: View {
    let provider: String
    let label: String
    var model: String?
    var working: String?

    var body: some View {
        HStack(spacing: Gutter.gap) {
            ProviderAvatar(provider: provider, size: Gutter.avatar)
            HStack(spacing: 8) {
                Text(label).font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.text)
                if let model { Text(model).font(Typo.caption).foregroundStyle(Palette.text3) }
                if let working { Tag(text: working, tone: .accent).fixedSize() }
            }
        }
        .padding(.top, 6).padding(.bottom, -8)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }
}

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

private struct AgentMessage: View {
    let event: LedgerEvent
    let label: String
    let review: MemoryChatReview?
    let canReview: Bool
    @State private var memoryReview: MemoryChatReview?
    @State private var hover = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            MarkdownBody(text: event.body)
            if let review {
                Button("ตรวจทานข้อเสนอความจำ", systemImage: "brain") { memoryReview = review }
                    .buttonStyle(SecondaryButtonStyle())
                    .disabled(!canReview)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.leading, Gutter.text)
        // In the gutter, so nothing moves when it appears.
        .overlay(alignment: .topLeading) { CopyButton(text: event.body).opacity(hover ? 1 : 0).offset(y: -4) }
        .contentShape(Rectangle())
        .onHover { hover = $0 }
        .sheet(item: $memoryReview) { reply in
            MemoryChatReviewView(review: reply, provider: label)
        }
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
                    Text(h.auto ? "ส่งงานต่ออัตโนมัติ" : "ส่งงานต่อ").font(Typo.caption).foregroundStyle(Palette.text)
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
            case "context_exhausted": "บทสนทนายาวเกินที่รับได้"
            case "failover": "ตัวเดิมทำต่อไม่ได้"
            case "user", "manual", nil: nil
            case .some(let s): s
            }
            // The second line is how the session began, for the agent.
            let goal = (o["goal"] as? String)?.split(separator: "\n").first.map(String.init)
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
            let parts = turn.parts
            // Laid out as the finished turn will be, so nothing jumps at the end.
            VStack(alignment: .leading, spacing: 16) {
                TurnHeader(provider: provider, label: provider.isEmpty ? "agent" : provider.capitalized,
                           working: busy ? (queued ? "รอคิว" : "กำลังทำ") : nil)
                if !turn.thoughts.isEmpty {
                    ThinkingBox(text: turn.thoughts, streaming: turn.message.isEmpty)
                        .padding(.leading, Gutter.text)
                }
                ForEach(Array(parts.enumerated()), id: \.offset) { i, part in
                    let last = i == parts.count - 1
                    switch part {
                    case .tools(let steps): ToolRunCard(run: ToolRun(live: steps), working: last && busy)
                    case .asked(let records):
                        AskedCard(records: records).transition(.opacity.combined(with: .scale(scale: 0.98, anchor: .top)))
                    case .text(let t):
                        Group { if last { LiveMarkdown(text: t) } else { MarkdownBody(text: t) } }
                            .padding(.leading, Gutter.text)
                    }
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
