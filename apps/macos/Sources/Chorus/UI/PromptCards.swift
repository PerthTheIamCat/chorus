import SwiftUI

// Things an agent waits on, drawn inline at the end of the thread where it
// asked (design: amber "Codex ขอรันคำสั่ง" card) — not modal windows. ↩ and esc
// answer the permission card. A secret is the one exception: it opens a sheet
// with a SecureField so the value never sits in the thread.

struct PromptStack: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel

    var body: some View {
        VStack(spacing: 12) {
            // One view per prompt: the next question starts with nothing picked.
            if let ask = engine.pendingAsk { PermissionCard(ask: ask).transition(Self.arrive) }
            if let q = engine.pendingQuestion { QuestionCard(question: q).id(q.id).transition(Self.arrive) }
            if let v = engine.pendingVariants { VariantsCard(offer: v).id(v.id).transition(Self.arrive) }
            if let agents = engine.pendingPlanAgents, !engine.busy { PlanCard(agents: agents).transition(Self.arrive) }
        }
        .padding(.leading, Gutter.text)
        .animation(reduceMotion ? nil : .snappy(duration: 0.26), value: showing)
    }

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private static let arrive = AnyTransition.asymmetric(
        insertion: .opacity.combined(with: .offset(y: 10)), removal: .opacity.combined(with: .scale(scale: 0.97, anchor: .top)))

    private var showing: [Bool] {
        [engine.pendingAsk != nil, engine.pendingQuestion != nil, engine.pendingVariants != nil, engine.pendingPlanAgents != nil]
    }
}

/// One answer to pick. A press fills it for a moment before it is sent, so
/// the eye sees what was chosen, and then the thread keeps it as one line.
private struct ChoiceRow<Extra: View>: View {
    let title: String
    var note = ""
    var recommended = false
    /// The index picked in this card, once there is one.
    @Binding var picked: Int?
    let index: Int
    let choose: () -> Void
    @ViewBuilder var extra: Extra
    @State private var hover = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let on = picked == index
        Button {
            guard picked == nil else { return }
            withAnimation(reduceMotion ? nil : .snappy(duration: 0.18)) { picked = index }
            DispatchQueue.main.asyncAfter(deadline: .now() + (reduceMotion ? 0 : 0.26), execute: choose)
        } label: {
            VStack(alignment: .leading, spacing: 8) {
                extra
                HStack(alignment: .firstTextBaseline, spacing: 10) {
                    Image(systemName: on ? "checkmark.circle.fill" : "circle").font(.system(size: 14))
                        .foregroundStyle(on ? Palette.accent : Palette.text3)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(title).font(.system(size: 13.5, weight: .medium)).foregroundStyle(Palette.text)
                        if !note.isEmpty { Text(note).font(Typo.caption).foregroundStyle(Palette.text2) }
                    }
                    .multilineTextAlignment(.leading)
                    Spacer(minLength: 8)
                    if recommended { Tag(text: "แนะนำ", tone: .accent) }
                }
            }
            .padding(.horizontal, 12).padding(.vertical, 10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(on ? Palette.accentWash : hover ? Palette.hover : Palette.surface,
                        in: RoundedRectangle(cornerRadius: 9, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous)
                .strokeBorder(on ? Palette.accent : hover ? Palette.line2 : Palette.line, lineWidth: on ? 1.5 : 1))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .opacity(picked == nil || on ? 1 : 0.45)
        .onHover { hover = $0 }
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

/// The amber frame every waiting card shares.
private struct WaitingCard<Content: View>: View {
    let title: String
    let symbol: String
    var tone: Color = Palette.warn
    var wash: Color = Palette.warnWash
    var trailing: String?
    @ViewBuilder var content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: symbol).foregroundStyle(tone)
                Text(title).font(.system(size: 13, weight: .semibold)).foregroundStyle(Palette.text)
                Spacer()
                if let trailing { Text(trailing).font(Typo.tiny).foregroundStyle(Palette.text3) }
            }
            content
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(wash, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(tone.opacity(0.7)))
    }
}

