import Foundation
import KinetoRuntimeC
import Metal
import QuartzCore
import UIKit

public enum KinetoRuntimeError: Error, Equatable, CustomStringConvertible {
    /// What kind of failure it is. The same names on every platform.
    public enum Status: UInt32, Sendable {
        case nullPointer = 1
        case invalidArgument = 2
        case loadFailed = 3
        case advanceFailed = 4
        case renderFailed = 5
        case unsupported = 6

        init(_ status: KinetoStatus) {
            self = Status(rawValue: UInt32(status.rawValue)) ?? .invalidArgument
        }
    }

    case loadFailed(Status, String)
    case operationFailed(Status, String)
    case invalidSurface

    public var description: String {
        switch self {
        case let .loadFailed(status, message):
            "Kineto load failed (\(status)): \(message)"
        case let .operationFailed(status, message):
            "Kineto operation failed (\(status)): \(message)"
        case .invalidSurface:
            "Kineto surface is not available"
        }
    }
}

/// A loaded document and its playback.
///
/// Safe to call from any thread: calls on one player wait for each other, so a
/// background `advance` cannot run while the view draws. Sound callbacks and views
/// still belong on the main thread.
///
/// A new player is already playing its first clip. Two things move it, and only one
/// of them is ``play()``: time passes in ``advance(_:)``, which a
/// ``KinetoPlayerViewController`` calls every frame, and ``play()`` and ``pause()``
/// are the switch of the timeline alone. State machines go on while it is paused.
public final class KinetoPlayer: @unchecked Sendable {
    private var handle: OpaquePointer?
    /// The engine allows one call per player at a time, and text it returns lives
    /// only until the next one.
    private let lock = NSRecursiveLock()

    public convenience init(contentsOf url: URL) throws {
        try self.init(data: Data(contentsOf: url))
    }

    public init(data: Data) throws {
        var status = KinetoStatus_Ok
        let loaded = data.withUnsafeBytes { rawBuffer in
            kineto_load(
                rawBuffer.bindMemory(to: UInt8.self).baseAddress,
                UInt(rawBuffer.count),
                &status
            )
        }
        guard let loaded, isOk(status) else {
            let reason = kineto_load_last_error_message().map(String.init(cString:)) ?? ""
            throw KinetoRuntimeError.loadFailed(.init(status), "Unable to load .kvk data: \(reason)")
        }
        handle = loaded
    }

    /// Wraps a player someone else loaded, taking a reference of its own.
    ///
    /// For a host that holds a raw C ABI handle, such as the Flutter plugin,
    /// and wants the audio director and timeline audio this package provides.
    /// The handle is retained here and released when this object goes, so
    /// the caller's own reference is unaffected.
    init(retaining handle: OpaquePointer) throws {
        let status = kineto_retain(handle)
        guard isOk(status) else {
            throw KinetoRuntimeError.loadFailed(.init(status), "Unable to retain the player")
        }
        self.handle = handle
    }

    deinit {
        if let handle {
            kineto_destroy(handle)
        }
    }

    public func advance(_ deltaTime: TimeInterval) throws {
        try withHandle { handle in
            try check(kineto_advance(handle, deltaTime))
        }
    }

    public func setBool(_ value: Bool, input inputName: String, in stateMachineId: String) throws {
        try withHandle { handle in
            try stateMachineId.withCString { stateMachine in
                try inputName.withCString { input in
                    try check(kineto_set_bool(handle, stateMachine, input, value))
                }
            }
        }
    }

    /// Sets a number input, in the units its author chose.
    ///
    /// The value is kept as given. A blend state compares it with its own
    /// thresholds, which can lie anywhere; a property bound to the input reads it
    /// as `0...1` and clamps it to that.
    public func setNumber(_ value: Double, input inputName: String, in stateMachineId: String) throws {
        try withHandle { handle in
            try stateMachineId.withCString { stateMachine in
                try inputName.withCString { input in
                    try check(kineto_set_number(handle, stateMachine, input, value))
                }
            }
        }
    }

