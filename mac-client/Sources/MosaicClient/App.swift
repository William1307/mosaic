import AppKit
import CoreImage
import MosaicCore
import MosaicStream

/// Command-line options, so agents can drive the app without clicking.
///
///   swift run MosaicClient [--host ADDR[:PORT]] [--identity DIR | --plain] [--scale N] [--dump-state PATH] [--exit-after SECS]
///   swift run MosaicClient --pair APOLLO_HOST [--pin NNNN]
///   swift run MosaicClient --host AGENT --stream APOLLO_HOST [--size WxH] [--fps N] [--bitrate KBPS] [--app NAME] [--save-frame PNG] [--probe-moves]
struct Options {
    var host = "127.0.0.1"
    var port = defaultPort
    /// Canvas pixels per Mac point. Defaults to the main screen's backing scale (2 on Retina).
    var scale: Double?
    /// Write registry + NSWindow frames as JSON here after every change (see StateDump).
    var dumpStatePath: String?
    var exitAfter: Double?
    /// Pairing identity and pinned hosts (client.crt, client.key, uniqueid, hosts.json); for the side
    /// channel's TLS and for --stream. `protocol/test-identity` matches `mosaic-fake-host`.
    var identityDir = ClientIdentity.defaultDirectory
    /// Plain TCP side channel, for `mosaic-fake-host --plain` on this Mac.
    var plain = false
    /// Pair with Apollo on this host and exit (PairCommand).
    var pairHost: String?
    var pin: String?
    /// Print what a paired Apollo reports about this Mac and exit.
    var statusHost: String?
    /// Video from Apollo on this (paired) host instead of SyntheticVideo.
    var streamHost: String?
    /// Apollo app to launch with --stream: the installer's app, which starts the agent (ADR-0007).
    var app = "Mosaic"
    /// Virtual display size in pixels; default: the Mac main screen's (one canvas pixel per Mac pixel).
    var size: Size?
    var fps = 60
    var bitrateKbps = 30_000
    /// Write the latest decoded canvas frame here every 5 s (to see what Apollo sends).
    var saveFramePath: String?
    /// Log how far apart each window move's rect and video arrive (MoveProbe).
    var probeMoves = false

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
            case "--identity":
                guard let v = it.next() else { fail("--identity needs a folder") }
                o.identityDir = URL(fileURLWithPath: v, isDirectory: true)
            case "--plain":
                o.plain = true
            case "--exit-after":
                guard let v = it.next(), let s = Double(v), s > 0 else { fail("--exit-after needs seconds > 0") }
                o.exitAfter = s
            case "--pair":
                guard let v = it.next() else { fail("--pair needs a host") }
                o.pairHost = v
            case "--status":
                guard let v = it.next() else { fail("--status needs a host") }
                o.statusHost = v
            case "--pin":
                guard let v = it.next(), v.count == 4, v.allSatisfy(\.isASCII), v.allSatisfy(\.isNumber) else { fail("--pin needs 4 digits") }
                o.pin = v
            case "--stream":
                guard let v = it.next() else { fail("--stream needs a host") }
                o.streamHost = v
            case "--app":
                guard let v = it.next(), !v.isEmpty else { fail("--app needs an app name") }
                o.app = v
            case "--size":
                let parts = it.next()?.split(separator: "x").compactMap { Int($0) } ?? []
                guard parts.count == 2, parts.allSatisfy({ (64...8192).contains($0) }) else { fail("--size needs WxH, e.g. 1920x1080") }
                o.size = Size(width: parts[0], height: parts[1])
            case "--fps":
                guard let v = it.next(), let n = Int(v), (1...240).contains(n) else { fail("--fps needs 1...240") }
                o.fps = n
            case "--bitrate":
                guard let v = it.next(), let n = Int(v), n >= 500 else { fail("--bitrate needs kbps >= 500") }
                o.bitrateKbps = n
            case "--probe-moves":
                o.probeMoves = true
            case "--save-frame":
                guard let v = it.next() else { fail("--save-frame needs a path") }
                o.saveFramePath = v
            case "-h", "--help":
                print("usage: MosaicClient [--host ADDR[:PORT]] [--identity DIR | --plain] [--scale N] [--dump-state PATH] [--exit-after SECS]")
                print("       MosaicClient --pair APOLLO_HOST [--pin NNNN]")
                print("       MosaicClient --status APOLLO_HOST")
                print("       MosaicClient --host AGENT --stream APOLLO_HOST [--size WxH] [--fps N] [--bitrate KBPS] [--app NAME] [--save-frame PNG] [--probe-moves]")
                exit(0)
            default:
                fail("unknown argument \(flag)")
            }
        }
        if o.plain && !["127.0.0.1", "localhost", "::1"].contains(o.host) {
            fail("--plain only for a host on this Mac: it has no authentication")
        }
        return o
    }

    private static func fail(_ message: String) -> Never {
        FileHandle.standardError.write(Data("error: \(message)\n".utf8))
        exit(2)
    }
}

