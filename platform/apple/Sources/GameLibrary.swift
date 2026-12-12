// SPDX-License-Identifier: MPL-2.0
import SwiftUI
import ImageIO

struct LibraryGame: Codable, Identifiable {
    var id: UUID
    var title: String
    var engine: String
    var bookmark: Data
}
final class GameLibrary: ObservableObject {
    @Published private(set) var games: [LibraryGame] = []
    init() {
        if let data = UserDefaults.standard.data(forKey: "gameLibrary.v1"),
           let saved = try? JSONDecoder().decode([LibraryGame].self, from: data) {
            games = Array(saved.prefix(256))
        }
    }
    func resolve(_ game: LibraryGame) throws -> URL {
        var stale = false
        #if os(macOS)
        let options: URL.BookmarkResolutionOptions = [.withSecurityScope, .withoutUI]
        #else
        let options: URL.BookmarkResolutionOptions = [.withoutUI]
        #endif
        return try URL(resolvingBookmarkData: game.bookmark, options: options,
                       relativeTo: nil, bookmarkDataIsStale: &stale)
    }
    func remember(_ url: URL, title: String, engine: String) throws {
        #if os(macOS)
        let options: URL.BookmarkCreationOptions = [.withSecurityScope]
        #else
        let options: URL.BookmarkCreationOptions = [.minimalBookmark]
        #endif
        let bookmark = try url.bookmarkData(options: options, includingResourceValuesForKeys: nil, relativeTo: nil)
        let index = games.firstIndex { (try? resolve($0).standardizedFileURL) == url.standardizedFileURL }
        let entry = LibraryGame(id: index.map { games[$0].id } ?? UUID(), title: title, engine: engine, bookmark: bookmark)
        if let index { games[index] = entry } else { games.insert(entry, at: 0) }
        games = Array(games.prefix(256))
        UserDefaults.standard.set(try JSONEncoder().encode(games), forKey: "gameLibrary.v1")
    }
}

private func coverImage(_ url: URL) -> CGImage? {
    let scoped = url.startAccessingSecurityScopedResource()
    defer { if scoped { url.stopAccessingSecurityScopedResource() } }
    for name in ["cover.jpg", "cover.png", "folder.jpg"] {
        let file = url.appendingPathComponent(name)
        guard let size = try? file.resourceValues(forKeys: [.fileSizeKey]).fileSize,
              size > 0 && size <= 16 * 1024 * 1024,
              let source = CGImageSourceCreateWithURL(file as CFURL, nil),
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = properties[kCGImagePropertyPixelWidth] as? Int,
              let height = properties[kCGImagePropertyPixelHeight] as? Int,
              width > 0 && height > 0 && width <= 8192 && height <= 8192 && width * height <= 16_777_216,
              let image = CGImageSourceCreateThumbnailAtIndex(source, 0, [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceThumbnailMaxPixelSize: 640,
                kCGImageSourceCreateThumbnailWithTransform: true
              ] as CFDictionary) else { continue }
        return image
    }
    return nil
}
private actor CoverDecoder {
    static let shared = CoverDecoder()
    func load(_ url: URL) -> CGImage? { Task.isCancelled ? nil : coverImage(url) }
}
private struct GameCover: View {
    let game: LibraryGame
    let url: URL?
    @State private var artwork: CGImage?
    var body: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 14).fill(LinearGradient(colors: [.indigo, .black], startPoint: .topLeading, endPoint: .bottomTrailing))
            if let artwork {
                Image(decorative: artwork, scale: 1).resizable().scaledToFill()
            } else {
                VStack(spacing: 18) {
                    Image(systemName: "gamecontroller").font(.system(size: 46))
                    Text(game.title).font(.title3.bold()).multilineTextAlignment(.center).padding(.horizontal)
                    Text("No cover artwork").font(.caption).opacity(0.7)
                }.foregroundColor(.white)
            }
        }
        .aspectRatio(0.7, contentMode: .fit).clipShape(RoundedRectangle(cornerRadius: 14))
        .task(id: url) {
            artwork = nil
            guard let url else { return }
            let decoded = await CoverDecoder.shared.load(url)
            if !Task.isCancelled { artwork = decoded }
        }
    }
}

