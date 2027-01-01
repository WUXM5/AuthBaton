import AppKit
import Foundation

// Directory polling and relative-time labels have separate observation paths.
@MainActor
final class ServiceController: ObservableObject {
    static let shared = ServiceController()
    @Published private(set) var snapshot: Snapshot?
    @Published private(set) var isRefreshing = false
    @Published private(set) var errorText: String?
    @Published private(set) var isConnected = false
    @Published private(set) var isConnecting = false
    @Published private var shownLogin: LoginAttempt?
    private(set) var login: LoginAttempt? {
        get { shownLogin }
        set { if newValue != shownLogin { shownLogin = newValue } }
    }
    // The attempt only names its provider; this is the account the app started it for.
    @Published private(set) var loginTarget: LoginTarget?
    @Published private(set) var loginBusy = false
    @Published private(set) var loginError: String?
    let directories = DirectoryState()
    private var nextClockRefresh = ContinuousClock.now
    private(set) var directory: AccountDirectory? {
        get { directories.directory }
        set {
            directories.directory = newValue
            if newValue != nil && ContinuousClock.now >= nextClockRefresh {
                nextClockRefresh = .now + .seconds(10)
                DisplayClock.shared.refresh()
            }
        }
    }
    @Published private(set) var accountError: String?
    @Published private(set) var accountErrorID: String?
    @Published private(set) var relayNotice: (provider: String, text: String)?
    private var noticeExpiry: Task<Void, Never>?
    @Published private(set) var directoryError: String?
    @Published private(set) var accountBusy = false
    @Published private(set) var quotaRequests: Set<String> = []
    @Published private(set) var quotaErrors: [String: String] = [:]
    // Requests for more than one account under way: "" for whatever is due, or a tool.
    private var quotaSweeps: Set<String> = []
    private var directoryTask: Task<Void, Never>?
    private var process: Process?
    private var lifetimePipe: Pipe?
    private var loginTask: Task<Void, Never>?
    private var connectionFailures = 0

    var socketPath: String {
        FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/AuthManager/service.sock").path
    }

    // Restarting cancels an official login and would cut off an operation in flight.
    var canRestart: Bool {
        !isConnecting && !isRefreshing && login?.isActive != true && !loginBusy && directory?.busy != true && !accountBusy
    }

    func start() async {
        guard !isConnecting, !isConnected, process == nil else { return }
        isConnecting = true
        defer { isConnecting = false }
        // The service belongs to the app: a caller that stops waiting must not abandon the handshake.
        await Task { await connect() }.value
    }

    private func connect() async {
        do {
            try await launchUntilReady()
            await refresh()
            await reloadAccounts()
            watchAccounts()
            await pollLogin()
            if login?.isActive == true { watchLogin() }
        } catch {
            errorText = error.localizedDescription
        }
    }

    // A service that was just told to quit keeps the lock while it stops its jobs, and a new one
    // exits at once until then. Each retry starts only after our previous child has exited.
    private func launchUntilReady() async throws {
        let path = socketPath
        for attempt in 0..<8 {
            if attempt > 0 { try await Task.sleep(for: .seconds(1)) }
            let child = try launchService()
            // A stale socket can remain after SIGTERM; readiness is an RPC fact.
            for _ in 0..<30 {
                if (try? await Task.detached { try IPCClient.ping(socketPath: path) }.value) != nil { return }
                if !child.isRunning { break }
                try await Task.sleep(for: .milliseconds(50))
            }
            if child.isRunning { throw ServiceError.connection }
        }
        throw ServiceError.connection
    }

    func refresh() async {
        guard !isRefreshing else { return }
        isRefreshing = true
        defer { isRefreshing = false }
        let path = socketPath
        do {
            let result = try await Task.detached(priority: .userInitiated) {
                try IPCClient.snapshot(socketPath: path)
            }.value
            if snapshot != result { snapshot = result }
            if errorText != nil { errorText = nil }
            reached(nil)
            await reloadAccounts()
        } catch {
            errorText = error.localizedDescription
            reached(error)
        }
    }

    func restart() async {
        guard canRestart else { return }
        isConnecting = true
        defer { isConnecting = false }
        stop()
        // Wait for our own child to exit before starting another lock owner.
        if let process, process.isRunning {
            await Task.detached { process.waitUntilExit() }.value
        }
        self.process = nil
        await connect()
    }

    func stop() {
        loginTask?.cancel()
        directoryTask?.cancel()
        // EOF tells the Rust owner to cancel and reap its official login child.
        try? lifetimePipe?.fileHandleForWriting.close()
        lifetimePipe = nil
        disconnect(nil)
    }

