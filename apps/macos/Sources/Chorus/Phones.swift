import CChorus
import Combine
import Foundation
import Network
import SwiftUI

// Paired phones. Who may connect and everything they read is in
// chorus-daemon/src/mobile.rs; this carries out what a phone asks, on the same
// path as a click in the window, and shows the switch and the devices.

@MainActor
final class Phones: ObservableObject {
    static let shared = Phones()
    static let onKey = "chorus.phones"

    struct Device: Decodable, Identifiable, Equatable {
        let device_id: String
        let device_name: String
        let paired_at: Double
        let last_seen_at: Double
        var id: String { device_id }
    }
    /// A phone that found this Mac and waits for a yes.
    struct Knock: Decodable, Equatable {
        let id: String
        let name: String
        let code: String
    }
    struct Status: Decodable {
        let ok: Bool
        var error: String?
        var on: Bool?
        var problem: String?
        var port: UInt16?
        var tls_port: UInt16?
        var address: String?
        var cert: String?
        var key: String?
        var devices: [Device]?
        var qr: String?
        var knock: Knock?
    }

    @Published private(set) var on = false
    /// Why phones cannot connect right now.
    @Published private(set) var problem: String?
    /// A phone on the same network can reach this Mac.
    @Published private(set) var reachable = false
    @Published private(set) var devices: [Device] = []

    private weak var shell: ShellModel?
    private var projects: AnyCancellable?
    private var door: PhoneDoor?
    private let network = NWPathMonitor()
    private let knock = PhoneKnock()
    private var again: DispatchWorkItem?

    func start(_ shell: ShellModel) {
        guard self.shell == nil else { return }
        self.shell = shell
        let cb: @convention(c) (UnsafeMutableRawPointer?, UnsafePointer<CChar>?, UnsafeMutablePointer<CChar>?, Int) -> Int32 = { _, json, buf, cap in
            guard let json, let buf, cap > 0 else { return 0 }
            let bytes = SessionRuntime.answerBytes(Phones.shared.perform(Data(String(cString: json).utf8)), cap: cap)
            for (i, b) in bytes.enumerated() { buf[i] = CChar(bitPattern: b) }
            buf[bytes.count] = 0
            return 1
        }
        take(chorus_mobile_start(cb, nil))
        projects = shell.projects.$projects.sink { [weak self] list in
            let rows = list.flatMap { p in
                p.folders.map { ["name": p.name, "folder": $0, "db": Engine.storePath(for: $0)] }
            }
            self?.call("projects", rows)
        }
        if UserDefaults.standard.bool(forKey: Self.onKey) { call("on") }
        // Another Wi-Fi, another address.
        network.pathUpdateHandler = { [weak self] _ in
            DispatchQueue.main.async { self?.refresh() }
        }
        network.start(queue: .global(qos: .utility))
    }

    func setOn(_ on: Bool) {
        UserDefaults.standard.set(on, forKey: Self.onKey)
        call(on ? "on" : "off")
    }

    func refresh() { call("status") }
    func remove(_ d: Device) { call("revoke", d.id) }
    /// A link for one phone, good for five minutes. Never stored or logged.
    func link() -> String? { call("pair", door?.pin)?.qr }

    /// Failures are not in the ledger, so the phone hears them from here.
    func turnEnded(_ rt: SessionRuntime) {
        guard shell != nil, rt.sessionID >= 0, let e = rt.lastError else { return }
        call("failed", ["db": rt.db, "session": rt.sessionID, "text": Engine.explain(e).text])
    }

    // MARK: what a phone asked

    struct Command: Decodable {
        let op: String
        let folder: String
        let db: String
        let session: Int64
        var text: String?
        var ask: String?
        var answer: String?
    }
    struct Outcome: Encodable {
        var ok: Bool?
        var error: String?
        var queued: Bool?
        var gone: Bool?
        var text: String?
    }

    private final class Box: @unchecked Sendable {
        let lock = NSLock()
        var expired = false
        var result: Outcome?
    }

    /// On a connection's thread; returns once it is done.
    private nonisolated func perform(_ json: Data) -> String {
        guard let cmd = try? JSONDecoder().decode(Command.self, from: json) else { return "{}" }
        let done = DispatchSemaphore(value: 0), box = Box()
        DispatchQueue.main.async {
            self.run(cmd, expired: { box.lock.withLock { box.expired } }) { r in
                box.lock.withLock { box.result = r }
                done.signal()
            }
        }
        _ = done.wait(timeout: .now() + 20)
        let r = box.lock.withLock { () -> Outcome in
            // The phone is told it failed and may send again: not twice.
            box.expired = true
            return box.result ?? Outcome(error: "Chorus บน Mac ไม่ตอบ ลองใหม่อีกครั้ง")
        }
        return (try? JSONEncoder().encode(r)).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
    }

