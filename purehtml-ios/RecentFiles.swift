import SwiftUI

struct RecentFile: Codable, Identifiable, Equatable {
    let id: UUID
    var name: String
    var path: String
    var bookmark: Data
    var lastOpened: Date
}

final class RecentFilesStore: ObservableObject {
    @Published private(set) var items: [RecentFile] = []

    private let storageKey = "recentHTMLFiles"
    private let maxItems = 6

    init() {
        load()
        pruneInvalid()
    }

    private func load() {
        guard let data = UserDefaults.standard.data(forKey: storageKey),
              let decoded = try? JSONDecoder().decode([RecentFile].self, from: data) else {
            items = []
            return
        }
        items = decoded
    }

    private func save() {
        guard let data = try? JSONEncoder().encode(items) else { return }
        UserDefaults.standard.set(data, forKey: storageKey)
    }

    func add(url: URL) {
        let normalized = url.standardizedFileURL
        guard let bookmark = try? normalized.bookmarkData(
            options: [],
            includingResourceValuesForKeys: nil,
            relativeTo: nil
        ) else { return }

        items.removeAll { $0.path == normalized.path }
        items.insert(
            RecentFile(
                id: UUID(),
                name: normalized.lastPathComponent,
                path: normalized.path,
                bookmark: bookmark,
                lastOpened: Date()
            ),
            at: 0
        )
        if items.count > maxItems {
            items = Array(items.prefix(maxItems))
        }
        save()
    }

    func remove(_ item: RecentFile) {
        items.removeAll { $0.id == item.id }
        save()
    }

    func resolve(_ item: RecentFile) -> URL? {
        var stale = false
        guard let url = try? URL(
            resolvingBookmarkData: item.bookmark,
            options: [.withoutUI],
            relativeTo: nil,
            bookmarkDataIsStale: &stale
        ) else { return nil }

        let accessed = url.startAccessingSecurityScopedResource()
        let exists = FileManager.default.fileExists(atPath: url.path) && !url.hasDirectoryPath
        if accessed { url.stopAccessingSecurityScopedResource() }
        return exists ? url : nil
    }

    func pruneInvalid() {
        var kept: [RecentFile] = []
        var changed = false

        for item in items {
            var stale = false
            guard let url = try? URL(
                resolvingBookmarkData: item.bookmark,
                options: [.withoutUI],
                relativeTo: nil,
                bookmarkDataIsStale: &stale
            ) else {
                changed = true
                continue
            }

            let accessed = url.startAccessingSecurityScopedResource()
            defer {
                if accessed { url.stopAccessingSecurityScopedResource() }
            }

            guard FileManager.default.fileExists(atPath: url.path), !url.hasDirectoryPath else {
                changed = true
                continue
            }

            var updated = item
            let newName = url.lastPathComponent
            let newPath = url.standardizedFileURL.path
            if newName != updated.name || newPath != updated.path {
                updated.name = newName
                updated.path = newPath
                changed = true
            }
            if stale, let refreshed = try? url.bookmarkData(
                options: [],
                includingResourceValuesForKeys: nil,
                relativeTo: nil
            ) {
                updated.bookmark = refreshed
                changed = true
            }
            kept.append(updated)
        }

        if changed || kept.count != items.count {
            items = kept
            save()
        }
    }
}
