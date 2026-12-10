import Foundation
import MosaicCore
import Network

/// TCP connection to the host's side channel. All callbacks run on the main queue,
/// so handlers can touch AppKit directly.
final class HostConnection {
    var onMessage: ((Message) -> Void)?
    var onStatus: ((String) -> Void)?

    private let connection: NWConnection
    private var framer = LineFramer()

    init(host: String, port: UInt16) {
        let endpointPort = NWEndpoint.Port(rawValue: port) ?? NWEndpoint.Port(integerLiteral: defaultPort)
        let tcp = NWProtocolTCP.Options()
        tcp.noDelay = true
        connection = NWConnection(host: NWEndpoint.Host(host), port: endpointPort, using: NWParameters(tls: nil, tcp: tcp))
    }

    func start() {
        connection.stateUpdateHandler = { [weak self] state in
            guard let self else { return }
            switch state {
            case .ready:
                self.onStatus?("connected")
                self.receive() // here, not in start(): a refused attempt ends the pending receive
                self.send(.hello(Hello(role: .client, name: Host.current().localizedName ?? "mac")))
            case .waiting(let error):
                // Refused until the agent listens (Vibepollo starts it with the session, ADR-0007);
                // NWConnection itself only retries on network changes.
                self.onStatus?("waiting: \(error.localizedDescription); retrying in 1 s")
                DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self] in self?.connection.restart() }
            case .failed(let error):
                self.onStatus?("failed: \(error.localizedDescription)")
            case .cancelled:
                self.onStatus?("cancelled")
            default:
                break
            }
        }
        connection.start(queue: .main)
    }

    func send(_ message: Message) {
        guard let data = try? WireCodec.encode(message) else {
            onStatus?("cannot encode \(message.typeName)")
            return
        }
        connection.send(content: data, completion: .contentProcessed { [weak self] error in
            if let error { self?.onStatus?("send failed: \(error.localizedDescription)") }
        })
    }

    func stop() {
        connection.cancel()
    }

    private func receive() {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 64 * 1024) { [weak self] data, _, isComplete, error in
            guard let self else { return }
            if let data, !data.isEmpty {
                for line in self.framer.append(data) {
                    do {
                        let message = try WireCodec.decode(line)
                        if case .unknown(let type) = message {
                            self.onStatus?("ignoring unknown message type \(type)")
                        } else {
                            self.onMessage?(message)
                        }
                    } catch {
                        self.onStatus?("bad line from host: \(error)")
                    }
                }
                if self.framer.overflowed {
                    self.onStatus?("host sent a line over \(LineFramer.maxLineBytes) bytes; dropped")
                }
            }
            if let error {
                self.onStatus?("disconnected: \(error.localizedDescription)")
            } else if isComplete {
                self.onStatus?("host closed the connection")
            } else {
                self.receive()
            }
        }
    }
}
