import AppKit
import MosaicCore

/// Writes "what the host says" next to "what the Mac shows" as JSON after every change.
/// tools/snap.sh pairs this with a screenshot, so an agent can check window sync without eyes.
@MainActor
final class StateDump {
    struct Entry: Encodable {
        let id: UInt64
        let title: String
        let kind: String
        let owner: UInt64?
        let canvasRect: Rect
        /// AppKit frame in points, origin bottom-left of the main screen. nil = no NSWindow.
        let macFrame: [Double]?
        let macVisible: Bool
        let macKey: Bool
        /// For `screencapture -l` in tools/snap.sh.
        let macWindowNumber: Int?
    }

    struct State: Encodable {
        let host: String?
        let canvas: Size?
        let synced: Bool
        let focusedID: UInt64?
        let pixelsPerPoint: Double
        let windows: [Entry]
    }

    private let url: URL
    private let encoder: JSONEncoder = {
        let e = JSONEncoder()
        e.outputFormatting = [.prettyPrinted, .sortedKeys]
        return e
    }()

    init(path: String) {
        url = URL(fileURLWithPath: path)
    }

    func write(_ manager: WindowManager) {
        let reg = manager.registry
        let entries = reg.orderedWindows.map { w -> Entry in
            let ns = manager.nsWindows[w.id]
            return Entry(
                id: w.id,
                title: w.title,
                kind: w.kind.rawValue,
                owner: w.owner,
                canvasRect: w.rect,
                macFrame: ns.map { win -> [Double] in
                    let f = win.frame
                    return [Double(f.minX), Double(f.minY), Double(f.width), Double(f.height)]
                },
                macVisible: ns?.isVisible ?? false,
                macKey: ns?.isKeyWindow ?? false,
                macWindowNumber: ns?.windowNumber
            )
        }
        let state = State(
            host: reg.host?.name,
            canvas: manager.renderer.canvas, // what the crops use
            synced: reg.isSynced,
            focusedID: reg.focusedID,
            pixelsPerPoint: manager.mapping.pixelsPerPoint,
            windows: entries
        )
        do {
            try encoder.encode(state).write(to: url, options: .atomic)
        } catch {
            mosaicLog("state dump failed: \(error)")
        }
    }
}
