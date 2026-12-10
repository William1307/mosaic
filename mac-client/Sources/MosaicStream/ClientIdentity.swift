import CMosaicCrypto
import Foundation
import Security

public struct MosaicStreamError: Error, CustomStringConvertible {
    public let description: String
    public init(_ description: String) { self.description = description }
}

/// This Mac's identity towards Apollo: a self-signed certificate made once and kept on disk, plus a
/// unique id. Apollo remembers a paired client by its certificate, so losing these files means
/// pairing again.
public struct ClientIdentity {
    public let certPem: String
    public let keyPem: String
    public let uniqueId: String
    /// The certificate + key for URLSession's client-certificate challenge (mTLS to Apollo's HTTPS port).
    public let secIdentity: SecIdentity

    /// ~/Library/Application Support/Mosaic
    public static var defaultDirectory: URL {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Mosaic", isDirectory: true)
    }

    /// Reads client.crt, client.key and uniqueid from `directory`, creating them on first use.
    public static func loadOrCreate(in directory: URL = defaultDirectory) throws -> ClientIdentity {
        let fm = FileManager.default
        let certURL = directory.appendingPathComponent("client.crt")
        let keyURL = directory.appendingPathComponent("client.key")
        let idURL = directory.appendingPathComponent("uniqueid")
        let files = [certURL, keyURL, idURL]
        let present = files.filter { fm.fileExists(atPath: $0.path) }
        if present.count == files.count {
            let cert = try String(contentsOf: certURL, encoding: .utf8)
            let key = try String(contentsOf: keyURL, encoding: .utf8)
            let id = try String(contentsOf: idURL, encoding: .utf8)
            return try ClientIdentity(certPem: cert, keyPem: key, uniqueId: id.trimmingCharacters(in: .whitespacesAndNewlines))
        }
        if !present.isEmpty {
            // Overwriting would orphan the paired host's certificate, so refuse and touch nothing.
            let missing = files.filter { !present.contains($0) }.map(\.lastPathComponent).joined(separator: ", ")
            throw MosaicStreamError("client identity in \(directory.path) is incomplete (missing \(missing)); not creating a new one, which would break pairing. Restore the missing files, or delete the folder and pair again")
        }
        let (cert, key) = try makeCertificate()
        let id = (0..<8).map { _ in String(format: "%02X", UInt8.random(in: 0...255)) }.joined()
        try fm.createDirectory(at: directory, withIntermediateDirectories: true)
        let ownerOnly: [FileAttributeKey: Any] = [.posixPermissions: 0o600]
        for (url, text) in [(keyURL, key), (certURL, cert), (idURL, id)] {
            guard fm.createFile(atPath: url.path, contents: Data(text.utf8), attributes: ownerOnly) else {
                throw MosaicStreamError("cannot write \(url.path)")
            }
        }
        return try ClientIdentity(certPem: cert, keyPem: key, uniqueId: id)
    }

    public init(certPem: String, keyPem: String, uniqueId: String) throws {
        self.certPem = certPem
        self.keyPem = keyPem
        self.uniqueId = uniqueId
        secIdentity = try Self.importIdentity(certPem: certPem, keyPem: keyPem)
    }

    static func makeCertificate() throws -> (cert: String, key: String) {
        var cert: UnsafeMutablePointer<CChar>?
        var key: UnsafeMutablePointer<CChar>?
        guard mosaic_make_certificate(&cert, &key) == 0, let cert, let key else {
            throw MosaicStreamError("cannot generate the client certificate")
        }
        defer {
            mosaic_free(cert)
            mosaic_free(key)
        }
        return (String(cString: cert), String(cString: key))
    }

    private static func importIdentity(certPem: String, keyPem: String) throws -> SecIdentity {
        let password = "mosaic" // only protects the in-memory PKCS#12 between OpenSSL and Security
        var der: UnsafeMutablePointer<UInt8>?
        var length: Int32 = 0
        guard mosaic_make_p12(certPem, keyPem, password, &der, &length) == 0, let der else {
            throw MosaicStreamError("cannot package the client certificate (bad PEM?)")
        }
        defer { mosaic_free(der) }
        var options: [String: Any] = [kSecImportExportPassphrase as String: password]
        if #available(macOS 15, *) {
            options[kSecImportToMemoryOnly as String] = true // don't touch the user's keychain
        }
        var items: CFArray?
        let status = SecPKCS12Import(Data(bytes: der, count: Int(length)) as CFData, options as CFDictionary, &items)
        guard status == errSecSuccess,
              let first = (items as? [[String: Any]])?.first,
              let identity = first[kSecImportItemIdentity as String] else {
            throw MosaicStreamError("Security refused the client certificate (\(status))")
        }
        return identity as! SecIdentity // swiftlint:disable:this force_cast — CF type, always this
    }
}
