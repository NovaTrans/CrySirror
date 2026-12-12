// SPDX-License-Identifier: MPL-2.0
#if os(iOS)
import SwiftUI
import GameController
import CryptoKit
import UIKit

/// App-main-thread owner. Each GCController has a separate runtime ID and model slot.
final class MobileControllers: ObservableObject {
    @Published var snapshot: [String: Any] = [:]
    @Published var error = ""
    @Published var visible = false
    private weak var player: Player?
    private var devices: [ObjectIdentifier: (GCController, UInt32)] = [:]
    private var nextID: UInt32 = 1
    private var observers: [NSObjectProtocol] = []
    private var keys: UInt64 = 0
    private var heldKeys: Set<GCKeyCode> = []
    private var active = true
    private let path: String
    init(player: Player) {
        self.player = player
        path = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("CrySirror/input-profiles.json").path
        request("poll")
        let center = NotificationCenter.default
        observers.append(center.addObserver(forName: .GCControllerDidConnect, object: nil, queue: .main) { [weak self] note in
            if let c = note.object as? GCController { self?.connect(c) }
        })
        observers.append(center.addObserver(forName: .GCControllerDidDisconnect, object: nil, queue: .main) { [weak self] note in
            if let c = note.object as? GCController { self?.disconnect(c) }
        })
        for name in [Notification.Name.GCKeyboardDidConnect, .GCKeyboardDidDisconnect] {
            observers.append(center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                self?.keys = 0; self?.heldKeys.removeAll(); self?.request("keys", ["down": UInt64(0)]); self?.bindKeyboard()
            })
        }
        for c in GCController.controllers() { connect(c) }
        bindKeyboard()
    }
    @discardableResult func request(_ kind: String, _ fields: [String: Any] = [:]) -> [String: Any] {
        var q = fields; q["op"] = "mobile_input"; q["kind"] = kind; q["path"] = path
        let result = jsonText(q).withCString { nativeJSON(crysirror_command(player?.session ?? 0, $0)) }
        if let message = result["error"] as? String { error = message; player?.message = message }
        else if kind != "trackpad" { snapshot = result; if !["poll", "sample", "keys", "pointer"].contains(kind) {error = ""} }
        return result
    }
    func connect(_ controller: GCController) {
        let key = ObjectIdentifier(controller)
        guard devices[key] == nil else { return }
        controller.handlerQueue = .main
        let id = nextID; nextID &+= 1
        let name = controller.vendorName ?? "Game controller"
        // These are model labels, not serial identities. Slots handle identical models.
        let model = "apple:" + SHA256.hash(data: Data((name + ":" + controller.productCategory).utf8)).map {String(format:"%02x",$0)}.joined()
        let label = controller.extendedGamepad == nil ? name + " (extended controls unavailable)" : name
        let result = request("connect", ["id":id, "name":label, "model":model])
        guard result["error"] == nil else { return }
        devices[key] = (controller, id)
        controller.extendedGamepad?.valueChangedHandler = { [weak self, weak controller] _, _ in
            guard let self, let controller, self.active else {return}
            self.sample(controller)
        }
        sample(controller)
    }
    func disconnect(_ controller: GCController) {
        guard let (_, id) = devices.removeValue(forKey: ObjectIdentifier(controller)) else {return}
        controller.extendedGamepad?.valueChangedHandler = nil
        request("disconnect", ["id":id])
    }
    func sample(_ controller: GCController) {
        guard let (_, id) = devices[ObjectIdentifier(controller)], let p = controller.extendedGamepad else {return}
        let values = ControllerSamples.values(p)
        request("sample", ["id":id, "values":values])
    }
    func bindKeyboard() {
        GCKeyboard.coalesced?.handlerQueue = .main
        GCKeyboard.coalesced?.keyboardInput?.keyChangedHandler = { [weak self] _, _, key, pressed in
            guard let self, self.active, Self.keyBits[key] != nil else {return}
            // Let a native text editor retain hardware text entry if one becomes first responder.
            if !self.visible && Self.editingText {return}
            if pressed {self.heldKeys.insert(key)} else {self.heldKeys.remove(key)}
            self.keys = self.heldKeys.reduce(UInt64(0)) {$0 | (UInt64(1) << Self.keyBits[$1]!)}
            self.request("keys", ["down":self.keys])
        }
    }
    private static var editingText: Bool {
        func editing(_ view: UIView) -> Bool {
            if view.isFirstResponder && (view is UITextField || view is UITextView) {return true}
            return view.subviews.contains(where: editing)
        }
        return UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
            .flatMap(\.windows).contains {editing($0)}
    }
    // USB HID usages used by GCKeyCode, restricted to the engine's logical key set.
    static let keyBits: [GCKeyCode: Int] = {
        let pairs: [(Int,Int)] = [(40,0),(44,1),(80,2),(79,3),(82,4),(81,5),(43,6),(26,7),(4,8),(22,9),(7,10),
            (225,11),(229,11),(224,12),(228,12),(8,13),(20,14),(9,15),(21,18),(41,19),(42,20),(74,21),(77,22),(75,23),(78,24),
            (39,25),(6,49),(15,50),(29,52),(73,53),(226,54),(230,54),(76,55),(11,56),(12,57),(13,58),(16,59),(25,60),(23,61),(5,62),(17,63)]
            + (1...9).map {($0+29,$0+25)} + (0..<12).map {($0+58,$0+35)}
        return Dictionary(uniqueKeysWithValues:pairs.map {(GCKeyCode(rawValue:$0.0),$0.1)})
    }()
    func setActive(_ value: Bool) {
        request("reset"); active = value
        if value {
            let current = GCController.controllers()
            for (controller,_) in Array(devices.values) where !current.contains(where: {$0 === controller}) {disconnect(controller)}
            for controller in current {connect(controller)}
            bindKeyboard()
        }
    }
    func show() {request("show");visible=true}
    func close() {request("close");visible=false}
    deinit {
        for token in observers {NotificationCenter.default.removeObserver(token)}
        for (controller,_) in devices.values {controller.extendedGamepad?.valueChangedHandler=nil}
        GCKeyboard.coalesced?.keyboardInput?.keyChangedHandler=nil
    }
}

