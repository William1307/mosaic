import Foundation
import XCTest
@testable import MosaicCore

private func win(_ id: UInt64, title: String = "w", x: Int = 0, y: Int = 0, w: Int = 100, h: Int = 80,
                 kind: WindowKind = .normal, owner: UInt64? = nil) -> RemoteWindow {
    RemoteWindow(id: id, pid: 1, process: "app.exe", title: title,
                 rect: Rect(x: x, y: y, width: w, height: h), kind: kind, owner: owner)
}

final class LineFramerTests: XCTestCase {
    func testSplitsAcrossChunksAndSkipsBlankLines() {
        var f = LineFramer()
        XCTAssertEqual(f.append(Data("{\"a\":".utf8)), [])
        let lines = f.append(Data("1}\r\n\n  \n{\"b\":2}\n{\"c\"".utf8))
        XCTAssertEqual(lines.map { String(decoding: $0, as: UTF8.self) }, ["{\"a\":1}", "{\"b\":2}"])
        XCTAssertEqual(f.append(Data(":3}\n".utf8)).map { String(decoding: $0, as: UTF8.self) }, ["{\"c\":3}"])
    }

    func testOverflowDropsBuffer() {
        var f = LineFramer()
        _ = f.append(Data(repeating: 0x41, count: LineFramer.maxLineBytes + 1))
        XCTAssertTrue(f.overflowed)
        XCTAssertEqual(f.append(Data("{}\n".utf8)).count, 1, "recovers at the next newline")
    }
}

final class WindowRegistryTests: XCTestCase {
    func testLifecycle() {
        var r = WindowRegistry()
        XCTAssertEqual(r.apply(.windowOpened(win(1))), [.opened(win(1))])
        XCTAssertEqual(r.apply(.focusChanged(1)), [.focus(1)])
        XCTAssertEqual(r.apply(.focusChanged(1)), [], "no-op focus produces no change")
        XCTAssertEqual(r.apply(.windowUpdated(win(1, title: "new"))), [.updated(old: win(1), new: win(1, title: "new"))])
        XCTAssertEqual(r.apply(.windowClosed(1)), [.closed(win(1, title: "new")), .focus(nil)])
        XCTAssertTrue(r.windows.isEmpty)
    }

    func testToleratesOutOfOrderMessages() {
        var r = WindowRegistry()
        XCTAssertEqual(r.apply(.windowUpdated(win(5))), [.opened(win(5))], "update for unknown = open")
        XCTAssertEqual(r.apply(.windowOpened(win(5))), [], "duplicate open with same state = nothing")
        XCTAssertEqual(r.apply(.windowClosed(99)), [], "closing unknown = nothing")
        XCTAssertEqual(r.apply(.focusChanged(99)), [], "focus on unknown = none, already none")
    }

    func testFocusRequestDoesNotEchoHostFocus() {
        var r = WindowRegistry()
        _ = r.apply(.windowOpened(win(1)))
        _ = r.apply(.windowOpened(win(2)))
        XCTAssertEqual(r.focusRequest(macKey: 2), .focusWindow(2), "user click on an unfocused window")
        _ = r.apply(.focusChanged(2))
        XCTAssertNil(r.focusRequest(macKey: 2), "Mac following the host's focus_changed sends nothing")
        XCTAssertNil(r.focusRequest(macKey: 99), "not a remote window")
    }

    func testHelloResetsState() {
        var r = WindowRegistry()
        _ = r.apply(.windowOpened(win(1)))
        _ = r.apply(.snapshotComplete)
        XCTAssertTrue(r.isSynced)
        let hello = Hello(role: .host, name: "h", canvas: Size(width: 10, height: 10))
        XCTAssertEqual(r.apply(.hello(hello)), [.hostHello(hello)])
        XCTAssertTrue(r.windows.isEmpty)
        XCTAssertFalse(r.isSynced)
        XCTAssertEqual(r.host, hello)
    }

    func testChildrenAndOrder() {
        var r = WindowRegistry()
        _ = r.apply(.windowOpened(win(2)))
        _ = r.apply(.windowOpened(win(1)))
        _ = r.apply(.windowOpened(win(3, kind: .dialog, owner: 2)))
        XCTAssertEqual(r.orderedWindows.map(\.id), [2, 1, 3])
        XCTAssertEqual(r.children(of: 2).map(\.id), [3])
    }
}