    func run(_ cmd: Command, expired: @escaping () -> Bool = { false }, then: @escaping (Outcome) -> Void) {
        guard let shell else { return then(Outcome(error: "Chorus ยังเปิดไม่เสร็จ")) }
        let open = shell.engine.runtime(StoreSession(db: cmd.db, id: cmd.session))
        switch cmd.op {
        case "knock":
            refresh()
            then(Outcome(ok: true))
        case "stop":
            // What a phone queued goes back to the phone, not to the Mac's field.
            let mine = open.map { rt in
                let c = rt.composer
                defer { c.queued.removeAll { $0.send.remote } }
                return c.queued.filter(\.send.remote).map(\.send.text).joined(separator: "\n\n")
            }
            if let open { shell.stop(open) }
            then(Outcome(ok: true, text: mine))
        case "answer":
            then(open?.answerFromPhone(cmd.ask ?? "", cmd.answer ?? "") == true ? Outcome(ok: true) : Outcome(gone: true))
        case "send":
            shell.engine.withSession(db: cmd.db, sessionID: cmd.session, folder: cmd.folder) { rt in
                guard let rt else { return then(Outcome(error: "เปิด session นี้บน Mac ไม่ได้ โฟลเดอร์อาจถูกย้าย")) }
                guard !expired() else { return }
                if open == nil { shell.continueWithLastModel(rt) }
                then(Outcome(ok: true, queued: shell.sendRemote(cmd.text ?? "", to: rt)))
            }
        default:
            then(Outcome(error: "ไม่รู้จักคำสั่งนี้"))
        }
    }

    // MARK: Rust

    @discardableResult
    private func call(_ op: String, _ arg: Any? = nil) -> Status? {
        let text: String = switch arg {
        case let s as String: s
        case let v?: (try? JSONSerialization.data(withJSONObject: v)).flatMap { String(data: $0, encoding: .utf8) } ?? ""
        case nil: ""
        }
        return op.withCString { o in text.withCString { a in take(chorus_mobile_json(o, a)) } }
    }

    @discardableResult
    private func take(_ raw: UnsafeMutablePointer<CChar>?) -> Status? {
        guard let raw else { return nil }
        defer { chorus_string_free(raw) }
        guard let s = try? JSONDecoder().decode(Status.self, from: Data(String(cString: raw).utf8)) else { return nil }
        guard s.ok else { problem = s.error; return s }
        guard let isOn = s.on else { return s }
        if on != isOn { on = isOn }
        ask(s.knock)
        let why = s.problem ?? follow(s)
        if problem != why { problem = why }
        let there = door?.address != nil
        if reachable != there { reachable = there }
        if devices != s.devices ?? [] { devices = s.devices ?? [] }
        return s
    }
}

extension Phones {
    private func ask(_ k: Knock?) {
        knock.show(k) { [weak self] yes in
            guard let self, let k else { return }
            self.call(yes ? "allow" : "deny", k.id)
        }
        again?.cancel()
        guard k != nil else { return }
        // The phone may give up first, and then the question goes too.
        let next = DispatchWorkItem { [weak self] in self?.refresh() }
        again = next
        DispatchQueue.main.asyncAfter(deadline: .now() + 1, execute: next)
    }

    /// Keep the TLS door where the network is. Returns what went wrong.
    private func follow(_ s: Status) -> String? {
        guard s.on == true, let address = s.address, let port = s.tls_port, let api = s.port else {
            door?.close()
            return nil
        }
        if door?.address == address { return nil }
        if door == nil {
            guard let files = call("identity"), let cert = files.cert, let key = files.key,
                  let c = FileManager.default.contents(atPath: cert), let k = FileManager.default.contents(atPath: key),
                  let d = PhoneDoor(cert: c, key: k) else { return "สร้างกุญแจเข้ารหัสสำหรับมือถือไม่ได้" }
            door = d
        }
        door?.open(address, port: port, api: api, announce: true) { [weak self] e in
            self?.problem = "เปิดรับมือถือไม่ได้: \(e)"
            self?.reachable = false
        }
        return nil
    }
}

extension SessionRuntime {
    /// False when that question is no longer on screen.
    func answerFromPhone(_ id: String, _ answer: String) -> Bool {
        if pendingAsk?.askID == id {
            answerPermission(answer == "once" ? .once : answer == "session" ? .session : .deny)
            return true
        }
        if pendingQuestion?.askID == id {
            answerQuestion(answer)
            return true
        }
        return false
    }
}

extension ShellModel {
    /// A session opened for a phone goes on with who answered last, which is
    /// what the phone shows; not with the choice of the session on screen.
    func continueWithLastModel(_ rt: SessionRuntime) {
        guard let last = rt.events.last(where: \.isReply) else { return }
        let known = engine.agents.flatMap { $0.models.map(\.id) }
        let name = last.actor.split(separator: "@").first.map(String.init) ?? last.actor
        if let m = last.model_id, known.contains(m) {
            rt.composer.model = m
        } else if let a = engine.agents.first(where: { $0.id == name }) {
            rt.composer.model = a.defaultModel
        } else { return }
        applyModel(rt)
    }

    /// A message from a paired phone. True when it waits for the current turn.
    func sendRemote(_ raw: String, to rt: SessionRuntime) -> Bool {
        let c = rt.composer
        let r = route(raw, model: c.model)
        // A bare "@codex" has nothing to send on: let the agent see it as typed.
        let send = r.text.isEmpty
            ? PendingSend(model: c.model, text: raw, attachments: [], explicitAgent: false, remote: true)
            : PendingSend(model: r.model, text: r.text, attachments: [], explicitAgent: r.explicit, remote: true)
        if rt.busy || c.routingInProgress || c.pendingRoute != nil {
            c.queued.append(.init(send: send))
            return true
        }
        routeOrDispatch(send, rt)
        return false
    }
}