    /// A pointer event at a document point. Whatever listens there drives its
    /// input; the host does not need to know which one.
    /// Returns how many listeners fired.
    @discardableResult
    public func pointerEvent(_ event: PointerEvent, x: Double, y: Double) throws -> Int {
        try withHandle { handle in
            var fired: UInt32 = 0
            try check(kineto_pointer_event(handle, event.raw, x, y, &fired))
            return Int(fired)
        }
    }

    /// A pointer *move* — a drag, or a mouse/trackpad hovering.
    ///
    /// It drives what reads the pointer continuously — following targets,
    /// extent-dragged bindings, pointer-sourced inputs. Without it a following
    /// target only updates on tap, so "look at my finger" means "look where I
    /// last tapped".
    ///
    /// It also moves the engine's hover set: Pointer Enter and Exit listeners
    /// fire as the pointer crosses a subject's edge. Send `.exit` through
    /// `pointerEvent` when a touch lifts or the pointer leaves the view.
    /// Returns how many listeners fired.
    @discardableResult
    public func pointerMoved(x: Double, y: Double) throws -> Int {
        try withHandle { handle in
            var fired: UInt32 = 0
            try check(kineto_pointer_moved(handle, x, y, &fired))
            return Int(fired)
        }
    }

    /// A point on the drawable, in document space.
    ///
    /// The renderer fits the document into the drawable and draws it through
    /// the camera; hit testing happens in the document's own coordinates, so a
    /// touch has to come back through exactly that. The conversion lives in
    /// the engine so the two cannot drift.
    public func documentPoint(
        surfaceWidth: Double,
        surfaceHeight: Double,
        x: Double,
        y: Double
    ) throws -> (x: Double, y: Double) {
        try withHandle { handle in
            var outX = x
            var outY = y
            try check(
                kineto_document_point(
                    handle,
                    surfaceWidth,
                    surfaceHeight,
                    x,
                    y,
                    &outX,
                    &outY
                )
            )
            return (outX, outY)
        }
    }

    /// The artboard background the surface clears to, as straight (not
    /// premultiplied) RGBA bytes. All zeros is transparent: no
    /// background, or a fully clear one — the same answer wasm and the vello
    /// surface give for the same file.
    public func backgroundColor() throws -> (r: UInt8, g: UInt8, b: UInt8, a: UInt8) {
        try withHandle { handle in
            var rgba: [UInt8] = [0, 0, 0, 0]
            try check(kineto_background_color(handle, &rgba))
            return (rgba[0], rgba[1], rgba[2], rgba[3])
        }
    }

    public enum PointerEvent {
        case down, up, enter, exit

        var raw: KinetoPointerEvent {
            switch self {
            case .down: return KinetoPointerEvent(rawValue: 0)
            case .up: return KinetoPointerEvent(rawValue: 1)
            case .enter: return KinetoPointerEvent(rawValue: 2)
            case .exit: return KinetoPointerEvent(rawValue: 3)
            }
        }
    }

    public func setTrigger(_ inputName: String, in stateMachineId: String) throws {
        try withHandle { handle in
            try stateMachineId.withCString { stateMachine in
                try inputName.withCString { input in
                    try check(kineto_set_trigger(handle, stateMachine, input))
                }
            }
        }
    }

    public func activeState(in stateMachineId: String) -> String? {
        guard let handle else {
            return nil
        }
        lock.lock()
        defer { lock.unlock() }
        return copyStateMachineString(stateMachineId, handle: handle, kineto_get_active_state)
    }

    public func activeTransition(in stateMachineId: String) -> String? {
        guard let handle else {
            return nil
        }
        lock.lock()
        defer { lock.unlock() }
        return copyStateMachineString(stateMachineId, handle: handle, kineto_get_active_transition)
    }

    /// How far the running transition is, `0...1`, and 0 without one. Throws for a
    /// state machine the document does not have.
    public func transitionProgress(in stateMachineId: String) throws -> Double {
        try withHandle { handle in
            try stateMachineId.withCString { stateMachine in
                var status = KinetoStatus_Ok
                let progress = kineto_get_transition_progress(handle, stateMachine, &status)
                try check(status)
                return progress
            }
        }
    }

