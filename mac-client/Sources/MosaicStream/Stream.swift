import CMoonlight
import Foundation
import MosaicCore

/// A stream Apollo has started for us: where to connect and the keys it was given.
public struct LaunchedStream {
    public let sessionURL: String
    public let serverInfo: NvResponse
    public let riKey: Data
    public let riKeyID: Int32
}

extension Apollo {
    /// Starts (or resumes) Apollo's app named `appName` on a virtual display of width x height (the canvas,
    /// ADR-0006). Adds a display to the Windows desktop until `cancel`.
    public static func launch(_ host: PairedHost, identity: ClientIdentity, appName: String = "Desktop",
                              width: Int, height: Int, fps: Int, log: (String) -> Void = { _ in }) async throws -> LaunchedStream {
        let info = try await serverInfo(host, identity: identity)
        guard info["PairStatus"] == "1" else {
            throw MosaicStreamError("\(host.address) doesn't accept this Mac (status \(info.statusCode) \(info.statusMessage)); pair again")
        }
        let apps = try await self.apps(host, identity: identity)
        guard let app = apps.first(where: { $0.values["AppTitle"] == appName }), let appID = app.values["ID"] else {
            let titles = apps.compactMap { $0.values["AppTitle"] }.joined(separator: ", ")
            throw MosaicStreamError("Apollo has no app named \(appName) (it has: \(titles))")
        }
        let riKey = Data((0..<16).map { _ in UInt8.random(in: 0...255) })
        let riKeyID = Int32.random(in: Int32.min...Int32.max)
        let current = info["currentgame"] ?? "0", resume = current != "0"
        // /resume continues whatever runs, so another app's prep-cmd would stand in for ours.
        guard !resume || current == appID else {
            throw MosaicStreamError("another Apollo app (id \(current)) is running; quit it first")
        }
        var query = [
            "appid=\(appID)", "mode=\(width)x\(height)x\(fps)", "additionalStates=1", "sops=0",
            "rikey=\(riKey.map { String(format: "%02x", $0) }.joined())", "rikeyid=\(riKeyID)",
            "localAudioPlayMode=1", // no audio on the Mac yet: keep it playing on the PC
            "surroundAudioInfo=\(0x3 << 16 | 2)", "remoteControllersBitmap=0", "gcmap=0", "gcpersist=0",
            "virtualDisplay=1",
        ].joined(separator: "&")
        let extra = String(cString: LiGetLaunchUrlQueryParameters())
        if !extra.isEmpty { query += extra.hasPrefix("&") ? extra : "&" + extra }
        let path = resume ? "/resume" : "/launch"
        log("apollo: \(path) \(app.values["AppTitle"] ?? appID) at \(width)x\(height)@\(fps) on a virtual display")
        let response = try await request(host, identity: identity, path: path, query: query, timeout: 60)
        guard response.isOK, let url = response["sessionUrl0"], !url.isEmpty else {
            throw MosaicStreamError("Apollo refused \(path): \(response.statusCode) \(response.statusMessage)")
        }
        return LaunchedStream(sessionURL: url, serverInfo: info, riKey: riKey, riKeyID: riKeyID)
    }

    /// The host's apps (/applist), each with its AppTitle, ID and UUID.
    public static func apps(_ host: PairedHost, identity: ClientIdentity) async throws -> [NvResponse.Item] {
        try await request(host, identity: identity, path: "/applist").items.filter { $0.name == "App" }
    }

    /// Quits the running app, which also removes Apollo's virtual display.
    public static func cancel(_ host: PairedHost, identity: ClientIdentity) async throws {
        let response = try await request(host, identity: identity, path: "/cancel")
        guard response.isOK else { throw MosaicStreamError("Apollo refused /cancel: \(response.statusCode) \(response.statusMessage)") }
    }

    static func request(_ host: PairedHost, identity: ClientIdentity, path: String, query: String = "",
                        timeout: TimeInterval = 10) async throws -> NvResponse {
        let uuid = UUID().uuidString.replacingOccurrences(of: "-", with: "")
        let all = "uniqueid=\(identity.uniqueId)&uuid=\(uuid)" + (query.isEmpty ? "" : "&" + query)
        guard let url = URL(string: "https://\(host.address):\(host.httpsPort)\(path)?\(all)") else {
            throw MosaicStreamError("bad URL for \(path)")
        }
        let body = try await ApolloHTTP(identity: identity).get(url, pinnedServerCertPem: host.serverCertPem, timeout: timeout)
        guard let response = NvResponse(xml: body) else { throw MosaicStreamError("\(path): not GameStream XML") }
        return response
    }
}

extension VideoFrame {
    /// moonlight-common-c's DECODE_UNIT: parameter-set buffers (start code included) then picture data.
    public init(_ unit: DECODE_UNIT, codec: VideoCodec) {
        var sets: [Data] = []
        var picture = Data(capacity: Int(unit.fullLength))
        var entry = unit.bufferList
        while let e = entry?.pointee {
            let bytes = Data(bytes: e.data, count: Int(e.length))
            if e.bufferType == BUFFER_TYPE_PICDATA {
                picture.append(bytes)
            } else if let nal = AnnexB.nalUnits(bytes).first {
                sets.append(nal)
            }
            entry = e.next
        }
        self.init(codec: codec, parameterSets: sets, annexB: picture)
    }
}

