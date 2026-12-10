import Foundation

/// Holds a window's new rect until the next decoded frame, so a Mac window never draws its new rect
/// from the old frame. Rects arrive ~13 ms before the video that shows them, and the next frame was the
/// right one in every measured move (docs/perf.md). After `maxWait` it applies anyway: a move can leave
/// the picture unchanged (window behind another), so no frame may come.
public struct RectGate {
    public let maxWait: Double
    private var pending: [UInt64: (window: RemoteWindow, since: Double)] = [:]

    public init(maxWait: Double = 0.1) {
        self.maxWait = maxWait
    }

    /// Whether this update must wait: its rect changed, or an earlier one for the window is waiting
    /// (applying a later title before it would undo nothing, but it would reorder the updates).
    public func shouldHold(old: RemoteWindow, new: RemoteWindow) -> Bool {
        old.rect != new.rect || pending[new.id] != nil
    }

    /// Keep `window` (the latest state replaces an earlier one; the wait counts from the first).
    public mutating func hold(_ window: RemoteWindow, at t: Double) {
        pending[window.id] = (window, pending[window.id]?.since ?? t)
    }

    /// A frame arrived: everything waiting is released.
    public mutating func frameArrived() -> [RemoteWindow] {
        defer { pending = [:] }
        return pending.values.map(\.window).sorted { $0.id < $1.id }
    }

    /// Windows that waited `maxWait` or longer by `t`.
    public mutating func expired(at t: Double) -> [RemoteWindow] {
        let due = pending.values.filter { t - $0.since >= maxWait }.map(\.window).sorted { $0.id < $1.id }
        for w in due { pending[w.id] = nil }
        return due
    }

    /// The window closed: drop what it was waiting for.
    public mutating func drop(_ id: UInt64) {
        pending[id] = nil
    }
}
