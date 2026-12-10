import CMoonlight
import MosaicCore
import XCTest
@testable import MosaicStream

final class DecodeUnitTests: XCTestCase {
    /// An HEVC IDR as moonlight-common-c delivers it: VPS, SPS, PPS buffers, then picture data in two parts.
    func testIDRSplitsParameterSetsFromPicture() {
        let buffers: [(type: Int32, bytes: [UInt8])] = [
            (1, [0, 0, 0, 1, 0x40, 0x01, 0xAA]),   // VPS (BUFFER_TYPE_VPS etc.: any non-PICDATA type)
            (2, [0, 0, 0, 1, 0x42, 0x01, 0xBB]),   // SPS
            (3, [0, 0, 1, 0x44, 0x01, 0xCC]),      // PPS, 3-byte start code
            (BUFFER_TYPE_PICDATA, [0, 0, 0, 1, 0x26, 0x01]),
            (BUFFER_TYPE_PICDATA, [0xAF, 0x10]),
        ]
        let storage = buffers.map { b -> UnsafeMutablePointer<CChar> in
            let p = UnsafeMutablePointer<CChar>.allocate(capacity: b.bytes.count)
            p.update(from: b.bytes.map { CChar(bitPattern: $0) }, count: b.bytes.count)
            return p
        }
        let entries = UnsafeMutablePointer<LENTRY>.allocate(capacity: buffers.count)
        defer {
            storage.forEach { $0.deallocate() }
            entries.deallocate()
        }
        for (i, b) in buffers.enumerated() {
            entries[i] = LENTRY(next: i + 1 < buffers.count ? entries + i + 1 : nil, data: storage[i],
                                length: Int32(b.bytes.count), bufferType: b.type)
        }
        var unit = DECODE_UNIT()
        unit.bufferList = entries
        unit.fullLength = Int32(buffers.reduce(0) { $0 + $1.bytes.count })

        let frame = VideoFrame(unit, codec: .hevc)
        XCTAssertEqual(frame.parameterSets, [Data([0x40, 0x01, 0xAA]), Data([0x42, 0x01, 0xBB]), Data([0x44, 0x01, 0xCC])])
        XCTAssertEqual(frame.annexB, Data([0, 0, 0, 1, 0x26, 0x01, 0xAF, 0x10]), "picture buffers are concatenated as-is")
        XCTAssertEqual(frame.codec, .hevc)
    }
}
