import AppKit
import Sparkle

// Sparkle runs only in builds that name a feed: scripts/build.sh writes SUFeedURL when AUTHMANAGER_UPDATE_FEED is set.
// It looks every hour and downloads a new version on its own. Once one is ready, Sparkle's window asks whether to install
// it now, at a moment that interrupts nobody (12-02, 用户「不打扰时弹」「第二天再弹」「在弹窗前就先下载好」): within
// five minutes of launch with AuthBaton in front, after five minutes with no input, or when someone brings AuthBaton to
// the front or clicks its menu bar item. 「退出应用时安装」 puts that version off for a day; quitting installs a downloaded
// update whatever was chosen.
@MainActor
final class AppUpdater: NSObject, SPUUpdaterDelegate {
    static let shared = AppUpdater()
    static let enabled = Bundle.main.object(forInfoDictionaryKey: "SUFeedURL") != nil
    // "<version>|<unix seconds>": no asking about that version before then.
    static let remindKey = "update.remindAfter"
    static let launchGrace: TimeInterval = 300
    static let awayAfter: TimeInterval = 300
    static let remindLater: TimeInterval = 86400

    private var controller: SPUStandardUpdaterController?
    private var pendingRelaunch: (() -> Void)?
    // Downloaded and waiting to be offered, and whether Sparkle's window is asking now.
    private var ready: SUAppcastItem?
    private var asking = false
    private let launchedAt = Date()

    func start() {
        guard Self.enabled, controller == nil else { return }
        controller = SPUStandardUpdaterController(startingUpdater: true, updaterDelegate: self, userDriverDelegate: nil)
    }

    // 自动检查更新 in 设置 (12-28); Sparkle keeps the choice. 检查更新… still works while it is off.
    var automatic: Bool {
        get { controller?.updater.automaticallyChecksForUpdates ?? false }
        set { controller?.updater.automaticallyChecksForUpdates = newValue }
    }

    func checkForUpdates() {
        controller?.checkForUpdates(nil)
    }

    // Someone came to AuthBaton: its window came to the front, or the menu bar item was clicked.
    func personHere() {
        offer(here: true)
    }

    // "Install and Relaunch" quits the app and the service with it. Wait until no login or operation is in flight and
    // no sheet is open: AppKit refuses to quit while a window has a sheet, and Sparkle does not ask a second time.
    private var canRelaunch: Bool {
        ServiceController.shared.canRestart && NSApp.windows.allSatisfy { $0.attachedSheet == nil }
    }

    func updater(_ updater: SPUUpdater, shouldPostponeRelaunchForUpdate item: SUAppcastItem, untilInvokingBlock installHandler: @escaping () -> Void) -> Bool {
        guard !canRelaunch else { return false }
        pendingRelaunch = installHandler
        Task { await relaunchWhenIdle() }
        return true
    }

    // Downloaded and checked, set to go in on quit; Sparkle alone would wait a week before saying anything. Returning
    // false ends this session, so that checkForUpdates() can bring up Sparkle's window for it (a held session refuses).
    func updater(_ updater: SPUUpdater, willInstallUpdateOnQuit item: SUAppcastItem, immediateInstallationBlock immediateInstallHandler: @escaping () -> Void) -> Bool {
        let waiting = ready != nil
        ready = item
        if !waiting { Task { await offerWhenCalm() } }
        return false
    }

    func updater(_ updater: SPUUpdater, userDidMake choice: SPUUserUpdateChoice, forUpdate updateItem: SUAppcastItem, state: SPUUserUpdateState) {
        asking = false
        switch choice {
        case .dismiss: Self.remind(updateItem.versionString, after: Date().addingTimeInterval(Self.remindLater))
        case .skip: Self.remind(updateItem.versionString, after: .distantFuture)
        default: break
        }
    }

    private func relaunchWhenIdle() async {
        while !canRelaunch {
            try? await Task.sleep(for: .seconds(2))
        }
        let relaunch = pendingRelaunch
        pendingRelaunch = nil
        relaunch?()
    }

    private func offerWhenCalm() async {
        while ready != nil {
            offer(here: false)
            try? await Task.sleep(for: .seconds(30))
        }
    }

    private func offer(here: Bool) {
        guard automatic, let item = ready, !asking, Date() >= Self.remindAfter(item.versionString),
              let updater = controller?.updater, !updater.sessionInProgress else { return }
        // Just opened, and still in front: started at login with someone already typing elsewhere does not count.
        let fresh = NSApp.isActive && Date().timeIntervalSince(launchedAt) < Self.launchGrace
        let idle = CGEventSource.secondsSinceLastEventType(.combinedSessionState, eventType: CGEventType(rawValue: ~0)!)
        guard here || fresh || idle >= Self.awayAfter else { return }
        asking = true
        // Sparkle's window opens behind other apps' windows otherwise (the menu bar click, the person away).
        NSApplication.shared.activate(ignoringOtherApps: true)
        controller?.checkForUpdates(nil)
    }

    static func remindAfter(_ version: String) -> Date {
        guard let mark = UserDefaults.standard.string(forKey: remindKey) else { return .distantPast }
        let parts = mark.split(separator: "|").map(String.init)
        guard parts.count == 2, parts[0] == version, let at = Double(parts[1]) else { return .distantPast }
        return Date(timeIntervalSince1970: at)
    }

    static func remind(_ version: String, after date: Date) {
        UserDefaults.standard.set("\(version)|\(date.timeIntervalSince1970)", forKey: remindKey)
    }
}
