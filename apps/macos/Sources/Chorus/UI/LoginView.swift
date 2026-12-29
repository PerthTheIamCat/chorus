import CChorus
import SwiftUI

/// How a login started from the app is going (`chorus_login`).
struct LoginAttempt: Codable, Equatable {
    var phase: String          // starting | waiting | done | failed
    var url: String?
    var wants_code: Bool
    var error: String?

    static let starting = LoginAttempt(phase: "starting", url: nil, wants_code: false, error: nil)
    var running: Bool { phase == "starting" || phase == "waiting" }
}

extension Engine {
    /// In order: a cancel must not overtake the start it cancels.
    nonisolated static let loginQueue = DispatchQueue(label: "chorus.login", qos: .userInitiated)

    /// `account` is "" for the CLI's own login.
    static func loginKey(_ agent: String, _ account: String) -> String {
        account.isEmpty ? agent : "\(agent)@\(account)"
    }

    func startLogin(agent: String, account: String = "") {
        let key = Self.loginKey(agent, account)
        guard logins[key]?.running != true else { return }
        logins[key] = .starting
        login("start", agent, account) { [weak self] in self?.followLogin(agent: agent, account: account) }
    }

    func cancelLogin(agent: String, account: String) {
        logins[Self.loginKey(agent, account)] = nil
        login("cancel", agent, account)
    }

    /// The code goes straight to the CLI; nothing here keeps it.
    func submitLoginCode(agent: String, account: String, code: String) {
        login("code", agent, account, code: code)
    }

    private func followLogin(agent: String, account: String) {
        let key = Self.loginKey(agent, account)
        guard let attempt = logins[key] else { return }
        if attempt.running {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) { [weak self] in
                guard self?.logins[key]?.running == true else { return }
                self?.login("status", agent, account) { self?.followLogin(agent: agent, account: account) }
            }
        } else if attempt.phase == "done" {
            loadAgents()
            loadUsage()
            DispatchQueue.main.asyncAfter(deadline: .now() + 4) { [weak self] in
                if self?.logins[key]?.phase == "done" { self?.logins[key] = nil }
            }
        }
    }

    private func login(_ action: String, _ agent: String, _ account: String, code: String? = nil,
                       then: (() -> Void)? = nil) {
        let key = Self.loginKey(agent, account)
        Self.loginQueue.async { [weak self] in
            struct R: Codable { let ok: Bool?; let login: LoginAttempt?; let error: String? }
            let json = agent.withCString { a in account.withCString { n in action.withCString { act in
                guard let code else { return Self.string(from: chorus_login(a, n, act, nil)) }
                return code.withCString { Self.string(from: chorus_login(a, n, act, $0)) }
            } } }
            let r = Self.decode(R.self, json)
            DispatchQueue.main.async {
                // Cancelled while this was on its way.
                guard let self, self.logins[key] != nil else { return }
                if let attempt = r?.login {
                    self.update(\.logins[key], attempt)
                } else {
                    self.logins[key] = LoginAttempt(phase: "failed", url: nil, wants_code: false,
                                                    error: r?.error ?? "login ไม่สำเร็จ")
                }
                then?()
            }
        }
    }
}

/// Login button for one account; once pressed it becomes the progress of that
/// login, wherever else the same account is shown too.
struct LoginControl: View {
    @EnvironmentObject private var engine: Engine
    let agent: String
    var account = ""
    var title = "Login"
    /// What to run in Terminal when the in-app way fails.
    var terminal: String?
    @State private var code = ""

    private var attempt: LoginAttempt? { engine.logins[Engine.loginKey(agent, account)] }

    var body: some View {
        if let attempt {
            VStack(alignment: .trailing, spacing: 6) {
                switch attempt.phase {
                case "done":
                    Label("login แล้ว", systemImage: "checkmark.circle.fill").foregroundStyle(Palette.ok)
                case "failed":
                    Text(attempt.error ?? "login ไม่สำเร็จ")
                        .foregroundStyle(Palette.warn).multilineTextAlignment(.trailing).lineLimit(3)
                        .textSelection(.enabled).frame(maxWidth: 280, alignment: .trailing)
                    HStack(spacing: 6) {
                        if let terminal {
                            Button("ใช้ Terminal") { engine.runLoginCommand(terminal); cancel() }
                        }
                        Button("ปิด", action: cancel)
                        Button("ลองใหม่") { engine.startLogin(agent: agent, account: account) }
                    }
                    .fixedSize()
                default:
                    HStack(spacing: 6) {
                        Spinner(size: 11)
                        Text(attempt.phase == "waiting" ? "รอคุณ login ในเบราว์เซอร์" : "กำลังเปิดหน้า login")
                            .foregroundStyle(Palette.text2)
                        if let url = attempt.url.flatMap(URL.init(string:)) {
                            Button("เปิดอีกครั้ง") { NSWorkspace.shared.open(url) }
                        }
                        Button("ยกเลิก", action: cancel)
                    }
                    .fixedSize()
                    if attempt.wants_code {
                        HStack(spacing: 6) {
                            SecureField("ถ้าหน้าเว็บให้รหัส วางที่นี่", text: $code)
                                .textFieldStyle(.roundedBorder).frame(width: 200)
                                .onSubmit(submit)
                            Button("ส่ง", action: submit).disabled(code.isEmpty)
                        }
                        .fixedSize()
                        if let error = attempt.error { Text(error).foregroundStyle(Palette.warn) }
                    }
                }
            }
            .font(Typo.small)
            .buttonStyle(SecondaryButtonStyle(small: true))
        } else {
            Button(title) { engine.startLogin(agent: agent, account: account) }
                .help("เปิดหน้า login ของเจ้านี้ในเบราว์เซอร์ Chorus ไม่เห็นรหัสผ่านหรือ token")
        }
    }

    private func submit() {
        guard !code.isEmpty else { return }
        engine.submitLoginCode(agent: agent, account: account, code: code)
        code = ""
    }

    private func cancel() {
        code = ""
        engine.cancelLogin(agent: agent, account: account)
    }
}