struct MobileInputSettings: View {
    @ObservedObject var input: MobileControllers
    @AppStorage("library.list") private var list = false
    @AppStorage("library.reduceMotion") private var reduceMotion = false
    @Environment(\.dismiss) private var dismiss
    private var selected: Int {input.snapshot["selected"] as? Int ?? 0}
    private var devices: [String] {input.snapshot["devices"] as? [String] ?? ["Keyboard"]}
    private var actions: [[String:Any]] {input.snapshot["actions"] as? [[String:Any]] ?? []}
    private let axisNames = ["Left X","Left Y","Right X","Right Y","Left trigger","Right trigger","D-pad X","D-pad Y"]
    var body: some View {
        NavigationView {
            Form {
                Section("Connected devices") {
                    Picker("Device", selection: Binding(get: {selected},set: {input.request("select",["index":$0])})) {
                        ForEach(Array(devices.enumerated()),id: \.offset) { i, name in Text(name).tag(i) }
                    }
                    if selected != 0 {
                        Picker("Profile slot",selection:Binding(get:{input.snapshot["slot"] as? Int ?? 0},set:{input.request("slot",["index":$0])})) {
                            ForEach(0..<16) {Text("Slot \($0+1)").tag($0)}
                        }
                        Text("Identical models use separate slots. Choose the same slot after reconnecting; slots do not assign multiplayer players.").font(.footnote)
                    } else {Text(GCKeyboard.coalesced == nil ? "No hardware keyboard connected. Touch text entry keeps its normal behavior." : "Hardware keyboard connected.").font(.footnote)}
                }
                Section("Live controls") {
                    Text(input.snapshot["live"] as? String ?? "Waiting for controls").font(.caption.monospaced())
                    if selected != 0, let axes = input.snapshot["axes"] as? [Double] {
                        ForEach(Array(axes.enumerated()), id: \.offset) {i,value in
                            HStack {Text(axisNames[i]);Spacer();Text(String(format:"%+.2f",value)).monospacedDigit()}
                        }
                    }
                }
                Section("Mapping") {
                    Text("Tap an output, then press a new control on the selected device. Release held controls first. Buttons map to buttons; axes map to axes.").font(.footnote)
                    Text(input.snapshot["status"] as? String ?? "")
                    if !input.error.isEmpty {Text(input.error).foregroundStyle(.red)}
                    if input.snapshot["conflict"] as? Bool == true {Button("Swap conflicting controls") {input.request("swap")}}
                    Button("Cancel capture / conflict") {input.request("cancel")}
                    Button("Restore selected defaults") {input.request("defaults")}
                    ForEach(Array(actions.enumerated()),id: \.offset) {_, row in
                        let action = row["action"] as? String ?? ""
                        let binding = row["binding"] as? [String:Any] ?? [:]
                        Button {input.request("capture",["action":action])} label: {
                            VStack(alignment:.leading) {Text(action.replacingOccurrences(of:"_",with:" "));Text(bindingLabel(binding)).font(.caption).foregroundStyle(.secondary)}
                        }
                    }
                }
                Section("Game library") {Toggle("Use accessible list",isOn:$list);Toggle("Reduce cover motion",isOn:$reduceMotion)}
            }.navigationTitle("Settings").toolbar {ToolbarItem(placement:.confirmationAction) {Button("Done") {dismiss()}}}
        }.onDisappear {input.close()}
    }
    private func bindingLabel(_ b:[String:Any]) -> String {
        (b["button"] as? String ?? b["axis"] as? String ?? b["key"] as? String ?? "Unassigned").replacingOccurrences(of:"_",with:" ")
    }
}
#endif
