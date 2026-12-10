import Foundation

// Swift mirror of protocol/PROTOCOL.md. If you change anything here, change the spec,
// the fixtures and host/crates/proto in the same commit. FixtureTests decodes every fixture.

public let protocolVersion = 2
public let defaultPort: UInt16 = 48100

public struct Size: Codable, Equatable, Sendable {
    public var width: Int
    public var height: Int
    public init(width: Int, height: Int) {
        self.width = width
        self.height = height
    }
}

public struct Rect: Codable, Equatable, Sendable {
    public var x: Int
    public var y: Int
    public var width: Int
    public var height: Int
    public init(x: Int, y: Int, width: Int, height: Int) {
        self.x = x
        self.y = y
        self.width = width
        self.height = height
    }
}

public enum WindowKind: String, Codable, Sendable {
    case normal, dialog, popup, tool
}

/// A top-level window on the Windows host. Called RemoteWindow to avoid clashing with NSWindow.
public struct RemoteWindow: Codable, Equatable, Sendable {
    public var id: UInt64
    public var pid: UInt32
    public var process: String
    public var title: String
    public var rect: Rect
    public var kind: WindowKind
    public var owner: UInt64?

    public init(id: UInt64, pid: UInt32, process: String, title: String, rect: Rect, kind: WindowKind, owner: UInt64?) {
        self.id = id
        self.pid = pid
        self.process = process
        self.title = title
        self.rect = rect
        self.kind = kind
        self.owner = owner
    }

    // `owner` must be written as null, not omitted.
    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(id, forKey: .id)
        try c.encode(pid, forKey: .pid)
        try c.encode(process, forKey: .process)
        try c.encode(title, forKey: .title)
        try c.encode(rect, forKey: .rect)
        try c.encode(kind, forKey: .kind)
        try c.encode(owner, forKey: .owner)
    }
}

public enum Role: String, Codable, Sendable {
    case host, client
}

public struct Hello: Codable, Equatable, Sendable {
    public var protocolVersion: Int
    public var role: Role
    public var name: String
    public var canvas: Size?

    public init(protocolVersion: Int = MosaicCore.protocolVersion, role: Role, name: String, canvas: Size? = nil) {
        self.protocolVersion = protocolVersion
        self.role = role
        self.name = name
        self.canvas = canvas
    }

    enum CodingKeys: String, CodingKey {
        case protocolVersion = "protocol"
        case role, name, canvas
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(protocolVersion, forKey: .protocolVersion)
        try c.encode(role, forKey: .role)
        try c.encode(name, forKey: .name)
        try c.encodeIfPresent(canvas, forKey: .canvas)
    }
}

public enum Message: Equatable, Sendable {
    // Both directions
    case hello(Hello)
    case error(String)
    // Host → client
    case windowOpened(RemoteWindow)
    case windowUpdated(RemoteWindow)
    case windowClosed(UInt64)
    case focusChanged(UInt64?)
    case snapshotComplete
    // Client → host
    case focusWindow(UInt64)
    case closeWindow(UInt64)
    /// A `type` this build doesn't know. Log and ignore (forward compatibility).
    case unknown(String)

    /// Every `type` in the protocol. Each has a fixture in protocol/fixtures/<type>.json.
    public static let allTypes = [
        "hello", "error", "window_opened", "window_updated", "window_closed",
        "focus_changed", "snapshot_complete", "focus_window", "close_window",
    ]

    public var typeName: String {
        switch self {
        case .hello: return "hello"
        case .error: return "error"
        case .windowOpened: return "window_opened"
        case .windowUpdated: return "window_updated"
        case .windowClosed: return "window_closed"
        case .focusChanged: return "focus_changed"
        case .snapshotComplete: return "snapshot_complete"
        case .focusWindow: return "focus_window"
        case .closeWindow: return "close_window"
        case .unknown(let t): return t
        }
    }
}

extension Message: Codable {
    private enum CodingKeys: String, CodingKey {
        case type, window, id, message
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let type = try c.decode(String.self, forKey: .type)
        switch type {
        case "hello": self = .hello(try Hello(from: decoder))
        case "error": self = .error(try c.decode(String.self, forKey: .message))
        case "window_opened": self = .windowOpened(try c.decode(RemoteWindow.self, forKey: .window))
        case "window_updated": self = .windowUpdated(try c.decode(RemoteWindow.self, forKey: .window))
        case "window_closed": self = .windowClosed(try c.decode(UInt64.self, forKey: .id))
        case "focus_changed": self = .focusChanged(try c.decodeIfPresent(UInt64.self, forKey: .id))
        case "snapshot_complete": self = .snapshotComplete
        case "focus_window": self = .focusWindow(try c.decode(UInt64.self, forKey: .id))
        case "close_window": self = .closeWindow(try c.decode(UInt64.self, forKey: .id))
        default: self = .unknown(type)
        }
    }

    public func encode(to encoder: Encoder) throws {
        if case .unknown(let t) = self {
            throw EncodingError.invalidValue(self, .init(codingPath: [], debugDescription: "cannot encode unknown type \(t)"))
        }
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(typeName, forKey: .type)
        switch self {
        case .hello(let h): try h.encode(to: encoder)
        case .error(let m): try c.encode(m, forKey: .message)
        case .windowOpened(let w), .windowUpdated(let w): try c.encode(w, forKey: .window)
        case .windowClosed(let id), .focusWindow(let id), .closeWindow(let id): try c.encode(id, forKey: .id)
        case .focusChanged(let id): try c.encode(id, forKey: .id) // nil is written as null
        case .snapshotComplete, .unknown: break
        }
    }
}
