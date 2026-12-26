import KinetoRuntime
import SwiftUI

/// Plays every document of the shared example gallery, with a control for each
/// state machine input and a log of states, listeners and sounds.
struct ContentView: View {
    @StateObject private var model = GalleryModel()

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                picker
                if let scene = model.scene {
                    KinetoPlayerView(scene: scene, model: model)
                        .aspectRatio(4 / 3, contentMode: .fit)
                        // A new document needs a new controller: it owns its player.
                        .id(scene.id)
                }
                details
            }
            .navigationTitle("Kineto gallery")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                Button(model.isPlaying ? "Pause" : "Play", action: model.togglePlayback)
                    .disabled(model.scene == nil)
            }
        }
        .task { model.loadCatalogue() }
        // The runtime has no state callback, so the page asks for the state.
        .onReceive(Timer.publish(every: 0.1, on: .main, in: .common).autoconnect()) { _ in
            model.readStates()
        }
    }

    private var picker: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack {
                ForEach(model.documents) { document in
                    Button(document.title) { model.open(document) }
                        .buttonStyle(.bordered)
                        .tint(document.id == model.current?.id ? .accentColor : .secondary)
                }
            }
            .padding(.horizontal)
            .padding(.vertical, 8)
        }
    }

    private var details: some View {
        List {
            if let error = model.error {
                Text(error).foregroundStyle(.red)
            }
            if let current = model.current {
                Section(current.covers) { Text(current.hint) }
            }
            if let scene = model.scene, !scene.inputs.isEmpty {
                Section("Inputs") {
                    ForEach(scene.inputs) { InputControl(input: $0, model: model) }
                }
                // Fresh controls, so none keeps the previous document's value.
                .id(scene.id)
            }
            Section("Log") {
                Text(model.log.joined(separator: "\n"))
                    .font(.caption.monospaced())
            }
        }
    }
}

/// One entry of `gallery/gallery.json`, shared by every platform.
struct GalleryDocument: Decodable, Identifiable {
    let file: String
    let title: String
    let covers: String
    let hint: String

    var id: String { file }

    private enum CodingKeys: String, CodingKey {
        case file, title, covers
        case hint = "try"
    }
}

/// An input together with the machine that owns it.
struct SceneInput: Identifiable {
    let machineID: String
    let info: KinetoPlayer.InputInfo

    var id: String { "\(machineID)/\(info.id)" }
}

struct GalleryScene: Identifiable {
    let id = UUID()
    let player: KinetoPlayer
    let machines: [KinetoPlayer.MachineInfo]
    let inputs: [SceneInput]
    let audio: KinetoAudioDirector
    let timelineAudio: KinetoTimelineAudio
}

@MainActor
final class GalleryModel: ObservableObject {
    @Published private(set) var documents: [GalleryDocument] = []
    @Published private(set) var current: GalleryDocument?
    @Published private(set) var scene: GalleryScene?
    @Published private(set) var isPlaying = true
    @Published private(set) var log: [String] = []
    @Published private(set) var error: String?

    private var states: [String: String] = [:]

    func loadCatalogue() {
        guard documents.isEmpty else { return }
        attempt {
            let data = try Data(contentsOf: Self.resource("gallery/gallery.json"))
            documents = try JSONDecoder().decode([GalleryDocument].self, from: data)
        }
        // `-file button.kvk` as a launch argument opens that document first.
        let asked = UserDefaults.standard.string(forKey: "file")
        if let first = documents.first(where: { $0.file == asked }) ?? documents.first {
            open(first)
        }
    }

    func open(_ document: GalleryDocument) {
        current = document
        scene?.audio.stopAll()
        scene?.timelineAudio.stopAll()
        scene = nil
        states = [:]
        log = []
        isPlaying = true
        attempt {
            let player = try KinetoPlayer(contentsOf: Self.resource("gallery/\(document.file)"))
            let machines = player.stateMachines()
            let audio = sounds(for: player)
            scene = GalleryScene(
                player: player,
                machines: machines,
                inputs: machines.flatMap { machine in
                    player.inputs(in: machine.id).map { SceneInput(machineID: machine.id, info: $0) }
                },
                audio: audio,
                timelineAudio: KinetoTimelineAudio(library: audio.library)
            )
        }
    }

