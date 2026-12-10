import Foundation
import XCTest
@testable import MosaicCore

/// Contract tests: the Swift side must decode every fixture the Rust side decodes.
final class FixtureTests: XCTestCase {
    static let repoRoot: URL = {
        // .../mac-client/Tests/MosaicCoreTests/FixtureTests.swift → repo root
        var url = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { url.deleteLastPathComponent() }
        return url
    }()

    static let fixtures = repoRoot.appendingPathComponent("protocol/fixtures")

    func testEveryTypeHasAFixtureThatRoundTrips() throws {
        for type in Message.allTypes {
            let url = Self.fixtures.appendingPathComponent("\(type).json")
            let data = try Data(contentsOf: url)
            let message = try WireCodec.decode(data)
            XCTAssertEqual(message.typeName, type, "fixture \(type).json decoded as \(message.typeName)")
            if case .unknown = message { XCTFail("\(type) decoded as unknown") }

            let encoded = try WireCodec.encode(message)
            XCTAssertEqual(encoded.filter { $0 == 0x0A }.count, 1, "encoding must be one line")
            XCTAssertEqual(try WireCodec.decode(encoded), message, "\(type) must round-trip")
        }
    }

    func testNoStrayFixtures() throws {
        let names = try FileManager.default.contentsOfDirectory(atPath: Self.fixtures.path)
        for name in names where name.hasSuffix(".json") {
            let type = String(name.dropLast(".json".count))
            XCTAssertTrue(Message.allTypes.contains(type), "fixture \(name) has no matching type")
        }
    }

    func testRequiredNullsAreWrittenNotOmitted() throws {
        let focus = String(decoding: try WireCodec.encode(.focusChanged(nil)), as: UTF8.self)
        XCTAssertTrue(focus.contains("\"id\":null"), focus)

        let w = RemoteWindow(id: 1, pid: 2, process: "a.exe", title: "t",
                             rect: Rect(x: 0, y: 0, width: 1, height: 1), kind: .normal, owner: nil)
        let opened = String(decoding: try WireCodec.encode(.windowOpened(w)), as: UTF8.self)
        XCTAssertTrue(opened.contains("\"owner\":null"), opened)
    }

    func testClientHelloOmitsCanvasAndUsesProtocolKey() throws {
        let line = String(decoding: try WireCodec.encode(.hello(Hello(role: .client, name: "mac"))), as: UTF8.self)
        XCTAssertTrue(line.contains("\"protocol\":\(protocolVersion)"), line)
        XCTAssertFalse(line.contains("canvas"), line)
    }

    func testUnknownTypeAndExtraFieldsAreTolerated() throws {
        XCTAssertEqual(try WireCodec.decode(Data(#"{"type":"from_the_future","x":1}"#.utf8)), .unknown("from_the_future"))
        XCTAssertEqual(try WireCodec.decode(Data(#"{"type":"window_closed","id":7,"extra":true}"#.utf8)), .windowClosed(7))
    }
}
