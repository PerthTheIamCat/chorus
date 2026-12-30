import SwiftUI

// What the person was asked and what they said, left in the thread as one line
// each: the question, the answer, and on a press the choices there were and the
// exact text the agent got. Written by Rust (`journal::note_asked`).

struct AskedRecord: Decodable, Equatable {
    /// `question`, `variants`, `secret`, `permission`, `computer` or `plan`.
    let kind: String
    var agent = ""
    var title: String
    var reason = ""
    var tool = ""
    var options: [String] = []
    var chosen: Int?
    /// Empty: closed without an answer.
    var answer: String
    var sent = ""

    static let marker = "chorus:asked "

    init?(ledger body: String) {
        guard body.hasPrefix(Self.marker),
              let r = try? JSONDecoder().decode(Self.self, from: Data(body.dropFirst(Self.marker.count).utf8)) else { return nil }
        self = r
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        func text(_ k: CodingKeys) throws -> String { try c.decodeIfPresent(String.self, forKey: k) ?? "" }
        self.init(kind: try c.decode(String.self, forKey: .kind), agent: try text(.agent), title: try text(.title),
                  reason: try text(.reason), tool: try text(.tool),
                  options: try c.decodeIfPresent([String].self, forKey: .options) ?? [],
                  chosen: try c.decodeIfPresent(Int.self, forKey: .chosen), answer: try text(.answer), sent: try text(.sent))
    }

    init(kind: String, agent: String, title: String, reason: String = "", tool: String = "", options: [String] = [],
         chosen: Int? = nil, answer: String, sent: String = "") {
        self.kind = kind
        self.agent = agent
        self.title = title
        self.reason = reason
        self.tool = tool
        self.options = options
        self.chosen = chosen
        self.answer = answer
        self.sent = sent
    }

    /// The Chorus tool an agent asks through, and the kind it records.
    static func kind(ofTool name: String?) -> String? {
        switch name {
        case "chorus_ask_user": "question"
        case "chorus_offer_variants": "variants"
        case "chorus_request_secret": "secret"
        default: nil
        }
    }

    /// Whether a permission was about this call.
    func isAbout(_ step: ToolStep) -> Bool {
        switch kind {
        case "permission": !tool.isEmpty && ToolStep.oneLine(tool) == step.title || ToolStep.oneLine(title) == step.title
        case "computer": ["app", "computer"].contains(step.chorusTool)
        case "browser": step.chorusTool == "browser"
        default: false
        }
    }

    var refused: Bool { answer.isEmpty || answer == "deny" || (kind == "variants" && chosen == nil) }

    /// What the person said, in a few words.
    var said: String {
        switch (kind, answer) {
        case ("permission", "once"), ("computer", "once"): "อนุญาตครั้งนี้"
        case ("permission", "session"), ("computer", "session"), ("browser", "session"): "อนุญาตตลอด session"
        case ("permission", _), ("computer", _), ("browser", _): "ไม่อนุญาต"
        case ("secret", "once"): "ใส่ค่าแล้ว ใช้แค่ตอนนี้"
        case ("secret", "project"): "ใส่ค่าแล้ว เก็บไว้ใช้ในโปรเจกต์นี้"
        case ("secret", "all"): "ใส่ค่าแล้ว เก็บไว้ใช้ทุกโปรเจกต์"
        case ("secret", _): "ไม่ให้"
        case ("variants", "none"): "ไม่เอาสักแบบ"
        case ("plan", _): "อนุมัติแผน เริ่มทำได้"
        case (_, ""): "ให้ agent ตัดสินใจเอง"
        default: answer
        }
    }

    var symbol: String {
        switch kind {
        case "permission": refused ? "hand.raised.fill" : "checkmark.shield.fill"
        case "computer": refused ? "hand.raised.fill" : "cursorarrow.click"
        case "browser": refused ? "hand.raised.fill" : "safari.fill"
        case "secret": "key.fill"
        case "variants": "rectangle.on.rectangle.angled"
        case "plan": "list.bullet.clipboard.fill"
        default: "checkmark.bubble.fill"
        }
    }

