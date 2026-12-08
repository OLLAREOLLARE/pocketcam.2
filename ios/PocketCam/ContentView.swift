import AVFoundation
import SwiftUI

struct CameraPreviewView: UIViewRepresentable {
    let session: AVCaptureSession
    var onTap: ((CGPoint) -> Void)?

    final class PreviewUIView: UIView {
        override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }
        var previewLayer: AVCaptureVideoPreviewLayer { layer as! AVCaptureVideoPreviewLayer }
        var onTap: ((CGPoint) -> Void)?

        @objc func handleTap(_ gesture: UITapGestureRecognizer) {
            let loc = gesture.location(in: self)
            let devicePt = previewLayer.captureDevicePointConverted(fromLayerPoint: loc)
            onTap?(devicePt)
        }
    }

    func makeUIView(context: Context) -> PreviewUIView {
        let view = PreviewUIView()
        view.backgroundColor = .black
        view.previewLayer.session = session
        view.previewLayer.videoGravity = .resizeAspectFill
        view.onTap = onTap
        let tap = UITapGestureRecognizer(target: view, action: #selector(PreviewUIView.handleTap(_:)))
        view.addGestureRecognizer(tap)
        return view
    }

    func updateUIView(_ uiView: PreviewUIView, context: Context) {
        uiView.onTap = onTap
    }
}

struct ContentView: View {
    @ObservedObject var camera: CameraEngine
    @ObservedObject var server: StreamServer

    @State private var showControls = false
    @State private var blackoutMode = false

    var body: some View {
        ZStack {
            CameraPreviewView(session: camera.session) { pt in
                camera.tapToFocus(normalizedPoint: pt)
            }
            .ignoresSafeArea()

            VStack {
                topStatusBar
                Spacer()
                if showControls {
                    controlDrawer
                }
                lensBar
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)

            if blackoutMode {
                Color.black
                    .ignoresSafeArea()
                    .overlay(
                        VStack(spacing: 12) {
                            Image(systemName: "video.fill")
                                .font(.title2)
                                .foregroundStyle(.white.opacity(0.45))
                            Text("Streaming in Power-Save Mode")
                                .font(.footnote.weight(.medium))
                                .foregroundStyle(.white.opacity(0.45))
                            Text("Tap anywhere to wake screen")
                                .font(.caption2)
                                .foregroundStyle(.white.opacity(0.3))
                        }
                    )
                    .onTapGesture {
                        blackoutMode = false
                    }
            }
        }
        .preferredColorScheme(.dark)
    }

    private var topStatusBar: some View {
        HStack(spacing: 10) {
            HStack(spacing: 6) {
                Circle()
                    .fill(server.connectedClients > 0 ? Color.green : Color.orange)
                    .frame(width: 8, height: 8)
                if server.connectedClients > 0 {
                    Text("LIVE (\(server.connectedClients) PC)")
                        .font(.caption.bold())
                } else if let ip = server.localAddresses.first {
                    Text("READY · \(ip):\(WireConstants.defaultPort)")
                        .font(.caption.monospacedDigit())
                } else {
                    Text("READY · USB / Bonjour")
                        .font(.caption.bold())
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(.ultraThinMaterial, in: Capsule())

            Text("\(camera.state.height)p\(camera.state.fps)")
                .font(.caption.bold().monospacedDigit())
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(.ultraThinMaterial, in: Capsule())

            Spacer()

            Button {
                blackoutMode = true
            } label: {
                Image(systemName: "moon.fill")
                    .font(.callout)
                    .padding(8)
                    .background(.ultraThinMaterial, in: Circle())
            }

            Button {
                withAnimation(.easeInOut(duration: 0.2)) {
                    showControls.toggle()
                }
            } label: {
                Image(systemName: showControls ? "slider.horizontal.3.circle.fill" : "slider.horizontal.3")
                    .font(.title3)
                    .padding(8)
                    .background(.ultraThinMaterial, in: Circle())
            }
        }
    }

    private var lensBar: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(camera.state.cameras) { cam in
                    let active = cam.id == camera.state.activeCameraId
                    Button {
                        camera.applyControl(ControlCommandDTO(
                            cmd: "set_camera",
                            cameraId: cam.id,
                            width: nil, height: nil, fps: nil, bps: nil,
                            value: nil, auto: nil, iso: nil, shutterUs: nil,
                            kelvin: nil, tint: nil, mode: nil, enabled: nil
                        ))
                    } label: {
                        Text(cam.name)
                            .font(.caption.weight(active ? .bold : .medium))
                            .padding(.horizontal, 12)
                            .padding(.vertical, 8)
                            .background(active ? Color.accentColor : Color.black.opacity(0.55), in: Capsule())
                            .foregroundStyle(.white)
                    }
                }
            }
            .padding(6)
            .background(.ultraThinMaterial, in: Capsule())
        }
    }

    private var controlDrawer: some View {
        VStack(spacing: 10) {
            HStack {
                Text("Resolution")
                    .font(.caption.bold())
                Spacer()
                ForEach(camera.state.presets, id: \.self) { preset in
                    let selected = preset.width == camera.state.width && preset.height == camera.state.height && preset.fps == camera.state.fps
                    Button(preset.label) {
                        camera.applyControl(ControlCommandDTO(
                            cmd: "set_format",
                            cameraId: nil,
                            width: preset.width, height: preset.height, fps: preset.fps, bps: nil,
                            value: nil, auto: nil, iso: nil, shutterUs: nil,
                            kelvin: nil, tint: nil, mode: nil, enabled: nil
                        ))
                    }
                    .font(.caption2.bold())
                    .padding(.horizontal, 7)
                    .padding(.vertical, 4)
                    .background(selected ? Color.accentColor : Color.white.opacity(0.12), in: RoundedRectangle(cornerRadius: 6))
                }
            }

            if let activeCam = camera.state.cameras.first(where: { $0.id == camera.state.activeCameraId }) {
                HStack {
                    Text("Zoom \(String(format: "%.1fx", camera.state.zoom))")
                        .font(.caption.monospacedDigit())
                        .frame(width: 72, alignment: .leading)
                    Slider(
                        value: Binding(
                            get: { camera.state.zoom },
                            set: { v in
                                camera.applyControl(ControlCommandDTO(
                                    cmd: "set_zoom", cameraId: nil, width: nil, height: nil, fps: nil, bps: nil,
                                    value: v, auto: nil, iso: nil, shutterUs: nil, kelvin: nil, tint: nil, mode: nil, enabled: nil
                                ))
                            }
                        ),
                        in: activeCam.minZoom...max(activeCam.minZoom + 0.1, activeCam.maxZoom)
                    )
                }

                if activeCam.hasTorch {
                    HStack {
                        Text("Torch")
                            .font(.caption)
                            .frame(width: 72, alignment: .leading)
                        Slider(
                            value: Binding(
                                get: { camera.state.torch },
                                set: { v in
                                    camera.applyControl(ControlCommandDTO(
                                        cmd: "set_torch", cameraId: nil, width: nil, height: nil, fps: nil, bps: nil,
                                        value: v, auto: nil, iso: nil, shutterUs: nil, kelvin: nil, tint: nil, mode: nil, enabled: nil
                                    ))
                                }
                            ),
                            in: 0...1
                        )
                    }
                }
            }
        }
        .padding(12)
        .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 14))
    }
}
