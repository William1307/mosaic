import AppKit
import MosaicCore

/// One NSWindow per remote window. Reacts only to WindowRegistry changes.
///
/// Each window shows its slice of the decoded canvas frame (CropView, CanvasMapping.textureRect).
///
/// Position policy for now: the Mac window mirrors the host rect (see docs/adr/0004).
@MainActor
final class WindowManager: NSObject, NSWindowDelegate {
    private(set) var registry = WindowRegistry()
    private(set) var nsWindows: [UInt64: NSWindow] = [:]
    var mapping: CanvasMapping
    var onChange: (() -> Void)?
    let renderer: CanvasRenderer
    /// --probe-moves: log how far each window move's rect and video are apart (MoveProbe).
    var probe: MoveProbe?
    /// Moves wait for the frame that shows them (RectGate), so the crop never shows old pixels at the new rect.
    private var gate = RectGate()

    private let send: (Message) -> Void
    /// Set while we apply host changes: AppKit key-window moves then (e.g. a new key window
    /// picked when the key one closes) aren't user requests, so they must not be sent back.
    private var applyingHost = false

    init(mapping: CanvasMapping, renderer: CanvasRenderer, send: @escaping (Message) -> Void) {
        self.mapping = mapping
        self.renderer = renderer
        self.send = send
    }

    func handle(_ message: Message) {
        applyingHost = true
        defer { applyingHost = false }
        for change in registry.apply(message) {
            switch change {
            case .hostHello(let hello):
                closeAll()
                gate = RectGate()
                renderer.helloCanvas = hello.canvas
                let canvas = hello.canvas.map { "\($0.width)x\($0.height)" } ?? "?"
                mosaicLog("host \(hello.name) (protocol \(hello.protocolVersion), canvas \(canvas))")
                if hello.protocolVersion != protocolVersion {
                    mosaicLog("protocol mismatch: we speak \(protocolVersion)")
                }
            case .hostError(let text):
                mosaicLog("host error: \(text)")
            case .opened(let w):
                open(w)
            case .updated(let old, let w):
                if gate.shouldHold(old: old, new: w) {
                    gate.hold(w, from: old.rect, at: CACurrentMediaTime())
                    DispatchQueue.main.asyncAfter(deadline: .now() + gate.maxWait) { [weak self] in self?.releaseExpired() }
                } else {
                    update(w)
                }
                if probe != nil, old.rect != w.rect, let r = probe?.moved(w.id, from: old.rect, to: w.rect, at: CACurrentMediaTime()) {
                    logProbe(r)
                }
            case .closed(let w):
                gate.drop(w.id)
                close(w.id)
            case .focus(let id):
                focus(id)
            case .synced:
                mosaicLog("synced: \(registry.windows.count) windows")
            }
        }
        onChange?()
    }

    /// A new decoded canvas frame: every window redraws its slice.
    func show(_ frame: DecodedFrame) {
        renderer.frame = frame
        let released = gate.frameArrived(frame.pixel)
        apply(released)
        if probe != nil {
            for r in probe?.frame(MoveProbe.Frame(at: CACurrentMediaTime(), pixel: frame.pixel)) ?? [] { logProbe(r) }
            logStaleReleases(released, "on a frame that doesn't show the move yet")
        }
        for window in nsWindows.values { (window.contentView as? CropView)?.render() }
    }

    private func releaseExpired() {
        let released = gate.expired(at: CACurrentMediaTime())
        apply(released)
        logStaleReleases(released, "after \(Int(gate.maxWait * 1000)) ms, before the video showed the move")
    }

    /// Apply held host updates outside `handle`: still host changes, so mark them as such.
    private func apply(_ held: [RemoteWindow]) {
        guard !held.isEmpty else { return }
        applyingHost = true
        defer { applyingHost = false }
        held.forEach(update)
        onChange?()
    }

    /// --probe-moves: windows the gate released while the probe still waits for their move's video.
    private func logStaleReleases(_ released: [RemoteWindow], _ how: String) {
        for w in released where probe?.isPending(w.id) == true { mosaicLog("probe: gate released \(w.id) \(how)") }
    }

    private func logProbe(_ r: MoveProbe.Result) {
        mosaicLog(String(format: "probe: move %llu video %+.1f ms after rect, %d stale frames", r.id, r.lag * 1000, r.staleFrames))
    }

