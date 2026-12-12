// SPDX-License-Identifier: MPL-2.0
#if os(iOS)
import UIKit

/// UIKit sends each captured contact to the same view until it ends.
/// Contacts starting outside all keys go straight to the underlying Metal view.
final class TouchGamepad: UIView {
    private struct Key: Decodable {
        let label: String
        let bit: Int
        let x, y, radius: CGFloat

        var center: CGPoint { CGPoint(x: x, y: y) }
        var rect: CGRect { CGRect(x: x-radius, y: y-radius, width: 2*radius, height: 2*radius) }
    }

    private let input: MobileControllers
    private var keys: [Key] = []
    private var contacts: [ObjectIdentifier: Int] = [:]
    private var held = 0
    private var previousSize = CGSize.zero

    init(input: MobileControllers) {
        self.input = input
        super.init(frame: .zero)
        isHidden = true
        isOpaque = false
        isMultipleTouchEnabled = true
        backgroundColor = .clear
        autoresizingMask = [.flexibleWidth, .flexibleHeight]
        NotificationCenter.default.addObserver(self, selector: #selector(cancelTouches),
            name: UIApplication.willResignActiveNotification, object: nil)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:)") }

    func setShown(_ show: Bool) {
        guard isHidden == show else { return }
        cancelTouches()
        if show {
            guard input.request("touch_connect")["error"] == nil else { return }
        } else {
            input.request("touch_disconnect")
        }
        isHidden = !show
        setNeedsLayout()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard bounds.size != previousSize else { return }
        cancelTouches()
        previousSize = bounds.size
        keys = []
        guard bounds.width >= 1, bounds.height >= 1 else { return }
        let request = jsonText(["op":"mobile_input", "kind":"touch_layout",
                                "width":bounds.width, "height":bounds.height])
        let result = request.withCString { nativeJSON(crysirror_command(0, $0)) }
        do {
            let data = try JSONSerialization.data(withJSONObject: result["keys"] ?? [])
            keys = try JSONDecoder().decode([Key].self, from: data)
            if let error = result["error"] as? String { input.error = error }
        } catch {
            input.error = error.localizedDescription
        }
        setNeedsDisplay()
    }

    override func draw(_ rect: CGRect) {
        for key in keys {
            let active = key.bit & held != 0
            let path = UIBezierPath(ovalIn: key.rect)
            let fill = active ? UIColor(red: 0.67, green: 0.92, blue: 1, alpha: 0.9)
                              : UIColor(red: 0.06, green: 0.09, blue: 0.14, alpha: 0.54)
            fill.setFill()
            path.fill()
            UIColor.white.withAlphaComponent(0.8).setStroke()
            path.stroke()
            let size = key.radius * (key.label.count > 2 ? 0.48 : 0.86)
            let style: [NSAttributedString.Key: Any] = [
                .font: UIFont.boldSystemFont(ofSize: size),
                .foregroundColor: active ? UIColor.black : UIColor.white
            ]
            let label = key.label as NSString
            let text = label.size(withAttributes: style)
            label.draw(at: CGPoint(x: key.x-text.width/2, y: key.y-text.height/2), withAttributes: style)
        }
    }

    private func hit(_ point: CGPoint) -> Int {
        keys.first { hypot(point.x-$0.x, point.y-$0.y) <= $0.radius }?.bit ?? 0
    }
    override func point(inside point: CGPoint, with event: UIEvent?) -> Bool { hit(point) != 0 }

    private func publish() {
        let mask = contacts.values.reduce(0, |)
        guard mask != held else { return }
        held = mask
        input.request("touch_buttons", ["mask": mask])
        setNeedsDisplay()
    }
    @objc func cancelTouches() {
        contacts.removeAll()
        publish()
    }
    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        for touch in touches { contacts[ObjectIdentifier(touch)] = hit(touch.location(in: self)) }
        publish()
    }
    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        for touch in touches where contacts[ObjectIdentifier(touch)] != nil {
            contacts[ObjectIdentifier(touch)] = hit(touch.location(in: self))
        }
        publish()
    }
    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        for touch in touches { contacts.removeValue(forKey: ObjectIdentifier(touch)) }
        publish()
    }
    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        touchesEnded(touches, with: event)
    }
}
#endif