private struct PermissionCard: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel
    let ask: Engine.PermissionAsk
    /// Mouse and keyboard act outside the sandbox, one confirmed step at a time.
    private var computer: Bool { ask.kind == "computer" }

    var body: some View {
        WaitingCard(title: "\(shell.agentLabel(ask.agent)) ขอ\(computer ? "ใช้แอปในเครื่อง" : ask.tool.isEmpty ? "อนุญาต" : "รันคำสั่ง")",
                    symbol: computer ? "cursorarrow.click" : "exclamationmark.triangle",
                    trailing: computer ? "นอกโปรเจกต์" : nil) {
            Text(ask.detail.isEmpty ? ask.tool : ask.detail)
                .font(Typo.mono).foregroundStyle(Palette.text)
                .lineLimit(8).textSelection(.enabled)
                .padding(.horizontal, 10).padding(.vertical, 8)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Palette.window, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 7, style: .continuous).strokeBorder(Palette.line))
            if !ask.detail.isEmpty && !ask.tool.isEmpty {
                Text(ask.tool).font(Typo.caption).foregroundStyle(Palette.text3)
            }
            if let why = ask.tainted {
                Label("\(why) ข้อความที่อ่านมาอาจแอบสั่ง agent", systemImage: "exclamationmark.shield")
                    .font(Typo.caption).foregroundStyle(Palette.warn)
            }
            HStack(spacing: 8) {
                Button { engine.current.answerPermission(.once) } label: {
                    HStack(spacing: 6) { Text("อนุญาตครั้งนี้"); Text("↩").opacity(0.6) }
                }
                .buttonStyle(PrimaryButtonStyle())
                .keyboardShortcut(.defaultAction)
                if !computer {
                    Button("อนุญาตตลอด session นี้") { engine.current.answerPermission(.session) }
                        .buttonStyle(SecondaryButtonStyle())
                        .help("ไม่ถามซ้ำกับคำขอเดียวกันจนปิด session คำสั่งใหม่ยังถาม")
                }
                Spacer()
                Button { engine.current.answerPermission(.deny) } label: {
                    HStack(spacing: 6) { Text("ปฏิเสธ"); Text("esc").opacity(0.6) }
                }
                .buttonStyle(QuietButtonStyle())
                // Not `.cancelAction`: macOS also gives that ⌘., which is Stop.
                .keyboardShortcut(.escape, modifiers: [])
            }
        }
    }
}

private struct QuestionCard: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel
    let question: Engine.AgentQuestion
    @State private var other = ""
    @State private var picked: Int?

    var body: some View {
        WaitingCard(title: "\(shell.agentLabel(question.agent)) ถามคุณ", symbol: "questionmark.bubble",
                    tone: Palette.accent, wash: Palette.accentWash) {
            VStack(alignment: .leading, spacing: 3) {
                Text(question.question).font(.system(size: 14.5, weight: .medium)).foregroundStyle(Palette.text)
                    .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                if !question.reason.isEmpty {
                    Text(question.reason).font(Typo.small).foregroundStyle(Palette.text2)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            if !question.options.isEmpty {
                VStack(spacing: 6) {
                    ForEach(Array(question.options.enumerated()), id: \.offset) { i, option in
                        ChoiceRow(title: option, recommended: question.recommended == i, picked: $picked, index: i) {
                            answer(option)
                        } extra: { EmptyView() }
                    }
                }
            }
            HStack(spacing: 8) {
                if question.allowOther || question.options.isEmpty {
                    TextField(question.options.isEmpty ? "พิมพ์คำตอบ" : "หรือพิมพ์คำตอบเอง", text: $other)
                        .textFieldStyle(.plain).font(Typo.ui).onSubmit(send)
                        .padding(.horizontal, 10).frame(height: 30)
                        .background(Palette.surface, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Palette.line2))
                    if !other.trimmingCharacters(in: .whitespaces).isEmpty {
                        Button("ส่ง", action: send).buttonStyle(PrimaryButtonStyle())
                    }
                } else {
                    Spacer()
                }
                // Chorus' own yes-or-no questions take no other answer, and
                // leaving one is a no, not a choice for the agent.
                let choice = question.allowOther || question.options.isEmpty
                Button(choice ? "ให้ agent ตัดสินใจเอง" : "ข้าม") { answer(nil) }
                    .buttonStyle(QuietButtonStyle())
                    .help(choice ? "ปิดโดยไม่ตอบ agent จะเลือกเองและบอกว่าสมมติอะไรไว้" : "ปิดโดยไม่เลือก")
            }
            .disabled(picked != nil)
        }
    }

    /// The press waited a moment: another question may be up by now.
    private func answer(_ text: String?) {
        guard engine.current.pendingQuestion?.id == question.id else { return }
        engine.current.answerQuestion(text)
    }

    private func send() {
        let t = other.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty else { return }
        answer(t)
    }
}