/// The moonlight-common-c video stream (no audio, no input yet). moonlight-common-c keeps global
/// state, so there is one connection per process (`current`), which its C callbacks reach.
public final class StreamConnection {
    public struct Stats {
        public var frames = 0
        public var bytes = 0
        /// Sum of DECODE_UNIT.frameHostProcessingLatency (0.1 ms units) over frames that reported it.
        public var hostLatencyTenthsMs = 0
        public var hostLatencyFrames = 0
        public var idrRequests = 0
    }

    /// Decode a frame on moonlight's decode thread; return false to ask the host for an IDR frame.
    public var onFrame: (VideoFrame) -> Bool
    public var onTerminated: ((Int32) -> Void)?
    public var log: (String) -> Void

    private var codec: VideoCodec = .hevc
    private var stats = Stats()
    private let lock = NSLock()
    private var cStrings: [UnsafeMutablePointer<CChar>] = []

    nonisolated(unsafe) private static var current: StreamConnection?

    public init(onFrame: @escaping (VideoFrame) -> Bool, log: @escaping (String) -> Void = { _ in }) {
        self.onFrame = onFrame
        self.log = log
    }

    /// Connects and blocks until the stream runs (seconds): call it off the main thread.
    public func start(address: String, launched: LaunchedStream, width: Int, height: Int, fps: Int, bitrateKbps: Int) throws {
        guard Self.current == nil else { throw MosaicStreamError("a stream is already running") }
        Self.current = self
        func keep(_ s: String) -> UnsafeMutablePointer<CChar> {
            let p = strdup(s)!
            cStrings.append(p)
            return p
        }
        var server = SERVER_INFORMATION()
        LiInitializeServerInformation(&server)
        server.address = UnsafePointer(keep(address))
        server.serverInfoAppVersion = UnsafePointer(keep(launched.serverInfo["appversion"] ?? ""))
        server.serverInfoGfeVersion = UnsafePointer(keep(launched.serverInfo["GfeVersion"] ?? ""))
        server.rtspSessionUrl = UnsafePointer(keep(launched.sessionURL))
        server.serverCodecModeSupport = Int32(launched.serverInfo["ServerCodecModeSupport"] ?? "") ?? 0

        var config = STREAM_CONFIGURATION()
        LiInitializeStreamConfiguration(&config)
        config.width = Int32(width)
        config.height = Int32(height)
        config.fps = Int32(fps)
        config.bitrate = Int32(bitrateKbps)
        config.packetSize = 1392
        config.streamingRemotely = STREAM_CFG_AUTO
        config.audioConfiguration = 0x3 << 16 | 2 << 8 | 0xCA // AUDIO_CONFIGURATION_STEREO
        config.supportedVideoFormats = VIDEO_FORMAT_H264 | VIDEO_FORMAT_H265
        config.colorSpace = COLORSPACE_REC_709
        config.colorRange = COLOR_RANGE_LIMITED
        withUnsafeMutableBytes(of: &config.remoteInputAesKey) { $0.copyBytes(from: launched.riKey) }
        withUnsafeMutableBytes(of: &config.remoteInputAesIv) { iv in
            iv.copyBytes(from: withUnsafeBytes(of: launched.riKeyID.bigEndian) { Array($0) } + Array(repeating: 0, count: 12))
        }

        var listener = CONNECTION_LISTENER_CALLBACKS()
        LiInitializeConnectionCallbacks(&listener)
        listener.stageFailed = { stage, error in
            StreamConnection.current?.log("stream: stage \(String(cString: LiGetStageName(stage))) failed (\(error))")
        }
        listener.connectionStarted = { StreamConnection.current?.log("stream: started") }
        listener.connectionTerminated = { error in
            StreamConnection.current?.log("stream: terminated (\(error))")
            StreamConnection.current?.onTerminated?(error)
        }
        var video = DECODER_RENDERER_CALLBACKS()
        LiInitializeVideoCallbacks(&video)
        video.setup = { format, width, height, fps, _, _ in
            let hevc = format & VIDEO_FORMAT_MASK_H265 != 0
            StreamConnection.current?.codec = hevc ? .hevc : .h264
            StreamConnection.current?.log("stream: \(hevc ? "HEVC" : "H.264") \(width)x\(height)@\(fps)")
            return 0
        }
        video.submitDecodeUnit = { unit in
            guard let unit, let c = StreamConnection.current else { return DR_OK }
            return c.submit(unit.pointee)
        }

        let status = LiStartConnection(&server, &config, &listener, &video, nil, nil, 0, nil, 0)
        guard status == 0 else {
            Self.current = nil
            freeStrings()
            throw MosaicStreamError("stream: connection failed (\(status))")
        }
    }

    public func stop() {
        guard Self.current === self else { return }
        LiStopConnection()
        Self.current = nil
        freeStrings()
    }

    /// Counters since the last call.
    public func takeStats() -> Stats {
        lock.lock()
        defer { lock.unlock() }
        let s = stats
        stats = Stats()
        return s
    }

    private func submit(_ unit: DECODE_UNIT) -> Int32 {
        let ok = onFrame(VideoFrame(unit, codec: codec))
        lock.lock()
        stats.frames += 1
        stats.bytes += Int(unit.fullLength)
        if unit.frameHostProcessingLatency > 0 {
            stats.hostLatencyTenthsMs += Int(unit.frameHostProcessingLatency)
            stats.hostLatencyFrames += 1
        }
        if !ok { stats.idrRequests += 1 }
        lock.unlock()
        return ok ? DR_OK : DR_NEED_IDR
    }

    private func freeStrings() {
        cStrings.forEach { free($0) }
        cStrings = []
    }
}
