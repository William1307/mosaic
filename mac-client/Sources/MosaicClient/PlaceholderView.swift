import AppKit
import MosaicCore

/// Stand-in for the video crop until milestone M4: a coloured box with the window's details,
/// so window sync can be built and checked (by eye or by screenshot) without any video.
final class PlaceholderView: NSView {
    var remote: RemoteWindow {
        didSet { refresh() }
    }

    private let label = NSTextField(labelWithString: "")

    init(window: RemoteWindow) {
        remote = window
        super.init(frame: .zero)
        wantsLayer = true
        label.alignment = .center
        label.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
        label.textColor = .white
        label.maximumNumberOfLines = 0
        label.translatesAutoresizingMaskIntoConstraints = false
        // The window size comes from the host: the label clips rather than growing small popups.
        label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        label.setContentCompressionResistancePriority(.defaultLow, for: .vertical)
        addSubview(label)
        NSLayoutConstraint.activate([
            label.centerXAnchor.constraint(equalTo: centerXAnchor),
            label.centerYAnchor.constraint(equalTo: centerYAnchor),
            label.widthAnchor.constraint(lessThanOrEqualTo: widthAnchor, constant: -16),
        ])
        refresh()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("not used")
    }

    private func refresh() {
        // Stable colour per window id, so screenshots are easy to compare.
        let hue = Double(remote.id % 360) / 360.0
        layer?.backgroundColor = NSColor(hue: hue, saturation: 0.55, brightness: 0.55, alpha: 1).cgColor
        let r = remote.rect
        let owner = remote.owner.map { " owner \($0)" } ?? ""
        label.stringValue = """
        \(remote.title.isEmpty ? "(untitled)" : remote.title)
        \(remote.process) · id \(remote.id) · \(remote.kind.rawValue)\(owner)
        canvas \(r.width)x\(r.height) @ \(r.x),\(r.y)
        """
    }
}
