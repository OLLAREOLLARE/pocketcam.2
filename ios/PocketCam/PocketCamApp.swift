import SwiftUI
import UIKit

@main
struct PocketCamApp: App {
    @StateObject private var camera = CameraEngine()
    @StateObject private var server = StreamServer()

    var body: some Scene {
        WindowGroup {
            ContentView(camera: camera, server: server)
                .onAppear {
                    UIApplication.shared.isIdleTimerDisabled = true
                    camera.onEncodedFrame = { ptsUs, w, h, isKey, annexB in
                        server.broadcastVideo(ptsUs: ptsUs, width: w, height: h, isKeyframe: isKey, annexB: annexB)
                    }
                    camera.onStateChanged = { state in
                        server.updateDeviceState(state)
                    }
                    server.onControlCommand = { cmd in
                        camera.applyControl(cmd)
                    }
                    server.onClientConnected = {
                        camera.requestKeyframe()
                    }
                    server.start()
                    camera.start()
                }
                .onDisappear {
                    UIApplication.shared.isIdleTimerDisabled = false
                    camera.stop()
                    server.stop()
                }
        }
    }
}