    /// One state machine in the document (introspection).
    public struct MachineInfo: Equatable, Identifiable, Sendable {
        public let id: String
        public let name: String
    }

    /// One input a machine exposes.
    public struct InputInfo: Equatable, Identifiable, Sendable {
        public enum Kind: UInt8, Sendable {
            case bool = 0
            case trigger = 1
            case number = 2
        }

        public let id: String
        public let name: String
        public let kind: Kind
        public let defaultBool: Bool
        public let defaultNumber: Double
    }

    /// One animation clip.
    public struct ClipInfo: Equatable, Identifiable, Sendable {
        public let id: String
        public let name: String
        public let duration: Double
    }

    /// The document's state machines, in document order.
    public func stateMachines() -> [MachineInfo] {
        guard let joined = text(kineto_state_machines) else {
            return []
        }
        return Self.records(joined, fields: 2).map {
            MachineInfo(id: $0[0], name: $0[1])
        }
    }

    /// One machine's inputs. Empty when nothing carries `machineID`.
    public func inputs(in machineID: String) -> [InputInfo] {
        let joined = text { handle in
            machineID.withCString { kineto_machine_inputs(handle, $0) }
        }
        guard let joined else {
            return []
        }
        return Self.records(joined, fields: 5).compactMap { fields in
            guard
                let raw = UInt8(fields[2]),
                let kind = InputInfo.Kind(rawValue: raw)
            else {
                // A kind this build does not know is skipped rather than
                // guessed at: driving an input by the wrong rule is worse
                // than not offering it.
                return nil
            }
            return InputInfo(
                id: fields[0],
                name: fields[1],
                kind: kind,
                defaultBool: fields[3] == "1",
                defaultNumber: Double(fields[4]) ?? 0
            )
        }
    }

    /// The document's animation clips.
    public func clips() -> [ClipInfo] {
        guard let joined = text(kineto_animations) else {
            return []
        }
        return Self.records(joined, fields: 3).map {
            ClipInfo(id: $0[0], name: $0[1], duration: Double($0[2]) ?? 0)
        }
    }

    /// Splits the runtime's newline/tab record format, dropping any row that
    /// does not carry the expected field count — a malformed row is a bug to
    /// notice elsewhere, not something to half-render.
    private static func records(_ joined: String, fields: Int) -> [[String]] {
        guard !joined.isEmpty else {
            return []
        }
        return joined.split(separator: "\n").compactMap { line in
            let parts = line.split(
                separator: "\t",
                maxSplits: fields - 1,
                omittingEmptySubsequences: false
            ).map(String.init)
            return parts.count == fields ? parts : nil
        }
    }

    /// Starts or resumes the timeline. A new player is already playing.
    public func play() throws {
        try withHandle { handle in
            try check(kineto_play(handle))
        }
    }

    /// Whether the timeline is playing.
    public var isPlaying: Bool {
        guard let handle else {
            return false
        }
        lock.lock()
        defer { lock.unlock() }
        return kineto_is_playing(handle)
    }

    /// Pauses the timeline where it is. State machines go on.
    public func pause() throws {
        try withHandle { handle in
            try check(kineto_pause(handle))
        }
    }

    /// Makes `animationID` the active clip, rewound to its start.
    public func selectAnimation(_ animationID: String) throws {
        try withHandle { handle in
            try animationID.withCString { id in
                try check(kineto_select_animation(handle, id))
            }
        }
    }

    /// One audio file the document refers to.
    ///
    /// A `.kvk` names its audio and carries none of it, so this is what a host
    /// asks the user for.
    public struct AudioAssetInfo: Equatable, Identifiable, Sendable {
        public let id: String
        /// The file name the asset was imported from.
        public let fileName: String
        public let duration: Double
    }

