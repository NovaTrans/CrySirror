// SPDX-License-Identifier: MPL-2.0
import SwiftUI
import Combine
import UniformTypeIdentifiers
import CryptoKit
import QuartzCore

func nativeJSON(_ pointer: UnsafeMutablePointer<CChar>?) -> [String: Any] {
    guard let pointer else { return ["error": "Native host returned no response"] }
    defer { crysirror_string_free(pointer) }
    let data = Data(String(cString: pointer).utf8)
    return (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? ["error": "Invalid native response"]
}
func jsonText(_ value: [String: Any]) -> String {
    String(data: try! JSONSerialization.data(withJSONObject: value), encoding: .utf8)!
}
struct ViewBinding { var session: UInt64 = 0; var generation: UInt64 = 0 }
final class Player: ObservableObject {
    let library = GameLibrary()
    #if os(iOS)
    lazy var controllers = MobileControllers(player: self)
    @Published var trackpad = false
    @Published var gameMenus = GameMenus.empty
    private var pointerKey = ""
    func switchPointer() {
        trackpad.toggle()
        UserDefaults.standard.set(trackpad, forKey: pointerKey)
    }
    #endif
    @Published var source: URL?
    @Published var engine = ""
    @Published var encodings: [String] = []
    @Published var nls = "auto"
    @Published var message = "Choose a game folder."
    @Published var probing = false
    @Published var playing = false
    var session: UInt64 = 0
    var surfaceGeneration: UInt64 = 0
    var scoped = false
    var paused = true
    private var probeGeneration: UInt64 = 0
    func select(_ url: URL, autoplay: Bool = false) {
        stop()
        if scoped { source?.stopAccessingSecurityScopedResource() }
        source = url; scoped = url.startAccessingSecurityScopedResource()
        #if os(iOS)
        pointerKey = "touch.mouse." + SHA256.hash(data: Data(url.path.utf8)).map {String(format:"%02x",$0)}.joined()
        trackpad = UserDefaults.standard.bool(forKey: pointerKey)
        #endif
        probeGeneration &+= 1
        let generation = probeGeneration
        probing = true; message = "Detecting engine…"; nls = "auto"
        let probeScoped = url.startAccessingSecurityScopedResource()
        DispatchQueue.global(qos: .userInitiated).async {
            defer { if probeScoped { url.stopAccessingSecurityScopedResource() } }
            let result = url.path.withCString { nativeJSON(crysirror_probe($0)) }
            DispatchQueue.main.async {
                guard self.source == url && self.probeGeneration == generation else { return }
                self.probing = false
                if let error = result["error"] as? String { self.message = error; self.engine = ""; return }
                self.engine = result["engine"] as? String ?? ""
                self.encodings = result["nls_options"] as? [String] ?? []
                self.message = result["title"] as? String ?? url.lastPathComponent
                do { try self.library.remember(url, title: self.message, engine: self.engine) }
                catch { self.message += " — Could not save library access: \(error.localizedDescription)" }
                if autoplay { self.playing = true }
            }
        }
    }
    func bind(layer: CAMetalLayer, size: CGSize, previous: ViewBinding) -> ViewBinding {
        guard playing, let source, size.width > 0, size.height > 0 else { return previous }
        if previous.generation != 0 {
            if previous.session == session && previous.generation == surfaceGeneration {
                command(["op":"resize", "width":Int(size.width), "height":Int(size.height)])
            }
            return previous
        }
        let pointer = Unmanaged.passUnretained(layer).toOpaque()
        let result: [String: Any]
        if session == 0 {
            let identity = SHA256.hash(data: Data(source.path.utf8)).map { String(format: "%02x", $0) }.joined()
            let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            let save = support.appendingPathComponent("CrySirror/Saves/\(identity)")
            let request = jsonText(["game": source.path, "state_dir": save.path, "nls": nls])
            result = request.withCString { nativeJSON(crysirror_start($0, pointer, UInt32(size.width), UInt32(size.height))) }
            session = (result["session"] as? NSNumber)?.uint64Value ?? 0
            command(["op":"pause", "paused": paused])
        } else {
            result = nativeJSON(crysirror_attach(session, pointer, UInt32(size.width), UInt32(size.height)))
        }
        if let error = result["error"] as? String { message = error; return ViewBinding() }
        message = "Loading…"
        surfaceGeneration = (result["surface_generation"] as? NSNumber)?.uint64Value ?? 0
        return ViewBinding(session: session, generation: surfaceGeneration)
    }
    func detach(_ binding: ViewBinding) {
        guard binding.session != 0, binding.session == session, binding.generation != 0 else {return}
        let result = nativeJSON(crysirror_detach(binding.session, binding.generation))
        if let error = result["error"] as? String {message = error}
    }
    #if os(macOS)
    func desktopSettings(_ op: String, x: Double = 0, y: Double = 0, down: UInt64 = 0) {
        let result = op.withCString { nativeJSON(crysirror_desktop_settings(session, $0, x, y, down)) }
        if let error = result["error"] as? String { message = error }
    }
    #endif
    func input(_ value: [String: Any], binding: ViewBinding) {
        guard binding.session == session, binding.generation != 0, binding.generation == surfaceGeneration else {return}
        #if os(macOS)
        if value["op"] as? String == "input" {
            desktopSettings("input", x: (value["x"] as? NSNumber)?.doubleValue ?? 0,
                            y: (value["y"] as? NSNumber)?.doubleValue ?? 0,
                            down: (value["down"] as? NSNumber)?.uint64Value ?? 0)
        } else { command(value) }
        #else
        command(value)
        #endif
    }
    func setPaused(_ value: Bool) {
        paused = value
        #if os(macOS)
        desktopSettings("reset")
        #else
        controllers.setActive(!value)
        #endif
        command(["op":"pause", "paused": value])
    }
    @discardableResult func command(_ value: [String: Any]) -> [String: Any] {
        #if os(iOS)
        if value["op"] as? String == "input" {
            return controllers.request("pointer", ["x":value["x"] ?? 0, "y":value["y"] ?? 0, "down":value["down"] ?? 0])
        }
        if controllers.visible && ["text", "backspace"].contains(value["op"] as? String ?? "") {return [:]}
        #endif
        guard session != 0 else { return [:] }
        return jsonText(value).withCString { nativeJSON(crysirror_command(session, $0)) }
    }
    func poll() {
        let result = command(["op": "status"])
        switch result["phase"] as? String {
        case "failed": message = result["message"] as? String ?? "Session failed"
        case "running":
            message = ""
            #if os(iOS)
            let snapshot = command(["op":"menu_state", "revision":gameMenus.revision])
            if snapshot["bars"] != nil,
               let data = try? JSONSerialization.data(withJSONObject: snapshot),
               let menus = try? JSONDecoder().decode(GameMenus.self, from: data) {
                gameMenus = menus
            }
            #endif
        case "waiting_surface": message = result["message"] as? String ?? "Waiting for display…"
        case "paused": message = "Paused"
        case "stopped": stop()
        default: break
        }
    }
    func stop() {
        #if os(iOS)
        gameMenus = .empty
        controllers.request("reset")
        #endif
        probeGeneration &+= 1
        let old = session; session = 0; surfaceGeneration = 0
        if old != 0 { crysirror_destroy(old) }
        playing = false
    }
    deinit { if session != 0 { crysirror_destroy(session) }; if scoped { source?.stopAccessingSecurityScopedResource() } }
}
@main struct CrySirrorApp: App {
    @StateObject private var player = Player()
    @State private var importer = false
    @State private var mobileSettings = false
    #if os(iOS)
    @AppStorage("touch.gamepad") private var showPad = false
    @AppStorage("touch.edgeMenu") private var showEdgeMenu = true

    private var useSystemMenu: Bool {
        if #available(iOS 26, *) { return UIDevice.current.userInterfaceIdiom == .pad }
        return false
    }

    @ViewBuilder private var playActions: some View {
        Section {
            Button { player.switchPointer() } label: {
                Label(player.trackpad ? "Use Direct Touch" : "Use Trackpad",
                      systemImage: player.trackpad ? "hand.tap" : "hand.draw")
            }
            .accessibilityHint("Slide to move. Tap to click. Hold to drag. Two fingers tap for right click or slide to scroll.")
            Toggle(isOn: $showPad) {
                Label("Virtual Gamepad", systemImage: "gamecontroller")
            }
            Button {
                player.controllers.show()
                mobileSettings = true
            } label: {
                Label("Input Settings", systemImage: "slider.horizontal.3")
            }
        }
        Section {
            if !player.gameMenus.hasCommands {
                Button {
                    player.command(["op":"input","down":1 << 17])
                    player.command(["op":"input","down":0])
                } label: { Label("Game Menu", systemImage:"line.3.horizontal") }
            }
            Button { player.stop() } label: { Label("Library", systemImage: "square.grid.2x2") }
            Button(role: .destructive) {
                player.command(["op":"close"])
            } label: { Label("Close Game", systemImage:"power") }
        }
    }

    #endif
    @Environment(\.scenePhase) private var phase
    let clock = Timer.publish(every: 0.25, on: .main, in: .common).autoconnect()
    #if os(macOS)
    let inputClock = Timer.publish(every: 1.0 / 60.0, on: .main, in: .common).autoconnect()
    #endif
    var body: some Scene {
        WindowGroup {
            VStack(spacing: 12) {
                if player.playing {
                    Group {
                        #if os(iOS)
                        NativePlayer(player: player, showPad: showPad, trackpad: player.trackpad, settingsVisible: mobileSettings)
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                            .ignoresSafeArea(.container)
                            .overlay {
                                if !useSystemMenu || showEdgeMenu {
                                    PlayControlDock(player: player, showPad: $showPad, settings: $mobileSettings)
                                }
                            }
                            .statusBarHidden(!useSystemMenu)
                            .persistentSystemOverlays(useSystemMenu ? .automatic : .hidden)
                        #else
                        NativePlayer(player: player)
                        #endif
                    }
                        .overlay(alignment: .topLeading) {
                            if !player.message.isEmpty { Text(player.message).padding().background(.black.opacity(0.8)).foregroundColor(.white).allowsHitTesting(false) }
                        }
                    #if os(macOS)
                    HStack {
                        Button("Menu") {
                            player.desktopSettings("input", down: 1 << 17)
                            player.desktopSettings("input")
                        }
                        Spacer()
                        Button("Close game") { player.command(["op":"close"]) }
                        Button("Library") { player.stop() }
                    }.padding(.horizontal)
                    #endif
                } else {
                    ScrollView {
                    VStack(spacing: 12) {
                    CoverLibrary(library: player.library) { game, autoplay in
                        do { player.select(try player.library.resolve(game), autoplay: autoplay) }
                        catch { player.message = "This folder is no longer available. Choose it again to renew access." }
                    }
                    #if os(iOS)
                    Button("Settings") { player.controllers.show(); mobileSettings = true }
                    #endif
                    Text("CrySirror").font(.largeTitle)
                    Text(player.message).textSelection(.enabled).frame(maxWidth: 560)
                    if !player.engine.isEmpty { Text(player.engine).foregroundStyle(.secondary) }
                    if !player.encodings.isEmpty {
                        Picker("Text encoding", selection: $player.nls) {
                            Text("Automatic").tag("auto")
                            ForEach(player.encodings, id: \.self) { Text($0.uppercased()).tag($0) }
                        }.frame(maxWidth: 320)
                    }
                    HStack {
                        Button("Choose game folder…") { importer = true }.disabled(player.probing)
                        Button("Play") { player.playing = true }.disabled(player.probing || player.engine.isEmpty)
                    }
                    }.frame(maxWidth: .infinity)
                    }
                }
            }
            .padding(player.playing ? 0 : 24)
            .frame(minWidth: 320, minHeight: 240)
            .fileImporter(isPresented: $importer, allowedContentTypes: [.folder]) { result in
                if case .success(let url) = result { player.select(url) }
            }
            #if os(macOS)
            .onReceive(inputClock) { _ in player.desktopSettings("poll") }
            #endif
            #if os(iOS)
            .sheet(isPresented: $mobileSettings) { MobileInputSettings(input: player.controllers) }
            #endif
            .onReceive(clock) { _ in if player.session != 0 { player.poll() } }
            .onAppear { player.setPaused(phase != .active) }
            .onChange(of: phase) { value in player.setPaused(value != .active) }
        }
        #if os(iOS)
        .commands {
            if player.playing && player.gameMenus.hasCommands {
                CommandMenu("Game") { player.menuCommands() }
            }
            CommandMenu("Player") {
                if player.playing {
                    playActions
                    if useSystemMenu {
                        Divider()
                        Toggle("Show Onscreen Menu", isOn: $showEdgeMenu)
                    }
                } else {
                    Button("Open Game Folder…") { importer = true }
                }
            }
        }
        #elseif os(macOS)
        .commands {
            CommandGroup(replacing: .appSettings) {
                Button("Settings…") { player.desktopSettings("show") }
                    .keyboardShortcut(",", modifiers: .command)
            }
        }
        #endif
    }
}
