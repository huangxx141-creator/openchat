import AVFoundation
import Foundation
import UIKit

/// The QR renderer uses the same compact module representation as the Rust
/// bridge. A four-module white quiet zone is added around the encoded matrix.
public enum InviteQR {
    public static func image(_ code: String) -> UIImage? {
        guard let raw = code.cString(using: .utf8),
              let pointer = openchat_ios_qr_modules(raw) else { return nil }
        defer { weiyi_core_free_string(pointer) }
        let json = Data(bytes: pointer, count: Int(strlen(pointer)))
        guard let object = try? JSONSerialization.jsonObject(with: json),
              let payload = object as? [String: Any],
              let width = payload["width"] as? Int,
              width > 0,
              let encoded = payload["modules_b64"] as? String,
              let modules = Data(base64Encoded: encoded),
              modules.count == width * width else { return nil }

        let quietZone = 4
        let modulePixels = 8
        let side = (width + quietZone * 2) * modulePixels
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.opaque = true
        let renderer = UIGraphicsImageRenderer(size: CGSize(width: side, height: side), format: format)
        return renderer.image { rendererContext in
            let context = rendererContext.cgContext
            context.setFillColor(UIColor.white.cgColor)
            context.fill(CGRect(x: 0, y: 0, width: side, height: side))
            context.setFillColor(UIColor.black.cgColor)
            modules.withUnsafeBytes { bytes in
                guard let base = bytes.baseAddress?.assumingMemoryBound(to: UInt8.self) else { return }
                for row in 0..<width {
                    for column in 0..<width where base[row * width + column] != 0 {
                        context.fill(CGRect(x: (column + quietZone) * modulePixels,
                                            y: (row + quietZone) * modulePixels,
                                            width: modulePixels,
                                            height: modulePixels))
                    }
                }
            }
        }
    }
}

/// A small camera screen that forwards only the signed invite code. Frames
/// are decoded from the camera's Y (brightness) plane, never from a UI image.
public final class QRScanner: UIViewController, AVCaptureVideoDataOutputSampleBufferDelegate {
    private let onResult: (String) -> Void
    private let session = AVCaptureSession()
    private let sessionQueue = DispatchQueue(label: "im.openchat.ios.qr-scanner", qos: .userInitiated)
    private var previewLayer: AVCaptureVideoPreviewLayer?
    private var output: AVCaptureVideoDataOutput?
    // These flags are read and written only on sessionQueue.
    private var finishing = false
    private var configured = false
    private var visible = false
    private var permissionPending = false
    // UI visibility is main-thread state, used to ignore late permission work.
    private var viewVisible = false
    private let statusLabel = UILabel()
    private let cancelButton = UIButton(type: .system)

    public init(onResult: @escaping (String) -> Void) {
        self.onResult = onResult
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    public override func loadView() {
        let root = UIView()
        root.backgroundColor = .black
        view = root

        statusLabel.text = "将邀请二维码放入取景框"
        statusLabel.textColor = .white
        statusLabel.font = .preferredFont(forTextStyle: .headline)
        statusLabel.adjustsFontForContentSizeCategory = true
        statusLabel.numberOfLines = 0
        statusLabel.textAlignment = .center
        statusLabel.backgroundColor = UIColor.black.withAlphaComponent(0.55)
        statusLabel.layer.cornerRadius = 8
        statusLabel.layer.masksToBounds = true
        statusLabel.translatesAutoresizingMaskIntoConstraints = false
        root.addSubview(statusLabel)

        cancelButton.setTitle("取消", for: .normal)
        cancelButton.setTitleColor(.white, for: .normal)
        cancelButton.titleLabel?.font = .preferredFont(forTextStyle: .body)
        cancelButton.titleLabel?.adjustsFontForContentSizeCategory = true
        cancelButton.backgroundColor = UIColor.black.withAlphaComponent(0.55)
        cancelButton.layer.cornerRadius = 8
        cancelButton.widthAnchor.constraint(greaterThanOrEqualToConstant: 80).isActive = true
        cancelButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 44).isActive = true
        cancelButton.addTarget(self, action: #selector(cancel), for: .touchUpInside)
        cancelButton.translatesAutoresizingMaskIntoConstraints = false
        root.addSubview(cancelButton)

        NSLayoutConstraint.activate([
            statusLabel.centerXAnchor.constraint(equalTo: root.safeAreaLayoutGuide.centerXAnchor),
            statusLabel.topAnchor.constraint(equalTo: root.safeAreaLayoutGuide.topAnchor, constant: 20),
            statusLabel.leadingAnchor.constraint(greaterThanOrEqualTo: root.safeAreaLayoutGuide.leadingAnchor, constant: 24),
            statusLabel.trailingAnchor.constraint(lessThanOrEqualTo: root.safeAreaLayoutGuide.trailingAnchor, constant: -24),
            cancelButton.centerXAnchor.constraint(equalTo: root.safeAreaLayoutGuide.centerXAnchor),
            cancelButton.bottomAnchor.constraint(equalTo: root.safeAreaLayoutGuide.bottomAnchor, constant: -20)
        ])
    }

    public override func viewDidLoad() {
        super.viewDidLoad()
        view.accessibilityViewIsModal = true
        requestCameraAccess()
    }

    public override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        viewVisible = true
        requestCameraAccess()
        sessionQueue.async { [weak self] in
            guard let self else { return }
            self.visible = true
            self.startSessionIfReadyLocked()
        }
    }

