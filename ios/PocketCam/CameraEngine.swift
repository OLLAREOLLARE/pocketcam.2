import AVFoundation
import Combine
import Foundation
import UIKit

@MainActor
final class CameraEngine: NSObject, ObservableObject {
    let session = AVCaptureSession()
    private let sessionQueue = DispatchQueue(label: "com.pocketcam.session", qos: .userInteractive)
    private let outputQueue = DispatchQueue(label: "com.pocketcam.output", qos: .userInteractive)
    private let videoOutput = AVCaptureVideoDataOutput()
    private let encoder = H264Encoder()

    private var currentInput: AVCaptureDeviceInput?
    private var activeDevice: AVCaptureDevice?
    private var discoveredDevices: [AVCaptureDevice] = []

    @Published private(set) var state: DeviceStateDTO
    var onEncodedFrame: ((_ ptsUs: UInt64, _ width: UInt16, _ height: UInt16, _ isKeyframe: Bool, _ annexB: Data) -> Void)?
    var onStateChanged: ((DeviceStateDTO) -> Void)?

    private var desiredWidth: UInt16 = 1920
    private var desiredHeight: UInt16 = 1080
    private var desiredFps: UInt16 = 30
    private var desiredBitrate: UInt32 = 10_000_000
    private var desiredOrientation: String = "landscapeRight"
    private var desiredStabilization: String = "standard"
    private var desiredMirror: Bool = false

    override init() {
        self.state = DeviceStateDTO(
            deviceName: UIDevice.current.name,
            activeCameraId: "",
            cameras: [],
            presets: [
                FormatPresetDTO(width: 1280, height: 720, fps: 30),
                FormatPresetDTO(width: 1280, height: 720, fps: 60),
                FormatPresetDTO(width: 1920, height: 1080, fps: 30),
                FormatPresetDTO(width: 1920, height: 1080, fps: 60),
                FormatPresetDTO(width: 3840, height: 2160, fps: 30),
                FormatPresetDTO(width: 3840, height: 2160, fps: 60),
            ],
            width: 1920,
            height: 1080,
            fps: 30,
            bitrateBps: 10_000_000,
            zoom: 1.0,
            focusAuto: true,
            focusPosition: 0.5,
            exposureAuto: true,
            iso: 100,
            shutterUs: 16666,
            evBias: 0.0,
            wbAuto: true,
            wbKelvin: 5200,
            wbTint: 0.0,
            torch: 0.0,
            stabilization: "standard",
            orientation: "landscapeRight",
            mirror: false
        )
        super.init()

        encoder.onEncodedFrame = { [weak self] ptsUs, w, h, isKey, annexB in
            self?.onEncodedFrame?(ptsUs, w, h, isKey, annexB)
        }
    }

    func start() {
        sessionQueue.async { [weak self] in
            self?.setupSessionOnQueue()
        }
    }

    func stop() {
        sessionQueue.async { [weak self] in
            guard let self else { return }
            if self.session.isRunning {
                self.session.stopRunning()
            }
            self.encoder.teardown()
        }
    }

    func requestKeyframe() {
        encoder.requestKeyframe()
    }

    func applyControl(_ cmd: ControlCommandDTO) {
        sessionQueue.async { [weak self] in
            self?.applyControlOnQueue(cmd)
        }
    }

    func tapToFocus(normalizedPoint: CGPoint) {
        sessionQueue.async { [weak self] in
            guard let self, let device = self.activeDevice else { return }
            do {
                try device.lockForConfiguration()
                if device.isFocusPointOfInterestSupported {
                    device.focusPointOfInterest = normalizedPoint
                }
                if device.isFocusModeSupported(.autoFocus) {
                    device.focusMode = .autoFocus
                }
                if device.isExposurePointOfInterestSupported {
                    device.exposurePointOfInterest = normalizedPoint
                }
                if device.isExposureModeSupported(.continuousAutoExposure) {
                    device.exposureMode = .continuousAutoExposure
                }
                device.unlockForConfiguration()
                self.publishStateOnQueue(focusAuto: true, exposureAuto: true)
            } catch {
                // Ignore transient lock failure
            }
        }
    }

