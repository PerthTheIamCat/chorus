import CryptoKit
import Foundation

enum APIError: LocalizedError {
    case invalidLink, unauthorized, server(Int, String), rejected

    var errorDescription: String? {
        switch self {
        case .invalidLink: "ลิงก์ไม่ถูกต้อง โปรดสแกนหรือวางลิงก์จาก Chorus อีกครั้ง"
        case .unauthorized: "กรุณาเชื่อมกับ Mac อีกครั้ง"
        case .server(_, let message): message
        case .rejected: "Mac ไม่รับคำขอ ลองอีกครั้ง"
        }
    }
}

/// Where the Mac is: `https://address:port#pin=…&host=…`. What follows `#`
/// never leaves the phone.
struct Route {
    /// SHA-256 of the Mac's certificate; none on loopback, where the simulator
    /// and the tests are.
    let pin: String?
    /// The Mac's name first, because its address changes; then the address.
    let bases: [URL]

    init?(_ endpoint: URL) {
        var query = URLComponents()
        query.percentEncodedQuery = endpoint.fragment(percentEncoded: true)
        let pin = query.queryItems?.first { $0.name == "pin" }?.value?.lowercased()
        guard var parts = URLComponents(url: endpoint, resolvingAgainstBaseURL: false), let host = parts.host else { return nil }
        parts.fragment = nil
        guard let address = parts.url else { return nil }
        switch parts.scheme {
        case "https":
            guard let pin, pin.count == 64, pin.allSatisfy(\.isHexDigit) else { return nil }
            self.pin = pin
        case "http":
            guard ["127.0.0.1", "localhost", "::1", "[::1]"].contains(host) else { return nil }
            self.pin = nil
        default: return nil
        }
        if let name = query.queryItems?.first(where: { $0.name == "host" })?.value, !name.isEmpty {
            parts.host = name
            bases = [parts.url, address].compactMap { $0 }
        } else { bases = [address] }
    }
}

/// Which way worked last, so a dead one is not tried on every request.
private final class LastRoute: @unchecked Sendable {
    static let shared = LastRoute()
    private let lock = NSLock()
    private var good: URL?
    func order(_ bases: [URL]) -> [URL] {
        let good = lock.withLock { self.good }
        guard let good, bases.contains(good) else { return bases }
        return [good] + bases.filter { $0 != good }
    }
    func worked(_ base: URL) { lock.withLock { good = base } }
}

final class MacOnly: NSObject, URLSessionTaskDelegate {
    let pin: String?
    init(_ pin: String?) { self.pin = pin }

    /// SHA-256 of the certificate that answered.
    static func hash(_ trust: SecTrust) -> String? {
        guard let leaf = (SecTrustCopyCertificateChain(trust) as? [SecCertificate])?.first else { return nil }
        return SHA256.hash(data: SecCertificateCopyData(leaf) as Data).map { String(format: "%02x", $0) }.joined()
    }

    /// The Mac's certificate is its own, so what counts is that it is the one
    /// this phone paired with, whatever address answers.
    func urlSession(_ session: URLSession, task: URLSessionTask, didReceive challenge: URLAuthenticationChallenge,
                    completionHandler: @escaping @Sendable (URLSession.AuthChallengeDisposition, URLCredential?) -> Void) {
        guard challenge.protectionSpace.authenticationMethod == NSURLAuthenticationMethodServerTrust else {
            return completionHandler(.performDefaultHandling, nil)
        }
        guard let pin, let trust = challenge.protectionSpace.serverTrust,
              Self.hash(trust) == pin
        else { return completionHandler(.cancelAuthenticationChallenge, nil) }
        completionHandler(.useCredential, URLCredential(trust: trust))
    }

    func urlSession(_ session: URLSession, task: URLSessionTask,
                    willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest,
                    completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}

struct API: Sendable {
    let endpoint: URL
    let token: String?
    private static let transport = URLSession(configuration: .ephemeral)
    private static let base = "/api/mobile/v1"

    static func parse(_ link: String) throws -> Pairing {
        guard let parts = URLComponents(string: link.trimmingCharacters(in: .whitespacesAndNewlines)),
              parts.scheme == "chorus", parts.host == "pair",
              let token = parts.queryItems?.first(where: { $0.name == "token" })?.value, !token.isEmpty,
              let raw = parts.queryItems?.first(where: { $0.name == "endpoint" })?.value,
              let url = URL(string: raw), Route(url) != nil, url.user == nil, url.password == nil,
              url.query == nil, ["", "/"].contains(url.path)
        else { throw APIError.invalidLink }
        return Pairing(endpoint: url, token: token)
    }

