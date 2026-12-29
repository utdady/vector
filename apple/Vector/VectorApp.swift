import SwiftUI

@main
struct VectorApp: App {
    @StateObject private var model = AppModel()

    var body: some Scene {
        WindowGroup {
            RootView()
                .environmentObject(model)
                .preferredColorScheme(.dark)
                .task { await model.reload() }
        }
    }
}

@MainActor
final class AppModel: ObservableObject {
    @Published var snapshot = Snapshot.empty
    @Published var error: String?
    @Published var draft = ""

    private let store: CoreStore
    private let dataDir: URL

    init() {
        let dir = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Vector", isDirectory: true)
        dataDir = dir
        var setupError: String?
        do {
            try Self.protectDataFolder(dir)
        } catch {
            setupError = error.localizedDescription
        }
        store = CoreStore(path: dir.appendingPathComponent("vector.db").path)
        do {
            try Self.protectDatabaseFiles(dir)
        } catch {
            setupError = error.localizedDescription
        }
        self.error = setupError
    }

    func reload() async {
        do {
            snapshot = try await store.snapshot()
            try Self.protectDatabaseFiles(dataDir)
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
    }

    func run(_ command: [String: Any]) async {
        do {
            snapshot = try await store.command(command)
            try Self.protectDatabaseFiles(dataDir)
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
    }

    func add(defaultDueToday: Bool) async {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        await run(["op": "add", "text": text, "default_due_today": defaultDueToday])
        if error == nil { draft = "" }
    }

    private static func protectDataFolder(_ dir: URL) throws {
        try FileManager.default.createDirectory(
            at: dir,
            withIntermediateDirectories: true,
            attributes: [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication]
        )
        var folder = dir
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try folder.setResourceValues(values)
        try FileManager.default.setAttributes(
            [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication],
            ofItemAtPath: dir.path
        )
    }

    private static func protectDatabaseFiles(_ dir: URL) throws {
        let fm = FileManager.default
        for name in ["vector.db", "vector.db-wal", "vector.db-shm"] {
            let url = dir.appendingPathComponent(name)
            guard fm.fileExists(atPath: url.path) else { continue }
            var file = url
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try file.setResourceValues(values)
            try fm.setAttributes(
                [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication],
                ofItemAtPath: url.path
            )
        }
    }
}
