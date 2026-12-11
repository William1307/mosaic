import Foundation

/// Holds a window's new rect until a decoded frame shows the window there, so a Mac window never draws
/// its new rect from an older frame (ADR-0010). Rects arrive ~1 ms after a move and the video 20–30 ms
/// later, and a frame captured just before the move can still be in flight (docs/perf.md).
///
/// A move releases on the first frame whose pixels at the new rect match the window's pixels at its old
/// rect in the frame it was last drawn from. A resize or a window whose content changes as it moves
/// never matches: it releases on the second frame. After `maxWait` it applies anyway: a move can leave
/// the picture unchanged (window behind another), so no frame may come.
public struct RectGate {
    /// RGB pixel reader in canvas pixels, nil outside the frame (`DecodedFrame.pixel`).
    public typealias Pixels = (Int, Int) -> MoveProbe.Pixel?

    public let maxWait: Double

    private struct Pending {
        var window: RemoteWindow
        let since: Double
        /// The window's pixels at its old rect, and that rect's size; nil without an earlier frame.
        let reference: (samples: [MoveProbe.Pixel?], width: Int, height: Int)?
        var frames = 0
    }

    private var pending: [UInt64: Pending] = [:]
    private var last: Pixels?

    public init(maxWait: Double = 0.1) {
        self.maxWait = maxWait
    }

    /// Whether this update must wait: its rect changed, or an earlier one for the window is waiting
    /// (applying a later title before it would undo nothing, but it would reorder the updates).
    public func shouldHold(old: RemoteWindow, new: RemoteWindow) -> Bool {
        old.rect != new.rect || pending[new.id] != nil
    }

    /// Keep `window`, which was drawn at `old` until now. A later update replaces an earlier one; the
    /// wait and the old picture count from the first.
    public mutating func hold(_ window: RemoteWindow, from old: Rect, at t: Double) {
        if pending[window.id] != nil {
            pending[window.id]?.window = window
            return
        }
        let reference = last.map { pixels in (Self.points(in: old).map { pixels($0.x, $0.y) }, old.width, old.height) }
        pending[window.id] = Pending(window: window, since: t, reference: reference)
    }

    /// A frame arrived: returns the windows it shows at their new rect, and those on their second frame.
    public mutating func frameArrived(_ pixels: @escaping Pixels) -> [RemoteWindow] {
        defer { last = pixels }
        var due: [RemoteWindow] = []
        for (id, var p) in pending {
            p.frames += 1
            if p.frames >= 2 || Self.shows(p, in: pixels) {
                due.append(p.window)
                pending[id] = nil
            } else {
                pending[id] = p
            }
        }
        return due.sorted { $0.id < $1.id }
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

    /// 5x5 points inside `r`, inset from the edges and below the title bar.
    static func points(in r: Rect) -> [(x: Int, y: Int)] {
        let fx = [0.2, 0.35, 0.5, 0.65, 0.8], fy = [0.3, 0.45, 0.6, 0.75, 0.9]
        return fy.flatMap { y in fx.map { x in (r.x + Int(Double(r.width) * x), r.y + Int(Double(r.height) * y)) } }
    }

    /// Whether `pixels` shows the window at its new rect. Without an old picture any frame does.
    private static func shows(_ p: Pending, in pixels: Pixels) -> Bool {
        guard let ref = p.reference else { return true }
        let rect = p.window.rect
        guard rect.width == ref.width, rect.height == ref.height else { return false }
        let pairs = zip(ref.samples, points(in: rect).map { pixels($0.x, $0.y) })
            .compactMap { a, b in a.flatMap { a in b.map { (a, $0) } } }
        guard pairs.count * 2 >= ref.samples.count else { return true } // mostly off-canvas: can't compare
        let same = pairs.filter { a, b in
            max(abs(Int(a.r) - Int(b.r)), abs(Int(a.g) - Int(b.g)), abs(Int(a.b) - Int(b.b))) <= 16 // encoder noise
        }
        return same.count * 5 >= pairs.count * 4
    }
}
