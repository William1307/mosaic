import Foundation

public struct Vec2: Equatable, Sendable {
    public var x: Double
    public var y: Double
    public init(x: Double, y: Double) {
        self.x = x
        self.y = y
    }
}

/// A rectangle in 0...1 texture coordinates, origin top-left (Metal convention).
public struct UnitRect: Equatable, Sendable {
    public var x: Double
    public var y: Double
    public var width: Double
    public var height: Double
    public init(x: Double, y: Double, width: Double, height: Double) {
        self.x = x
        self.y = y
        self.width = width
        self.height = height
    }
}

/// Converts between host canvas pixels and Mac points.
///
/// Conventions (kept AppKit-free so they're testable):
/// - Canvas: pixels, origin top-left, y down.
/// - "local" Mac coordinates: points inside a window's content area, origin top-left, y down.
///   The AppKit layer flips its bottom-left coordinates before calling in here.
public struct CanvasMapping: Equatable, Sendable {
    /// Canvas pixels per Mac point. 2.0 on a Retina display = one host pixel per Mac pixel.
    public var pixelsPerPoint: Double

    public init(pixelsPerPoint: Double) {
        precondition(pixelsPerPoint > 0, "pixelsPerPoint must be > 0")
        self.pixelsPerPoint = pixelsPerPoint
    }

    /// Size of a window's content on the Mac, in points.
    public func contentSize(of window: RemoteWindow) -> Vec2 {
        Vec2(x: Double(window.rect.width) / pixelsPerPoint, y: Double(window.rect.height) / pixelsPerPoint)
    }

    /// Canvas size that covers `points` (e.g. the Mac screen) at one canvas pixel per Mac pixel.
    public func canvasSize(ofPoints points: Vec2) -> Size {
        Size(width: Int((points.x * pixelsPerPoint).rounded()), height: Int((points.y * pixelsPerPoint).rounded()))
    }

    /// Offset of `child` from `owner`'s top-left, in points. Used to keep dialogs and menus
    /// where they belong relative to their parent, wherever the parent sits on the Mac.
    public func offset(of child: RemoteWindow, from owner: RemoteWindow) -> Vec2 {
        Vec2(
            x: Double(child.rect.x - owner.rect.x) / pixelsPerPoint,
            y: Double(child.rect.y - owner.rect.y) / pixelsPerPoint
        )
    }

    /// Mouse position inside a Mac window → canvas pixel, clamped to the window so a drag
    /// that leaves the window never clicks on a neighbour.
    public func canvasPoint(local: Vec2, in window: RemoteWindow) -> (x: Int, y: Int) {
        let r = window.rect
        let px = (local.x * pixelsPerPoint).rounded(.down)
        let py = (local.y * pixelsPerPoint).rounded(.down)
        let x = r.x + Int(min(max(px, 0), Double(max(r.width - 1, 0))))
        let y = r.y + Int(min(max(py, 0), Double(max(r.height - 1, 0))))
        return (x, y)
    }

    /// The part of the full-canvas video frame that shows `window`, for the Metal crop.
    public static func textureRect(of window: RemoteWindow, canvas: Size) -> UnitRect {
        let cw = Double(max(canvas.width, 1))
        let ch = Double(max(canvas.height, 1))
        return UnitRect(
            x: Double(window.rect.x) / cw,
            y: Double(window.rect.y) / ch,
            width: Double(window.rect.width) / cw,
            height: Double(window.rect.height) / ch
        )
    }
}
