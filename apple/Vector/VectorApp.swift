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

    init() {
        let dir = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Vector", isDirectory: true)
        store = CoreStore(path: dir.appendingPathComponent("vector.db").path)
    }

    func reload() async {
        do {
            snapshot = try await store.snapshot()
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
    }

    func run(_ command: [String: Any]) async {
        do {
            snapshot = try await store.command(command)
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
}
