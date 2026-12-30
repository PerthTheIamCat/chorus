import CryptoKit
import Foundation
import Network
import Security

/// TLS on the local network in front of the phone API, which itself is plain
/// HTTP on loopback (chorus-daemon/src/mobile.rs). Only moves bytes: who may
/// connect is decided there.
final class PhoneDoor: @unchecked Sendable {
    /// SHA-256 of the certificate. A phone accepts this one and no other.
    let pin: String
    static let service = "_chorus._tcp"
    private let identity: sec_identity_t
    private let queue = DispatchQueue(label: "chorus.phone.door")
    private var listener: NWListener?
    private(set) var address: String?

    init?(cert: Data, key: Data) {
        let kind = [kSecAttrKeyType: kSecAttrKeyTypeRSA, kSecAttrKeyClass: kSecAttrKeyClassPrivate] as CFDictionary
        guard let c = SecCertificateCreateWithData(nil, cert as CFData),
              let k = SecKeyCreateWithData(key as CFData, kind, nil),
              let i = SecIdentityCreate(nil, c, k), let id = sec_identity_create(i) else { return nil }
        identity = id
        pin = SHA256.hash(data: cert).map { String(format: "%02x", $0) }.joined()
    }

    /// Listen at `address`:`port` for the API on loopback at `api`. `failed` is
    /// called on the main queue. `announce`: phones on the network see this Mac's
    /// name; the QR code works without.
    func open(_ address: String, port: UInt16, api: UInt16, announce: Bool = false, failed: @escaping @MainActor (String) -> Void) {
        close()
        guard let at = NWEndpoint.Port(rawValue: port), let api = NWEndpoint.Port(rawValue: api) else { return }
        let tls = NWProtocolTLS.Options()
        sec_protocol_options_set_local_identity(tls.securityProtocolOptions, identity)
        sec_protocol_options_set_min_tls_protocol_version(tls.securityProtocolOptions, .TLSv12)
        let tcp = NWProtocolTCP.Options()
        tcp.noDelay = true
        tcp.enableKeepalive = true
        let params = NWParameters(tls: tls, tcp: tcp)
        params.allowLocalEndpointReuse = true
        params.requiredLocalEndpoint = .hostPort(host: .init(address), port: at)
        do {
            let l = try NWListener(using: params)
            if announce { l.service = .init(type: Self.service) }
            l.stateUpdateHandler = { [weak self, weak l] state in
                guard case let .failed(e) = state else { return }
                DispatchQueue.main.async {
                    guard let self, let l, self.listener === l else { return }
                    self.close()
                    // The person may have said no to being seen.
                    if announce { return self.open(address, port: port, api: api.rawValue, failed: failed) }
                    failed(e.localizedDescription)
                }
            }
            l.newConnectionHandler = { phone in Self.join(phone, api) }
            l.start(queue: queue)
            listener = l
            self.address = address
        } catch {
            DispatchQueue.main.async { failed(error.localizedDescription) }
        }
    }

    func close() {
        listener?.cancel()
        listener = nil
        address = nil
    }

    private static func join(_ phone: NWConnection, _ port: NWEndpoint.Port) {
        // One queue for both ends, or their callbacks overtake each other.
        let queue = DispatchQueue(label: "chorus.phone.connection")
        let api = NWConnection(host: "127.0.0.1", port: port, using: .tcp)
        let end: @Sendable () -> Void = { phone.cancel(); api.cancel() }
        // Someone who connects and never finishes the handshake.
        let late = DispatchWorkItem(block: end)
        queue.asyncAfter(deadline: .now() + 10, execute: late)
        phone.stateUpdateHandler = { state in
            switch state {
            case .ready:
                late.cancel()
                api.start(queue: queue)
                pump(phone, api, last: false, end)
                pump(api, phone, last: true, end)
            case .failed, .cancelled:
                late.cancel()
                end()
            default: break
            }
        }
        api.stateUpdateHandler = { if case .failed = $0 { end() } else if case .waiting = $0 { end() } }
        phone.start(queue: queue)
    }

    private static func pump(_ from: NWConnection, _ to: NWConnection, last: Bool, _ end: @escaping @Sendable () -> Void) {
        from.receive(minimumIncompleteLength: 1, maximumLength: 64 * 1024) { data, _, done, error in
            guard error == nil, data?.isEmpty == false || done else { return end() }
            to.send(content: data, contentContext: .defaultStream, isComplete: done,
                    completion: .contentProcessed { failed in
                        if failed != nil { return end() }
                        // A phone that is finished asking still waits for its
                        // answer; the API closing is the end of both.
                        if !done { return pump(from, to, last: last, end) }
                        if last { end() }
                    })
        }
    }
}