    func togglePlayback() {
        guard let player = scene?.player else { return }
        attempt {
            if isPlaying { try player.pause() } else { try player.play() }
            isPlaying.toggle()
        }
    }

    func write(_ change: (KinetoPlayer) throws -> Void) {
        guard let player = scene?.player else { return }
        attempt { try change(player) }
    }

    func readStates() {
        guard let scene else { return }
        for machine in scene.machines {
            let state = scene.player.activeState(in: machine.id) ?? "none"
            guard states[machine.id] != state else { continue }
            states[machine.id] = state
            addLog("state \(state)")
        }
    }

    func addLog(_ line: String) {
        log = Array(([line] + log).prefix(30))
    }

    /// A `.kvk` names its sounds and carries none: match them to the app's files.
    private func sounds(for player: KinetoPlayer) -> KinetoAudioDirector {
        var library = KinetoAudioLibrary()
        let files = player.audioEvents().compactMap(\.sourceName) + player.audioAssets().map(\.fileName)
        for file in Set(files) {
            let url = Self.resource("sounds/\(file)")
            if FileManager.default.fileExists(atPath: url.path) {
                library.bind(sourceName: file, to: url)
            }
        }
        let director = KinetoAudioDirector(player: player, library: library)
        director.onPlay = { [weak self] event in self?.addLog("sound \(event.sourceName ?? event.name)") }
        director.onMiss = { [weak self] miss in self?.addLog("no sound: \(miss)") }
        return director
    }

    private func attempt(_ work: () throws -> Void) {
        do {
            try work()
            error = nil
        } catch {
            self.error = String(describing: error)
        }
    }

    private static func resource(_ path: String) -> URL {
        Bundle.main.bundleURL.appendingPathComponent(path)
    }
}

private struct InputControl: View {
    let input: SceneInput
    let model: GalleryModel

    @State private var isOn: Bool
    @State private var number: Double

    init(input: SceneInput, model: GalleryModel) {
        self.input = input
        self.model = model
        _isOn = State(initialValue: input.info.defaultBool)
        _number = State(initialValue: input.info.defaultNumber)
    }

    var body: some View {
        switch input.info.kind {
        case .bool:
            Toggle(input.info.name, isOn: $isOn)
                .onChange(of: isOn) { _, value in
                    model.write { try $0.setBool(value, input: input.info.name, in: input.machineID) }
                }
        case .number:
            LabeledContent(input.info.name) {
                // The gallery's numbers all run from -1 or 0 to 1.
                Slider(value: $number, in: -1...1)
                Text(number, format: .number.precision(.fractionLength(2)))
                    .monospacedDigit()
            }
            .onChange(of: number) { _, value in
                model.write { try $0.setNumber(value, input: input.info.name, in: input.machineID) }
            }
        case .trigger:
            Button(input.info.name) {
                model.write { try $0.setTrigger(input.info.name, in: input.machineID) }
            }
        }
    }
}

/// SwiftUI wrapper around the runtime's Metal view controller.
private struct KinetoPlayerView: UIViewControllerRepresentable {
    let scene: GalleryScene
    let model: GalleryModel

    func makeUIViewController(context: Context) -> KinetoPlayerViewController {
        let controller = KinetoPlayerViewController(player: scene.player)
        controller.audio = scene.audio
        controller.timelineAudio = scene.timelineAudio
        controller.onError = { [weak model] error in model?.addLog("error: \(error)") }
        controller.onPointerEvent = { [weak model] event, fired in
            guard fired > 0 else { return }
            model?.addLog("\(event): \(fired) listener(s)")
        }
        return controller
    }

    func updateUIViewController(_ controller: KinetoPlayerViewController, context: Context) {}
}
