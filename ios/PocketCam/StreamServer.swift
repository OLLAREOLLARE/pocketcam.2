import Foundation
import Network
import UIKit

final class StreamServer: ObservableObject {
    @Published private(set) var connectedClients: Int = 0
    @Published private(set) var localAddresses: [String] = []
    @Published private(set) var isListening: Bool = false

    private let queue = DispatchQueue(label: "com.pocketcam.network", qos: .userInteractive)
    private var listener: NWListener?
    private var clients: [ObjectIdentifier: ClientSession] = [:]
    private var latestStateData: Data?

    var onControlCommand: ((ControlCommandDTO) -> Void)?
    var onClientConnected: (() -> Void)?

    final class ClientSession {
        let connection: NWConnection
        var recvBuffer = Data()
        var pendingSendCount = 0

        init(connection: NWConnection) {
            self.connection = connection
        }
    }

    func start() {
        queue.async { [weak self] in
            self?.startOnQueue()
        }
    }

    func stop() {
        queue.async { [weak self] in
            guard let self else { return }
            self.listener?.cancel()
            self.listener = nil
            for client in self.clients.values {
                client.connection.cancel()
            }
            self.clients.removeAll()
            self.publishStatusOnQueue()
        }
    }

    func updateDeviceState(_ state: DeviceStateDTO) {
        guard let json = try? JSONEncoder().encode(state) else { return }
        let pkt = WirePacket(type: .deviceState, flags: 0, payload: json).serialize()
        queue.async { [weak self] in
            guard let self else { return }
            self.latestStateData = pkt
            for client in self.clients.values {
                self.sendRaw(pkt, to: client, droppable: false)
            }
        }
    }

    func broadcastVideo(ptsUs: UInt64, width: UInt16, height: UInt16, isKeyframe: Bool, annexB: Data) {
        queue.async { [weak self] in
            guard let self, !self.clients.isEmpty else { return }
            let pkt = WirePacket.videoPacket(ptsUs: ptsUs, width: width, height: height, isKeyframe: isKeyframe, annexB: annexB)
            for client in self.clients.values {
                self.sendRaw(pkt, to: client, droppable: !isKeyframe)
            }
        }
    }

    private func startOnQueue() {
        if listener != nil { return }
        refreshLocalIPsOnQueue()

        let params = NWParameters.tcp
        if let tcpOpts = params.defaultProtocolStack.transportProtocol as? NWProtocolTCP.Options {
            tcpOpts.noDelay = true
        }

        do {
            let port = NWEndpoint.Port(rawValue: WireConstants.defaultPort)!
            let listener = try NWListener(using: params, on: port)
            listener.service = NWListener.Service(name: UIDevice.current.name, type: "_pocketcam._tcp")
            listener.stateUpdateHandler = { [weak self] state in
                guard let self else { return }
                switch state {
                case .ready:
                    self.refreshLocalIPsOnQueue()
                    Task { @MainActor in self.isListening = true }
                case .failed, .cancelled:
                    Task { @MainActor in self.isListening = false }
                default:
                    break
                }
            }
            listener.newConnectionHandler = { [weak self] conn in
                self?.acceptClient(conn)
            }
            listener.start(queue: queue)
            self.listener = listener
        } catch {
            Task { @MainActor in self.isListening = false }
        }
    }

    private func acceptClient(_ conn: NWConnection) {
        let session = ClientSession(connection: conn)
        let key = ObjectIdentifier(session)
        clients[key] = session

        conn.stateUpdateHandler = { [weak self] state in
            guard let self else { return }
            switch state {
            case .ready:
                self.publishStatusOnQueue()
                if let statePkt = self.latestStateData {
                    self.sendRaw(statePkt, to: session, droppable: false)
                }
                self.onClientConnected?()
                self.receiveLoop(session: session, key: key)
            case .failed, .cancelled:
                self.clients.removeValue(forKey: key)
                self.publishStatusOnQueue()
            default:
                break
            }
        }
        conn.start(queue: queue)
    }

