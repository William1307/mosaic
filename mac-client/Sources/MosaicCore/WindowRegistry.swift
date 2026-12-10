import Foundation

/// The client's copy of the host's window state, plus a list of what changed per message.
/// The AppKit layer only reacts to `Change`s; it never interprets raw messages itself.
public struct WindowRegistry {
    public enum Change: Equatable {
        case hostHello(Hello)
        case hostError(String)
        case opened(RemoteWindow)
        case updated(old: RemoteWindow, new: RemoteWindow)
        case closed(RemoteWindow)
        case focus(UInt64?)
        case synced
    }

    public private(set) var host: Hello?
    public private(set) var windows: [UInt64: RemoteWindow] = [:]
    /// Ids in the order the host first reported them.
    public private(set) var order: [UInt64] = []
    public private(set) var focusedID: UInt64?
    /// True after `snapshot_complete`: the registry mirrors the host.
    public private(set) var isSynced = false

    public init() {}

    public var orderedWindows: [RemoteWindow] { order.compactMap { windows[$0] } }

    public func children(of id: UInt64) -> [RemoteWindow] {
        orderedWindows.filter { $0.owner == id }
    }

    /// What to send when the Mac makes `id` key: nothing if the host already focuses it (that's
    /// the host's own focus_changed being applied; answering would loop) or if it isn't ours.
    public func focusRequest(macKey id: UInt64) -> Message? {
        windows[id] != nil && focusedID != id ? .focusWindow(id) : nil
    }

    /// Apply one host message. Tolerant on purpose: a duplicate open is an update,
    /// an update for an unknown window is an open, closing an unknown window is a no-op.
    public mutating func apply(_ message: Message) -> [Change] {
        switch message {
        case .hello(let h):
            self = WindowRegistry()
            host = h
            return [.hostHello(h)]
        case .error(let text):
            return [.hostError(text)]
        case .windowOpened(let w), .windowUpdated(let w):
            if let old = windows[w.id] {
                windows[w.id] = w
                return old == w ? [] : [.updated(old: old, new: w)]
            }
            windows[w.id] = w
            order.append(w.id)
            return [.opened(w)]
        case .windowClosed(let id):
            guard let w = windows.removeValue(forKey: id) else { return [] }
            order.removeAll { $0 == id }
            var changes: [Change] = [.closed(w)]
            if focusedID == id {
                focusedID = nil
                changes.append(.focus(nil))
            }
            return changes
        case .focusChanged(let id):
            // Focus on a window we don't know (shell, filtered window) means "none of ours".
            let normalized: UInt64? = id.flatMap { (i: UInt64) -> UInt64? in windows[i] == nil ? nil : i }
            guard normalized != focusedID else { return [] }
            focusedID = normalized
            return [.focus(normalized)]
        case .snapshotComplete:
            isSynced = true
            return [.synced]
        case .focusWindow, .closeWindow, .unknown:
            return []
        }
    }
}
