import Flutter
import KinetoRuntimeC
import Metal
import QuartzCore
import UIKit

public class KinetoRuntimePlugin: NSObject, FlutterPlugin {
    public static func register(with registrar: FlutterPluginRegistrar) {
        registrar.register(
            KinetoRuntimePlayerFactory(
                messenger: registrar.messenger(),
                assetPath: { key in
                    Bundle.main.path(forResource: registrar.lookupKey(forAsset: key), ofType: nil)
                }
            ),
            withId: "kineto/runtime_player"
        )
    }
}

private final class KinetoRuntimePlayerFactory: NSObject, FlutterPlatformViewFactory {
    /// Where a Flutter asset key lives in the app bundle.
    private let assetPath: (String) -> String?

    private let messenger: FlutterBinaryMessenger

    init(messenger: FlutterBinaryMessenger, assetPath: @escaping (String) -> String?) {
        self.messenger = messenger
        self.assetPath = assetPath
    }

    func create(
        withFrame frame: CGRect,
        viewIdentifier viewId: Int64,
        arguments args: Any?
    ) -> FlutterPlatformView {
        KinetoRuntimePlatformView(
            frame: frame,
            arguments: args,
            reports: FlutterMethodChannel(
                name: "kineto/runtime_player/\(viewId)",
                binaryMessenger: messenger
            ),
            assetPath: assetPath
        )
    }

    func createArgsCodec() -> FlutterMessageCodec & NSObjectProtocol {
        FlutterStandardMessageCodec.sharedInstance()
    }
}

private final class KinetoRuntimePlatformView: NSObject, FlutterPlatformView {
    private let hostView: KinetoRuntimeMetalHostView

    init(
        frame: CGRect,
        arguments args: Any?,
        reports: FlutterMethodChannel,
        assetPath: @escaping (String) -> String?
    ) {
        let config = KinetoRuntimePlatformView.parseConfig(args)
        hostView = KinetoRuntimeMetalHostView(
            frame: frame,
            playerHandle: config.handle,
            autoplay: config.autoplay
        )
        super.init()
        hostView.onError = { status, message in
            reports.invokeMethod(
                "error",
                arguments: ["status": Int(status.rawValue), "message": message]
            )
        }
        if let handle = config.handle,
           let sounds = (args as? [String: Any])?["sounds"] as? [String: Any] {
            hostView.attachSounds(
                KinetoRuntimeSounds(handle: handle, params: sounds, assetPath: assetPath)
            )
        }
    }

    func view() -> UIView {
        hostView
    }

    private static func parseConfig(_ args: Any?) -> (handle: OpaquePointer?, autoplay: Bool) {
        guard let dictionary = args as? [String: Any] else {
            return (nil, true)
        }
        let handleAddress = (dictionary["handle"] as? NSNumber)?.uint64Value ?? 0
        let autoplay = (dictionary["autoplay"] as? NSNumber)?.boolValue ?? true
        guard handleAddress != 0 else {
            return (nil, autoplay)
        }
        return (OpaquePointer(bitPattern: UInt(handleAddress)), autoplay)
    }
}

private final class KinetoRuntimeMetalHostView: UIView {
    private let playerHandle: OpaquePointer?
    private let autoplay: Bool
    private let errorLabel = UILabel()
    private var renderSurface: UnsafeMutableRawPointer?
    private var displayLink: CADisplayLink?
    private var lastTimestamp: CFTimeInterval?
    private var lastLoggedFailure: String?
    /// What stops playback now, so that each failure is reported once and one
    /// that comes back after a good frame is reported again.
    private var currentFailure: String?
    /// Called when drawing or advancing starts to fail, and when the reason changes.
    var onError: ((KinetoStatus, String) -> Void)?
    private var isPreparingSurface = false
    private var hasSurfaceFailed = false
    private var sounds: KinetoRuntimeSounds?

