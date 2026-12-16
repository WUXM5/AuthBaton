import Foundation

// The usage page reads the usage database through the bundled usage-service, on a background thread; the
// service's own loop only imports (services/auth-service/src/usage.rs). A 30-day dashboard takes about 0.4 s.
struct LiveUsageBackend: UsageBackend {
    let binary: URL
    let database: URL
    let socketPath: String

    // Next to the app's own executable, as the service finds it; nil in a build without it.
    static func bundled(socketPath: String) -> LiveUsageBackend? {
        guard let binary = Bundle.main.executableURL?.deletingLastPathComponent().appendingPathComponent("usage-service"),
              FileManager.default.isExecutableFile(atPath: binary.path) else { return nil }
        let database = URL(fileURLWithPath: socketPath).deletingLastPathComponent().appendingPathComponent("usage.sqlite3")
        return LiveUsageBackend(binary: binary, database: database, socketPath: socketPath)
    }

    func query(_ request: UsageRequest) async throws -> Data {
        let (binary, database) = (binary, database)
        let input = try JSONEncoder().encode(request)
        return try await Task.detached(priority: .userInitiated) {
            try Self.run(binary: binary, database: database, input: input)
        }.value
    }

    private static func run(binary: URL, database: URL, input: Data) throws -> Data {
        let process = Process()
        process.executableURL = binary
        process.arguments = [database.path, "query"]
        let stdin = Pipe(), stdout = Pipe()
        process.standardInput = stdin
        process.standardOutput = stdout
        process.standardError = FileHandle.nullDevice
        try process.run()
        stdin.fileHandleForWriting.write(input)
        try? stdin.fileHandleForWriting.close()
        let output = stdout.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        guard let answer = try? JSONSerialization.jsonObject(with: output) as? [String: Any] else {
            throw UsageFailure(message: "用量统计没有回应")
        }
        guard answer["ok"] as? Bool == true else {
            throw UsageFailure(message: answer["error"] as? String ?? "用量统计出错了")
        }
        return try JSONSerialization.data(withJSONObject: answer["result"] ?? NSNull(), options: [.fragmentsAllowed])
    }

    func status() async -> UsageServiceStatus? {
        let path = socketPath
        return try? await Task.detached { try IPCClient.usage(method: "usage.status", socketPath: path) }.value
    }

    func relayPace(provider: String) async -> RelayPaceReply? {
        let path = socketPath
        return try? await Task.detached(priority: .utility) {
            try IPCClient.relayPace(provider: provider, socketPath: path)
        }.value
    }

    func syncSoon() async {
        let path = socketPath
        _ = try? await Task.detached { try IPCClient.usage(method: "usage.sync", socketPath: path) }.value
    }
}