    public override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        previewLayer?.frame = view.bounds
    }

    public override func viewWillDisappear(_ animated: Bool) {
        viewVisible = false
        stopSession()
        super.viewWillDisappear(animated)
    }

    deinit {
        let session = session
        sessionQueue.async {
            session.outputs.compactMap { $0 as? AVCaptureVideoDataOutput }
                .forEach { $0.setSampleBufferDelegate(nil, queue: nil) }
            if session.isRunning { session.stopRunning() }
        }
    }

    private func requestCameraAccess() {
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized:
            sessionQueue.async { [weak self] in
                guard let self else { return }
                self.startSessionIfReadyLocked()
            }
        case .notDetermined:
            sessionQueue.async { [weak self] in
                guard let self, !self.permissionPending, !self.finishing else { return }
                self.permissionPending = true
                AVCaptureDevice.requestAccess(for: .video) { [weak self] allowed in
                    DispatchQueue.main.async { [weak self] in
                        guard let self else { return }
                        let visibleNow = self.viewVisible
                        self.sessionQueue.async { [weak self] in
                            guard let self else { return }
                            self.permissionPending = false
                            guard visibleNow, self.visible, !self.finishing else { return }
                            if allowed {
                                self.startSessionIfReadyLocked()
                            } else {
                                DispatchQueue.main.async { [weak self] in
                                    guard let self, self.viewVisible else { return }
                                    self.showPermissionFailure()
                                }
                            }
                        }
                    }
                }
            }
        case .denied, .restricted:
            if viewVisible { showPermissionFailure() }
        @unknown default:
            if viewVisible { showPermissionFailure() }
        }
    }

    private func startSessionIfReadyLocked() {
        dispatchPrecondition(condition: .onQueue(sessionQueue))
        guard visible, !finishing else { return }
        if !configured { configureSessionLocked() }
        guard configured, !finishing, visible, !session.isRunning else { return }
        session.startRunning()
    }

    private func configureSessionLocked() {
        dispatchPrecondition(condition: .onQueue(sessionQueue))
        guard visible, !configured, !finishing else { return }
        guard let camera = AVCaptureDevice.default(for: .video) else {
            DispatchQueue.main.async { [weak self] in
                guard let self, self.viewVisible else { return }
                self.showStatus("无法使用摄像头")
            }
            return
        }

        do {
            let input = try AVCaptureDeviceInput(device: camera)
            let output = AVCaptureVideoDataOutput()
            guard session.canAddInput(input), session.canAddOutput(output) else {
                throw ScannerError.unavailable
            }
            if camera.isExposureModeSupported(.continuousAutoExposure) {
                do {
                    try camera.lockForConfiguration()
                    defer { camera.unlockForConfiguration() }
                    camera.exposureMode = .continuousAutoExposure
                    if let range = camera.activeFormat.videoSupportedFrameRateRanges.first {
                        let fastest = min(30.0, range.maxFrameRate)
                        let slowest = max(15.0, range.minFrameRate)
                        if fastest >= slowest {
                            camera.activeVideoMinFrameDuration = CMTime(value: 1, timescale: Int32(fastest.rounded()))
                            camera.activeVideoMaxFrameDuration = CMTime(value: 1, timescale: Int32(slowest.rounded()))
                        }
                    }
                } catch {
                    // Exposure/frame-rate tuning is best effort; capture can proceed.
                }
            }

            session.beginConfiguration()
            var transactionOpen = true
            defer {
                if transactionOpen { session.commitConfiguration() }
            }
            if session.canSetSessionPreset(.hd1280x720) {
                session.sessionPreset = .hd1280x720
            }
            output.videoSettings = [
                kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
            ]
            output.alwaysDiscardsLateVideoFrames = true
            session.addInput(input)
            session.addOutput(output)
            output.setSampleBufferDelegate(self, queue: sessionQueue)
            self.output = output
            session.commitConfiguration()
            transactionOpen = false
            configured = true

            DispatchQueue.main.async { [weak self] in
                guard let self, self.viewVisible else { return }
                let preview = AVCaptureVideoPreviewLayer(session: self.session)
                preview.videoGravity = .resizeAspectFill
                preview.frame = self.view.bounds
                self.previewLayer = preview
                self.view.layer.insertSublayer(preview, at: 0)
            }
        } catch {
            output?.setSampleBufferDelegate(nil, queue: nil)
            self.output = nil
            if session.isRunning { session.stopRunning() }
            if !session.inputs.isEmpty { session.inputs.forEach { session.removeInput($0) } }
            if !session.outputs.isEmpty { session.outputs.forEach { session.removeOutput($0) } }
            DispatchQueue.main.async { [weak self] in
                guard let self, self.viewVisible else { return }
                self.showStatus("无法启动摄像头")
            }
        }
    }

    private func stopSession() {
        sessionQueue.async { [weak self] in
            guard let self else { return }
            self.visible = false
            if self.session.isRunning { self.session.stopRunning() }
        }
    }

    private func showPermissionFailure() {
        showStatus("需要相机权限才能扫描邀请二维码")
        cancelButton.setTitle("关闭", for: .normal)
    }

    private func showStatus(_ text: String) {
        statusLabel.text = text
    }

    @objc private func cancel() {
        viewVisible = false
        sessionQueue.async { [weak self] in
            guard let self else { return }
            self.finishing = true
            self.visible = false
            self.output?.setSampleBufferDelegate(nil, queue: nil)
            if self.session.isRunning { self.session.stopRunning() }
        }
        dismiss(animated: true)
    }

    public func captureOutput(_ output: AVCaptureOutput, didOutput sampleBuffer: CMSampleBuffer,
                              from connection: AVCaptureConnection) {
        guard !finishing else { return }
        guard let buffer = CMSampleBufferGetImageBuffer(sampleBuffer),
              CVPixelBufferGetPlaneCount(buffer) > 0 else { return }
        let width: Int
        let height: Int
        let luminance: [UInt8]
        CVPixelBufferLockBaseAddress(buffer, .readOnly)
        if let base = CVPixelBufferGetBaseAddressOfPlane(buffer, 0) {
            width = CVPixelBufferGetWidthOfPlane(buffer, 0)
            height = CVPixelBufferGetHeightOfPlane(buffer, 0)
            let stride = CVPixelBufferGetBytesPerRowOfPlane(buffer, 0)
            if width > 0, height > 0, width <= 2048, height <= 2048, stride >= width {
                var copy = [UInt8](repeating: 0, count: width * height)
                let source = base.assumingMemoryBound(to: UInt8.self)
                for row in 0..<height {
                    copy.replaceSubrange((row * width)..<(row * width + width),
                                         with: UnsafeBufferPointer(start: source + row * stride, count: width))
                }
                luminance = copy
            } else {
                CVPixelBufferUnlockBaseAddress(buffer, .readOnly)
                return
            }
        } else {
            CVPixelBufferUnlockBaseAddress(buffer, .readOnly)
            return
        }
        CVPixelBufferUnlockBaseAddress(buffer, .readOnly)
        guard let code = decode(luminance, width: width, height: height) else { return }
        finish(with: code)
    }

    private func decode(_ luminance: [UInt8], width: Int, height: Int) -> String? {
        luminance.withUnsafeBufferPointer { buffer in
            guard let pointer = openchat_ios_qr_read(buffer.baseAddress, width, height) else { return nil }
            defer { weiyi_core_free_string(pointer) }
            return String(cString: pointer)
        }
    }

    private func finish(with code: String) {
        guard !finishing else { return }
        finishing = true
        visible = false
        output?.setSampleBufferDelegate(nil, queue: nil)
        if session.isRunning { session.stopRunning() }
        let callback = onResult
        DispatchQueue.main.async { [weak self, callback] in
            guard let self else {
                callback(code)
                return
            }
            self.dismiss(animated: true) { callback(code) }
        }
    }

    private enum ScannerError: Error { case unavailable }
}
