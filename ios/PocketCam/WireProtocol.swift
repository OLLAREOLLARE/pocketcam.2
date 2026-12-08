import Foundation

enum WireConstants {
    static let magic: [UInt8] = [0x50, 0x4B, 0x43, 0x4D] // "PKCM"
    static let version: UInt8 = 1
    static let headerSize = 12
    static let defaultPort: UInt16 = 55888
    static let flagKeyframe: UInt16 = 0x0001
}

enum MessageType: UInt8 {
    case videoH264 = 0x01
    case deviceState = 0x02
    case ping = 0x03
    case pong = 0x04
    case controlCmd = 0x10
}

struct WirePacket {
    let type: MessageType
    let flags: UInt16
    let payload: Data

    func serialize() -> Data {
        var data = Data(capacity: WireConstants.headerSize + payload.count)
        data.append(contentsOf: WireConstants.magic)
        data.append(WireConstants.version)
        data.append(type.rawValue)
        var flagsLE = flags.littleEndian
        data.append(Data(bytes: &flagsLE, count: 2))
        var lenLE = UInt32(payload.count).littleEndian
        data.append(Data(bytes: &lenLE, count: 4))
        data.append(payload)
        return data
    }

    static func videoPacket(ptsUs: UInt64, width: UInt16, height: UInt16, isKeyframe: Bool, annexB: Data) -> Data {
        var payload = Data(capacity: 12 + annexB.count)
        var ptsLE = ptsUs.littleEndian
        var wLE = width.littleEndian
        var hLE = height.littleEndian
        payload.append(Data(bytes: &ptsLE, count: 8))
        payload.append(Data(bytes: &wLE, count: 2))
        payload.append(Data(bytes: &hLE, count: 2))
        payload.append(annexB)
        return WirePacket(
            type: .videoH264,
            flags: isKeyframe ? WireConstants.flagKeyframe : 0,
            payload: payload
        ).serialize()
    }
}

struct CameraInfoDTO: Codable, Identifiable, Equatable {
    let id: String
    let name: String
    let position: String
    let deviceType: String
    let minZoom: Float
    let maxZoom: Float
    let hasTorch: Bool
    let supportsManualFocus: Bool
    let minIso: Float
    let maxIso: Float
    let minShutterUs: UInt32
    let maxShutterUs: UInt32
}

struct FormatPresetDTO: Codable, Equatable, Hashable {
    let width: UInt16
    let height: UInt16
    let fps: UInt16

    var label: String { "\(height)p\(fps)" }
}

struct DeviceStateDTO: Codable, Equatable {
    let deviceName: String
    let activeCameraId: String
    let cameras: [CameraInfoDTO]
    let presets: [FormatPresetDTO]
    let width: UInt16
    let height: UInt16
    let fps: UInt16
    let bitrateBps: UInt32
    let zoom: Float
    let focusAuto: Bool
    let focusPosition: Float
    let exposureAuto: Bool
    let iso: Float
    let shutterUs: UInt32
    let evBias: Float
    let wbAuto: Bool
    let wbKelvin: Float
    let wbTint: Float
    let torch: Float
    let stabilization: String
    let orientation: String
    let mirror: Bool
}

struct ControlCommandDTO: Codable {
    let cmd: String
    let cameraId: String?
    let width: UInt16?
    let height: UInt16?
    let fps: UInt16?
    let bps: UInt32?
    let value: Float?
    let auto: Bool?
    let iso: Float?
    let shutterUs: UInt32?
    let kelvin: Float?
    let tint: Float?
    let mode: String?
    let enabled: Bool?
}