    private func setupSessionOnQueue() {
        let deviceTypes: [AVCaptureDevice.DeviceType] = [
            .builtInTripleCamera,
            .builtInDualWideCamera,
            .builtInDualCamera,
            .builtInWideAngleCamera,
            .builtInUltraWideCamera,
            .builtInTelephotoCamera,
        ]
        let discovery = AVCaptureDevice.DiscoverySession(
            deviceTypes: deviceTypes,
            mediaType: .video,
            position: .unspecified
        )
        discoveredDevices = discovery.devices

        let preferred = discoveredDevices.first(where: { $0.position == .back && $0.deviceType == .builtInWideAngleCamera })
            ?? discoveredDevices.first

        session.beginConfiguration()
        session.sessionPreset = .inputPriority

        videoOutput.videoSettings = [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
        ]
        videoOutput.alwaysDiscardsLateVideoFrames = true
        videoOutput.setSampleBufferDelegate(self, queue: outputQueue)
        if session.canAddOutput(videoOutput) {
            session.addOutput(videoOutput)
        }
        session.commitConfiguration()

        if let preferred {
            switchCameraOnQueue(cameraId: preferred.uniqueID)
        }
        if !session.isRunning {
            session.startRunning()
        }
    }

    private func switchCameraOnQueue(cameraId: String) {
        guard let target = discoveredDevices.first(where: { $0.uniqueID == cameraId }) else { return }
        do {
            let newInput = try AVCaptureDeviceInput(device: target)
            session.beginConfiguration()
            if let old = currentInput {
                session.removeInput(old)
            }
            if session.canAddInput(newInput) {
                session.addInput(newInput)
                currentInput = newInput
                activeDevice = target
            } else if let old = currentInput, session.canAddInput(old) {
                session.addInput(old)
            }
            session.commitConfiguration()

            desiredMirror = (target.position == .front)
            configureActiveFormatOnQueue()
            applyConnectionSettingsOnQueue()
            encoder.requestKeyframe()
            publishStateOnQueue()
        } catch {
            // Keep existing input
        }
    }

    private func configureActiveFormatOnQueue() {
        guard let device = activeDevice else { return }
        let targetW = Int32(desiredWidth)
        let targetH = Int32(desiredHeight)
        let targetFps = Double(desiredFps)

        let matching = device.formats.filter { fmt in
            let dims = CMVideoFormatDescriptionGetDimensions(fmt.formatDescription)
            let supportsFps = fmt.videoSupportedFrameRateRanges.contains { r in
                r.minFrameRate <= targetFps && targetFps <= r.maxFrameRate + 0.01
            }
            return dims.width == targetW && dims.height == targetH && supportsFps
        }

        let chosen = matching.first(where: {
            CMFormatDescriptionGetMediaSubType($0.formatDescription) == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
        }) ?? matching.first ?? device.formats.last(where: { fmt in
            let dims = CMVideoFormatDescriptionGetDimensions(fmt.formatDescription)
            return dims.width <= 1920 && dims.height <= 1080
        })

        guard let format = chosen else { return }
        let dims = CMVideoFormatDescriptionGetDimensions(format.formatDescription)
        let maxRangeFps = format.videoSupportedFrameRateRanges.map(\.maxFrameRate).max() ?? 30.0
        let actualFps = min(targetFps, maxRangeFps)
        let frameDuration = CMTime(value: 1, timescale: CMTimeScale(max(1, Int(actualFps.rounded()))))

        do {
            try device.lockForConfiguration()
            device.activeFormat = format
            device.activeVideoMinFrameDuration = frameDuration
            device.activeVideoMaxFrameDuration = frameDuration
            device.unlockForConfiguration()

            desiredWidth = UInt16(dims.width)
            desiredHeight = UInt16(dims.height)
            desiredFps = UInt16(max(1, Int(actualFps.rounded())))
            encoder.configure(width: dims.width, height: dims.height, fps: Int(desiredFps), bitrateBps: Int(desiredBitrate))
        } catch {
            // Ignore lock error
        }
    }

