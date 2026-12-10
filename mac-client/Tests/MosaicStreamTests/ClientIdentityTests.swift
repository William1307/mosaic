import Security
import XCTest
@testable import MosaicStream

final class ClientIdentityTests: XCTestCase {
    func testCreatesOnceThenReloadsTheSameIdentity() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("mosaic-id-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }

        let first = try ClientIdentity.loadOrCreate(in: dir)
        XCTAssertTrue(first.certPem.hasPrefix("-----BEGIN CERTIFICATE-----"))
        XCTAssertEqual(first.uniqueId.count, 16)
        let keyMode = try FileManager.default.attributesOfItem(atPath: dir.appendingPathComponent("client.key").path)[.posixPermissions] as? Int
        XCTAssertEqual(keyMode, 0o600, "private key is owner-only")

        // Security.framework accepted the PKCS#12 and the identity carries our certificate.
        var cert: SecCertificate?
        XCTAssertEqual(SecIdentityCopyCertificate(first.secIdentity, &cert), errSecSuccess)
        XCTAssertEqual(cert.flatMap { SecCertificateCopySubjectSummary($0) as String? }, "NVIDIA GameStream Client")

        let again = try ClientIdentity.loadOrCreate(in: dir)
        XCTAssertEqual(again.certPem, first.certPem)
        XCTAssertEqual(again.uniqueId, first.uniqueId)
    }

    func testEmptyDirectoryCreatesFilesThenReturnsSameUniqueId() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("mosaic-id-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)

        let first = try ClientIdentity.loadOrCreate(in: dir)
        for name in ["client.crt", "client.key", "uniqueid"] {
            XCTAssertTrue(FileManager.default.fileExists(atPath: dir.appendingPathComponent(name).path), name)
        }
        XCTAssertEqual(try ClientIdentity.loadOrCreate(in: dir).uniqueId, first.uniqueId)
    }

    /// A partial identity must not be silently replaced: that would orphan the paired hosts.
    func testPartialIdentityThrowsAndWritesNothing() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("mosaic-id-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try Data("cert".utf8).write(to: dir.appendingPathComponent("client.crt"))

        XCTAssertThrowsError(try ClientIdentity.loadOrCreate(in: dir)) { error in
            XCTAssertTrue(String(describing: error).contains("client.key"), "\(error)")
        }
        XCTAssertFalse(FileManager.default.fileExists(atPath: dir.appendingPathComponent("client.key").path))
        XCTAssertFalse(FileManager.default.fileExists(atPath: dir.appendingPathComponent("uniqueid").path))
    }

    func testRejectsBadPem() {
        XCTAssertThrowsError(try ClientIdentity(certPem: "nope", keyPem: "nope", uniqueId: "0"))
    }
}
