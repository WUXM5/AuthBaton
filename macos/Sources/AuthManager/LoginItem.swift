import ServiceManagement

// 登录 Mac 时启动 (12-28). macOS keeps the login item and can take it off in System Settings, so its state is read, not saved.
@MainActor
final class LoginItem: ObservableObject {
    // waiting: registered, but macOS wants it allowed in System Settings first.
    enum State { case off, waiting, on }
    static let shared = LoginItem()
    @Published private(set) var state = LoginItem.read()
    @Published private(set) var error: String?

    func reload() {
        error = nil
        state = Self.read()
    }

    func set(_ on: Bool) {
        reload()
        do {
            try on ? SMAppService.mainApp.register() : SMAppService.mainApp.unregister()
        } catch {
            // Taken off in System Settings: register() refuses, and the state says where to allow it.
            if Self.read() != .waiting { self.error = "没设成：\(error.localizedDescription)" }
        }
        state = Self.read()
    }

    func openSystemSettings() { SMAppService.openSystemSettingsLoginItems() }

    private static func read() -> State {
        switch SMAppService.mainApp.status {
        case .enabled: .on
        case .requiresApproval: .waiting
        default: .off
        }
    }
}