    /// Every audio file this document needs, timeline and machine alike.
    public func audioAssets() -> [AudioAssetInfo] {
        guard let joined = text(kineto_audio_assets) else {
            return []
        }
        return Self.records(joined, fields: 3).map { fields in
            AudioAssetInfo(
                id: fields[0],
                fileName: fields[1],
                duration: Double(fields[2]) ?? 0
            )
        }
    }

    /// One audio clip that should be sounding right now, on the timeline.
    ///
    /// `sourcePosition` is the point *inside the file* that belongs at the
    /// current playhead, so a host can start there and stay in step.
    public struct ActiveAudioClip: Equatable, Identifiable, Sendable {
        public var id: String { trackID }
        public let trackID: String
        public let assetID: String
        /// The file the clip was imported from, which is how a host matches it
        /// against its own bundle.
        public let fileName: String
        public let sourcePosition: Double
        public let volume: Double
    }

    /// The timeline audio that should be sounding at the current playhead.
    ///
    /// Poll it after each `advance`. Empty means silence, which is also the
    /// answer while paused somewhere no clip covers.
    public func activeAudioClips() -> [ActiveAudioClip] {
        guard let joined = text(kineto_active_audio_clips) else {
            return []
        }
        return Self.records(joined, fields: 5).compactMap { fields in
            guard
                let position = Double(fields[3]),
                let volume = Double(fields[4])
            else {
                return nil
            }
            return ActiveAudioClip(
                trackID: fields[0],
                assetID: fields[1],
                fileName: fields[2],
                sourcePosition: position,
                volume: volume
            )
        }
    }

    /// One sound a state machine can fire.
    ///
    /// A `.kvk` carries no audio bytes: it names the sound, and the app ships
    /// the file. `sourceName` is the file the sound was authored against, when
    /// the author recorded one.
    public struct AudioEvent: Equatable, Sendable {
        public let id: String
        public let name: String
        public let sourceName: String?
    }

    /// The sounds fired since the last call, in the order they fired.
    ///
    /// Call it after `advance` and after `pointerEvent`, and play whatever
    /// your app ships for each id. Draining, so a per-frame caller is never
    /// handed the same firing twice; never de-duplicated, because the same
    /// sound twice is two firings — which is what a double-tap is.
    public func takeFiredAudioEvents() -> [String] {
        guard let joined = text({ kineto_take_fired_audio_events($0, nil) }) else {
            return []
        }
        return joined.split(separator: "\n").map(String.init)
    }

    /// Every sound the document names, so a firing can be mapped onto the
    /// app's own audio.
    public func audioEvents() -> [AudioEvent] {
        guard let records = text(kineto_audio_events) else {
            return []
        }
        // `id\tname\tsourceName`, with an empty third field when the sound
        // carries no breadcrumb.
        return Self.records(records, fields: 3).map { fields in
            AudioEvent(
                id: fields[0],
                name: fields[1],
                sourceName: fields[2].isEmpty ? nil : fields[2]
            )
        }
    }

    public func hitTestDocumentPoint(_ point: CGPoint) -> String? {
        guard let handle else {
            return nil
        }
        lock.lock()
        defer { lock.unlock() }
        let required = kineto_hit_test_document_point(handle, Double(point.x), Double(point.y), nil, 0)
        guard required > 1 else {
            return nil
        }
        var buffer = [CChar](repeating: 0, count: Int(required))
        let copied = kineto_hit_test_document_point(
            handle,
            Double(point.x),
            Double(point.y),
            &buffer,
            UInt(buffer.count)
        )
        guard copied == required else {
            return nil
        }
        return String(cString: buffer)
    }

    fileprivate func render(on surface: UnsafeMutableRawPointer) throws {
        try withHandle { handle in
            try check(kineto_render(handle, surface))
        }
    }

    /// The engine's answer, copied before another call can replace it.
    private func text(_ call: (OpaquePointer) -> UnsafePointer<CChar>?) -> String? {
        guard let handle else {
            return nil
        }
        lock.lock()
        defer { lock.unlock() }
        return call(handle).map(String.init(cString:))
    }

