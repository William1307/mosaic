import AppKit
import MosaicCore

/// Command-line options, so agents can drive the app without clicking.
///
///   swift run MosaicClient [--host ADDR[:PORT]] [--scale N] [--dump-state PATH] [--exit-after SECS]
struct Options {
    var host = "127.0.0.1"
    var port = defaultPort
    /// Canvas pixels per Mac point. Defaults to the main screen's backing scale (2 on Retina).
    var scale: Double?
    /// Write registry + NSWindow frames as JSON here after every change (see StateDump).
    var dumpStatePath: String?
    var exitAfter: Double?

    static func parse(_ args: [String]) -> Options {
        var o = Options()
        var it = args.dropFirst().makeIterator()
        while let flag = it.next() {
            switch flag {
            case "--host":
                guard let v = it.next() else { fail("--host needs a value") }
                let parts = v.split(separator: ":", maxSplits: 1)
                o.host = String(parts[0])
                if parts.count == 2 {
                    guard let p = UInt16(parts[1]) else { fail("bad port in --host \(v)") }
                    o.port = p
                }
            case "--scale":
                guard let v = it.next(), let s = Double(v), s > 0 else { fail("--scale needs a number > 0") }
                o.scale = s
            case "--dump-state":
                guard let v = it.next() else { fail("--dump-state needs a path") }
                o.dumpStatePath = v
            case "--exit-after":
                guard let v = it.next(), let s = Double(v), s > 0 else { fail("--exit-after needs seconds > 0") }
                o.exitAfter = s
            case "-h", "--help":
                print("usage: MosaicClient [--host ADDR[:PORT]] [--scale N] [--dump-state PATH] [--exit-after SECS]")
                exit(0)
            default:
                fail("unknown argument \(flag)")
            }
        }
        return o
    }

    private static func fail(_ message: String) -> Never {
        FileHandle.standardError.write(Data("error: \(message)\n".utf8))
        exit(2)
    }
}

func mosaicLog(_ message: String) {
    print("[mosaic] \(message)")
    fflush(stdout)
}

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    private let options: Options
    private var connection: HostConnection?
    private var windows: WindowManager?
    private var dump: StateDump?

    init(options: Options) {
        self.options = options
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.mainMenu = Self.makeMenu()
        let scale = options.scale ?? Double(NSScreen.main?.backingScaleFactor ?? 2)
        let connection = HostConnection(host: options.host, port: options.port)
        let manager = WindowManager(mapping: CanvasMapping(pixelsPerPoint: scale)) { [weak connection] message in
            connection?.send(message)
        }
        if let path = options.dumpStatePath {
            let dump = StateDump(path: path)
            manager.onChange = { [weak manager] in
                if let manager { dump.write(manager) }
            }
            self.dump = dump
        }
        connection.onMessage = { [weak manager] message in manager?.handle(message) }
        connection.onStatus = { status in mosaicLog(status) }
        self.connection = connection
        self.windows = manager

        mosaicLog("connecting to \(options.host):\(options.port), \(scale) px/pt")
        connection.start()

        if let secs = options.exitAfter {
            DispatchQueue.main.asyncAfter(deadline: .now() + secs) {
                mosaicLog("--exit-after reached")
                NSApp.terminate(nil)
            }
        }
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        false // remote windows come and go; the app stays connected
    }

    private static func makeMenu() -> NSMenu {
        let main = NSMenu()
        let appItem = NSMenuItem()
        main.addItem(appItem)
        let appMenu = NSMenu()
        appMenu.addItem(withTitle: "Quit Mosaic", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        appItem.submenu = appMenu
        return main
    }
}

@main
enum MosaicClientMain {
    @MainActor
    static func main() {
        let options = Options.parse(CommandLine.arguments)
        let app = NSApplication.shared
        let delegate = AppDelegate(options: options) // NSApp.delegate is weak; this local keeps it alive
        app.delegate = delegate
        app.setActivationPolicy(.regular)
        app.run()
        _ = delegate
    }
}
