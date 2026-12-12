// SPDX-License-Identifier: MPL-2.0
#if os(iOS)
import SwiftUI

struct GameMenus: Decodable {
    struct Bar: Decodable {
        let owner, bar: UInt32
        let items: [Item]
    }
    struct Item: Decodable, Identifiable {
        let id: UInt32
        let label: String
        let visible, enabled, checked, radio, separator: Bool
        let children: [Item]
    }
    let revision: UInt64
    let bars: [Bar]
    static let empty = GameMenus(revision: 0, bars: [])
    var hasCommands: Bool {
        bars.contains { $0.items.contains { $0.visible && !$0.separator } }
    }
}

// Each menu tree scopes its own IDs. Capture the session and revision that
// presented it so an old system menu cannot act on a newly opened game.
struct GameMenuCommands: View {
    let menus: GameMenus
    let activate: (GameMenus.Bar, UInt32) -> Void

    var body: some View {
        ForEach(menus.bars.indices, id: \.self) { index in
            let bar = menus.bars[index]
            GameMenuItems(items: bar.items) { activate(bar, $0) }
        }
    }
}

private struct GameMenuItems: View {
    let items: [GameMenus.Item]
    let activate: (UInt32) -> Void

    var body: some View {
        ForEach(items.filter(\.visible)) { item in
            if item.separator {
                Divider()
            } else if !item.children.isEmpty {
                Menu {
                    GameMenuItems(items: item.children, activate: activate)
                } label: {
                    Text(verbatim: item.label)
                }.disabled(!item.enabled)
            } else {
                Button { activate(item.id) } label: {
                    if item.checked {
                        Label {
                            Text(verbatim: item.label)
                        } icon: {
                            Image(systemName: item.radio ? "largecircle.fill.circle" : "checkmark")
                        }
                    } else {
                        Text(verbatim: item.label)
                    }
                }.disabled(!item.enabled)
            }
        }
    }
}

extension Player {
    func menuCommands(dismiss: @escaping () -> Void = {}) -> GameMenuCommands {
        GameMenuCommands(menus: gameMenus) { [weak self, session, gameMenus] bar, item in
            guard let self, self.session == session, self.gameMenus.revision == gameMenus.revision else { return }
            dismiss()
            self.command(["op":"menu_select", "revision":gameMenus.revision,
                          "owner":bar.owner, "bar":bar.bar, "item":item])
        }
    }
}
#endif