    init(frame: CGRect, playerHandle: OpaquePointer?, autoplay: Bool) {
        self.playerHandle = playerHandle
        self.autoplay = autoplay
        super.init(frame: frame)
        isOpaque = false
        backgroundColor = .clear
        errorLabel.translatesAutoresizingMaskIntoConstraints = false
        errorLabel.numberOfLines = 0
        errorLabel.textAlignment = .center
        errorLabel.textColor = UIColor(white: 1, alpha: 0.72)
        errorLabel.font = UIFont.preferredFont(forTextStyle: .footnote)
        errorLabel.isHidden = true
        addSubview(errorLabel)
        NSLayoutConstraint.activate([
            errorLabel.leadingAnchor.constraint(greaterThanOrEqualTo: leadingAnchor, constant: 24),
            errorLabel.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor, constant: -24),
            errorLabel.centerXAnchor.constraint(equalTo: centerXAnchor),
            errorLabel.centerYAnchor.constraint(equalTo: centerYAnchor)
        ])
    }

    required init?(coder: NSCoder) {
        nil
    }

    deinit {
        stopDisplayLink()
        sounds?.stop()
        // Released before the player's own reference, which may be the last.
        sounds = nil
        if let renderSurface {
            kineto_surface_destroy(renderSurface)
        }
        // Dart retained the handle for this view (`native_view_io.dart`), so a
        // player disposed while the view is still drawing is not freed under it.
        if let playerHandle {
            kineto_destroy(playerHandle)
        }
    }

    override class var layerClass: AnyClass {
        CAMetalLayer.self
    }

    private var metalLayer: CAMetalLayer {
        layer as! CAMetalLayer
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        if window == nil {
            stopDisplayLink()
            // The machine stops advancing, so its sounds stop too, as in
            // KinetoPlayerViewController.
            sounds?.stop()
        } else {
            hasSurfaceFailed = false
            ensureSurface()
            startDisplayLink()
        }
    }

    func attachSounds(_ sounds: KinetoRuntimeSounds?) {
        self.sounds?.stop()
        self.sounds = sounds
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        ensureSurface()
    }

    /// Fits the surface to the view, making it first when there is none.
    ///
    /// A surface that could not be made is tried again when the view next enters
    /// a window, not on every layout.
    private func ensureSurface() {
        guard playerHandle != nil else {
            return
        }
        let (width, height) = metalLayer.fit(bounds.size, scale: screenScale)
        if let renderSurface {
            logSurfaceFailureIfNeeded(
                operation: "resize",
                status: kineto_surface_resize(renderSurface, width, height)
            )
            return
        }
        guard !isPreparingSurface, !hasSurfaceFailed else {
            return
        }
        isPreparingSurface = true
        KinetoGPU.prepare { [weak self] in
            self?.isPreparingSurface = false
            self?.createSurface()
        }
    }

    private func createSurface() {
        guard renderSurface == nil else {
            return
        }
        // Measured again: the view may have been laid out while the GPU was set up.
        let (width, height) = metalLayer.fit(bounds.size, scale: screenScale)
        var status = KinetoStatus_Ok
        renderSurface = kineto_surface_create_from_ca_metal_layer(
            Unmanaged.passUnretained(metalLayer).toOpaque(),
            width,
            height,
            &status
        )
        if status.rawValue != KinetoStatus_Ok.rawValue {
            renderSurface = nil
            hasSurfaceFailed = true
            logSurfaceFailureIfNeeded(operation: "create", status: status)
        } else {
            errorLabel.isHidden = true
        }
    }

    private var screenScale: CGFloat {
        window?.screen.scale ?? UIScreen.main.scale
    }

    private func startDisplayLink() {
        guard displayLink == nil else {
            return
        }
        let link = CADisplayLink(target: self, selector: #selector(displayLinkDidTick(_:)))
        link.add(to: .main, forMode: .common)
        displayLink = link
    }

    private func stopDisplayLink() {
        displayLink?.invalidate()
        displayLink = nil
        lastTimestamp = nil
    }

    @objc private func displayLinkDidTick(_ link: CADisplayLink) {
        guard let playerHandle, let renderSurface else {
            return
        }

        let delta = KinetoFrameClock.delta(from: lastTimestamp, to: link.timestamp)
        lastTimestamp = link.timestamp
        var succeeded = true
        if autoplay {
            succeeded = logFailureIfNeeded(
                operation: "advance",
                status: kineto_advance(playerHandle, delta),
                playerHandle: playerHandle
            )
            // After the advance, so a sound is never heard for a transition
            // this frame did not take. A touch's firing, delivered from Dart,
            // is heard here on the next frame.
            sounds?.pump()
        }
        let rendered = logFailureIfNeeded(
            operation: "render",
            status: kineto_render(playerHandle, renderSurface),
            playerHandle: playerHandle
        )
        if succeeded && rendered {
            // A failure that passed is not left standing over a playing animation.
            errorLabel.isHidden = true
            currentFailure = nil
        }
    }

    /// Returns whether the call succeeded.
    private func logFailureIfNeeded(
        operation: String,
        status: KinetoStatus,
        playerHandle: OpaquePointer
    ) -> Bool {
        guard status.rawValue != KinetoStatus_Ok.rawValue else {
            return true
        }
        let message = kineto_last_error_message(playerHandle).map(String.init(cString:)) ?? ""
        showError("Kineto runtime \(operation) failed")
        let failure = "\(operation):\(status.rawValue):\(message)"
        report(failure, status: status, message: message)
        if failure != lastLoggedFailure {
            lastLoggedFailure = failure
            NSLog("KinetoRuntime \(operation) failed (\(status.rawValue)): \(message)")
        }
        return false
    }

    private func logSurfaceFailureIfNeeded(operation: String, status: KinetoStatus) {
        guard status.rawValue != KinetoStatus_Ok.rawValue else {
            return
        }
        let message = kineto_surface_last_error_message().map(String.init(cString:)) ?? ""
        showError("Kineto renderer unavailable\n\(message)")
        let failure = "surface_\(operation):\(status.rawValue):\(message)"
        report(failure, status: status, message: message)
        guard failure != lastLoggedFailure else {
            return
        }
        lastLoggedFailure = failure
        NSLog("KinetoRuntime surface_\(operation) failed (\(status.rawValue)): \(message)")
    }

    private func report(_ failure: String, status: KinetoStatus, message: String) {
        guard failure != currentFailure else { return }
        currentFailure = failure
        onError?(status, message)
    }

    private func showError(_ message: String) {
        errorLabel.text = message
        errorLabel.isHidden = false
    }
}