/// Our errors carry their own text; system ones (URLSession) are clearer as localizedDescription.
func describe(_ error: Error) -> String {
    (error as? MosaicStreamError)?.description ?? error.localizedDescription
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
    private var decoder: VideoDecoder?
    private var synthetic: SyntheticVideo?
    private var renderer: CanvasRenderer?
    // Apollo stream (--stream)
    private var apollo: (host: PairedHost, identity: ClientIdentity)?
    private var stream: StreamConnection?
    private var streamRequested = false
    /// A launch was sent, so quitting must /cancel.
    private var launched = false
    private var timers: [Any] = []
    private var cleaningUp = false
    private var cleanedUp = false

    init(options: Options) {
        self.options = options
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.mainMenu = Self.makeMenu()
        let scale = options.scale ?? Double(NSScreen.main?.backingScaleFactor ?? 2)
        guard let renderer = CanvasRenderer(), let decoder = VideoDecoder(device: renderer.device) else {
            mosaicLog("no Metal device or video decoder")
            exit(1)
        }
        var sideTLS: HostConnection.TLS?
        if !options.plain {
            guard let pinned = PairedHosts.load(in: options.identityDir)[options.host],
                  let der = ApolloHTTP.der(fromPEM: pinned.serverCertPem) else {
                mosaicLog("not paired with \(options.host): run MosaicClient --pair \(options.host), or pass --plain for mosaic-fake-host --plain")
                exit(2)
            }
            do {
                sideTLS = HostConnection.TLS(identity: try ClientIdentity.loadOrCreate(in: options.identityDir).secIdentity,
                                             pinnedServerDER: der)
            } catch {
                mosaicLog(describe(error))
                exit(2)
            }
        }
        let connection = HostConnection(host: options.host, port: options.port, tls: sideTLS)
        let manager = WindowManager(mapping: CanvasMapping(pixelsPerPoint: scale), renderer: renderer) { [weak connection] message in
            connection?.send(message)
        }
        decoder.onFrame = { [weak manager] frame in
            DispatchQueue.main.async { manager?.show(frame) }
        }
        let dump = options.dumpStatePath.map(StateDump.init(path:))
        manager.onChange = { [weak self, weak manager] in
            guard let self, let manager else { return }
            dump?.write(manager)
            self.updateSyntheticVideo(manager)
        }
        self.dump = dump
        self.decoder = decoder
        self.renderer = renderer
        if let host = options.streamHost {
            guard let paired = PairedHosts.load(in: options.identityDir)[host] else {
                mosaicLog("not paired with \(host): run MosaicClient --pair \(host) first")
                exit(2)
            }
            do {
                apollo = (paired, try ClientIdentity.loadOrCreate(in: options.identityDir))
            } catch {
                mosaicLog(describe(error))
                exit(2)
            }
        }
        // Ctrl-C / kill go through terminate, so Apollo's virtual display is removed (/cancel).
        for sig in [SIGINT, SIGTERM] {
            signal(sig, SIG_IGN)
            let source = DispatchSource.makeSignalSource(signal: sig, queue: .main)
            source.setEventHandler { NSApp.terminate(nil) }
            source.resume()
            timers.append(source)
        }
        connection.onMessage = { [weak manager] message in manager?.handle(message) }
        connection.onStatus = { status in mosaicLog(status) }
        self.connection = connection
        self.windows = manager
        if options.probeMoves { manager.probe = MoveProbe() }

        if apollo != nil, let screen = NSScreen.main {
            // The virtual display gets the Mac screen's size: one canvas pixel = one Mac pixel.
            // The agent reports rects on that display once Vibepollo has made it the only one.
            let points = Vec2(x: screen.frame.width, y: screen.frame.height)
            let size = options.size ?? manager.mapping.canvasSize(ofPoints: points)
            renderer.streamCanvas = size
            startStream(canvas: size) // connects to the agent once launched
        } else {
            connectToAgent()
        }

        if let secs = options.exitAfter {
            DispatchQueue.main.asyncAfter(deadline: .now() + secs) {
                mosaicLog("--exit-after reached")
                NSApp.terminate(nil)
            }
        }
    }

    /// Video comes from Apollo with --stream, else from SyntheticVideo, repainted on every change.
    private func updateSyntheticVideo(_ manager: WindowManager) {
        guard let canvas = manager.registry.host?.canvas, let decoder else { return }
        if apollo != nil { return }
        if synthetic == nil {
            synthetic = SyntheticVideo(canvas: canvas) { frame in _ = decoder.decode(frame) }
        }
        synthetic?.render(manager.registry.orderedWindows)
    }

    private func connectToAgent() {
        mosaicLog("connecting to \(options.host):\(options.port)")
        connection?.start()
    }

    /// Launch Apollo on a virtual display of `canvas` pixels, then connect (ADR-0006). The side
    /// channel connects after /launch: the launch's prep-cmd stops any old agent and starts ours.
    private func startStream(canvas: Size) {
        guard let (host, identity) = apollo, let decoder else { return }
        streamRequested = true
        let fps = options.fps, bitrate = options.bitrateKbps, appName = options.app
        let connection = StreamConnection(onFrame: { decoder.decode($0) }, log: mosaicLog)
        connection.onTerminated = { _ in DispatchQueue.main.async { mosaicLog("stream ended; Mac windows keep the last frame") } }
        stream = connection
        Task {
            do {
                launched = true // before the request: a quit mid-launch must still /cancel
                let started = try await Apollo.launch(host, identity: identity, appName: appName, width: canvas.width, height: canvas.height,
                                                      fps: fps, log: mosaicLog)
                connectToAgent()
                try await Task.detached {
                    try connection.start(address: host.address, launched: started, width: canvas.width,
                                         height: canvas.height, fps: fps, bitrateKbps: bitrate)
                }.value
                startStats()
            } catch {
                mosaicLog(describe(error))
            }
        }
    }

    private func startStats() {
        let timer = Timer.scheduledTimer(withTimeInterval: 5, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.logStats(over: 5) }
        }
        timers.append(timer)
    }

    private func logStats(over seconds: Double) {
        guard let s = stream?.takeStats() else { return }
        let latency = s.hostLatencyFrames > 0 ? String(format: "%.1f ms", Double(s.hostLatencyTenthsMs) / Double(s.hostLatencyFrames) / 10) : "n/a"
        mosaicLog(String(format: "stream: %.1f fps, %.2f Mbit/s, host capture→send %@, IDR requests %d",
                         Double(s.frames) / seconds, Double(s.bytes) * 8 / seconds / 1_000_000, latency, s.idrRequests))
        if let path = options.saveFramePath, let frame = renderer?.frame {
            let image = CIImage(cvPixelBuffer: frame.pixelBuffer)
            do {
                try CIContext().writePNGRepresentation(of: image, to: URL(fileURLWithPath: path), format: .RGBA8,
                                                       colorSpace: CGColorSpace(name: CGColorSpace.sRGB)!)
            } catch {
                mosaicLog("save frame: \(error)")
            }
        }
    }

    /// Stop the stream and quit Apollo's app (removes the virtual display) before exiting.
    /// Cancels the first terminate and terminates again when done: `.terminateLater` deadlocks when
    /// terminate is called from a main-queue block (--exit-after, signals), as the cleanup needs that queue.
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard let (host, identity) = apollo, streamRequested, !cleanedUp else { return .terminateNow }
        guard !cleaningUp else { return .terminateCancel }
        cleaningUp = true
        let connection = stream, wasLaunched = launched
        Task {
            await Task.detached { connection?.stop() }.value
            if wasLaunched {
                do {
                    try await Apollo.cancel(host, identity: identity)
                    mosaicLog("apollo: app quit, virtual display removed")
                } catch {
                    mosaicLog("apollo: /cancel failed (\(describe(error))); quit the session from Apollo's web UI")
                }
            }
            cleanedUp = true
            NSApp.terminate(nil)
        }
        return .terminateCancel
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
        if let host = options.pairHost { PairCommand.run(host: host, pin: options.pin) }
        if let host = options.statusHost { PairCommand.status(host: host) }
        let app = NSApplication.shared
        let delegate = AppDelegate(options: options) // NSApp.delegate is weak; this local keeps it alive
        app.delegate = delegate
        app.setActivationPolicy(.regular)
        app.run()
        _ = delegate
    }
}