    private func applyConnectionSettingsOnQueue() {
        guard let conn = videoOutput.connection(with: .video) else { return }
        if conn.isVideoMirroringSupported {
            conn.automaticallyAdjustsVideoMirroring = false
            conn.isVideoMirrored = desiredMirror
        }
        if conn.isVideoOrientationSupported {
            switch desiredOrientation {
            case "portrait": conn.videoOrientation = .portrait
            case "portraitUpsideDown": conn.videoOrientation = .portraitUpsideDown
            case "landscapeLeft": conn.videoOrientation = .landscapeLeft
            default: conn.videoOrientation = .landscapeRight
            }
        }
        if conn.isVideoStabilizationSupported {
            switch desiredStabilization {
            case "off": conn.preferredVideoStabilizationMode = .off
            case "cinematic": conn.preferredVideoStabilizationMode = .cinematic
            case "cinematicExtended": conn.preferredVideoStabilizationMode = .cinematicExtended
            default: conn.preferredVideoStabilizationMode = .standard
            }
        }
        // Reconfigure encoder if portrait swapped width/height
        if desiredOrientation == "portrait" || desiredOrientation == "portraitUpsideDown" {
            encoder.configure(width: Int32(desiredHeight), height: Int32(desiredWidth), fps: Int(desiredFps), bitrateBps: Int(desiredBitrate))
        } else {
            encoder.configure(width: Int32(desiredWidth), height: Int32(desiredHeight), fps: Int(desiredFps), bitrateBps: Int(desiredBitrate))
        }
    }

