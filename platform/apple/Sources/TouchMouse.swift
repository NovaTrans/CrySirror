// SPDX-License-Identifier: MPL-2.0
#if os(iOS)
import UIKit

/// Relative touch input only. The game owns all pointer feedback.
final class TouchMouse: NSObject {
    private weak var view: UIView?
    private let input: MobileControllers
    private var active: [ObjectIdentifier: CGPoint] = [:]
    private var holdTimer: Timer?
    private var surface = CGSize.zero
    private(set) var enabled = false

    init(view: UIView, input: MobileControllers) {
        self.view = view
        self.input = input
        super.init()
        NotificationCenter.default.addObserver(self, selector: #selector(cancelTouches),
            name: UIApplication.willResignActiveNotification, object: nil)
    }

    func setEnabled(_ value: Bool) {
        guard enabled != value else { return }
        enabled = value
        active.removeAll()
        holdTimer?.invalidate()
        if value { send("sync") }
        else { input.request("trackpad", ["phase":"disable"]) }
    }

    func bind(_ pixels: CGSize) {
        guard surface != pixels else { return }
        cancelTouches()
        surface = pixels
        if enabled { send("sync") }
    }

    @objc func cancelTouches() {
        holdTimer?.invalidate()
        active.removeAll()
        if enabled { send("cancel") }
    }

    func update(_ touches: Set<UITouch>, event: UIEvent?) {
        for touch in touches {
            let key = ObjectIdentifier(touch)
            switch touch.phase {
            case .began: active[key] = touch.location(in: view)
            case .moved where active[key] != nil: active[key] = touch.location(in: view)
            case .ended: active.removeValue(forKey: key)
            case .cancelled: cancelTouches(); return
            default: break
            }
        }
        if active.count != 1 { holdTimer?.invalidate() }
        send("sample", time: event?.timestamp ?? ProcessInfo.processInfo.systemUptime)
    }

    private func send(_ phase: String, time: TimeInterval = 0) {
        guard let bounds = view?.bounds, bounds.width >= 1, bounds.height >= 1, surface.width >= 1, surface.height >= 1 else {return}
        let divisor = CGFloat(max(1, active.count))
        let fields: [String:Any] = [
            "phase": phase, "width": bounds.width, "height": bounds.height,
            "pixelWidth": Int(surface.width), "pixelHeight": Int(surface.height),
            "x": active.values.reduce(CGFloat.zero) { $0+$1.x }/divisor,
            "y": active.values.reduce(CGFloat.zero) { $0+$1.y }/divisor,
            "count": active.count, "ms": UInt64(time*1000)
        ]
        let result = input.request("trackpad", fields)
        if let delay = result["holdMs"] as? Int, delay > 0 {
            holdTimer?.invalidate()
            holdTimer = Timer.scheduledTimer(withTimeInterval: Double(delay)/1000, repeats: false) {
                [weak self] _ in self?.send("hold")
            }
        }
    }
}
#endif
