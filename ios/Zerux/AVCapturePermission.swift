import AVFoundation

enum AVCapturePermission {
    static func ask(_ then: @escaping @MainActor (Bool) -> Void) {
        AVCaptureDevice.requestAccess(for: .video) { allowed in
            Task { @MainActor in then(allowed) }
        }
    }
}
