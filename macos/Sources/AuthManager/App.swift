import AppKit
import Combine
import SwiftUI

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    var reopenWindow: (() -> Void)?
    private var firstDirectory: AnyCancellable?

    func applicationDidFinishLaunching(_ notification: Notification) {
        ChangelogModel.shared.launch()
        // With no version recorded, the first accounts list tells an existing user from a fresh install (12-01).
        firstDirectory = ServiceController.shared.directories.changes.receive(on: RunLoop.main).sink { [weak self] _ in
            guard let directory = ServiceController.shared.directory else { return }
            let guided = [Onboarding.codexKey, Onboarding.claudeKey].contains { UserDefaults.standard.string(forKey: $0) == Onboarding.done }
            ChangelogModel.shared.firstSight(existing: !directory.accounts.isEmpty || guided)
            self?.firstDirectory = nil
        }
        // The service runs with the app, not with the window: closing the window must not cut its start short.
        Task { await ServiceController.shared.start() }
        UsageStore.shared.backend = LiveUsageBackend.bundled(socketPath: ServiceController.shared.socketPath)
        AppUpdater.shared.start()
        MenuBarController.shared.start { [weak self] in self?.reopenWindow?() }
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }

    func applicationDidBecomeActive(_ notification: Notification) {
        Task { await ServiceController.shared.refreshQuotaIfNeeded() }
        ChangelogModel.shared.activated()
        AppUpdater.shared.personHere()
    }

    func applicationDidResignActive(_ notification: Notification) {
        ChangelogModel.shared.resigned()
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        if !flag { reopenWindow?() }
        return true
    }

    func applicationWillTerminate(_ notification: Notification) {
        ServiceController.shared.stop()
    }
}

@main
struct AuthManagerApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @StateObject private var service = ServiceController.shared

    var body: some Scene {
        Window("AuthBaton", id: "main") {
            ManagedWindow(delegate: delegate).environmentObject(service)
        }
        // The sidebar runs up under the traffic lights; pages carry their own titles.
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 1020, height: 660)
        .commands {
            CommandGroup(replacing: .appSettings) {
                Button("设置…") {
                    AppNavigation.shared.show(.settings)
                    delegate.reopenWindow?()
                }
                .keyboardShortcut(",")
            }
            CommandGroup(after: .appInfo) {
                if AppUpdater.enabled {
                    Button("检查更新…") { AppUpdater.shared.checkForUpdates() }
                }
                Button("更新记录…") {
                    ChangelogModel.shared.showAll()
                    delegate.reopenWindow?()
                }
            }
            CommandGroup(after: .newItem) {
                Button("刷新状态与额度") { Task { await service.refresh(); await service.refreshQuota() } }
                    .keyboardShortcut("r")
                    .disabled(service.isRefreshing)
            }
        }
    }
}

private struct ManagedWindow: View {
    let delegate: AppDelegate
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        DashboardView().onAppear {
            delegate.reopenWindow = {
                ChangelogModel.shared.opened()
                openWindow(id: "main")
                Task { await ServiceController.shared.refreshQuotaIfNeeded() }
            }
        }
    }
}
