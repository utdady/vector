import Foundation

/// Owns the Rust database handle. All calls hop off the main actor.
actor CoreStore {
    private var handle: OpaquePointer?
    private let openError: String?

    init(path: String) {
        handle = path.withCString { vector_open($0) }
        if handle == nil {
            if let raw = vector_open_error() {
                defer { vector_string_free(raw) }
                let text = String(cString: raw)
                openError = text.isEmpty ? nil : text
            } else {
                openError = nil
            }
        } else {
            openError = nil
        }
    }

    deinit {
        if let handle {
            vector_close(handle)
        }
    }

    func snapshot() throws -> Snapshot {
        guard let handle else { throw StoreFailure.message(openError ?? "Could not open the Vector database.") }
        return try decode(vector_snapshot(handle))
    }

    func command(_ object: [String: Any]) throws -> Snapshot {
        guard let handle else { throw StoreFailure.message(openError ?? "Could not open the Vector database.") }
        let data = try JSONSerialization.data(withJSONObject: object)
        guard let json = String(data: data, encoding: .utf8) else { throw StoreFailure.badCommand }
        return try json.withCString { ptr in
            try decode(vector_command(handle, ptr))
        }
    }

    private func decode(_ raw: UnsafeMutablePointer<CChar>?) throws -> Snapshot {
        guard let raw else { throw StoreFailure.empty }
        defer { vector_string_free(raw) }
        let data = Data(String(cString: raw).utf8)
        if let object = try JSONSerialization.jsonObject(with: data) as? [String: Any],
           object["today"] == nil,
           let message = object["error"] as? String {
            throw StoreFailure.message(message)
        }
        return try JSONDecoder().decode(Snapshot.self, from: data)
    }
}

enum StoreFailure: LocalizedError {
    case open
    case empty
    case badCommand
    case message(String)

    var errorDescription: String? {
        switch self {
        case .open: return "Could not open the Vector database."
        case .empty: return "The Vector core returned nothing."
        case .badCommand: return "Could not encode that action."
        case .message(let text): return text
        }
    }
}
