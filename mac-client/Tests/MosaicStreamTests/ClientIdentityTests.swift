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

    func testRejectsBadPem() {
        XCTAssertThrowsError(try ClientIdentity(certPem: "nope", keyPem: "nope", uniqueId: "0"))
    }
}
