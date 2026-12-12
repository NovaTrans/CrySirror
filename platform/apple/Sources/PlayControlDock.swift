// SPDX-License-Identifier: MPL-2.0
#if os(iOS)
import SwiftUI

struct PlayControlDock: View {
    @ObservedObject var player: Player
    @Binding var showPad: Bool
    @Binding var settings: Bool
    @AppStorage("controls.edge") private var edge = "right"
    @AppStorage("controls.offset") private var offset = 0.5
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var open = false
    @State private var pendingSettings = false
    @GestureState private var drag: CGSize?

    // Coordinates are relative to the safe area, independent of the game surface.
    private func position(in size: CGSize, delta: CGSize = .zero) -> CGPoint {
        let w = max(0, size.width - 48), h = max(0, size.height - 48)
        let x = edge == "left" ? 0 : edge == "right" ? w : w * offset
        let y = edge == "top" ? 0 : edge == "bottom" ? h : h * offset
        return CGPoint(x: 24 + min(w, max(0, x + delta.width)),
                       y: 24 + min(h, max(0, y + delta.height)))
    }

    private func dock(_ p: CGPoint, in size: CGSize) {
        let x = p.x - 24, y = p.y - 24
        let w = max(0, size.width - 48), h = max(0, size.height - 48)
        if min(x, w - x) <= min(y, h - y) {
            edge = x < w / 2 ? "left" : "right"
            offset = y / max(1, h)
        } else {
            edge = y < h / 2 ? "top" : "bottom"
            offset = x / max(1, w)
        }
    }

    private func gesture(in size: CGSize) -> some Gesture {
        DragGesture(minimumDistance: 0, coordinateSpace: .global)
            .updating($drag) { value, delta, _ in
                let d = value.translation
                if delta != nil || hypot(d.width, d.height) > 6 { delta = d }
            }
            .onEnded { value in
                let d = value.translation
                if drag == nil && hypot(d.width, d.height) <= 6 {
                    open = true
                } else {
                    let p = position(in: size, delta: d)
                    withAnimation(reduceMotion ? nil : .easeOut(duration: 0.175)) { dock(p, in: size) }
                }
            }
    }

    private var glyph: some View {
        Image(systemName: "ellipsis").font(.system(size: 16, weight: .semibold))
            .frame(width: 32, height: 32)
    }

    var body: some View {
        GeometryReader { area in
            Group {
                if #available(iOS 26, *) {
                    glyph.glassEffect(.regular.interactive(), in: Circle())
                } else {
                    glyph.background(.regularMaterial, in: Circle())
                }
            }
            .scaleEffect(drag == nil || reduceMotion ? 1 : 1.15)
            .frame(width: 48, height: 48)
            .contentShape(Circle())
            .gesture(gesture(in: area.size))
            .accessibilityLabel("Game controls")
            .accessibilityHint("Drag to dock on any edge.")
            .accessibilityAddTraits(.isButton)
            .accessibilityAction { open = true }
            .popover(isPresented: $open) {
                Group {
                    if #available(iOS 16.4, *) {
                        panel.presentationCompactAdaptation(.popover)
                    } else {
                        panel.presentationDetents([.medium, .large])
                    }
                }
                .onDisappear {
                    if pendingSettings && player.playing {
                        pendingSettings = false
                        player.controllers.show()
                        settings = true
                    }
                }
            }
            .position(position(in: area.size, delta: drag ?? .zero))
        }
    }

    private var panel: some View {
        ScrollView {
            VStack(spacing: 10) {
                HStack {
                    Text(player.source?.lastPathComponent ?? "Game").font(.headline).lineLimit(1)
                    Spacer()
                    Button { open = false } label: {
                        Image(systemName: "xmark.circle.fill").font(.title2)
                            .symbolRenderingMode(.hierarchical).foregroundStyle(.secondary)
                            .frame(width: 44, height: 44)
                    }.buttonStyle(.plain).accessibilityLabel("Dismiss").padding(.trailing, -10)
                }
                Picker("Input", selection: Binding(get: { player.trackpad }, set: { value in
                    if player.trackpad != value { player.switchPointer() }
                })) {
                    Text("Touch").tag(false)
                    Text("Trackpad").tag(true)
                }.pickerStyle(.segmented)
                .accessibilityHint("Slide to move. Tap to click. Hold to drag. Tap with two fingers for right click or slide to scroll.")
                VStack(spacing: 0) {
                    Toggle(isOn: $showPad) { Label("Virtual Gamepad", systemImage: "gamecontroller") }
                        .frame(minHeight: 44)
                    Divider().padding(.leading, 33)
                    Button { pendingSettings = true; open = false } label: {
                        row("Input Settings", "slider.horizontal.3")
                    }
                    Divider().padding(.leading, 33)
                    if player.gameMenus.hasCommands {
                        Menu { player.menuCommands { open = false } } label: {
                            row("Game Menu", "menubar.rectangle")
                        }
                    } else {
                        Button {
                            open = false
                            player.command(["op":"input", "down":1 << 17])
                            player.command(["op":"input", "down":0])
                        } label: { row("Game Menu", "menubar.rectangle", disclosure: false) }
                    }
                }.font(.subheadline).buttonStyle(.plain)
                HStack(spacing: 10) {
                    Button { open = false; player.stop() } label: {
                        Label("Library", systemImage: "square.grid.2x2").frame(maxWidth: .infinity)
                    }
                    Button(role: .destructive) {
                        open = false
                        player.command(["op":"close"])
                    } label: {
                        Label("Close", systemImage: "power").frame(maxWidth: .infinity)
                    }
                    .accessibilityLabel("Close Game")
                }.font(.subheadline.weight(.medium)).buttonStyle(.bordered)
                    .buttonBorderShape(.capsule).controlSize(.large).lineLimit(1).minimumScaleFactor(0.8)
            }.padding(.horizontal, 18).padding(.top, 6).padding(.bottom, 16)
        }.frame(idealWidth: 316, idealHeight: 318)
    }

    private func row(_ title: LocalizedStringKey, _ icon: String, disclosure: Bool = true) -> some View {
        HStack {
            Label(title, systemImage: icon)
            Spacer()
            if disclosure {
                Image(systemName: "chevron.forward").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
            }
        }.frame(minHeight: 44).contentShape(Rectangle())
    }
}
#endif