/// `KinetoSounds.toCreationParams()` from Dart, played through the Swift
/// runtime's own `KinetoAudioDirector` and `KinetoTimelineAudio`, so Flutter
/// and native iOS hosts sound the same.
final class KinetoRuntimeSounds {
    private let player: KinetoPlayer
    private let director: KinetoAudioDirector
    private let timeline: KinetoTimelineAudio?

    init?(handle: OpaquePointer, params: [String: Any], assetPath: (String) -> String?) {
        guard let player = try? KinetoPlayer(retaining: handle) else {
            return nil
        }
        var library = KinetoAudioLibrary()
        func bindAll(_ key: String, _ bind: (inout KinetoAudioLibrary, String, URL) -> Void) {
            guard let bindings = params[key] as? [String: Any] else { return }
            for (name, encoded) in bindings {
                guard
                    let encoded = encoded as? [String: Any],
                    let url = Self.url(for: encoded, assetPath: assetPath)
                else { continue }
                bind(&library, name, url)
            }
        }
        bindAll("byEventId") { $0.bind(eventID: $1, to: $2) }
        bindAll("byName") { $0.bind(name: $1, to: $2) }
        bindAll("bySourceName") { $0.bind(sourceName: $1, to: $2) }

        self.player = player
        director = KinetoAudioDirector(player: player, library: library)
        director.onMiss = { miss in NSLog("KinetoRuntime no sound: \(miss)") }
        let wantsTimeline = (params["timeline"] as? NSNumber)?.boolValue ?? true
        timeline = wantsTimeline ? KinetoTimelineAudio(library: library) : nil
        if params["iosAudioSession"] as? String == "playback",
           let error = KinetoAudioSession.activatePlayback() {
            NSLog("KinetoRuntime could not activate the audio session: \(error)")
        }
    }

    /// Plays what fired since the last frame and converges the soundtrack.
    func pump() {
        director.pump(player)
        director.collectFinished()
        timeline?.sync(player.activeAudioClips())
    }

    func stop() {
        director.stopAll()
        timeline?.pauseAll()
    }

    private static func url(for encoded: [String: Any], assetPath: (String) -> String?) -> URL? {
        switch encoded["kind"] as? String {
        case "asset":
            return (encoded["value"] as? String).flatMap(assetPath).map(URL.init(fileURLWithPath:))
        case "file":
            return (encoded["value"] as? String).map(URL.init(fileURLWithPath:))
        case "bytes":
            guard let data = (encoded["value"] as? FlutterStandardTypedData)?.data else {
                return nil
            }
            let ext = (encoded["extension"] as? String) ?? ""
            return cached(data, extension: ext)
        default:
            return nil
        }
    }

    /// Writes bytes to the caches directory once per content and reuses the
    /// file: AVAudioPlayer plays a URL.
    private static func cached(_ data: Data, extension ext: String) -> URL? {
        // FNV-1a: stable across launches, unlike `Hasher`, so the file is reused.
        var hash: UInt64 = 0xcbf2_9ce4_8422_2325
        for byte in data {
            hash = (hash ^ UInt64(byte)) &* 0x0000_0100_0000_01b3
        }
        let name = "\(String(hash, radix: 16))-\(data.count)"
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("kineto-sounds", isDirectory: true)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        var file = directory.appendingPathComponent(name)
        if !ext.isEmpty {
            file.appendPathExtension(ext)
        }
        if !FileManager.default.fileExists(atPath: file.path) {
            guard (try? data.write(to: file)) != nil else { return nil }
        }
        return file
    }
}
