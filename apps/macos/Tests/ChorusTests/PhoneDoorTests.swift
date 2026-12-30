import CryptoKit
import Network
import XCTest
@testable import Chorus

/// The TLS in front of the phone API, over a real socket.
@MainActor
final class PhoneDoorTests: XCTestCase {
    private final class Trust: NSObject, URLSessionDelegate {
        let pin: String
        init(_ pin: String) { self.pin = pin }
        func urlSession(_ s: URLSession, didReceive c: URLAuthenticationChallenge,
                        completionHandler done: @escaping (URLSession.AuthChallengeDisposition, URLCredential?) -> Void) {
            guard let t = c.protectionSpace.serverTrust, let chain = SecTrustCopyCertificateChain(t) as? [SecCertificate], let leaf = chain.first,
                  SHA256.hash(data: SecCertificateCopyData(leaf) as Data).map({ String(format: "%02x", $0) }).joined() == pin
            else { return done(.cancelAuthenticationChallenge, nil) }
            done(.useCredential, URLCredential(trust: t))
        }
    }

    private func door() throws -> PhoneDoor {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        for args in ["req -x509 -newkey rsa:2048 -nodes -days 2 -subj /CN=Chorus -keyout k.pem -out c.pem",
                     "rsa -in k.pem -outform DER -out k.der", "x509 -in c.pem -outform DER -out c.der"] {
            let p = Process()
            p.executableURL = URL(fileURLWithPath: "/usr/bin/openssl")
            p.arguments = args.split(separator: " ").map(String.init)
            p.currentDirectoryURL = dir
            p.standardError = FileHandle.nullDevice
            try p.run()
            p.waitUntilExit()
        }
        return try XCTUnwrap(PhoneDoor(cert: Data(contentsOf: dir.appendingPathComponent("c.der")),
                                       key: Data(contentsOf: dir.appendingPathComponent("k.der"))))
    }

    /// Stands in for the API: answers and closes, as it does.
    private func api(_ body: String) async throws -> NWListener {
        let p = NWParameters.tcp
        p.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: .any)
        let l = try NWListener(using: p)
        l.newConnectionHandler = { c in
            c.start(queue: .global())
            c.receive(minimumIncompleteLength: 1, maximumLength: 65536) { _, _, _, _ in
                let reply = "HTTP/1.1 200 OK\r\nContent-Length: \(body.utf8.count)\r\nConnection: close\r\n\r\n\(body)"
                c.send(content: Data(reply.utf8), contentContext: .finalMessage, isComplete: true, completion: .contentProcessed { _ in })
            }
        }
        l.start(queue: .global())
        for _ in 0..<100 where l.port == nil || l.port == .any { try await Task.sleep(for: .milliseconds(20)) }
        return l
    }

    func testOnlyThePinnedCertificateIsAnsweredAndNothingIsLost() async throws {
        let door = try door()
        let body = String(repeating: "ก", count: 200_000)
        let api = try await api(body)
        defer { api.cancel(); door.close() }
        let port = UInt16.random(in: 50000..<60000)
        // Not the real network: that would ask whoever runs the tests.
        let lan = "127.0.0.1"
        door.open(lan, port: port, api: try XCTUnwrap(api.port?.rawValue)) { XCTFail($0) }
        try await Task.sleep(for: .milliseconds(300))
        let url = try XCTUnwrap(URL(string: "https://\(lan):\(port)/health"))

        let quick = URLSessionConfiguration.ephemeral
        quick.timeoutIntervalForRequest = 5
        let known = URLSession(configuration: quick, delegate: Trust(door.pin), delegateQueue: nil)
        let (data, _) = try await known.data(from: url)
        XCTAssertEqual(String(data: data, encoding: .utf8), body)

        let other = URLSession(configuration: quick, delegate: Trust(String(repeating: "0", count: 64)), delegateQueue: nil)
        do { _ = try await other.data(from: url); XCTFail("another certificate was accepted") } catch {}

        door.close()
        try await Task.sleep(for: .milliseconds(200))
        let again = URLSession(configuration: quick, delegate: Trust(door.pin), delegateQueue: nil)
        do { _ = try await again.data(from: url); XCTFail("still open after closing") } catch {}
    }
}
