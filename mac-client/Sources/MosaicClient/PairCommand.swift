import Foundation
import MosaicStream

/// `MosaicClient --pair HOST [--pin NNNN]`: pair with Apollo from the terminal, then check that
/// Apollo accepts this Mac's certificate over HTTPS. Exits 0 when paired.
@MainActor
enum PairCommand {
    static func run(host: String, pin: String?) -> Never {
        let pin = pin ?? String(format: "%04d", Int.random(in: 0...9999))
        // Apollo shows this in its client list; must be URL-safe without spaces or it becomes "roth".
        let machine = ProcessInfo.processInfo.hostName.split(separator: ".").first.map(String.init) ?? "mac"
        let deviceName = "Mosaic-" + String(machine.unicodeScalars.filter { CharacterSet.alphanumerics.contains($0) || $0 == "-" })
        Task {
            do {
                let identity = try ClientIdentity.loadOrCreate()
                print("PIN \(pin): type it in Apollo's web UI (https://\(host):47990, PIN page) as \(deviceName)")
                fflush(stdout)
                let paired = try await Apollo.pair(address: host, pin: pin, deviceName: deviceName, identity: identity, log: mosaicLog)
                mosaicLog("paired; server certificate pinned in \(ClientIdentity.defaultDirectory.path)/hosts.json")
                let info = try await Apollo.serverInfo(paired, identity: identity)
                let status = info["PairStatus"] ?? "?"
                mosaicLog("serverinfo over HTTPS: status \(info.statusCode), PairStatus \(status), host \(info["hostname"] ?? "?"), appversion \(info["appversion"] ?? "?")")
                exit(status == "1" ? 0 : 1)
            } catch {
                mosaicLog("\(error)")
                exit(1)
            }
        }
        dispatchMain()
    }

    /// `MosaicClient --status HOST`: what a paired Apollo says about this Mac (HTTPS /serverinfo) and its apps.
    static func status(host: String) -> Never {
        Task {
            do {
                guard let paired = PairedHosts.load()[host] else { throw MosaicStreamError("not paired with \(host)") }
                let identity = try ClientIdentity.loadOrCreate()
                let info = try await Apollo.serverInfo(paired, identity: identity)
                print("status \(info.statusCode) \(info.statusMessage)")
                for key in ["hostname", "appversion", "PairStatus", "Permission", "state", "currentgame",
                            "VirtualDisplayCapable", "VirtualDisplayDriverReady", "ServerCodecModeSupport", "MaxLumaPixelsHEVC"] {
                    print("  \(key): \(info[key] ?? "-")")
                }
                for app in try await Apollo.apps(paired, identity: identity) {
                    print("  app: \(app.values["AppTitle"] ?? "-") id=\(app.values["ID"] ?? "-") uuid=\(app.values["UUID"] ?? "-")")
                }
                exit(0)
            } catch {
                mosaicLog(describe(error))
                exit(1)
            }
        }
        dispatchMain()
    }
}
