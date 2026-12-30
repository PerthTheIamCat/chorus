import CryptoKit
import Foundation
import Network
import Observation

/// Macs on this network that take phones, by name.
@MainActor @Observable
final class Nearby {
    struct Mac: Identifiable, Hashable {
        let name: String
        let endpoint: NWEndpoint
        var id: String { name }
    }

    private(set) var macs: [Mac] = []
    /// The person said no to the local network; nothing can be found.
    private(set) var denied = false
    private var browser: NWBrowser?

    func start() {
        guard browser == nil else { return }
        let b = NWBrowser(for: .bonjour(type: "_chorus._tcp", domain: nil), using: .tcp)
        b.browseResultsChangedHandler = { [weak self] found, _ in
            let macs = found.compactMap { r -> Mac? in
                guard case .service(let name, _, _, _) = r.endpoint else { return nil }
                return Mac(name: name, endpoint: r.endpoint)
            }.sorted { $0.name < $1.name }
            MainActor.assumeIsolated { self?.macs = macs }
        }
        b.stateUpdateHandler = { [weak self] state in
            MainActor.assumeIsolated {
                guard let self else { return }
                switch state {
                case .waiting(.dns(let e)), .failed(.dns(let e)): self.denied = e == -65570 // kDNSServiceErr_PolicyDenied
                case .ready: self.denied = false
                default: break
                }
            }
        }
        b.start(queue: .main)
        browser = b
    }

    func stop() {
        browser?.cancel()
        browser = nil
        macs = []
    }

    /// Where that Mac is right now.
    nonisolated static func address(of mac: NWEndpoint) async throws -> URL {
        let params = NWParameters.tcp
        // The Mac answers phones on its IPv4 address.
        (params.defaultProtocolStack.internetProtocol as? NWProtocolIP.Options)?.version = .v4
        let c = NWConnection(to: mac, using: params)
        defer { c.cancel() }
        let states = AsyncStream<NWConnection.State> { to in
            c.stateUpdateHandler = { to.yield($0) }
            c.start(queue: .global(qos: .userInitiated))
            Task { try? await Task.sleep(for: .seconds(8)); to.finish() }
        }
        for await state in states {
            if case .failed(let e) = state { throw e }
            guard case .ready = state else { continue }
            guard case .hostPort(let host, let port)? = c.currentPath?.remoteEndpoint else { break }
            let ip = "\(host)".split(separator: "%").first.map(String.init) ?? ""
            if let url = URL(string: "https://\(ip):\(port.rawValue)") { return url }
        }
        throw URLError(.cannotConnectToHost)
    }
}

/// Pairing with six digits instead of a QR code: `docs/mobile/api.md`, and why
/// it is safe in `chorus-daemon/src/knock.rs`.
struct Knock: Sendable {
    let base: URL
    private let mac = FirstMac()
    private static let transport = URLSession(configuration: .ephemeral)

    init(_ base: URL) { self.base = base }

    static func sha256(_ s: String) -> String {
        SHA256.hash(data: Data(s.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    static func code(pin: String, number: String, nonce: String) -> String {
        let n = UInt32(sha256("chorus-pair-1|\(pin)|\(number)|\(nonce)").prefix(8), radix: 16) ?? 0
        return String(format: "%06d", n % 1_000_000)
    }

    /// Returns once the person allowed it on the Mac. `show` gets the digits.
    func pair(device: String, show: @MainActor (String) -> Void) async throws -> Pairing {
        struct Hello: Decodable { let id, nonce: String }
        struct Done: Decodable { let ok: Bool }
        struct Wait: Decodable { let status: String; let authToken: String?; let endpoint: String? }
        let number = SymmetricKey(size: .bits256).withUnsafeBytes { $0.map { String(format: "%02x", $0) }.joined() }
        // Promised before the Mac's number is known, so neither side can aim.
        let hello: Hello = try await post("hello", ["promise": Self.sha256(number), "device_name": device])
        let pin = mac.pin ?? ""
        do {
            let _: Done = try await post("open", ["id": hello.id, "number": number])
            await show(Self.code(pin: pin, number: number, nonce: hello.nonce))
            var failures = 0
            while true {
                try await Task.sleep(for: .seconds(1))
                let reply: Wait
                do { reply = try await post("wait", ["id": hello.id]); failures = 0 }
                catch let e as URLError {
                    try Task.checkCancellation()
                    failures += 1
                    if failures > 5 { throw e }
                    continue
                }
                guard reply.status == "allowed", let token = reply.authToken, !token.isEmpty else { continue }
                // The Mac also knows its name; believed only for the same certificate.
                if let url = reply.endpoint.flatMap(URL.init(string:)), let route = Route(url), route.pin == mac.pin {
                    return Pairing(endpoint: url, token: token)
                }
                let here = pin.isEmpty ? base : URL(string: base.absoluteString + "#pin=" + pin) ?? base
                return Pairing(endpoint: here, token: token)
            }
        } catch {
            // Take the question off the Mac's screen, also when this task is over.
            Task.detached { [self] in let _: Done? = try? await post("cancel", ["id": hello.id]) }
            throw error
        }
    }

    private struct Problem: Decodable { let error: String }

    private func post<T: Decodable>(_ step: String, _ body: [String: String]) async throws -> T {
        var request = URLRequest(url: base.appending(path: "api/pairing/" + step), timeoutInterval: 10)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try JSONEncoder().encode(body)
        let (data, response) = try await Self.transport.data(for: request, delegate: mac)
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        guard (200..<300).contains(status) else {
            // An older Chorus answers 401 to a call it does not know.
            let old = status == 401 || status == 404
            throw APIError.server(status, old ? "Chorus บน Mac เป็นรุ่นเก่า อัปเดตก่อน หรือใช้ QR"
                : (try? JSONDecoder().decode(Problem.self, from: data))?.error ?? "ติดต่อ Mac ไม่ได้")
        }
        return try JSONDecoder.mobile.decode(T.self, from: data)
    }
}

/// Whoever answered first, and nobody else after that. Whether it is the
/// person's Mac is what the digits show.
private final class FirstMac: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    private let lock = NSLock()
    private var seen: String?
    var pin: String? { lock.withLock { seen } }

    func urlSession(_ session: URLSession, task: URLSessionTask, didReceive challenge: URLAuthenticationChallenge,
                    completionHandler: @escaping @Sendable (URLSession.AuthChallengeDisposition, URLCredential?) -> Void) {
        guard challenge.protectionSpace.authenticationMethod == NSURLAuthenticationMethodServerTrust else {
            return completionHandler(.performDefaultHandling, nil)
        }
        guard let trust = challenge.protectionSpace.serverTrust, let hash = MacOnly.hash(trust),
              lock.withLock({ seen = seen ?? hash; return seen == hash })
        else { return completionHandler(.cancelAuthenticationChallenge, nil) }
        completionHandler(.useCredential, URLCredential(trust: trust))
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}