    private func applyControlOnQueue(_ cmd: ControlCommandDTO) {
        switch cmd.cmd {
        case "set_camera":
            if let id = cmd.cameraId {
                switchCameraOnQueue(cameraId: id)
            }
        case "set_format":
            if let w = cmd.width, let h = cmd.height, let fps = cmd.fps {
                desiredWidth = w
                desiredHeight = h
                desiredFps = fps
                configureActiveFormatOnQueue()
                applyConnectionSettingsOnQueue()
                publishStateOnQueue()
            }
        case "set_bitrate":
            if let bps = cmd.bps {
                desiredBitrate = max(500_000, min(35_000_000, bps))
                applyConnectionSettingsOnQueue()
                publishStateOnQueue()
            }
        case "set_zoom":
            if let val = cmd.value, let device = activeDevice {
                do {
                    try device.lockForConfiguration()
                    let clamped = max(device.minAvailableVideoZoomFactor, min(min(device.maxAvailableVideoZoomFactor, 12.0), CGFloat(val)))
                    device.videoZoomFactor = clamped
                    device.unlockForConfiguration()
                    publishStateOnQueue()
                } catch {}
            }
        case "set_focus":
            if let device = activeDevice {
                do {
                    try device.lockForConfiguration()
                    if cmd.auto == true {
                        if device.isFocusModeSupported(.continuousAutoFocus) {
                            device.focusMode = .continuousAutoFocus
                        }
                        device.unlockForConfiguration()
                        publishStateOnQueue(focusAuto: true)
                    } else if let val = cmd.value, device.isLockingFocusWithCustomLensPositionSupported {
                        let clamped = max(0.0, min(1.0, val))
                        device.setFocusModeLocked(lensPosition: clamped, completionHandler: nil)
                        device.unlockForConfiguration()
                        publishStateOnQueue(focusAuto: false)
                    } else {
                        device.unlockForConfiguration()
                    }
                } catch {}
            }
        case "set_exposure":
            if let device = activeDevice {
                do {
                    try device.lockForConfiguration()
                    if cmd.auto == true {
                        if device.isExposureModeSupported(.continuousAutoExposure) {
                            device.exposureMode = .continuousAutoExposure
                        }
                        device.unlockForConfiguration()
                        publishStateOnQueue(exposureAuto: true)
                    } else if device.isExposureModeSupported(.custom) {
                        let minIso = device.activeFormat.minISO
                        let maxIso = device.activeFormat.maxISO
                        let iso = max(minIso, min(maxIso, cmd.iso ?? device.iso))
                        let us = Double(cmd.shutterUs ?? 16666) / 1_000_000.0
                        let dur = CMTime(seconds: us, preferredTimescale: 1_000_000)
                        let clampedDur = CMTimeClampToRange(
                            dur,
                            range: CMTimeRange(start: device.activeFormat.minExposureDuration, end: device.activeFormat.maxExposureDuration)
                        )
                        device.setExposureModeCustom(duration: clampedDur, iso: iso, completionHandler: nil)
                        device.unlockForConfiguration()
                        publishStateOnQueue(exposureAuto: false)
                    } else {
                        device.unlockForConfiguration()
                    }
                } catch {}
            }
        case "set_ev_bias":
            if let val = cmd.value, let device = activeDevice {
                do {
                    try device.lockForConfiguration()
                    let clamped = max(device.minExposureTargetBias, min(device.maxExposureTargetBias, val))
                    device.setExposureTargetBias(clamped, completionHandler: nil)
                    device.unlockForConfiguration()
                    publishStateOnQueue()
                } catch {}
            }
        case "set_wb":
            if let device = activeDevice {
                do {
                    try device.lockForConfiguration()
                    if cmd.auto == true {
                        if device.isWhiteBalanceModeSupported(.continuousAutoWhiteBalance) {
                            device.whiteBalanceMode = .continuousAutoWhiteBalance
                        }
                        device.unlockForConfiguration()
                        publishStateOnQueue(wbAuto: true)
                    } else if device.isWhiteBalanceModeSupported(.locked) {
                        let temp = cmd.kelvin ?? 5200
                        let tint = cmd.tint ?? 0
                        var gains = device.deviceWhiteBalanceGains(
                            for: AVCaptureDevice.WhiteBalanceTemperatureAndTintValues(temperature: temp, tint: tint)
                        )
                        let maxGain = device.maxWhiteBalanceGain
                        gains.redGain = max(1.0, min(maxGain, gains.redGain))
                        gains.greenGain = max(1.0, min(maxGain, gains.greenGain))
                        gains.blueGain = max(1.0, min(maxGain, gains.blueGain))
                        device.setWhiteBalanceModeLocked(with: gains, completionHandler: nil)
                        device.unlockForConfiguration()
                        publishStateOnQueue(wbAuto: false, wbKelvin: temp, wbTint: tint)
                    } else {
                        device.unlockForConfiguration()
                    }
                } catch {}
            }
        case "set_torch":
            if let val = cmd.value, let device = activeDevice, device.hasTorch {
                do {
                    try device.lockForConfiguration()
                    if val <= 0.01 {
                        device.torchMode = .off
                    } else {
                        try device.setTorchModeOn(level: min(1.0, val))
                    }
                    device.unlockForConfiguration()
                    publishStateOnQueue()
                } catch {}
            }
        case "set_stabilization":
            if let mode = cmd.mode {
                desiredStabilization = mode
                applyConnectionSettingsOnQueue()
                publishStateOnQueue()
            }
        case "set_orientation":
            if let mode = cmd.mode {
                desiredOrientation = mode
                applyConnectionSettingsOnQueue()
                publishStateOnQueue()
            }
        case "set_mirror":
            if let enabled = cmd.enabled {
                desiredMirror = enabled
                applyConnectionSettingsOnQueue()
                publishStateOnQueue()
            }
        case "request_keyframe":
            encoder.requestKeyframe()
        default:
            break
        }
    }