    private enum CodingKeys: String, CodingKey { case kind, agent, title, reason, tool, options, chosen, answer, sent }
}

/// Everything answered between two messages, one row each.
struct AskedCard: View {
    let records: [AskedRecord]

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(records.enumerated()), id: \.offset) { i, r in
                if i > 0 { Hairline() }
                AskedRow(record: r)
            }
        }
        .background(Palette.surface, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Palette.line))
        .padding(.leading, Gutter.text)
    }
}

private struct AskedRow: View {
    let record: AskedRecord
    @State private var open = false

    /// A command reads as code, a question as a sentence.
    private var code: Bool { ["permission", "secret"].contains(record.kind) }
    private var tint: Color { record.refused ? Palette.text3 : Palette.accent }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button { withAnimation(.snappy(duration: 0.22)) { open.toggle() } } label: {
                HStack(spacing: 10) {
                    Image(systemName: record.symbol).font(.system(size: 12)).foregroundStyle(tint)
                        .frame(width: 26, height: 26)
                        .background(record.refused ? Palette.selected : Palette.accentWash, in: Circle())
                    VStack(alignment: .leading, spacing: 1) {
                        Text(record.title).font(code ? Typo.monoSmall : Typo.caption).foregroundStyle(Palette.text3)
                            .lineLimit(open ? nil : 1).truncationMode(.tail).multilineTextAlignment(.leading)
                        Text(record.said).font(.system(size: 13, weight: .medium)).foregroundStyle(Palette.text)
                            .lineLimit(open ? nil : 2).multilineTextAlignment(.leading)
                    }
                    Spacer(minLength: 8)
                    Image(systemName: "chevron.down").font(.system(size: 9, weight: .bold)).foregroundStyle(Palette.text3)
                        .rotationEffect(.degrees(open ? 180 : 0))
                }
                .padding(.horizontal, 12).padding(.vertical, 9)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityElement(children: .combine)
            .accessibilityHint(open ? "ซ่อนรายละเอียด" : "ดูคำถามเต็มและสิ่งที่ส่งให้ agent")
            if open { detail.transition(.opacity) }
        }
    }

    private var detail: some View {
        VStack(alignment: .leading, spacing: 10) {
            if !record.reason.isEmpty {
                Text(record.reason).font(Typo.caption).foregroundStyle(Palette.text3)
            }
            if !record.options.isEmpty {
                VStack(alignment: .leading, spacing: 5) {
                    ForEach(Array(record.options.enumerated()), id: \.offset) { i, o in
                        let on = i == record.chosen
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Image(systemName: on ? "largecircle.fill.circle" : "circle").font(.system(size: 11))
                                .foregroundStyle(on ? Palette.accent : Palette.text3)
                            Text(o).font(Typo.small).foregroundStyle(on ? Palette.text : Palette.text3)
                        }
                        .accessibilityElement(children: .combine)
                        .accessibilityAddTraits(on ? .isSelected : [])
                    }
                }
            }
            VStack(alignment: .leading, spacing: 4) {
                HStack {
                    GroupHeader("ข้อความที่ agent ได้รับ")
                    Spacer()
                    if !record.sent.isEmpty { CopyButton(text: record.sent) }
                }
                Text(sent).font(Typo.monoSmall).foregroundStyle(Palette.text2)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(10)
                    .background(Palette.hover, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
            }
        }
        .textSelection(.enabled)
        .fixedSize(horizontal: false, vertical: true)
        .padding(.leading, 48).padding(.trailing, 12).padding(.bottom, 12)
    }

    private var sent: String {
        if !record.sent.isEmpty { return record.sent }
        switch record.kind {
        case "permission", "computer", "browser": return record.refused ? "ปฏิเสธ (ไม่มีข้อความอื่น)" : "อนุญาต (ไม่มีข้อความอื่น)"
        default: return "กำลังส่ง ดูได้เมื่อ agent ตอบจบ"
        }
    }
}