    // Every answer shows the service is there. A few connection failures in a row mean it is not,
    // and what it published earlier must not stay on screen as if it were current.
    private func reached(_ error: Error?) {
        guard let error else {
            connectionFailures = 0
            if !isConnected { isConnected = true; errorText = nil }
            return
        }
        guard case ServiceError.connection = error else { return }
        connectionFailures += 1
        if connectionFailures >= 3, isConnected {
            disconnect("后台服务没响应，账号和额度暂停显示；恢复后会自动刷新，也可以重新连接。")
        }
    }

    // Accounts, quota and login attempts all live in the service; without it none of them is current.
    private func disconnect(_ message: String?) {
        isConnected = false
        directory = nil
        login = nil
        errorText = message
    }

    // A child that exits without stop() having closed its pipe has crashed or quit on its own.
    // It is not restarted behind the user's back: whatever made it exit may need a look first.
    // While connecting, the handshake judges its own child.
    private func exited(_ child: Process) {
        guard child === process else { return }
        process = nil
        guard lifetimePipe != nil, !isConnecting else { return }
        stop()
        errorText = "后台服务已退出，账号和额度不再更新；重新连接后恢复。"
    }
    func resetHistory(accountID: String?, before: String? = nil) async throws -> ResetHistoryPage {
        let path = socketPath
        return try await Task.detached {
            try IPCClient.resetHistory(accountID: accountID, before: before, socketPath: path)
        }.value
    }

    func startLogin(provider: String, label: String, accountID: String? = nil, cloudAccountID: String? = nil) async {
        loginBusy = true
        await accountOperation("accounts.login", params: LoginParams(provider: provider, id: accountID, label: label, cloud_account_id: cloudAccountID))
        loginBusy = false
        loginError = accountError
        if accountError == nil { loginTarget = LoginTarget(accountID: accountID, cloudAccountID: cloudAccountID) }
        watchLogin()
    }

    func cancelLogin() async {
        guard let login else { return }
        await loginOperation("login.cancel", params: LoginParams(attempt_id: login.attemptId))
        if self.login?.isActive != true { await refresh() }
    }

    func submitLoginCode(_ code: String) async {
        guard let login else { return }
        await loginOperation("login.code", params: LoginParams(attempt_id: login.attemptId, code: code))
    }

    func clearLogin() {
        guard login?.isActive != true else { return }
        login = nil
        loginTarget = nil
        loginError = nil
    }

    private func loginOperation(_ method: String, params: LoginParams) async {
        guard !loginBusy else { return }
        loginBusy = true
        defer { loginBusy = false }
        let path = socketPath
        do {
            login = try await Task.detached { try IPCClient.login(method: method, params: params, socketPath: path) }.value.attempt
            loginError = nil
        } catch { loginError = error.localizedDescription }
    }

    private func pollLogin() async {
        let path = socketPath
        do {
            login = try await Task.detached { try IPCClient.login(method: "login.status", socketPath: path) }.value.attempt
            if loginError != nil { loginError = nil }
        } catch { loginError = error.localizedDescription }
    }

    private func watchLogin() {
        loginTask?.cancel()
        loginTask = Task {
            while !Task.isCancelled && login?.isActive == true {
                do { try await Task.sleep(for: .milliseconds(500)) } catch { return }
                if !loginBusy { await pollLogin() }
            }
            if !Task.isCancelled { await refresh() }
        }
    }

    func clearAccountError() {
        accountError = nil
        accountErrorID = nil
    }

    private func relayMessage(_ text: String?, for account: ManagedAccount) {
        noticeExpiry?.cancel()
        guard let text else { relayNotice = nil; return }
        relayNotice = (account.provider, text)
        noticeExpiry = Task { [weak self] in
            try? await Task.sleep(for: .seconds(4))
            if !Task.isCancelled { self?.relayNotice = nil }
        }
    }

