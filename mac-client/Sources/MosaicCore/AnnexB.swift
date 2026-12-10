import Foundation

public enum VideoCodec: Sendable {
    case h264, hevc
}

/// One compressed frame, shaped like moonlight-common-c's DECODE_UNIT: parameter sets (only on IDR
/// frames) as NAL units without start codes, and the picture as Annex B.
public struct VideoFrame: Equatable, Sendable {
    public var codec: VideoCodec
    public var parameterSets: [Data]
    public var annexB: Data

    public init(codec: VideoCodec, parameterSets: [Data], annexB: Data) {
        self.codec = codec
        self.parameterSets = parameterSets
        self.annexB = annexB
    }
}

/// H.264/HEVC byte-stream helpers. moonlight-common-c hands frames over as Annex B
/// (NAL units separated by 00 00 01 / 00 00 00 01 start codes); VideoToolbox wants each NAL unit
/// prefixed with its 4-byte big-endian length instead.
public enum AnnexB {
    /// The NAL units in an Annex B stream, without start codes.
    /// Emulation prevention guarantees 00 00 01 never occurs inside a NAL unit, and a NAL unit never
    /// ends in 00, so trailing zeros before a start code belong to the start code.
    public static func nalUnits(_ data: Data) -> [Data] {
        var units: [Data] = []
        data.withUnsafeBytes { (raw: UnsafeRawBufferPointer) in
            let b = raw.bindMemory(to: UInt8.self)
            let n = b.count
            var start: Int? = nil
            var i = 0
            func finish(_ end: Int) {
                guard let s = start else { return }
                var e = end
                while e > s && b[e - 1] == 0 { e -= 1 }
                if e > s { units.append(Data(b[s..<e])) }
            }
            while i + 2 < n {
                if b[i] == 0 && b[i + 1] == 0 && b[i + 2] == 1 {
                    finish(i)
                    i += 3
                    start = i
                } else {
                    i += 1
                }
            }
            finish(n)
        }
        return units
    }

    /// Annex B → 4-byte length-prefixed NAL units.
    public static func lengthPrefixed(_ data: Data) -> Data {
        var out = Data(capacity: data.count + 16)
        for unit in nalUnits(data) {
            var len = UInt32(unit.count).bigEndian
            withUnsafeBytes(of: &len) { out.append(contentsOf: $0) }
            out.append(unit)
        }
        return out
    }

    /// 4-byte length-prefixed NAL units → Annex B with 4-byte start codes.
    /// Returns nil if a length runs past the end (corrupt input).
    public static func fromLengthPrefixed(_ data: Data) -> Data? {
        var out = Data(capacity: data.count)
        var i = data.startIndex
        while i < data.endIndex {
            guard data.endIndex - i >= 4 else { return nil }
            let len = data[i..<i + 4].reduce(0) { $0 << 8 | Int($1) }
            i += 4
            guard data.endIndex - i >= len else { return nil }
            out.append(contentsOf: [0, 0, 0, 1])
            out.append(data[i..<i + len])
            i += len
        }
        return out
    }
}
