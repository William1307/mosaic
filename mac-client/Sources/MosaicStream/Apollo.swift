import CMoonlight
import Foundation
import MosaicCore
import Security

/// A host we paired with: where it is and the certificate it proved it owns during pairing.
public struct PairedHost: Codable, Equatable {
    public var address: String
    public var httpPort: Int
    public var httpsPort: Int
    public var serverCertPem: String
}

/// HTTP(S) to Apollo's GameStream ports. HTTPS presents our client certificate and trusts exactly
/// one server certificate: Apollo's is self-signed and was pinned at pairing.
public struct ApolloHTTP {
    public let identity: ClientIdentity

    public init(identity: ClientIdentity) { self.identity = identity }

    /// `timeout` nil = wait as long as it takes (the pairing request held open until the PIN is typed).
    public func get(_ url: URL, pinnedServerCertPem: String? = nil, timeout: TimeInterval? = 10) async throws -> Data {
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = timeout ?? 24 * 3600
        config.timeoutIntervalForResource = timeout ?? 24 * 3600
        let delegate = TrustDelegate(identity: identity.secIdentity, pinnedDER: pinnedServerCertPem.flatMap(Self.der(fromPEM:)))
        let session = URLSession(configuration: config, delegate: delegate, delegateQueue: nil)
        defer { session.finishTasksAndInvalidate() }
        return try await session.data(from: url).0
    }

    public static func der(fromPEM pem: String) -> Data? {
        let base64 = pem.split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty && !$0.hasPrefix("-----") }
            .joined()
        return Data(base64Encoded: base64)
    }

    private final class TrustDelegate: NSObject, URLSessionDelegate {
        let identity: SecIdentity
        let pinnedDER: Data?

        init(identity: SecIdentity, pinnedDER: Data?) {
            self.identity = identity
            self.pinnedDER = pinnedDER
        }

        func urlSession(_ session: URLSession, didReceive challenge: URLAuthenticationChallenge)
            async -> (URLSession.AuthChallengeDisposition, URLCredential?) {
            switch challenge.protectionSpace.authenticationMethod {
            case NSURLAuthenticationMethodServerTrust:
                guard let trust = challenge.protectionSpace.serverTrust,
                      let pinnedDER,
                      let leaf = (SecTrustCopyCertificateChain(trust) as? [SecCertificate])?.first,
                      SecCertificateCopyData(leaf) as Data == pinnedDER else {
                    return (.cancelAuthenticationChallenge, nil) // not the host we paired with
                }
                return (.useCredential, URLCredential(trust: trust))
            case NSURLAuthenticationMethodClientCertificate:
                return (.useCredential, URLCredential(identity: identity, certificates: nil, persistence: .forSession))
            default:
                return (.performDefaultHandling, nil)
            }
        }
    }
}

public enum Apollo {
    public static let defaultHTTPPort = 47989

