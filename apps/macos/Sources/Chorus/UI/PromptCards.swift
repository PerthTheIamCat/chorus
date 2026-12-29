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
            if let ask = engine.pendingAsk { PermissionCard(ask: ask) }
            if let q = engine.pendingQuestion { QuestionCard(question: q) }
            if let v = engine.pendingVariants { VariantsCard(offer: v) }
            if let agents = engine.pendingPlanAgents, !engine.busy { PlanCard(agents: agents) }
            if !engine.busy, engine.pendingAsk == nil, engine.pendingQuestion == nil,
               engine.copyPath != nil || !engine.diffFiles.isEmpty {
                ChangesBar()
            }
        }
        .padding(.leading, Gutter.text)
    }
}

/// What the session changed, with the way to ship it, at the end of the
/// thread where the person is already looking — not behind a menu.
private struct ChangesBar: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel

    var body: some View {
        if engine.copyPath != nil { copy } else { project }
    }

    /// A session in its own copy: what is left to bring into the project.
    @ViewBuilder
    private var copy: some View {
        let s = engine.copyStatus
        let files = s?.files ?? []
        let marked = s?.conflicts ?? []
        let clash = marked.isEmpty ? engine.copyConflict : marked
        bar(symbol: clash.isEmpty ? "square.on.square" : "exclamationmark.triangle",
            tone: clash.isEmpty ? Palette.text2 : Palette.warn,
            title: !clash.isEmpty ? "แก้ชนกับโปรเจกต์ \(clash.count) ไฟล์"
                : files.isEmpty ? "ทำงานในสำเนาแยก" : "สำเนาแยกมีงานที่ยังไม่ได้รวม \(files.count) ไฟล์",
            detail: !clash.isEmpty ? names(clash)
                : !files.isEmpty ? names(files)
                : engine.mergeNote ?? "มีอีก session ทำงานในโปรเจกต์นี้ตอนเริ่ม ไฟล์จึงแยกกันจนกว่าจะรวม") {
            if engine.merging { ProgressView().controlSize(.small) }
            if !files.isEmpty { diffButton }
            if !clash.isEmpty {
                Button("ให้ agent แก้จุดที่ชน") { shell.settleConflicts() }
                    .buttonStyle(PrimaryButtonStyle())
                    .disabled(engine.merging)
            } else if !files.isEmpty {
                Button("รวมเข้าโปรเจกต์") { engine.current.mergeCopy() }
                    .buttonStyle(PrimaryButtonStyle())
                    .disabled(engine.merging)
                    .help("ใส่งานจากสำเนาลงในโฟลเดอร์โปรเจกต์ โดยยังไม่ commit ถ้าชนกันโปรเจกต์จะไม่ถูกแตะ")
            }
        }
        .help("สำเนาไม่มีไฟล์ที่ git ไม่เก็บ เช่น node_modules, ผล build และ .env (เพิ่มได้ใน .worktreeinclude)")
        if let kept = s?.left_out, !kept.isEmpty {
            Text("ไม่รวมให้เพราะอาจเป็นความลับ: \(names(kept)) — ถ้าต้องใช้ให้คัดลอกเอง")
                .font(Typo.caption).foregroundStyle(Palette.text3)
        }
    }

    private func names(_ files: [String]) -> String {
        files.prefix(3).map { ($0 as NSString).lastPathComponent }.joined(separator: " · ")
            + (files.count > 3 ? " +\(files.count - 3)" : "")
    }

    @ViewBuilder
    private var project: some View {
        let files = engine.diffFiles
        bar(symbol: "doc.badge.ellipsis", tone: Palette.text2,
            title: "เซสชันนี้แก้ \(files.count) ไฟล์", detail: names(files)) {
            diffButton
            Button { shell.showShip = true } label: {
                HStack(spacing: 6) { Image(systemName: "arrow.triangle.branch"); Text("Commit & PR") }
            }
            .buttonStyle(PrimaryButtonStyle())
        }
    }

    private var diffButton: some View {
        Button("ดู diff") {
            shell.workbenchTab = .changes
            shell.stage = .workbench
        }
        .buttonStyle(SecondaryButtonStyle())
    }

    private func bar(symbol: String, tone: Color, title: String, detail: String,
                     @ViewBuilder buttons: () -> some View) -> some View {
        HStack(spacing: 10) {
            Image(systemName: symbol).foregroundStyle(tone)
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(Typo.small)
                Text(detail).font(Typo.caption).foregroundStyle(Palette.text3).lineLimit(1)
            }
            Spacer()
            buttons()
        }
        .padding(.horizontal, 12).padding(.vertical, 10)
        .background(Palette.surface, in: RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Palette.line))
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
                    trailing: computer ? "นอกโปรเจกต์" : "Seatbelt เปิด") {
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
                .keyboardShortcut(.cancelAction)
            }
        }
    }
}