    static func pair(_ link: String, device: String) async throws -> Pairing {
        struct Response: Decodable { let authToken: String }
        let input = try parse(link)
        let api = API(endpoint: input.endpoint, token: nil)
        let result: Response = try await api.call("/api/pairing/complete",
            body: ["pairing_token": input.token, "device_name": device])
        guard !result.authToken.isEmpty else { throw APIError.rejected }
        return Pairing(endpoint: input.endpoint, token: result.authToken)
    }

    private func escape(_ value: String) -> String {
        value.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? ""
    }

    private func session(_ id: String) -> String { Self.base + "/sessions/" + escape(id) }

    /// `ask` on the way that reaches the Mac. Trying the other way after one
    /// failed is safe: the Mac takes a message, a stop or an answer only once.
    private func reach<T>(_ path: String, _ edit: (inout URLRequest) throws -> Void,
                          _ ask: (URLRequest, MacOnly) async throws -> T) async throws -> T {
        guard let route = Route(endpoint) else { throw APIError.unauthorized }
        let trust = MacOnly(route.pin)
        var failure: any Error = APIError.invalidLink
        for base in LastRoute.shared.order(route.bases) {
            guard let url = URL(string: path, relativeTo: base)?.absoluteURL else { throw APIError.invalidLink }
            var request = URLRequest(url: url, timeoutInterval: 25)
            if let token { request.setValue("Bearer " + token, forHTTPHeaderField: "Authorization") }
            try edit(&request)
            do {
                let answer = try await ask(request, trust)
                LastRoute.shared.worked(base)
                return answer
            } catch let e as URLError {
                try Task.checkCancellation()
                failure = e
            }
        }
        throw failure
    }

    private func check(_ response: URLResponse, data: Data = Data()) throws {
        struct Problem: Decodable { let error: String }
        guard let http = response as? HTTPURLResponse else { throw APIError.rejected }
        if http.statusCode == 401 { throw APIError.unauthorized }
        guard (200..<300).contains(http.statusCode) else {
            let problem = try? JSONDecoder().decode(Problem.self, from: data)
            throw APIError.server(http.statusCode, problem?.error ?? "ติดต่อ Mac ไม่ได้")
        }
    }

    private func call<T: Decodable>(_ path: String, body: [String: String]? = nil) async throws -> T {
        let (data, response) = try await reach(path, { req in
            guard let body else { return }
            req.httpMethod = "POST"
            req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            req.httpBody = try JSONEncoder().encode(body)
        }, { try await Self.transport.data(for: $0, delegate: $1) })
        try check(response, data: data)
        return try JSONDecoder.mobile.decode(T.self, from: data)
    }

    func health() async throws -> String {
        struct Health: Decodable { let status: String }
        let result: Health = try await API(endpoint: endpoint, token: nil).call("/health")
        return result.status
    }

    func sessions() async throws -> IndexResponse { try await call(Self.base + "/sessions") }

    func page(_ id: String, before: Int? = nil) async throws -> Page {
        try await call(session(id) + "?limit=60" + (before.map { "&before=\($0)" } ?? ""))
    }

    func send(_ text: String, to id: String, client: UUID) async throws -> Receipt {
        let receipt: Receipt = try await call(session(id) + "/messages",
                                               body: ["text": text, "client_id": client.uuidString])
        guard receipt.accepted else { throw APIError.rejected }
        return receipt
    }

    private func confirm(_ path: String, _ body: [String: String]) async throws {
        struct Result: Decodable { let ok: Bool }
        let result: Result = try await call(path, body: body)
        guard result.ok else { throw APIError.rejected }
    }

    /// Returns what was queued from a phone and will not be sent now.
    func stop(_ id: String) async throws -> String {
        struct Result: Decodable { let ok: Bool; let text: String? }
        let result: Result = try await call(session(id) + "/stop", body: [:])
        guard result.ok else { throw APIError.rejected }
        return result.text ?? ""
    }

    func answer(_ id: String, text: String) async throws {
        do { try await confirm(Self.base + "/asks/" + escape(id), ["answer": text]) }
        catch APIError.server(409, _) { return }
    }

    func changes(_ id: String) async throws -> [Change] {
        struct Changes: Decodable { let files: [Change] }
        let result: Changes = try await call(session(id) + "/changes")
        return result.files
    }

    func diff(_ id: String, path: String) async throws -> String {
        struct File: Decodable { let diff: String }
        let file: File = try await call(session(id) + "/changes/file?path=" + escape(path))
        return file.diff
    }

    func events(_ receive: @Sendable (Event) async -> Void) async throws {
        let (bytes, response) = try await reach(Self.base + "/events", {
            $0.setValue("text/event-stream", forHTTPHeaderField: "Accept")
        }, { try await Self.transport.bytes(for: $0, delegate: $1) })
        defer { bytes.task.cancel() }
        try check(response)
        await receive(.connected)
        var parser = SSE()
        for try await byte in bytes {
            if let event = try parser.feed(byte) { await receive(event) }
        }
    }
}
