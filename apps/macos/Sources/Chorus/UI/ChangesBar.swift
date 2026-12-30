import SwiftUI

/// What the session changed, above the field where the person already is:
/// how much, a way to read it, and the way to ship or merge it.
struct ChangesBar: View {
    @EnvironmentObject private var engine: Engine
    @EnvironmentObject private var shell: ShellModel

    var body: some View {
        if engine.copyPath != nil { copy } else if !engine.diffFiles.isEmpty { project }
    }

    /// A session in its own copy: what is left to bring into the project.
    @ViewBuilder
    private var copy: some View {
        let s = engine.copyStatus
        let files = s?.files ?? []
        let marked = s?.conflicts ?? []
        let clash = marked.isEmpty ? engine.copyConflict : marked
        VStack(alignment: .leading, spacing: 4) {
            bar(symbol: clash.isEmpty ? "square.on.square" : "exclamationmark.triangle",
                tone: clash.isEmpty ? Palette.text2 : Palette.warn,
                title: !clash.isEmpty ? "แก้ชนกับโปรเจกต์ \(clash.count) ไฟล์"
                    : files.isEmpty ? "ทำงานในสำเนาแยก" : "สำเนาแยก · ยังไม่รวม \(files.count) ไฟล์",
                counted: clash.isEmpty ? Set(files) : [],
                detail: !clash.isEmpty ? names(clash)
                    : files.isEmpty ? engine.mergeNote ?? "มีอีก session ทำงานในโปรเจกต์นี้ตอนเริ่ม" : names(files)) {
                if engine.merging { ProgressView().controlSize(.small) }
                if !files.isEmpty { look }
                if !clash.isEmpty {
                    Button("ให้ agent แก้จุดที่ชน") { shell.settleConflicts() }
                        .buttonStyle(PrimaryButtonStyle(small: true))
                        .disabled(engine.merging || engine.busy)
                } else if !files.isEmpty {
                    Button("รวมเข้าโปรเจกต์") { engine.current.mergeCopy() }
                        .buttonStyle(PrimaryButtonStyle(small: true))
                        .disabled(engine.merging || engine.busy)
                        .help("ใส่งานจากสำเนาลงในโฟลเดอร์โปรเจกต์ โดยยังไม่ commit ถ้าชนกันโปรเจกต์จะไม่ถูกแตะ")
                }
            }
            .help("สำเนาไม่มีไฟล์ที่ git ไม่เก็บ เช่น node_modules, ผล build และ .env (เพิ่มได้ใน .worktreeinclude)")
            if let kept = s?.left_out, !kept.isEmpty {
                Text("ไม่รวมให้เพราะอาจเป็นความลับ: \(names(kept)) — ถ้าต้องใช้ให้คัดลอกเอง")
                    .font(Typo.caption).foregroundStyle(Palette.text3).padding(.horizontal, 12)
            }
        }
    }

    @ViewBuilder
    private var project: some View {
        let left = engine.uncommitted
        bar(symbol: "plus.forwardslash.minus", tone: Palette.text2,
            title: "แก้ \(engine.diffFiles.count) ไฟล์" + (left?.isEmpty == true && !engine.busy ? " · commit แล้ว" : ""),
            counted: Set(engine.diffFiles), detail: names(engine.diffFiles)) {
            look
            if let left, !left.isEmpty {
                Button("Commit…") { shell.showShip = true }
                    .buttonStyle(PrimaryButtonStyle(small: true))
                    .disabled(engine.busy)
            }
        }
    }

    private var look: some View {
        Button("ดู") { shell.openPanel(.changes) }.buttonStyle(SecondaryButtonStyle(small: true))
    }

    private func names(_ files: [String]) -> String {
        files.prefix(3).map { ($0 as NSString).lastPathComponent }.joined(separator: " · ")
            + (files.count > 3 ? " +\(files.count - 3)" : "")
    }

    private func bar(symbol: String, tone: Color, title: String, counted: Set<String>, detail: String,
                     @ViewBuilder buttons: () -> some View) -> some View {
        let hunks = engine.diffHunks.filter { counted.contains($0.file) }
        let add = hunks.reduce(0) { $0 + $1.addCount }, del = hunks.reduce(0) { $0 + $1.delCount }
        return HStack(spacing: 8) {
            Image(systemName: symbol).font(.system(size: 12)).foregroundStyle(tone)
            Text(title).font(Typo.small).foregroundStyle(Palette.text).fixedSize()
            if add > 0 { Text("+\(add)").font(Typo.monoSmall).foregroundStyle(Palette.ok).fixedSize() }
            if del > 0 { Text("−\(del)").font(Typo.monoSmall).foregroundStyle(Palette.bad).fixedSize() }
            Text(detail).font(Typo.caption).foregroundStyle(Palette.text3).lineLimit(1)
            Spacer(minLength: 4)
            HStack(spacing: 6) { buttons() }.fixedSize()
        }
        .padding(.leading, 12).padding(.trailing, 6).frame(height: 36)
        .background(Palette.surface, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Palette.line))
    }
}