    private func withHandle<T>(_ body: (OpaquePointer) throws -> T) throws -> T {
        guard let handle else {
            throw KinetoRuntimeError.operationFailed(.nullPointer, "Player has been destroyed")
        }
        lock.lock()
        defer { lock.unlock() }
        return try body(handle)
    }

    private func check(_ status: KinetoStatus) throws {
        guard isOk(status) else {
            throw KinetoRuntimeError.operationFailed(.init(status), lastErrorMessage())
        }
    }

    private func lastErrorMessage() -> String {
        guard let handle, let message = kineto_last_error_message(handle) else {
            return ""
        }
        return String(cString: message)
    }

    private func copyStateMachineString(
        _ stateMachineId: String,
        handle: OpaquePointer,
        _ copy: (OpaquePointer?, UnsafePointer<CChar>?, UnsafeMutablePointer<CChar>?, UInt) -> UInt
    ) -> String? {
        stateMachineId.withCString { stateMachine in
            let required = copy(handle, stateMachine, nil, 0)
            guard required > 1 else {
                return nil
            }
            var buffer = [CChar](repeating: 0, count: Int(required))
            let copied = copy(handle, stateMachine, &buffer, UInt(buffer.count))
            guard copied == required else {
                return nil
            }
            return String(cString: buffer)
        }
    }
}

/// Plays a ``KinetoPlayer`` full view and delivers touch, pointer and pencil to it.
public final class KinetoPlayerViewController: UIViewController {
    public let player: KinetoPlayer

    /// Whether this controller moves the player on every frame.
    ///
    /// False freezes everything, state machines included, whatever
    /// ``KinetoPlayer/play()`` says: use it to hold a frame, or to call
    /// ``KinetoPlayer/advance(_:)`` yourself. To start with only the timeline
    /// standing still, call ``KinetoPlayer/pause()`` and leave this true.
    public var isPlaybackEnabled: Bool {
        didSet {
            if !isPlaybackEnabled {
                timelineAudio?.pauseAll()
            }
        }
    }

    /// Called after every frame that was drawn, on the main thread.
    public var onFrame: (() -> Void)?

    /// Called when drawing or advancing starts to fail, and when the reason
    /// changes: show a still image instead, for example.
    public var onError: ((Error) -> Void)?

    /// Whether a failure is also written over the artwork. Turn it off to show
    /// your own fallback from ``onError``.
    public var showsErrors = true {
        didSet {
            errorLabel.isHidden = !showsErrors || lastError == nil
        }
    }

    /// Why nothing is drawn, or nil while all is well.
    public private(set) var lastError: String?

    /// Plays the timeline's soundtrack: the selected clip's and that of every clip
    /// an active state plays. Optional, like ``audio``.
    public var timelineAudio: KinetoTimelineAudio? {
        didSet {
            if timelineAudio !== oldValue {
                oldValue?.pauseAll()
            }
        }
    }

    /// Plays the sounds the machine fires.
    ///
    /// Optional, and nil by default: a `.kvk` carries no audio files, so a
    /// host that ships none has nothing to play. Set one and every frame
    /// pumps it — including the pointer events this controller does not
    /// deliver itself, as long as the host pumps after those too.
    public var audio: KinetoAudioDirector?

    private var renderSurface: UnsafeMutableRawPointer?
    private var displayLink: CADisplayLink?
    private let errorLabel = UILabel()
    private var surfaceError: KinetoRuntimeError?
    private var isPreparingSurface = false
    private var lastTimestamp: CFTimeInterval?

    public init(player: KinetoPlayer, autoplay: Bool = true) {
        self.player = player
        self.isPlaybackEnabled = autoplay
        super.init(nibName: nil, bundle: nil)
    }

    public required init?(coder: NSCoder) {
        nil
    }

    deinit {
        stopDisplayLink()
        if let renderSurface {
            kineto_surface_destroy(renderSurface)
        }
    }

    public override func loadView() {
        view = KinetoMetalView()
    }