final class CanvasMappingTests: XCTestCase {
    let retina = CanvasMapping(pixelsPerPoint: 2)

    func testContentSizeIsHalvedOnRetina() {
        XCTAssertEqual(retina.contentSize(of: win(1, w: 1200, h: 800)), Vec2(x: 600, y: 400))
    }

    func testOffsetFromOwner() {
        let owner = win(1, x: 100, y: 100)
        let dialog = win(2, x: 300, y: 160, owner: 1)
        XCTAssertEqual(retina.offset(of: dialog, from: owner), Vec2(x: 100, y: 30))
    }

    func testCanvasPointIsClampedInsideWindow() {
        let w = win(1, x: 1000, y: 500, w: 200, h: 100)
        let inside = retina.canvasPoint(local: Vec2(x: 10, y: 5), in: w)
        XCTAssertEqual(inside.x, 1020)
        XCTAssertEqual(inside.y, 510)
        let outside = retina.canvasPoint(local: Vec2(x: -50, y: 9999), in: w)
        XCTAssertEqual(outside.x, 1000)
        XCTAssertEqual(outside.y, 599)
    }

    func testCanvasSizeOfScreen() {
        // 14" MacBook Pro: 1728x1117 points at 2x.
        XCTAssertEqual(CanvasMapping(pixelsPerPoint: 2).canvasSize(ofPoints: Vec2(x: 1728, y: 1117)), Size(width: 3456, height: 2234))
    }

    func testTextureRect() {
        let rect = CanvasMapping.textureRect(of: win(1, x: 960, y: 540, w: 960, h: 540), canvas: Size(width: 1920, height: 1080))
        XCTAssertEqual(rect, UnitRect(x: 0.5, y: 0.5, width: 0.5, height: 0.5))
    }
}

final class AnnexBTests: XCTestCase {
    func testSplitsOnThreeAndFourByteStartCodes() {
        let stream = Data([0, 0, 0, 1, 0x67, 0xAA, 0, 0, 1, 0x68, 0xBB, 0x00, 0, 0, 0, 1, 0x65, 1, 2, 3])
        XCTAssertEqual(AnnexB.nalUnits(stream), [Data([0x67, 0xAA]), Data([0x68, 0xBB]), Data([0x65, 1, 2, 3])],
                       "trailing zeros before a start code are not part of the NAL unit")
        XCTAssertEqual(AnnexB.nalUnits(Data([1, 2, 3])), [], "no start code, no NAL units")
    }

    func testLengthPrefixedRoundTrip() {
        let stream = Data([0, 0, 1, 0x40, 1, 0, 0, 0, 1, 0x26, 0x01, 0xAF, 0x00, 0x00, 0x03, 0x01])
        let avcc = AnnexB.lengthPrefixed(stream)
        XCTAssertEqual(avcc, Data([0, 0, 0, 2, 0x40, 1, 0, 0, 0, 7, 0x26, 0x01, 0xAF, 0x00, 0x00, 0x03, 0x01]))
        XCTAssertEqual(AnnexB.fromLengthPrefixed(avcc), Data([0, 0, 0, 1, 0x40, 1, 0, 0, 0, 1, 0x26, 0x01, 0xAF, 0x00, 0x00, 0x03, 0x01]))
        XCTAssertNil(AnnexB.fromLengthPrefixed(Data([0, 0, 0, 9, 1])), "length past the end")
    }
}

final class NvResponseTests: XCTestCase {
    func testServerInfo() throws {
        let xml = Data("""
        <?xml version="1.0" encoding="utf-8"?>
        <root status_code="200"><hostname>DESKTOP</hostname><appversion>7.1.431.-1</appversion>
        <HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><ServerCommand>a</ServerCommand>
        <ServerCommand>b</ServerCommand><PairStatus>1</PairStatus><state>SUNSHINE_SERVER_FREE</state></root>
        """.utf8)
        let r = try XCTUnwrap(NvResponse(xml: xml))
        XCTAssertTrue(r.isOK)
        XCTAssertEqual(r["appversion"], "7.1.431.-1")
        XCTAssertEqual(r["HttpsPort"], "47984")
        XCTAssertEqual(r["ServerCommand"], "a", "first of repeated elements")
        XCTAssertEqual(r["PairStatus"], "1")
    }