private struct QuestionCard: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel
    let question: Engine.AgentQuestion
    @State private var other = ""

    var body: some View {
        WaitingCard(title: "\(shell.agentLabel(question.agent)) ถามคุณ", symbol: "questionmark.bubble",
                    tone: Palette.accent, wash: Palette.accentWash) {
            Text(question.question).font(Typo.body).foregroundStyle(Palette.text)
                .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            if !question.reason.isEmpty {
                Text(question.reason).font(Typo.caption).foregroundStyle(Palette.text3)
            }
            ForEach(Array(question.options.enumerated()), id: \.offset) { i, option in
                Button { engine.current.answerQuestion(option) } label: {
                    HStack {
                        Text(option).multilineTextAlignment(.leading)
                        Spacer()
                        if question.recommended == i { Tag(text: "แนะนำ", tone: .accent) }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .buttonStyle(SecondaryButtonStyle())
            }
            if question.allowOther || question.options.isEmpty {
                HStack {
                    TextField("พิมพ์คำตอบ", text: $other).textFieldStyle(.roundedBorder).onSubmit(send)
                    Button("ส่ง", action: send).buttonStyle(PrimaryButtonStyle(small: true))
                        .disabled(other.trimmingCharacters(in: .whitespaces).isEmpty)
                }
            }
            HStack {
                Spacer()
                Button("ให้ agent ตัดสินใจเอง") { engine.current.answerQuestion(nil) }
                    .buttonStyle(QuietButtonStyle(small: true))
                    .help("ปิดโดยไม่ตอบ agent จะเลือกเองและบอกว่าสมมติอะไรไว้")
            }
        }
    }

    private func send() {
        let t = other.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty else { return }
        engine.current.answerQuestion(t)
    }
}

private struct VariantsCard: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel
    let offer: VariantOffer
    @State private var note = ""

    var body: some View {
        WaitingCard(title: "\(shell.agentLabel(offer.agent)) ให้เลือกแบบ", symbol: "rectangle.on.rectangle.angled",
                    tone: Palette.accent, wash: Palette.accentWash) {
            Text(offer.title).font(Typo.body).fixedSize(horizontal: false, vertical: true)
            ForEach(Array(offer.variants.enumerated()), id: \.offset) { i, v in
                Button { engine.current.answerVariants(VariantChoice(chosen: i, comments: [], note: note)) } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        HStack {
                            Text(v.label).fontWeight(.medium)
                            if offer.recommended == i { Tag(text: "แนะนำ", tone: .accent) }
                        }
                        if !v.note.isEmpty { Text(v.note).font(Typo.caption).foregroundStyle(Palette.text3) }
                        Text(v.target).font(Typo.monoSmall).foregroundStyle(Palette.text3).lineLimit(1)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.vertical, 6)
                }
                .buttonStyle(SecondaryButtonStyle())
            }
            TextField("ข้อความถึง agent (ไม่บังคับ)", text: $note).textFieldStyle(.roundedBorder)
            HStack {
                Button("ไม่เอาสักแบบ") { engine.current.answerVariants(VariantChoice(chosen: nil, comments: [], note: note)) }
                    .buttonStyle(SecondaryButtonStyle(small: true))
                Spacer()
                Button("ปิด") { engine.current.answerVariants(nil) }.buttonStyle(QuietButtonStyle(small: true))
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
                    trailing: "อ่านอย่างเดียว · ไม่มีไฟล์ถูกแก้") {
            Text("อนุมัติแล้วข้อความ \"แผนผ่าน\" ลง ledger — agent ตัวถัดไปรู้ว่าแผนนี้ถูกอนุมัติแล้ว")
                .font(Typo.caption).foregroundStyle(Palette.text3)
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
                        subtitle: "agent จะเห็นแค่ชื่อตัวแปร ไม่เห็นค่า · ใช้ได้ตั้งแต่เทิร์นถัดไป") { engine.current.answerSecret(nil) }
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
