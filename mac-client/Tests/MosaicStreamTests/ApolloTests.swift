import XCTest
@testable import MosaicStream

final class ApolloTests: XCTestCase {
    func testDERFromPEM() {
        let pem = "-----BEGIN CERTIFICATE-----\r\nAAEC\r\nAwQ=\n-----END CERTIFICATE-----\n"
        XCTAssertEqual(ApolloHTTP.der(fromPEM: pem), Data([0, 1, 2, 3, 4]))
    }

    /// The C state machine loop ends with an error, not a hang, when the host isn't there.
    func testPairingWithNoHostFailsCleanly() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("mosaic-pair-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        let identity = try ClientIdentity.loadOrCreate(in: dir)
        do {
            _ = try await Apollo.pair(address: "127.0.0.1", httpPort: 1, pin: "1234", deviceName: "test", identity: identity)
            XCTFail("paired with nobody")
        } catch let error as MosaicStreamError {
            XCTAssertTrue(error.description.hasPrefix("pairing failed"), error.description)
            XCTAssertTrue(error.description.contains("network error"), error.description)
        }
        XCTAssertTrue(PairedHosts.load(in: dir).isEmpty)
    }
}
