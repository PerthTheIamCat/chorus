import SwiftUI
import AppKit
import CChorus

/// Commit → push → PR in one sheet. The logic is `chorus_core::gitflow`;
/// this only collects the choices and shows the result.
struct GitShipSheet: View {
    let workspace: String
    /// Files the session changed (Changes tab). Empty = unknown, show everything.
    var sessionFiles: [String] = []
    /// What the user asked for; seeds the commit message.
    var goal: String = ""
    var onClose: () -> Void

    struct FileRow: Decodable, Identifiable { let path: String; let code: String; let blocked: Bool; var id: String { path } }
    struct GitStatus: Decodable {
        let branch: String; let default_branch: String?; let on_default: Bool
        let upstream: String?; let ahead: Int; let has_remote: Bool; let gh_ready: Bool
        let files: [FileRow]; let hidden: Int?
    }
    struct GitInfo: Decodable { let status: GitStatus; let suggestion: String }
    private struct Reply<T: Decodable>: Decodable { let ok: Bool; let error: String?; let git: T? }
    private struct Generic: Decodable {
        struct Commit: Decodable { let branch: String }
        let ok: Bool; let error: String?; let url: String?; let commit: Commit?
    }

    @State private var showAll = false
    @State private var info: GitInfo?
    @State private var loadError: String?
    @State private var chosen: Set<String> = []
    @State private var message = ""
    @State private var doPush = true
    @State private var doPR = false
    @State private var prBody = ""
    @State private var busy = false
    @State private var log: [String] = []
    @State private var failure: String?
    @State private var prURL: String?