    private func receiveLoop(session: ClientSession, key: ObjectIdentifier) {
        session.connection.receive(minimumIncompleteLength: 1, maximumLength: 64 * 1024) { [weak self] data, _, isComplete, error in
            guard let self else { return }
            if let data, !data.isEmpty {
                session.recvBuffer.append(data)
                self.drainFrames(session: session)
            }
            if isComplete || error != nil {
                session.connection.cancel()
                self.clients.removeValue(forKey: key)
                self.publishStatusOnQueue()
                return
            }
            self.receiveLoop(session: session, key: key)
        }
    }

    private func drainFrames(session: ClientSession) {
        while session.recvBuffer.count >= WireConstants.headerSize {
            let hdr = session.recvBuffer
            let base = hdr.startIndex
            guard hdr[base] == WireConstants.magic[0],
                  hdr[base + 1] == WireConstants.magic[1],
                  hdr[base + 2] == WireConstants.magic[2],
                  hdr[base + 3] == WireConstants.magic[3],
                  hdr[base + 4] == WireConstants.version else {
                session.recvBuffer.removeAll()
                return
            }
            let typeByte = hdr[base + 5]
            let lenLE = hdr.subdata(in: (base + 8)..<(base + 12)).withUnsafeBytes {
                $0.load(as: UInt32.self).littleEndian
            }
            let payloadLen = Int(lenLE)
            let totalLen = WireConstants.headerSize + payloadLen
            guard session.recvBuffer.count >= totalLen else { return }

            let payload = session.recvBuffer.subdata(in: (base + WireConstants.headerSize)..<(base + totalLen))
            session.recvBuffer.removeFirst(totalLen)

            if typeByte == MessageType.controlCmd.rawValue {
                if let cmd = try? JSONDecoder().decode(ControlCommandDTO.self, from: payload) {
                    onControlCommand?(cmd)
                }
            } else if typeByte == MessageType.ping.rawValue {
                let pong = WirePacket(type: .pong, flags: 0, payload: payload).serialize()
                sendRaw(pong, to: session, droppable: false)
            }
        }
    }

    private func sendRaw(_ data: Data, to session: ClientSession, droppable: Bool) {
        if droppable && session.pendingSendCount > 3 {
            return
        }
        session.pendingSendCount += 1
        session.connection.send(content: data, completion: .contentProcessed { _ in
            session.pendingSendCount = max(0, session.pendingSendCount - 1)
        })
    }

    private func publishStatusOnQueue() {
        let count = clients.count
        let ips = Self.getWiFiAddresses()
        Task { @MainActor in
            self.connectedClients = count
            self.localAddresses = ips
        }
    }

    private func refreshLocalIPsOnQueue() {
        let ips = Self.getWiFiAddresses()
        Task { @MainActor in
            self.localAddresses = ips
        }
    }

    private static func getWiFiAddresses() -> [String] {
        var results: [String] = []
        var ifaddr: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&ifaddr) == 0, let first = ifaddr else { return results }
        defer { freeifaddrs(ifaddr) }

        var ptr: UnsafeMutablePointer<ifaddrs>? = first
        while let current = ptr {
            let flags = Int32(current.pointee.ifa_flags)
            let addr = current.pointee.ifa_addr
            if (flags & (IFF_UP | IFF_RUNNING | IFF_LOOPBACK)) == (IFF_UP | IFF_RUNNING),
               let addr,
               addr.pointee.sa_family == UInt8(AF_INET) {
                let name = String(cString: current.pointee.ifa_name)
                if name.hasPrefix("en") || name.hasPrefix("bridge") {
                    var host = [CChar](repeating: 0, count: Int(NI_MAXHOST))
                    getnameinfo(addr, socklen_t(addr.pointee.sa_len), &host, socklen_t(host.count), nil, 0, NI_NUMERICHOST)
                    let ip = String(cString: host)
                    if !ip.isEmpty {
                        results.append(ip)
                    }
                }
            }
            ptr = current.pointee.ifa_next
        }
        return results
    }
}
