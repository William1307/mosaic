import Foundation

/// Debug measurement for M4's "moves show up within 2 frames": how far apart the Mac applies a window's
/// new rect and receives the first decoded frame that shows the window there. Rects and video come on
/// separate channels, so in between the crop shows stale pixels.
///
/// Detection needs a window whose page is flat near-white (Notepad) and moves that don't overlap the
/// old rect, so the probe points at the new rect's centre were not that window before the move.
public struct MoveProbe {
    public typealias Pixel = (r: UInt8, g: UInt8, b: UInt8)

    /// One decoded frame: arrival time (seconds) and a pixel reader in canvas pixels (nil outside).
    public struct Frame {
        public let at: Double
        public let pixel: (Int, Int) -> Pixel?
        public init(at: Double, pixel: @escaping (Int, Int) -> Pixel?) {
            self.at = at
            self.pixel = pixel
        }
    }

    public struct Result: Equatable, Sendable {
        public let id: UInt64
        public let rectAt: Double
        public let videoAt: Double
        /// Frames that arrived after the rect but before the move: each was drawn with stale pixels.
        public let staleFrames: Int
        /// Seconds from rect to video; negative when the video came first (then only a bound,
        /// since only the last `history` frames are kept).
        public var lag: Double { videoAt - rectAt }
    }

    /// Frames kept to catch video that arrives before its rect.
    public static let history = 4

    private var recent: [Frame] = []
    private var pending: [UInt64: (x: Int, y: Int, at: Double, stale: Int)] = [:]

    public init() {}

    /// The host moved window `id`. Returns a result at once if a recent frame already showed it.
    public mutating func moved(_ id: UInt64, from old: Rect, to new: Rect, at t: Double) -> Result? {
        let x = new.x + Int(new.width) / 2, y = new.y + Int(new.height) / 2
        pending[id] = nil
        if x >= old.x && x < old.x + Int(old.width) && y >= old.y && y < old.y + Int(old.height) {
            return nil // overlapping move: the old window already covers the probe point
        }
        if recent.count == Self.history, recent.allSatisfy({ Self.showsPage($0, x, y) }) {
            return nil // page-coloured before the move too (a white web page behind): can't tell
        }
        if let early = recent.first(where: { Self.showsPage($0, x, y) }) {
            return Result(id: id, rectAt: t, videoAt: early.at, staleFrames: 0)
        }
        pending[id] = (x, y, t, 0)
        return nil
    }

    /// Whether the video hasn't shown window `id`'s last move yet: a gate releasing it now shows old pixels.
    public func isPending(_ id: UInt64) -> Bool {
        pending[id] != nil
    }

    /// A new decoded frame. Returns the moves it is the first to show.
    public mutating func frame(_ f: Frame) -> [Result] {
        recent.append(f)
        if recent.count > Self.history { recent.removeFirst() }
        var done: [Result] = []
        for (id, p) in pending {
            if Self.showsPage(f, p.x, p.y) {
                done.append(Result(id: id, rectAt: p.at, videoAt: f.at, staleFrames: p.stale))
                pending[id] = nil
            } else {
                pending[id]?.stale += 1
            }
        }
        return done.sorted { $0.id < $1.id }
    }

    /// Flat light grey at 4 of 5 points around (x, y); one may be under the mouse pointer.
    static func showsPage(_ f: Frame, _ x: Int, _ y: Int) -> Bool {
        let points = [(0, 0), (-60, 0), (60, 0), (0, -60), (0, 60)]
        let flat = points.filter { dx, dy in
            guard let p = f.pixel(x + dx, y + dy) else { return false }
            let lo = min(p.r, p.g, p.b), hi = max(p.r, p.g, p.b)
            return lo >= 240 && hi - lo <= 4
        }
        return flat.count >= 4
    }
}