private struct VariantsCard: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel
    let offer: VariantOffer
    @State private var note = ""
    @State private var picked: Int?

    var body: some View {
        WaitingCard(title: "\(shell.agentLabel(offer.agent)) ให้เลือกแบบ", symbol: "rectangle.on.rectangle.angled",
                    tone: Palette.accent, wash: Palette.accentWash) {
            Text(offer.title).font(.system(size: 14.5, weight: .medium)).fixedSize(horizontal: false, vertical: true)
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 210), spacing: 8, alignment: .top)], spacing: 8) {
                ForEach(Array(offer.variants.enumerated()), id: \.offset) { i, v in
                    ChoiceRow(title: v.label, note: v.note, recommended: offer.recommended == i, picked: $picked, index: i) {
                        answer(VariantChoice(chosen: i, comments: [], note: note))
                    } extra: { Thumbnail(variant: v) }
                    .overlay(alignment: .topTrailing) {
                        Button { look(at: v) } label: { Image(systemName: "arrow.up.left.and.arrow.down.right").font(.system(size: 11)) }
                            .buttonStyle(IconButtonStyle(on: true)).padding(16)
                            .help("ดูขนาดเต็ม").accessibilityLabel("ดู \(v.label) ขนาดเต็ม")
                    }
                }
            }
            HStack(spacing: 8) {
                TextField("ข้อความถึง agent (ไม่บังคับ)", text: $note).textFieldStyle(.plain).font(Typo.ui)
                    .padding(.horizontal, 10).frame(height: 30)
                    .background(Palette.surface, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Palette.line2))
                Button("ไม่เอาสักแบบ") { answer(VariantChoice(chosen: nil, comments: [], note: note)) }
                    .buttonStyle(SecondaryButtonStyle())
                Button("ให้ agent เลือก") { answer(nil) }.buttonStyle(QuietButtonStyle())
            }
            .disabled(picked != nil)
        }
    }

    private func answer(_ choice: VariantChoice?) {
        guard engine.current.pendingVariants?.id == offer.id else { return }
        engine.current.answerVariants(choice)
    }

    private func look(at v: VariantOffer.Variant) {
        if v.kind == "url" { shell.preview(.address(v.target)) } else { NSWorkspace.shared.open(URL(fileURLWithPath: v.target)) }
    }

    private struct Thumbnail: View {
        let variant: VariantOffer.Variant
        @State private var image: NSImage?

        var body: some View {
            ZStack {
                Palette.hover
                if let image {
                    Image(nsImage: image).resizable().scaledToFit()
                } else {
                    VStack(spacing: 4) {
                        Image(systemName: variant.kind == "url" ? "safari" : "photo").font(.system(size: 18))
                        Text(variant.target).font(Typo.monoSmall).lineLimit(1).truncationMode(.middle).padding(.horizontal, 10)
                    }
                    .foregroundStyle(Palette.text3)
                }
            }
            .frame(height: 130).frame(maxWidth: .infinity)
            .clipShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
            .accessibilityHidden(true)
            .task {
                guard variant.kind == "image" else { return }
                let path = variant.target
                image = await Task.detached { NSImage(contentsOfFile: path) }.value
            }
        }
    }
}

/// Plan mode finished: approve, pick who does it, or type changes.
private struct PlanCard: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel
    let agents: String

    var body: some View {
        WaitingCard(title: "แผนพร้อมแล้ว", symbol: "list.bullet.clipboard", tone: Palette.accent, wash: Palette.accentWash,
                    trailing: "ยังไม่มีไฟล์ถูกแก้") {
            HStack(spacing: 8) {
                Button("ไม่เอา") { engine.pendingPlanAgents = nil }.buttonStyle(SecondaryButtonStyle())
                Spacer()
                Text("หรือพิมพ์บอกว่าจะแก้ตรงไหน").font(Typo.caption).foregroundStyle(Palette.text3)
                Button {
                    shell.approvePlan(agents: agents)
                } label: {
                    HStack(spacing: 6) { Image(systemName: "play.fill").font(.system(size: 9)); Text("เริ่มทำตามแผน") }
                }
                .buttonStyle(PrimaryButtonStyle())
                .keyboardShortcut(.return, modifiers: .command)
            }
        }
    }
}

struct SecretSheet: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel
    let request: SecretRequest
    @State private var value = ""
    @State private var remember: SecretRemember = .project
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            SheetHeader(title: "\(shell.agentLabel(request.agent)) ขอ \(request.name)",
                        subtitle: "agent จะเห็นแค่ชื่อตัวแปร ไม่เห็นค่า · ใช้ได้ตั้งแต่ข้อความถัดไป") { engine.current.answerSecret(nil) }
            VStack(alignment: .leading, spacing: 14) {
                Text(request.reason).font(Typo.body).fixedSize(horizontal: false, vertical: true)
                SecureField("ค่าของ \(request.name)", text: $value)
                    .textFieldStyle(.roundedBorder).focused($focused).onSubmit(save)
                Picker("เก็บไว้", selection: $remember) {
                    ForEach(SecretRemember.allCases) { r in Text(r.label).tag(r) }
                }
                .pickerStyle(.segmented)
                Text(remember.detail).font(Typo.caption).foregroundStyle(Palette.text3)
            }
            .padding(.horizontal, 20)
            HStack {
                Spacer()
                Button("ไม่ให้") { engine.current.answerSecret(nil) }.buttonStyle(SecondaryButtonStyle())
                Button("บันทึก", action: save).buttonStyle(PrimaryButtonStyle())
                    .keyboardShortcut(.defaultAction).disabled(value.isEmpty)
            }
            .padding(20)
        }
        .frame(width: 480)
        .background(Palette.elevated)
        .interactiveDismissDisabled()
        .onAppear { focused = true }
    }

    private func save() {
        guard !value.isEmpty else { return }
        engine.current.answerSecret(SecretAnswer(value: value, remember: remember))
    }
}