    private var done: Bool { !log.isEmpty && !busy && failure == nil }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            SheetHeader(title: "Commit", subtitle: info.map(place), close: onClose)
            Hairline()
            VStack(alignment: .leading, spacing: 14) {
                if let loadError {
                    Text(loadError).foregroundStyle(Palette.bad).textSelection(.enabled)
                } else if let info {
                    if done { result } else { form(info.status) }
                } else {
                    ProgressView().frame(maxWidth: .infinity).padding(.vertical, 30)
                }
                if let failure {
                    Label(failure, systemImage: "xmark.octagon.fill").font(Typo.caption).foregroundStyle(Palette.bad).textSelection(.enabled)
                }
            }
            .padding(20)
            Hairline()
            HStack(spacing: 8) {
                Spacer()
                if done {
                    Button("เสร็จ", action: onClose).buttonStyle(PrimaryButtonStyle()).keyboardShortcut(.defaultAction)
                } else {
                    Button("ยกเลิก", action: onClose).buttonStyle(SecondaryButtonStyle()).disabled(busy)
                    Button(action: run) {
                        HStack(spacing: 6) {
                            if busy { Spinner(size: 12) }
                            Text(actionTitle)
                        }
                    }
                    .buttonStyle(PrimaryButtonStyle())
                    .keyboardShortcut(.defaultAction)
                    .disabled(busy || info == nil || chosen.isEmpty || message.trimmingCharacters(in: .whitespaces).isEmpty)
                }
            }
            .padding(16)
        }
        .onAppear(perform: load)
    }

    private func place(_ i: GitInfo) -> String {
        i.status.on_default ? "จะแยก branch ใหม่ให้ ไม่ลง \(i.status.branch) ตรง ๆ" : "ลง branch \(i.status.branch)"
    }

    private var actionTitle: String {
        doPR ? "Commit, push และเปิด PR" : doPush ? "Commit และ push" : "Commit \(chosen.count) ไฟล์"
    }

    private var result: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(log, id: \.self) { Label($0, systemImage: "checkmark.circle.fill").foregroundStyle(Palette.ok) }
            if let prURL, let url = URL(string: prURL) { Link(prURL, destination: url).font(Typo.small) }
        }
        .font(Typo.ui)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private func form(_ s: GitStatus) -> some View {
        if s.files.isEmpty {
            Text("ไม่มีไฟล์ที่เปลี่ยน").foregroundStyle(Palette.text2).frame(maxWidth: .infinity).padding(.vertical, 24)
        } else {
            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    GroupHeader("ไฟล์ \(chosen.count) จาก \(s.files.count)")
                    Spacer()
                    if let hidden = s.hidden, hidden > 0 {
                        Button("แสดงอีก \(hidden) ไฟล์ที่ session นี้ไม่ได้แก้") { showAll = true; load() }
                            .buttonStyle(QuietButtonStyle(small: true))
                    }
                }
                ScrollView {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(s.files) { file($0) }
                    }
                    .padding(10).frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(height: min(CGFloat(s.files.count) * 24 + 16, 168))
                .background(Palette.surface, in: RoundedRectangle(cornerRadius: 8))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Palette.line))
            }
            VStack(alignment: .leading, spacing: 6) {
                GroupHeader("ข้อความ commit")
                editor($message, height: 84)
            }
            // Nowhere to push: nothing to choose.
            if s.has_remote {
                VStack(alignment: .leading, spacing: 8) {
                    Toggle("Push ขึ้น remote", isOn: $doPush).disabled(doPR)
                    Toggle("เปิด pull request", isOn: $doPR).disabled(!s.gh_ready)
                        .onChange(of: doPR) { _, on in if on { doPush = true } }
                    if !s.gh_ready {
                        Text("เปิด PR ได้หลังรัน gh auth login ในเทอร์มินัล").font(Typo.caption).foregroundStyle(Palette.text3)
                    }
                }
                .toggleStyle(.checkbox).font(Typo.ui)
                if doPR {
                    VStack(alignment: .leading, spacing: 6) {
                        GroupHeader("รายละเอียด PR (ไม่บังคับ)")
                        editor($prBody, height: 64)
                    }
                }
            } else {
                Text("โปรเจกต์นี้ยังไม่มี remote จึง commit ไว้ในเครื่องอย่างเดียว").font(Typo.caption).foregroundStyle(Palette.text3)
            }
        }
    }

    private func file(_ f: FileRow) -> some View {
        Toggle(isOn: Binding(
            get: { chosen.contains(f.path) },
            set: { on in if on { chosen.insert(f.path) } else { chosen.remove(f.path) } }
        )) {
            HStack(spacing: 8) {
                Text(f.path).font(Typo.monoSmall).foregroundStyle(Palette.text).lineLimit(1).truncationMode(.head)
                Text(Self.change(f.code)).font(Typo.caption).foregroundStyle(Palette.text3)
                if f.blocked { Label("ไฟล์ลับ", systemImage: "lock.fill").font(Typo.caption).foregroundStyle(Palette.warn) }
            }
        }
        .toggleStyle(.checkbox)
        .disabled(f.blocked)
    }

    /// git's two-letter status in words.
    private static func change(_ code: String) -> String {
        if code.contains("?") || code.contains("A") { return "ใหม่" }
        if code.contains("D") { return "ลบ" }
        if code.contains("R") { return "ย้าย" }
        return "แก้"
    }

    private func editor(_ text: Binding<String>, height: CGFloat) -> some View {
        TextEditor(text: text)
            .font(Typo.mono).scrollContentBackground(.hidden).padding(8)
            .frame(height: height)
            .background(Palette.surface, in: RoundedRectangle(cornerRadius: 8))
            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Palette.line2))
    }

    private static func call(_ f: () -> UnsafeMutablePointer<CChar>?) -> Data {
        guard let p = f() else { return Data() }
        defer { chorus_string_free(p) }
        return Data(String(cString: p).utf8)
    }

    private func load() {
        let ws = workspace
        DispatchQueue.global().async {
            let scopeJSON = (showAll || sessionFiles.isEmpty) ? "null"
                : (String(data: (try? JSONEncoder().encode(sessionFiles)) ?? Data("null".utf8), encoding: .utf8) ?? "null")
            let goalText = goal
            let data = Self.call { ws.withCString { w in scopeJSON.withCString { sc in goalText.withCString { chorus_git_status_scoped_json(w, sc, $0) } } } }
            let r = try? JSONDecoder().decode(Reply<GitInfo>.self, from: data)
            DispatchQueue.main.async {
                if let g = r?.git, r?.ok == true {
                    info = g
                    if !g.status.has_remote { doPush = false; doPR = false }
                    chosen = Set(g.status.files.filter { !$0.blocked }.map(\.path))
                    message = g.suggestion
                } else {
                    loadError = r?.error ?? "อ่านสถานะ git ไม่ได้"
                }
            }
        }
    }

    private func run() {
        busy = true; failure = nil; log = []
        let canPush = info?.status.has_remote ?? false
        let (ws, msg, paths, push, pr, body) = (workspace, message, Array(chosen), doPush && canPush, doPR && canPush, prBody)
        let base = info?.status.default_branch
        DispatchQueue.global().async {
            func step(_ f: () -> UnsafeMutablePointer<CChar>?) -> Generic? {
                try? JSONDecoder().decode(Generic.self, from: Self.call(f))
            }
            func fail(_ e: String?) { DispatchQueue.main.async { failure = e ?? "ไม่สำเร็จ"; busy = false } }
            let pathsJSON = String(data: (try? JSONEncoder().encode(paths)) ?? Data("[]".utf8), encoding: .utf8) ?? "[]"
            let c = step({ ws.withCString { w in msg.withCString { m in pathsJSON.withCString { chorus_git_commit_json(w, m, $0) } } } })
            guard c?.ok == true else { return fail(c?.error ?? "commit ไม่สำเร็จ") }
            DispatchQueue.main.async { log.append("commit \(paths.count) ไฟล์ลง \(c?.commit?.branch ?? "branch นี้") แล้ว") }
            if push || pr {
                let p = step({ ws.withCString { chorus_git_push_json($0) } })
                guard p?.ok == true else { return fail("commit แล้วแต่ push ไม่สำเร็จ: " + (p?.error ?? "")) }
                DispatchQueue.main.async { log.append("push แล้ว") }
            }
            if pr {
                let title = msg.components(separatedBy: "\n").first ?? msg
                let r = step({ ws.withCString { w in title.withCString { t in body.withCString { b in
                    (base ?? "").withCString { chorus_git_pr_json(w, t, b, $0) } } } } })
                guard r?.ok == true, let url = r?.url else { return fail("push แล้วแต่เปิด PR ไม่สำเร็จ: " + (r?.error ?? "")) }
                DispatchQueue.main.async { prURL = url; log.append("เปิด PR แล้ว") }
            }
            DispatchQueue.main.async { busy = false }
        }
    }
}