struct CoverLibrary: View {
    @ObservedObject var library: GameLibrary
    var open: (LibraryGame, Bool) -> Void
    @AppStorage("library.list") private var list = false
    @AppStorage("library.reduceMotion") private var preferReducedMotion = false
    @Environment(\.accessibilityReduceMotion) private var systemReducedMotion
    @State private var selected = 0
    @State private var drag: CGFloat = 0
    @State private var details: LibraryGame?
    private var reducedMotion: Bool { systemReducedMotion || preferReducedMotion }
    var body: some View {
        VStack(spacing: 12) {
            Picker("Library view", selection: $list) {
                Text("Covers").tag(false); Text("List").tag(true)
            }.pickerStyle(.segmented).frame(maxWidth: 320)
            if library.games.isEmpty {
                Text("Your games will appear here. Add a game folder to begin.").foregroundStyle(.secondary).padding()
            } else if list {
                ScrollView {
                    LazyVStack {
                        ForEach(library.games) { game in
                            Button { details = game } label: {
                                HStack { Image(systemName: "gamecontroller"); VStack(alignment: .leading) { Text(game.title); Text(game.engine).font(.caption).foregroundStyle(.secondary) }; Spacer(); Image(systemName: "chevron.right") }.padding()
                            }.buttonStyle(.plain).accessibilityLabel("\(game.title), \(game.engine), details and play")
                        }
                    }
                }.frame(minHeight: 200, maxHeight: 330)
            } else {
                GeometryReader { geometry in
                    let width = min(geometry.size.width * 0.58, 220.0)
                    let step = width + 18
                    HStack(spacing: 18) {
                        ForEach(Array(library.games.enumerated()), id: \.element.id) { index, game in
                            Button { if index == selected { details = game } else { choose(index) } } label: {
                                GameCover(game: game, url: abs(index - selected) <= 1 ? (try? library.resolve(game)) : nil)
                                    .frame(width: width, height: 300)
                                    .rotation3DEffect(.degrees(reducedMotion ? 0 : Double(index - selected).clamped(-1...1) * -28), axis: (x: 0, y: 1, z: 0))
                                    .scaleEffect(index == selected || reducedMotion ? 1 : 0.86)
                            }.buttonStyle(.plain).accessibilityLabel("\(game.title), \(index + 1) of \(library.games.count)")
                                .accessibilityHint(index == selected ? "Open details and play" : "Select cover")
                        }
                    }
                    .offset(x: (geometry.size.width - width) / 2 - CGFloat(selected) * step + drag)
                    .gesture(DragGesture(minimumDistance: 12).onChanged { drag = $0.translation.width }.onEnded {
                        let movement = Int(($0.predictedEndTranslation.width / step).rounded())
                        choose(selected - (movement == 0 && abs($0.translation.width) > width / 4 ? ($0.translation.width < 0 ? -1 : 1) : movement))
                    })
                }.frame(height: 310).clipped()
                if library.games.indices.contains(selected) {
                    Text(library.games[selected].title).font(.headline).multilineTextAlignment(.center)
                    HStack {
                        Button("Previous") { choose(selected - 1) }.disabled(selected == 0)
                        Text("\(selected + 1) / \(library.games.count)").monospacedDigit()
                        Button("Next") { choose(selected + 1) }.disabled(selected + 1 == library.games.count)
                    }
                }
            }
        }
        .onChange(of: library.games.count) { count in selected = max(0, min(selected, count - 1)) }
        .sheet(item: $details) { game in
            VStack(spacing: 20) {
                Text(game.title).font(.title2.bold()).multilineTextAlignment(.center)
                Text(game.engine).foregroundStyle(.secondary)
                GameCover(game: game, url: try? library.resolve(game)).frame(height: 220)
                Button("Play") { details = nil; open(game, true) }.buttonStyle(.borderedProminent).controlSize(.large)
                Button("Select and configure") { details = nil; open(game, false) }
                Button("Done") { details = nil }
            }.padding(28)
        }
    }
    private func choose(_ index: Int) {
        let next = max(0, min(index, library.games.count - 1))
        if reducedMotion { selected = next; drag = 0 }
        else { withAnimation(.easeOut(duration: 0.22)) { selected = next; drag = 0 } }
    }
}
private extension Double { func clamped(_ range: ClosedRange<Double>) -> Double { min(range.upperBound, max(range.lowerBound, self)) } }

struct MobileLibrarySettings: View {
    @AppStorage("library.list") private var list = false
    @AppStorage("library.reduceMotion") private var reduceMotion = false
    @Environment(\.dismiss) private var dismiss
    var body: some View {
        NavigationView {
            Form {
                Section("Game library") {
                    Toggle("Use accessible list", isOn: $list)
                    Toggle("Reduce cover motion", isOn: $reduceMotion)
                    Text("System Reduce Motion is always respected. Covers use cover.jpg, cover.png or folder.jpg from your game folder; missing artwork gets a title card.").font(.footnote).foregroundStyle(.secondary)
                }
            }.navigationTitle("Settings").toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
    }
}