    public override func viewDidLoad() {
        super.viewDidLoad()
        configureErrorLabel()
        // iPadOS pointer (mouse, trackpad) and Apple Pencil hover: a move with
        // nothing pressed, so Pointer Enter/Exit fire without a tap.
        view.addGestureRecognizer(
            UIHoverGestureRecognizer(target: self, action: #selector(hovered(_:)))
        )
    }

    public override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        surfaceError = nil
        ensureSurface()
        startDisplayLink()
    }

    public override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        stopDisplayLink()
        // The machine stops advancing, so its sounds stop too — the same rule
        // the editor follows when you leave the Logic tab.
        audio?.stopAll()
        timelineAudio?.pauseAll()
    }

    public override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        ensureSurface()
    }

    // MARK: - Touch

    /// Called with how many listeners a touch fired, so a host can log or react. Optional: the machine drives itself either way.
    public var onPointerEvent: ((KinetoPlayer.PointerEvent, Int) -> Void)?

    /// Whether a touch or click is down, so a hover ending under a press is
    /// not read as the pointer leaving.
    private var isTouchDown = false

    public override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        super.touchesBegan(touches, with: event)
        isTouchDown = true
        deliver(.down, touches)
    }

    public override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        super.touchesMoved(touches, with: event)
        guard let touch = touches.first else {
            return
        }
        // A drag drives, and fires Enter/Exit as it crosses a subject's edge.
        moved(to: touch.location(in: view))
    }

    public override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        super.touchesEnded(touches, with: event)
        release(touches)
    }

    public override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        super.touchesCancelled(touches, with: event)
        // A cancelled touch is an "up" as far as the machine is concerned:
        // leaving a pointer-down listener latched would strand the state.
        release(touches)
    }

    private func release(_ touches: Set<UITouch>) {
        isTouchDown = false
        deliver(.up, touches)
        // A lifted finger is no longer over anything: end the hover so an
        // Enter effect does not stick. A pointer click (mouse, trackpad) is
        // still over what it released on; the hover recognizer goes on
        // tracking it.
        if touches.first?.type != .indirectPointer {
            deliver(.exit, touches)
        }
    }

    @objc private func hovered(_ recognizer: UIHoverGestureRecognizer) {
        handleHover(recognizer.state, at: recognizer.location(in: view))
    }

    /// The hover recognizer's work, apart so tests can drive it.
    func handleHover(_ state: UIGestureRecognizer.State, at location: CGPoint) {
        switch state {
        case .began, .changed:
            moved(to: location)
        case .ended, .cancelled, .failed:
            if !isTouchDown {
                deliver(.exit, at: location)
            }
        default:
            break
        }
    }

    private func moved(to location: CGPoint) {
        guard let point = documentPoint(of: location) else {
            return
        }
        try? player.pointerMoved(x: point.x, y: point.y)
        // An Enter or Exit listener may have fired a sound.
        audio?.pump(player)
    }

    /// A touch, in the document's own coordinates.
    ///
    /// Two conversions, and the second one is easy to forget: view space to
    /// drawable pixels through the layer's contents scale, then drawable to
    /// document through the fit the renderer applies. That second step landed
    /// when the surface started fitting the document into the drawable
    /// — until then a drawable pixel *was* a document unit, and
    /// this multiplied by the scale and stopped. Every touch has been landing
    /// where the artwork is not ever since, which reads as "the target does
    /// not react".
    private func documentPoint(of point: CGPoint) -> (x: Double, y: Double)? {
        let scale = (view as? KinetoMetalView)?.metalLayer.contentsScale
            ?? view.window?.screen.scale
            ?? 1
        let drawable = (view as? KinetoMetalView)?.metalLayer.drawableSize
            ?? CGSize(
                width: view.bounds.width * scale,
                height: view.bounds.height * scale
            )
        return try? player.documentPoint(
            surfaceWidth: Double(drawable.width),
            surfaceHeight: Double(drawable.height),
            x: Double(point.x) * scale,
            y: Double(point.y) * scale
        )
    }

    /// Hands a touch to the runtime in document coordinates.
    private func deliver(_ event: KinetoPlayer.PointerEvent, _ touches: Set<UITouch>) {
        guard let touch = touches.first else {
            return
        }
        deliver(event, at: touch.location(in: view))
    }

    private func deliver(_ event: KinetoPlayer.PointerEvent, at location: CGPoint) {
        guard let point = documentPoint(of: location) else {
            return
        }
        do {
            let fired = try player.pointerEvent(event, x: point.x, y: point.y)
            // A listener may have fired a sound, and a firing outside a tick
            // reaches the host only if something asks.
            if let audio {
                audio.pump(player)
            }
            onPointerEvent?(event, fired)
        } catch {
            onPointerEvent?(event, 0)
        }
    }

    public func renderFrame(deltaTime: TimeInterval = 0) throws {
        if isPlaybackEnabled {
            try player.advance(deltaTime)
            // After the advance, so a sound is never heard for a transition
            // this frame did not actually take.
            if let audio {
                audio.pump(player)
                audio.collectFinished()
            }
            timelineAudio?.sync(player.activeAudioClips())
        }
        guard let renderSurface else {
            throw KinetoRuntimeError.invalidSurface
        }
        try player.render(on: renderSurface)
    }

    /// Fits the surface to the view, making it first when there is none.
    ///
    /// A surface that could not be made is tried again when the view next
    /// appears, not on every layout.
    private func ensureSurface() {
        guard let metalView = view as? KinetoMetalView else {
            return
        }
        let (width, height) = metalView.metalLayer.fit(
            metalView.bounds.size,
            scale: metalView.window?.screen.scale ?? UIScreen.main.scale
        )
        if let renderSurface {
            let status = kineto_surface_resize(renderSurface, width, height)
            if !isOk(status) {
                report(.operationFailed(.init(status), surfaceLastErrorMessage()))
            }
            return
        }
        guard !isPreparingSurface, surfaceError == nil else {
            return
        }
        isPreparingSurface = true
        KinetoGPU.prepare { [weak self] in
            self?.isPreparingSurface = false
            self?.createSurface()
        }
    }

    private func createSurface() {
        guard renderSurface == nil, let metalView = view as? KinetoMetalView else {
            return
        }
        // Measured again: the view may have been laid out while the GPU was set up.
        let (width, height) = metalView.metalLayer.fit(
            metalView.bounds.size,
            scale: metalView.window?.screen.scale ?? UIScreen.main.scale
        )
        var status = KinetoStatus_Ok
        let layer = Unmanaged.passUnretained(metalView.metalLayer).toOpaque()
        renderSurface = kineto_surface_create_from_ca_metal_layer(layer, width, height, &status)
        if !isOk(status) {
            renderSurface = nil
            let error = KinetoRuntimeError.operationFailed(.init(status), surfaceLastErrorMessage())
            surfaceError = error
            report(error)
        } else {
            surfaceError = nil
            clearError()
        }
    }

    private func startDisplayLink() {
        guard displayLink == nil else {
            return
        }
        let displayLink = CADisplayLink(target: self, selector: #selector(displayLinkDidTick(_:)))
        displayLink.add(to: .main, forMode: .common)
        self.displayLink = displayLink
    }

    private func stopDisplayLink() {
        displayLink?.invalidate()
        displayLink = nil
        lastTimestamp = nil
    }

    @objc private func displayLinkDidTick(_ link: CADisplayLink) {
        guard !isPreparingSurface else {
            // Nothing can be drawn yet; the animation starts when it can.
            return
        }
        let delta = KinetoFrameClock.delta(from: lastTimestamp, to: link.timestamp)
        lastTimestamp = link.timestamp
        do {
            try renderFrame(deltaTime: delta)
            clearError()
            onFrame?()
        } catch KinetoRuntimeError.invalidSurface {
            report(surfaceError ?? .invalidSurface)
        } catch {
            report(error)
        }
    }

    private func configureErrorLabel() {
        errorLabel.translatesAutoresizingMaskIntoConstraints = false
        errorLabel.numberOfLines = 0
        errorLabel.textAlignment = .center
        errorLabel.font = .preferredFont(forTextStyle: .footnote)
        errorLabel.textColor = .secondaryLabel
        errorLabel.backgroundColor = UIColor.systemBackground.withAlphaComponent(0.92)
        errorLabel.isHidden = true
        view.addSubview(errorLabel)
        NSLayoutConstraint.activate([
            errorLabel.leadingAnchor.constraint(equalTo: view.layoutMarginsGuide.leadingAnchor),
            errorLabel.trailingAnchor.constraint(equalTo: view.layoutMarginsGuide.trailingAnchor),
            errorLabel.centerYAnchor.constraint(equalTo: view.centerYAnchor),
        ])
    }

    /// Tells the host once per reason, not once per frame.
    private func report(_ error: Error) {
        let message = String(describing: error)
        guard message != lastError else {
            return
        }
        lastError = message
        errorLabel.text = "Kineto renderer unavailable\n\(message)"
        errorLabel.isHidden = !showsErrors
        onError?(error)
    }

    private func report(_ error: KinetoRuntimeError) {
        report(error as Error)
    }

    private func clearError() {
        guard lastError != nil else {
            return
        }
        lastError = nil
        errorLabel.isHidden = true
    }

    private func surfaceLastErrorMessage() -> String {
        guard let message = kineto_surface_last_error_message() else {
            return ""
        }
        return String(cString: message)
    }
}