    private func publishStateOnQueue(
        focusAuto: Bool? = nil,
        exposureAuto: Bool? = nil,
        wbAuto: Bool? = nil,
        wbKelvin: Float? = nil,
        wbTint: Float? = nil
    ) {
        let cameras: [CameraInfoDTO] = discoveredDevices.map { dev in
            let pos = dev.position == .front ? "front" : (dev.position == .back ? "back" : "unspecified")
            let minUs = UInt32(max(1, CMTimeGetSeconds(dev.activeFormat.minExposureDuration) * 1_000_000.0))
            let maxUs = UInt32(min(500_000, CMTimeGetSeconds(dev.activeFormat.maxExposureDuration) * 1_000_000.0))
            return CameraInfoDTO(
                id: dev.uniqueID,
                name: friendlyDeviceName(dev),
                position: pos,
                deviceType: dev.deviceType.rawValue,
                minZoom: Float(dev.minAvailableVideoZoomFactor),
                maxZoom: Float(min(dev.maxAvailableVideoZoomFactor, 12.0)),
                hasTorch: dev.hasTorch,
                supportsManualFocus: dev.isLockingFocusWithCustomLensPositionSupported,
                minIso: dev.activeFormat.minISO,
                maxIso: dev.activeFormat.maxISO,
                minShutterUs: minUs,
                maxShutterUs: max(minUs, maxUs)
            )
        }

        let dev = activeDevice
        let isPortrait = desiredOrientation == "portrait" || desiredOrientation == "portraitUpsideDown"
        let outW = isPortrait ? desiredHeight : desiredWidth
        let outH = isPortrait ? desiredWidth : desiredHeight

        let snapshot = DeviceStateDTO(
            deviceName: UIDevice.current.name,
            activeCameraId: dev?.uniqueID ?? "",
            cameras: cameras,
            presets: [
                FormatPresetDTO(width: 1280, height: 720, fps: 30),
                FormatPresetDTO(width: 1280, height: 720, fps: 60),
                FormatPresetDTO(width: 1920, height: 1080, fps: 30),
                FormatPresetDTO(width: 1920, height: 1080, fps: 60),
                FormatPresetDTO(width: 3840, height: 2160, fps: 30),
                FormatPresetDTO(width: 3840, height: 2160, fps: 60),
            ],
            width: outW,
            height: outH,
            fps: desiredFps,
            bitrateBps: desiredBitrate,
            zoom: Float(dev?.videoZoomFactor ?? 1.0),
            focusAuto: focusAuto ?? (dev?.focusMode != .locked),
            focusPosition: dev?.lensPosition ?? 0.5,
            exposureAuto: exposureAuto ?? (dev?.exposureMode != .custom),
            iso: dev?.iso ?? 100,
            shutterUs: UInt32(max(1, CMTimeGetSeconds(dev?.exposureDuration ?? CMTime(value: 1, timescale: 60)) * 1_000_000.0)),
            evBias: dev?.exposureTargetBias ?? 0,
            wbAuto: wbAuto ?? (dev?.whiteBalanceMode != .locked),
            wbKelvin: wbKelvin ?? 5200,
            wbTint: wbTint ?? 0,
            torch: dev?.torchMode == .on ? (dev?.torchLevel ?? 1.0) : 0.0,
            stabilization: desiredStabilization,
            orientation: desiredOrientation,
            mirror: desiredMirror
        )

        Task { @MainActor [weak self] in
            self?.state = snapshot
            self?.onStateChanged?(snapshot)
        }
    }

    private func friendlyDeviceName(_ dev: AVCaptureDevice) -> String {
        let side = dev.position == .front ? "Front" : "Back"
        switch dev.deviceType {
        case .builtInTripleCamera: return "\(side) Triple (Auto)"
        case .builtInDualWideCamera: return "\(side) Dual Wide"
        case .builtInDualCamera: return "\(side) Dual"
        case .builtInUltraWideCamera: return "\(side) Ultra Wide (0.5x)"
        case .builtInTelephotoCamera: return "\(side) Telephoto"
        case .builtInWideAngleCamera: return "\(side) Wide (1x)"
        default: return dev.localizedName
        }
    }
}

extension CameraEngine: AVCaptureVideoDataOutputSampleBufferDelegate {
    nonisolated func captureOutput(
        _ output: AVCaptureOutput,
        didOutput sampleBuffer: CMSampleBuffer,
        from connection: AVCaptureConnection
    ) {
        encoder.encode(sampleBuffer: sampleBuffer)
    }
}