    func id(of window: NSWindow) -> UInt64? {
        nsWindows.first { $0.value === window }?.key
    }

    // MARK: - Changes

    private func open(_ w: RemoteWindow) {
        let style = Self.styleMask(for: w.kind)
        let content = contentRect(for: w)
        let window = NSWindow(contentRect: content, styleMask: style, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.title = displayTitle(w)
        window.contentView = CropView(window: w, renderer: renderer)
        window.delegate = self
        if w.kind == .popup {
            window.level = .popUpMenu
            window.hasShadow = true
        }
        nsWindows[w.id] = window
        if let owner = w.owner, let ownerWindow = nsWindows[owner] {
            ownerWindow.addChildWindow(window, ordered: .above)
        }
        window.orderFront(nil) // focus follows the host's focus_changed, not window creation
        mosaicLog("open \(w.id) \(w.process) \"\(w.title)\" \(w.kind.rawValue)")
    }

    private func update(_ w: RemoteWindow) {
        guard let window = nsWindows[w.id] else { return open(w) }
        window.title = displayTitle(w)
        (window.contentView as? CropView)?.remote = w
        window.setFrame(window.frameRect(forContentRect: contentRect(for: w)), display: true)
    }

    private func close(_ id: UInt64) {
        guard let window = nsWindows.removeValue(forKey: id) else { return }
        window.delegate = nil
        // Keep owned windows on screen until the host closes them too.
        for child in window.childWindows ?? [] { window.removeChildWindow(child) }
        window.parent?.removeChildWindow(window)
        window.orderOut(nil)
        mosaicLog("close \(id)")
    }

    private func closeAll() {
        for id in Array(nsWindows.keys) { close(id) }
    }

    private func focus(_ id: UInt64?) {
        mosaicLog("host focus \(id.map(String.init) ?? "none")")
        guard let id, let window = nsWindows[id] else { return }
        if window.canBecomeKey {
            window.makeKeyAndOrderFront(nil)
        } else {
            window.orderFront(nil)
        }
    }

    // MARK: - NSWindowDelegate (Mac → host)

    func windowDidBecomeKey(_ notification: Notification) {
        guard !applyingHost,
              let window = notification.object as? NSWindow,
              let id = id(of: window),
              let request = registry.focusRequest(macKey: id) else { return }
        mosaicLog("send focus_window \(id)")
        send(request)
    }

    /// The red close button asks the host; the window disappears when the host says it closed.
    func windowShouldClose(_ sender: NSWindow) -> Bool {
        if let id = id(of: sender) {
            mosaicLog("send close_window \(id)")
            send(.closeWindow(id))
        }
        return false
    }

    func windowDidMove(_ notification: Notification) { onChange?() }
    func windowDidResize(_ notification: Notification) { onChange?() }

    // MARK: - Geometry

    private static func styleMask(for kind: WindowKind) -> NSWindow.StyleMask {
        switch kind {
        case .popup: return [.borderless]
        case .tool: return [.titled, .closable]
        case .normal, .dialog: return [.titled, .closable, .miniaturizable]
        }
    }

    private func displayTitle(_ w: RemoteWindow) -> String {
        w.title.isEmpty ? w.process : w.title
    }

    /// Content rect in AppKit screen coordinates (origin bottom-left).
    private func contentRect(for w: RemoteWindow) -> NSRect {
        let size = mapping.contentSize(of: w)
        // Owned windows keep their offset from the owner's content area, wherever the owner is.
        if let ownerID = w.owner, let owner = registry.windows[ownerID], let ownerWindow = nsWindows[ownerID] {
            let ownerContent = ownerWindow.contentRect(forFrameRect: ownerWindow.frame)
            let offset = mapping.offset(of: w, from: owner)
            let top = ownerContent.maxY - offset.y
            return NSRect(x: ownerContent.minX + offset.x, y: top - size.y, width: size.x, height: size.y)
        }
        let screen = NSScreen.main?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)
        let x = screen.minX + Double(w.rect.x) / mapping.pixelsPerPoint
        let top = screen.maxY - Double(w.rect.y) / mapping.pixelsPerPoint
        return NSRect(x: x, y: top - size.y, width: size.x, height: size.y)
    }
}