    // Only a service-verified set of current turns may offer a stop button. Closing the
    // sheet, pressing Return or pressing Esc all leave both the account and the turns alone.
    private func askToStop(_ account: ManagedAccount, count: Int, canStop: Bool) async -> Bool {
        guard count > 0, let window = NSApp.keyWindow ?? NSApp.mainWindow else { return false }
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "自动接力队列暂无可用账号"
        alert.informativeText = canStop
            ? "移出 \(account.label) 后，\(count) 个正在使用它的对话将终止当前回合。\n\n当前登录和对话记录会保留。"
            : "\(account.label) 还有 \(count) 个对话正在进行。请先在客户端停止当前回合，再移出账号。"
        let cancel = alert.addButton(withTitle: canStop ? "取消" : "知道了")
        if canStop {
            let stop = alert.addButton(withTitle: "停止并移出")
            stop.hasDestructiveAction = true
            stop.keyEquivalent = ""
        }
        alert.window.defaultButtonCell = cancel.cell as? NSButtonCell
        // AppKit clears a button's Escape shortcut when it becomes the default button.
        // Limit these shortcuts to this sheet, including the numeric keypad's Enter.
        let sheet = alert.window
        let monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
            guard event.window === sheet, [53, 36, 76].contains(event.keyCode) else { return event }
            cancel.performClick(nil)
            return nil
        }
        defer { if let monitor { NSEvent.removeMonitor(monitor) } }
        let choice = await alert.beginSheetModal(for: window)
        return canStop && choice == .alertSecondButtonReturn
    }

    private func leaveRelay(_ account: ManagedAccount) async throws {
        clearAccountError()
        let path = socketPath
        var request = LoginParams(id: account.id)
        for _ in 0..<48 {
            try Task.checkCancellation()
            let params = request
            let result = try await Task.detached {
                try IPCClient.accounts(method: "accounts.relay_leave", params: params, socketPath: path)
            }.value
            if let next = result.directory { directory = next }
            guard let leave = result.relayLeave else { break }
            switch leave.state {
            case "checking":
                guard let token = leave.token else { break }
                relayMessage("正在核对可用账号和对话…", for: account)
                request = LoginParams(id: account.id, leave_token: token)
                try await Task.sleep(for: .milliseconds(250))
                continue
            case "manual", "confirm":
                relayMessage(nil, for: account)
                let canStop = leave.state == "confirm" && leave.token != nil
                guard await askToStop(account, count: leave.count ?? 0, canStop: canStop) else { return }
                request = LoginParams(id: account.id, confirm: true, leave_token: leave.token)
                continue
            case "retained":
                relayMessage("已移出自动接力，继续使用 \(account.label)", for: account)
                return
            case "switching":
                let name = directory?.accounts.first { $0.id == leave.target }?.label ?? "下一个账号"
                relayMessage("正在切换到 \(name)…", for: account)
                return
            case "stopping":
                relayMessage("正在停止已确认的回合…", for: account)
                return
            case "removed", "switched":
                relayMessage(nil, for: account)
                return
            default: break
            }
            break
        }
        relayMessage(nil, for: account)
        accountError = "暂时无法确认可用账号或对话状态，未移出账号。请稍后重试。"
    }

    func accountOperation(_ method: String, params: LoginParams = LoginParams()) async {
        guard !accountBusy else {
            accountError = "上一个操作还没完成，稍后再试"
            accountErrorID = params.id
            return
        }
        accountBusy = true
        defer { accountBusy = false }
        let path = socketPath
        if method == "accounts.relay_leave" {
            guard let account = directory?.accounts.first(where: { $0.id == params.id }) else { return }
            do { try await leaveRelay(account) }
            catch {
                relayMessage(nil, for: account)
                accountError = error.localizedDescription
                accountErrorID = nil
            }
            return
        }
        do {
            let result = try await Task.detached { try IPCClient.accounts(method: method, params: params, socketPath: path) }.value
            if let next = result.directory { directory = next }
            if method == "accounts.login" { login = result.attempt }
            if result.needsSwitch != nil {
                // Disconnecting a source while one of its rows is in use: the service asks to switch away first.
                accountError = "有外部账号在用：先换到本机账号再断开，或选「换回本机账号并断开」。"
                accountErrorID = params.id
            } else {
                accountError = nil
                accountErrorID = nil
            }
        } catch { accountError = error.localizedDescription; accountErrorID = params.id }
    }

    func reloadAccounts() async {
        guard !accountBusy else { return }
        let path = socketPath
        do {
            let result = try await Task.detached { try IPCClient.accounts(socketPath: path) }.value
            // A poll that stop() cancelled must not bring back the state of the service it left.
            guard !Task.isCancelled else { return }
            reached(nil)
            if let next = result.directory { directory = next }
            if directoryError != nil { directoryError = nil }
            if result.attempt?.isActive == true || (login != nil && login?.attemptId == result.attempt?.attemptId) { login = result.attempt }
        } catch {
            guard !Task.isCancelled else { return }
            if directoryError != error.localizedDescription { directoryError = error.localizedDescription }
            reached(error)
        }
    }

    // Whatever is due, when a page opens or the app comes forward.
    func refreshQuotaIfNeeded() async {
        guard isConnected else { return }
        await checkQuota()
    }

    // A person pressed refresh: every account of the tool (of both, without one) is asked for again. The service
    // leaves out those it queried within the last 30 seconds and those the endpoint limits for now. Without a tool,
    // also the Antigravity account in use, the one 账号 and the menu bar show.
    func refreshQuota(_ provider: String? = nil) async {
        guard isConnected else { return }
        for tool in provider.map({ [$0] }) ?? ["codex", "claude"] { await checkQuota(provider: tool) }
        if provider == nil, let account = directory?.antigravity?.current {
            await passive("accounts.antigravity", LoginParams(account: account, antigravity_action: "refresh"))
        }
    }

    // Reads who the CLIs' default sign-ins belong to, for 「导入」 to show and name the account after.
    func readClientSignIns() async { await passive("accounts.clients", LoginParams()) }

    // Keeps the service reading traffic and nearby networks while a page that shows them is open.
    func watchNetwork() async { await passive("accounts.network", LoginParams(network_action: "watch")) }

    // Not an account operation: it must not wait for one, report "上一项操作尚未完成" or put an error into a sheet.
    private func passive(_ method: String, _ params: LoginParams) async {
        guard isConnected else { return }
        let path = socketPath
        if let result = try? await Task.detached(operation: {
            try IPCClient.accounts(method: method, params: params, socketPath: path)
        }).value, !Task.isCancelled {
            if let next = result.directory { directory = next }
        }
    }

    func checkQuota(id: String? = nil, provider: String? = nil) async {
        if let id {
            guard quotaRequests.insert(id).inserted else { return }
        } else {
            guard quotaSweeps.insert(provider ?? "").inserted else { return }
        }
        defer {
            if let id { quotaRequests.remove(id) }
            else { quotaSweeps.remove(provider ?? "") }
        }
        let path = socketPath
        do {
            let result = try await Task.detached {
                try IPCClient.accounts(method: "accounts.quota", params: LoginParams(provider: provider, id: id), socketPath: path)
            }.value
            if let next = result.directory { directory = next }
            if let id {
                if quotaErrors[id] != nil { quotaErrors[id] = nil }
            } else if directoryError != nil { directoryError = nil }
        } catch {
            if let id { quotaErrors[id] = error.localizedDescription }
            else { directoryError = error.localizedDescription }
        }
    }

    private func watchAccounts() {
        directoryTask?.cancel()
        directoryTask = Task {
            while !Task.isCancelled {
                do { try await Task.sleep(for: pollInterval) } catch { return }
                await reloadAccounts()
            }
        }
    }

    // Set while the Chrome 登录同步 sheet is open.
    var watchingChromeSync = false

    var pollInterval: Duration {
        let chrome = directory?.claudeDesktop?.chromeSync
        // Chrome sync waiting for the person (its extension not in Chrome yet, a sign-in to finish there) can
        // last for days: only the sheet that shows the wait follows it closely.
        let chromeWaits = watchingChromeSync && (chrome?.state == "awaiting_login" || (chrome?.enabled == true && chrome?.connected == false))
        // A Claude desktop switch reports each step; follow it closely while it runs.
        // A network switch too; while its page or the menu bar shows it, once a second.
        return directory?.claudeDesktop?.busy == true
            || directory?.claudeDesktop?.codeRelay?.busy == true
            || chrome?.busy == true
            || chromeWaits
            || directory?.network?.switching == true
            // An Antigravity sign-in brings its page, a switch its result.
            || directory?.grok?.busy == true || directory?.antigravity?.operation?.running == true ? .milliseconds(500)
            : directory?.network?.watching == true ? .seconds(1) : .seconds(2)
    }

    // Up to 0.53.5 a fresh install's first folder was made by usage-service, readable by others. auth-service refuses
    // such a folder and never changes one, so those installs could not connect until it is closed here.
    static func makePrivate(_ folder: String) {
        guard let attributes = try? FileManager.default.attributesOfItem(atPath: folder),
              attributes[.type] as? FileAttributeType == .typeDirectory,
              let mode = attributes[.posixPermissions] as? Int, mode & 0o077 != 0 else { return }
        try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: folder)
    }

    private func launchService() throws -> Process {
        guard let directory = Bundle.main.executableURL?.deletingLastPathComponent() else {
            throw ServiceError.missingExecutable
        }
        let executable = directory.appendingPathComponent("auth-service")
        guard FileManager.default.isExecutableFile(atPath: executable.path) else {
            throw ServiceError.missingExecutable
        }
        Self.makePrivate((socketPath as NSString).deletingLastPathComponent)
        let child = Process()
        child.executableURL = executable
        child.arguments = ["serve", "--socket", socketPath, "--managed"]
        let pipe = Pipe()
        child.standardInput = pipe
        child.standardOutput = FileHandle.nullDevice
        child.standardError = FileHandle.nullDevice
        child.terminationHandler = { [weak self] child in
            Task { @MainActor in self?.exited(child) }
        }
        try child.run()
        lifetimePipe = pipe
        process = child
        return child
    }
}