    func testAppList() throws {
        let xml = Data("""
        <root status_code="200"><App><IsHdrSupported>0</IsHdrSupported><AppTitle>Desktop</AppTitle><ID>881448767</ID></App>
        <App><AppTitle>Steam Big Picture</AppTitle><ID>1093255277</ID></App></root>
        """.utf8)
        let apps = try XCTUnwrap(NvResponse(xml: xml)).items.filter { $0.name == "App" }
        XCTAssertEqual(apps.map { $0.values["AppTitle"] }, ["Desktop", "Steam Big Picture"])
        XCTAssertEqual(apps.first?.values["ID"], "881448767")
    }

    func testErrorStatusAndGarbage() {
        let unauthorized = NvResponse(xml: Data(#"<root status_code="401" status_message="The client is not authorized."/>"#.utf8))
        XCTAssertEqual(unauthorized?.statusCode, 401)
        XCTAssertEqual(unauthorized?.isOK, false)
        XCTAssertNil(NvResponse(xml: Data("not xml".utf8)))
        XCTAssertNil(NvResponse(xml: Data("<root><a>1</a></root>".utf8)), "no status_code")
    }
}

final class MoveProbeTests: XCTestCase {
    /// A frame where `page` is flat white and everything else is dark.
    private func frame(at t: Double, page: Rect?) -> MoveProbe.Frame {
        MoveProbe.Frame(at: t) { x, y in
            guard let r = page, x >= r.x, x < r.x + r.width, y >= r.y, y < r.y + r.height else { return (20, 40, 60) }
            return (249, 249, 249)
        }
    }

    private let a = Rect(x: 0, y: 0, width: 400, height: 300)
    private let b = Rect(x: 1000, y: 800, width: 400, height: 300)

    func testRectFirstCountsStaleFrames() {
        var probe = MoveProbe()
        XCTAssertEqual(probe.frame(frame(at: 0.0, page: a)), [])
        XCTAssertNil(probe.moved(7, from: a, to: b, at: 0.010))
        XCTAssertEqual(probe.frame(frame(at: 0.016, page: a)), []) // still the old picture
        XCTAssertTrue(probe.isPending(7), "a gate releasing 7 now would show old pixels")
        let done = probe.frame(frame(at: 0.033, page: b))
        XCTAssertEqual(done, [MoveProbe.Result(id: 7, rectAt: 0.010, videoAt: 0.033, staleFrames: 1)])
        XCTAssertEqual(done[0].lag, 0.023, accuracy: 1e-9)
        XCTAssertEqual(probe.frame(frame(at: 0.050, page: b)), []) // reported once
        XCTAssertFalse(probe.isPending(7))
    }

    func testVideoFirstIsNegativeLag() {
        var probe = MoveProbe()
        _ = probe.frame(frame(at: 0.0, page: a))
        _ = probe.frame(frame(at: 0.016, page: b))
        let r = probe.moved(7, from: a, to: b, at: 0.020)
        XCTAssertEqual(r?.videoAt, 0.016)
        XCTAssertLessThan(r!.lag, 0)
    }

    func testPageColouredBackgroundIsSkipped() {
        var probe = MoveProbe()
        let whiteAtB = Rect(x: 900, y: 700, width: 600, height: 500) // e.g. a white web page behind b
        for i in 0..<MoveProbe.history { _ = probe.frame(frame(at: Double(i) * 0.05, page: whiteAtB)) }
        XCTAssertNil(probe.moved(7, from: a, to: b, at: 0.2), "white before the move: not this window")
        XCTAssertEqual(probe.frame(frame(at: 0.22, page: whiteAtB)), [], "and not measured later either")
    }

    func testOverlappingMoveIsSkipped() {
        var probe = MoveProbe()
        let near = Rect(x: 100, y: 50, width: 400, height: 300)
        XCTAssertNil(probe.moved(7, from: a, to: near, at: 0.01))
        XCTAssertEqual(probe.frame(frame(at: 0.02, page: near)), [])
    }

    func testPointerOverOneProbePointStillCounts() {
        let withPointer = MoveProbe.Frame(at: 0) { x, y in (x == 200 && y == 150) ? (0, 0, 0) : (249, 249, 249) }
        XCTAssertTrue(MoveProbe.showsPage(withPointer, 200, 150))
        XCTAssertFalse(MoveProbe.showsPage(frame(at: 0, page: nil), 200, 150))
    }
}

final class RectGateTests: XCTestCase {
    /// A canvas that is dark, with a window at `rect`: a diagonal gradient that moves with it.
    private func frame(_ rect: Rect?) -> RectGate.Pixels {
        { x, y in
            guard let r = rect, x >= r.x, x < r.x + r.width, y >= r.y, y < r.y + r.height else { return (20, 40, 60) }
            let v = UInt8(40 + (x - r.x + y - r.y) % 200)
            return (v, 255 - v, 128)
        }
    }

    private let old = win(1, x: 0, y: 0, w: 400, h: 300)
    private let moved = win(1, x: 1000, y: 600, w: 400, h: 300)

    func testMoveWaitsForTheFrameThatShowsIt() {
        var gate = RectGate()
        XCTAssertEqual(gate.frameArrived(frame(old.rect)), [])
        XCTAssertTrue(gate.shouldHold(old: old, new: moved))
        XCTAssertFalse(gate.shouldHold(old: old, new: win(1, title: "renamed", w: 400, h: 300)), "title only: apply now")
        gate.hold(moved, from: old.rect, at: 0)
        XCTAssertEqual(gate.frameArrived(frame(moved.rect)), [moved])
        XCTAssertEqual(gate.frameArrived(frame(moved.rect)), [], "released once")
    }

    func testFrameInFlightBeforeTheMoveIsSkipped() {
        var gate = RectGate()
        _ = gate.frameArrived(frame(old.rect))
        gate.hold(moved, from: old.rect, at: 0)
        XCTAssertEqual(gate.frameArrived(frame(old.rect)), [], "captured before the move")
        XCTAssertEqual(gate.frameArrived(frame(moved.rect)), [moved])
    }

    func testNoMatchReleasesOnTheSecondFrame() {
        var gate = RectGate()
        _ = gate.frameArrived(frame(old.rect))
        gate.hold(moved, from: old.rect, at: 0)
        let changedContent: RectGate.Pixels = { _, _ in (200, 10, 10) } // e.g. a video in the window
        XCTAssertEqual(gate.frameArrived(changedContent), [])
        XCTAssertEqual(gate.frameArrived(changedContent), [moved])
    }

    func testResizeReleasesOnTheSecondFrame() {
        var gate = RectGate()
        _ = gate.frameArrived(frame(old.rect))
        let bigger = win(1, x: 1000, y: 600, w: 600, h: 300)
        gate.hold(bigger, from: old.rect, at: 0)
        XCTAssertEqual(gate.frameArrived(frame(bigger.rect)), [], "no old picture of this size")
        XCTAssertEqual(gate.frameArrived(frame(bigger.rect)), [bigger])
    }

    func testWithoutAnEarlierFrameTheNextOneReleases() {
        var gate = RectGate()
        gate.hold(moved, from: old.rect, at: 0)
        XCTAssertEqual(gate.frameArrived(frame(nil)), [moved])
    }

    func testLaterUpdateReplacesAndKeepsOrder() {
        var gate = RectGate()
        let a = win(1, x: 500), b = win(1, title: "renamed", x: 500)
        gate.hold(a, from: win(1).rect, at: 0)
        XCTAssertTrue(gate.shouldHold(old: a, new: b), "queued behind the waiting move")
        gate.hold(b, from: a.rect, at: 0.05)
        XCTAssertEqual(gate.expired(at: 0.09), [], "wait counts from the first hold")
        XCTAssertEqual(gate.expired(at: 0.1), [b])
    }

    func testDragComparesWithThePictureBeforeTheFirstMove() {
        var gate = RectGate()
        _ = gate.frameArrived(frame(old.rect))
        let step = win(1, x: 500, y: 300, w: 400, h: 300)
        gate.hold(step, from: old.rect, at: 0)
        gate.hold(moved, from: step.rect, at: 0.01) // old picture still shows the window at `old`
        XCTAssertEqual(gate.frameArrived(frame(moved.rect)), [moved])
    }

    func testClosedWindowIsDropped() {
        var gate = RectGate()
        gate.hold(win(1, x: 500), from: win(1).rect, at: 0)
        gate.drop(1)
        XCTAssertEqual(gate.frameArrived(frame(nil)), [])
    }
}