/// The GPU every view shares, set up once per process.
///
/// That takes long enough to freeze an app, so it happens off the main thread.
/// Call from the main thread.
enum KinetoGPU {
    private static let queue = DispatchQueue(label: "app.kineto.runtime.gpu", qos: .userInitiated)
    private static var isReady = false

    /// Calls back on the main thread when the slow part is over, at once when it
    /// was before. Creating the surface is what tells whether the GPU will do:
    /// some only answer to one.
    static func prepare(_ completion: @escaping () -> Void) {
        if isReady {
            completion()
            return
        }
        queue.async {
            let isPrepared = isOk(kineto_gpu_prepare())
            DispatchQueue.main.async {
                isReady = isReady || isPrepared
                completion()
            }
        }
    }
}

/// Time between frames, as the player sees it.
enum KinetoFrameClock {
    /// The longest step a frame takes, the same as on Android. A display link
    /// stands still while the app is in the background; without a limit the
    /// animation would jump ahead by all that time on return.
    static let longestStep: CFTimeInterval = 0.05

    static func delta(from last: CFTimeInterval?, to now: CFTimeInterval) -> CFTimeInterval {
        guard let last else {
            return 0
        }
        return min(max(now - last, 0), longestStep)
    }
}

extension CAMetalLayer {
    /// Sizes the layer in pixels and returns that size. Writes only what changed:
    /// a layer that is configured again gives up its drawables.
    func fit(_ size: CGSize, scale: CGFloat) -> (width: UInt32, height: UInt32) {
        let width = max(1, UInt32((size.width * scale).rounded()))
        let height = max(1, UInt32((size.height * scale).rounded()))
        let drawable = CGSize(width: CGFloat(width), height: CGFloat(height))
        if device == nil {
            device = MTLCreateSystemDefaultDevice()
        }
        if pixelFormat != .bgra8Unorm {
            pixelFormat = .bgra8Unorm
        }
        if framebufferOnly {
            framebufferOnly = false
        }
        if contentsScale != scale {
            contentsScale = scale
        }
        if drawableSize != drawable {
            drawableSize = drawable
        }
        return (width, height)
    }
}

private final class KinetoMetalView: UIView {
    override class var layerClass: AnyClass {
        CAMetalLayer.self
    }

    var metalLayer: CAMetalLayer {
        layer as! CAMetalLayer
    }
}

private func isOk(_ status: KinetoStatus) -> Bool {
    status.rawValue == KinetoStatus_Ok.rawValue
}
