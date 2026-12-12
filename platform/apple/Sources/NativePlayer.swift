// SPDX-License-Identifier: MPL-2.0
import SwiftUI
import QuartzCore
#if os(macOS)
import AppKit
struct NativePlayer: NSViewRepresentable {
    let player: Player
    func makeNSView(context: Context) -> MetalView { MetalView(player: player) }
    func updateNSView(_ view: MetalView, context: Context) {}
    static func dismantleNSView(_ view: MetalView, coordinator: ()) { view.retire() }
}
final class MetalView: NSView {
    let player: Player
    var binding = ViewBinding()
    var retired = false
    let metal = CAMetalLayer()
    var down: UInt64 = 0
    var pointer = CGPoint.zero
    var focusObservers: [NSObjectProtocol] = []
    init(player: Player) { self.player = player; super.init(frame: .zero); wantsLayer = true; layer = metal; metal.isOpaque = true }
    required init?(coder: NSCoder) { fatalError("init(coder:)") }
    override var acceptsFirstResponder: Bool { true }
    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        focusObservers.forEach { NotificationCenter.default.removeObserver($0) }; focusObservers = []
        if let window {
            for name in [NSWindow.didResignKeyNotification, NSWindow.didBecomeKeyNotification] {
                focusObservers.append(NotificationCenter.default.addObserver(forName: name, object: window, queue: .main) { [weak self] _ in
                    self?.down = 0; self?.player.desktopSettings("reset")
                })
            }
        }
        if window == nil { releaseSurface() } else { window?.makeFirstResponder(self); resize() }
    }
    func releaseSurface() { player.detach(binding); binding = ViewBinding(); down = 0 }
    func retire() { retired = true; releaseSurface() }
    override func layout() { super.layout(); resize() }
    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        for area in trackingAreas { removeTrackingArea(area) }
        addTrackingArea(NSTrackingArea(rect: bounds, options: [.mouseMoved,.activeInKeyWindow,.inVisibleRect], owner:self))
    }
    override func mouseMoved(with event: NSEvent) { mouse(event,mask:0,pressed:false) }
    func resize() {
        guard window != nil, !retired else {return}
        let scale = window?.backingScaleFactor ?? 1
        metal.contentsScale = scale
        let size = CGSize(width: bounds.width * scale, height: bounds.height * scale)
        guard size.width > 0, size.height > 0 else { return }
        metal.drawableSize = size
        DispatchQueue.main.async { [weak self] in
            guard let self, !self.retired, self.window != nil else {return}
            self.binding = self.player.bind(layer:self.metal, size:size, previous:self.binding)
        }
    }
    func mouse(_ event: NSEvent, mask: UInt64, pressed: Bool) {
        let p = convert(event.locationInWindow, from: nil); let scale = metal.contentsScale
        pointer = CGPoint(x:p.x*scale,y:(bounds.height-p.y)*scale)
        if pressed { down |= mask } else { down &= ~mask }
        player.input(["op":"input", "x":pointer.x,"y":pointer.y,"down":down], binding:binding)
    }
    override func mouseDown(with event: NSEvent) { mouse(event,mask:1<<16,pressed:true) }
    override func mouseUp(with event: NSEvent) { mouse(event,mask:1<<16,pressed:false) }
    override func mouseDragged(with event: NSEvent) { mouse(event,mask:1<<16,pressed:true) }
    override func rightMouseDown(with event: NSEvent) { mouse(event,mask:1<<17,pressed:true) }
    override func rightMouseUp(with event: NSEvent) { mouse(event,mask:1<<17,pressed:false) }
    func key(_ event: NSEvent, pressed: Bool) {
        let keys: [UInt16: Int] = [76:0,82:25,83:26,84:27,85:28,86:29,87:30,88:31,89:32,91:33,92:34,36:0,49:1,123:2,124:3,126:4,125:5,48:6,
            13:7,0:8,1:9,2:10,14:13,12:14,3:15,15:18,53:19,51:20,
            115:21,119:22,116:23,121:24,29:25,18:26,19:27,20:28,21:29,
            23:30,22:31,26:32,28:33,25:34,122:35,120:36,99:37,118:38,
            96:39,97:40,98:41,100:42,101:43,109:44,103:45,111:46,
            114:47,8:50,37:51,6:53,117:55,4:56,34:57,38:58,46:59,
            9:60,17:61,11:62,45:63]
        guard let bit = keys[event.keyCode] else { return }
        let mask: UInt64 = 1 << bit
        if pressed { down |= mask } else { down &= ~mask }
        player.input(["op":"input", "x":pointer.x,"y":pointer.y,"down":down], binding:binding)
    }
    override func flagsChanged(with event: NSEvent) {
        down &= ~((1<<11)|(1<<12)|(1<<54))
        if event.modifierFlags.contains(.shift) {down |= 1<<11}
        if event.modifierFlags.contains(.control) {down |= 1<<12}
        if event.modifierFlags.contains(.option) {down |= 1<<54}
        player.input(["op":"input", "x":pointer.x,"y":pointer.y,"down":down], binding:binding)
    }
    override func keyDown(with event: NSEvent) { key(event,pressed:true) }
    override func keyUp(with event: NSEvent) { key(event,pressed:false) }
    deinit { focusObservers.forEach { NotificationCenter.default.removeObserver($0) } }
}
#else
import UIKit
struct NativePlayer: UIViewRepresentable {
    let player: Player
    let showPad: Bool
    let trackpad: Bool
    let settingsVisible: Bool
    func makeUIView(context: Context) -> MetalView { MetalView(player:player) }
    func updateUIView(_ view: MetalView, context: Context) {
        view.pad.setShown(showPad)
        view.setTrackpad(trackpad)
        if settingsVisible { view.pad.cancelTouches(); view.mouse.cancelTouches() }
    }
    static func dismantleUIView(_ view: MetalView, coordinator: ()) { view.retire() }
}
final class MetalView: UIView {
    override class var layerClass: AnyClass { CAMetalLayer.self }
    let player: Player
    var binding = ViewBinding()
    var retired = false
    lazy var pad = TouchGamepad(input: player.controllers)
    lazy var mouse = TouchMouse(view: self, input: player.controllers)
    private var pointerID: ObjectIdentifier?
    func setTrackpad(_ enabled: Bool) {
        guard mouse.enabled != enabled else {return}
        if pointerID != nil {
            player.input(["op":"input","down":0], binding:binding)
            pointerID=nil
        }
        mouse.setEnabled(enabled)
    }
    func releaseSurface() {
        pointerID=nil
        mouse.bind(.zero)
        pad.cancelTouches()
        player.detach(binding)
        binding=ViewBinding()
    }
    func retire() {retired=true;mouse.setEnabled(false);pad.setShown(false);releaseSurface()}
    override func didMoveToWindow() {
        super.didMoveToWindow()
        if window == nil {releaseSurface()} else {setNeedsLayout()}
    }
    init(player: Player) {
        self.player=player
        super.init(frame:.zero)
        isMultipleTouchEnabled=true
        isOpaque=true
        pad.frame = bounds
        addSubview(pad)
    }
    required init?(coder:NSCoder) { fatalError("init(coder:)") }
    override func layoutSubviews() {
        super.layoutSubviews()
        guard window != nil, !retired else {return}
        let metal=layer as! CAMetalLayer
        let scale=window?.screen.scale ?? contentScaleFactor
        metal.contentsScale=scale
        let size=CGSize(width:bounds.width*scale,height:bounds.height*scale)
        guard size.width>0 && size.height>0 else {return}
        metal.drawableSize=size
        DispatchQueue.main.async { [weak self] in
            guard let self, !self.retired, self.window != nil else {return}
            self.binding=self.player.bind(layer:metal,size:size,previous:self.binding)
            if self.binding.generation != 0 { self.mouse.bind(size) }
        }
    }
    func input(_ touches:Set<UITouch>,event:UIEvent?,down:Bool) {
        guard binding.generation != 0, player.session==binding.session else {return}
        if mouse.enabled {mouse.update(touches,event:event);return}
        if pointerID == nil, let first=touches.first(where: {$0.phase == .began}) {
            pointerID=ObjectIdentifier(first)
        }
        guard let touch=touches.first(where: {ObjectIdentifier($0)==pointerID}) else {return}
        if !down {pointerID=nil}
        let point=touch.location(in:self)
        let scale=(layer as! CAMetalLayer).contentsScale
        player.input(["op":"input","x":point.x*scale,"y":point.y*scale,"down":down ? 1<<16 : 0], binding:binding)
    }
    override func touchesBegan(_ touches:Set<UITouch>,with event:UIEvent?) {input(touches,event:event,down:true)}
    override func touchesMoved(_ touches:Set<UITouch>,with event:UIEvent?) {input(touches,event:event,down:true)}
    override func touchesEnded(_ touches:Set<UITouch>,with event:UIEvent?) {input(touches,event:event,down:false)}
    override func touchesCancelled(_ touches:Set<UITouch>,with event:UIEvent?) {input(touches,event:event,down:false)}
}
#endif
