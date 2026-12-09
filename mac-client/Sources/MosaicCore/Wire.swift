import Foundation

/// Splits a TCP byte stream into NDJSON lines.
public struct LineFramer {
    /// A line longer than this is a protocol error; the buffer is dropped to stay bounded.
    public static let maxLineBytes = 1 << 20

    private var buffer = Data()
    public private(set) var overflowed = false

    public init() {}

    /// Feed bytes, get back every complete non-blank line (without `\n` or a trailing `\r`).
    public mutating func append(_ data: Data) -> [Data] {
        buffer.append(data)
        var lines: [Data] = []
        while let newline = buffer.firstIndex(of: 0x0A) {
            var line = Data(buffer[buffer.startIndex..<newline])
            buffer = Data(buffer[buffer.index(after: newline)...])
            if line.last == 0x0D { line.removeLast() }
            if line.contains(where: { $0 != 0x20 && $0 != 0x09 }) {
                lines.append(line)
            }
        }
        if buffer.count > Self.maxLineBytes {
            buffer.removeAll()
            overflowed = true
        }
        return lines
    }
}

public enum WireCodec {
    public static func decode(_ line: Data) throws -> Message {
        try JSONDecoder().decode(Message.self, from: line)
    }

    /// One line including the trailing `\n`. JSONEncoder escapes newlines inside strings,
    /// so the output is always a single line.
    public static func encode(_ message: Message) throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        var data = try encoder.encode(message)
        data.append(0x0A)
        return data
    }
}