    /// Pairs with Apollo at `address` using moonlight-common-c's pairing state machine. The user must
    /// type `pin` (4 digits) in Apollo's web UI while this waits. Returns the host, with its pinned
    /// certificate, and remembers it (see `PairedHosts`).
    public static func pair(address: String, httpPort: Int = defaultHTTPPort, pin: String, deviceName: String,
                            identity: ClientIdentity, log: (String) -> Void = { _ in }) async throws -> PairedHost {
        let strings = [pin, identity.certPem, identity.keyPem, identity.uniqueId, deviceName].map { $0.withCString { strdup($0)! } } // explicit: Swift 6.1 (CI) infers the wrong closure type for strdup($0)
        defer { strings.forEach { free($0) } } // the library keeps its own copies
        var config = PAIRING_CONFIG(pin: strings[0], clientCertPem: strings[1], clientKeyPem: strings[2],
                                    uniqueId: strings[3], clientDeviceName: strings[4], appVersion: nil)
        guard let ctx = LiAllocatePairingContext(&config) else {
            throw MosaicStreamError("pairing setup refused (empty PIN or non-alphanumeric unique id?)")
        }
        defer { LiFreePairingContext(ctx) }

        let http = ApolloHTTP(identity: identity)
        var body: Data?
        var httpsPort = 47984
        var serverCert: String?
        var lastTransportError: Error?
        while true {
            var request: PHTTP_REQUEST_DATA?
            let status: Int32 = if let body {
                body.withUnsafeBytes { LiNextPairingStep(ctx, &request, $0.bindMemory(to: UInt8.self).baseAddress, body.count) }
            } else {
                LiNextPairingStep(ctx, &request, nil, 0)
            }
            guard status == LI_PS_SEND_REQ else {
                if status == LI_PS_OK, let serverCert {
                    let host = PairedHost(address: address, httpPort: httpPort, httpsPort: httpsPort, serverCertPem: serverCert)
                    try PairedHosts.save(host)
                    return host
                }
                throw MosaicStreamError(pairingFailure(status, transport: lastTransportError))
            }
            guard let r = request?.pointee else { throw MosaicStreamError("pairing: empty request") }
            let path = String(cString: r.path)
            let query = r.query.map { String(cString: $0) }
            let https = r.useHttps
            let pinned = r.unverifiedCertPem.map { String(cString: $0) }
            let timeout: TimeInterval? = r.timeoutMs == 0 ? nil : Double(r.timeoutMs) / 1000
            LiFreeHttpRequestData(request)

            if https { serverCert = pinned } // the only time the library hands the server certificate out
            let port = https ? httpsPort : httpPort
            guard let url = URL(string: "\(https ? "https" : "http")://\(address):\(port)\(path)\(query.map { "?\($0)" } ?? "")") else {
                throw MosaicStreamError("pairing: bad URL for \(path)")
            }
            log("pairing: \(path) over \(https ? "HTTPS" : "HTTP")\(timeout == nil ? " (waiting for the PIN on the host)" : "")")
            do {
                body = try await http.get(url, pinnedServerCertPem: pinned, timeout: timeout)
                if path == "/serverinfo", let p = body.flatMap(NvResponse.init(xml:))?["HttpsPort"].flatMap(Int.init) {
                    httpsPort = p
                }
            } catch {
                body = nil // the library then sends /unpair (if pairing started) and fails
                lastTransportError = error
                log("pairing: \(path) failed: \(error.localizedDescription)")
            }
        }
    }

    /// `/serverinfo` over HTTPS as a paired client. `PairStatus` "1" = Apollo accepts our certificate.
    public static func serverInfo(_ host: PairedHost, identity: ClientIdentity) async throws -> NvResponse {
        guard let url = URL(string: "https://\(host.address):\(host.httpsPort)/serverinfo?uniqueid=\(identity.uniqueId)&uuid=\(UUID().uuidString.replacingOccurrences(of: "-", with: ""))") else {
            throw MosaicStreamError("bad host address \(host.address)")
        }
        let body = try await ApolloHTTP(identity: identity).get(url, pinnedServerCertPem: host.serverCertPem)
        guard let response = NvResponse(xml: body) else { throw MosaicStreamError("serverinfo: not GameStream XML") }
        return response
    }

    static func pairingFailure(_ status: Int32, transport: Error?) -> String {
        let reason = switch status {
        case LI_PS_INCORRECT_PIN: "wrong PIN"
        case LI_PS_ALREADY_IN_PROGRESS: "another client is pairing with the host"
        case LI_PS_SERVER_ERROR: "the host refused (pairing disabled, or it gave up waiting for the PIN)"
        case LI_PS_CRYPTO_ERROR: "the host's signature didn't verify (not the host you think?)"
        case LI_PS_INVALID_RESP: "unexpected response from the host"
        case LI_PS_MISSING_RESP: "no response from the host"
        default: "error \(status)"
        }
        return "pairing failed: \(reason)" + (transport.map { " (last network error: \($0.localizedDescription))" } ?? "")
    }
}

/// Paired hosts, in hosts.json next to the client identity.
public enum PairedHosts {
    public static func load(in directory: URL = ClientIdentity.defaultDirectory) -> [String: PairedHost] {
        (try? loadStrict(in: directory)) ?? [:]
    }

    /// `[:]` only when hosts.json does not exist; a file that can't be read or decoded throws.
    public static func loadStrict(in directory: URL = ClientIdentity.defaultDirectory) throws -> [String: PairedHost] {
        let url = directory.appendingPathComponent("hosts.json")
        guard FileManager.default.fileExists(atPath: url.path) else { return [:] }
        do {
            return try JSONDecoder().decode([String: PairedHost].self, from: Data(contentsOf: url))
        } catch {
            throw MosaicStreamError("cannot read \(url.path): \(error.localizedDescription)")
        }
    }

    public static func save(_ host: PairedHost, in directory: URL = ClientIdentity.defaultDirectory) throws {
        var all = try loadStrict(in: directory) // a corrupt file must not be overwritten with just this host
        all[host.address] = host
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try encoder.encode(all).write(to: directory.appendingPathComponent("hosts.json"), options: .atomic)
    }
}
