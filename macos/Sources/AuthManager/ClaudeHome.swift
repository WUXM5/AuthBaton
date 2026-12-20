import SwiftUI

// Claude: Claude Code and Claude 桌面 on one page. Quota and reset cards belong to the account, so each
// account shows once; which client it is switched into depends on how this Mac uses Claude.

// How this Mac uses Claude. Until someone picks, what is set up here decides.
enum ClaudeUse: String, CaseIterable {
    case code, desktop, both

    static let key = "claude.use"
    static let scopeKey = "claude.switchScope"
    static let driftKey = "claude.driftDismissed"

    var title: String {
        switch self {
        case .code: "只用 Code"
        case .desktop: "只用桌面"
        case .both: "Code 与桌面"
        }
    }

    var menuTitle: String {
        switch self {
        case .code: "只用 Claude Code"
        case .desktop: "只用 Claude 桌面"
        case .both: "Code 与桌面都用"
        }
    }

    var code: Bool { self != .desktop }
    var desk: Bool { self != .code }

    static func resolve(_ setting: String, _ directory: AccountDirectory) -> ClaudeUse {
        if let use = ClaudeUse(rawValue: setting) { return use }
        let code = !directory.relay("claude").isEmpty
        let desk = directory.claudeDesktop.map { $0.installed && !$0.known.isEmpty } ?? false
        return code && desk ? .both : desk ? .desktop : .code
    }
}

// Where 换上 sends an account when both clients are in use; remembered from the last choice.
enum SwitchScope: String, CaseIterable {
    case both, code, desktop

    // Until someone picks: with 无感换号 on the desktop's Code tab already follows Code, so 换上 moves Code
    // only and leaves Claude 桌面's chat / work where it is (11-22); without it, both.
    static func remembered(_ setting: String?, _ directory: AccountDirectory?) -> SwitchScope {
        SwitchScope(rawValue: setting ?? "") ?? (directory?.claudeDesktop?.codeRelay?.enabled == true ? .code : .both)
    }

    var title: String {
        switch self {
        case .both: "一起换"
        case .code: "只换 Code"
        case .desktop: "只换桌面"
        }
    }
}

// One Claude account: its AuthBaton login (what Claude Code uses, and what quota and reset cards need),
// its saved Claude 桌面 login, or both.
struct ClaudeEntry: Identifiable {
    let cli: ManagedAccount?
    let desk: ClaudeDesktopStatus.Account?

    var id: String { cli?.id ?? "desktop:" + (desk?.handle ?? "") }
    var name: String { cli?.displayName ?? desk?.display ?? "" }
    var inCode: Bool { cli?.native == true }
    var inDesk: Bool { desk?.inUse == true }
    var inUse: Bool { inCode || inDesk }

    // Code-mode pages list AuthBaton logins in relay order; desktop pages list Claude 桌面's numbered list first.
    static func all(_ directory: AccountDirectory, use: ClaudeUse) -> [ClaudeEntry] {
        let known = directory.claudeDesktop?.known ?? []
        let relay = directory.relay("claude")
        let linked = Dictionary(known.compactMap { desk in desk.linkedAccount.map { ($0, desk) } }, uniquingKeysWith: { first, _ in first })
        let paired = relay.map { ClaudeEntry(cli: $0, desk: use.desk ? linked[$0.id] : nil) }
        let deskOnly = known.filter { desk in desk.linkedAccount.map { id in !relay.contains { $0.id == id } } ?? true }
            .map { ClaudeEntry(cli: nil, desk: $0) }
        switch use {
        case .code: return paired
        case .both: return paired + deskOnly
        case .desktop:
            let numbered = (paired.filter { $0.desk != nil } + deskOnly).sorted { ($0.desk?.number ?? .max) < ($1.desk?.number ?? .max) }
            return numbered + paired.filter { $0.desk == nil }
        }
    }

    static func find(_ id: String?, in entries: [ClaudeEntry]) -> ClaudeEntry? {
        entries.first { $0.id == id || ($0.desk != nil && $0.desk?.handle == id) }
    }
}

// What 换上 can do for an entry right now, and what it does by default.
struct ClaudeSwitchPlan {
    let canCode: Bool
    let canDesk: Bool

    @MainActor init(_ entry: ClaudeEntry, use: ClaudeUse, directory: AccountDirectory, service: ServiceController) {
        let status = directory.claudeDesktop
        let codeRelayOn = status?.codeRelay?.enabled == true
        canCode = (use.code || codeRelayOn) && entry.cli.map { directory.primaryAction(for: $0) == .switchTo && !directory.switchDisabled(for: $0) } == true
            && !service.accountBusy
        canDesk = use.desk && entry.desk?.canSwitch == true && status?.switchSupported == true && status?.busy != true && !service.accountBusy
    }

    var any: Bool { canCode || canDesk }
    var choice: Bool { canCode && canDesk }

    // The remembered scope where it applies; when it moves nothing, the side that can still move.
    func targets(_ scope: SwitchScope) -> (code: Bool, desk: Bool) {
        let code = canCode && scope != .desktop
        let desk = canDesk && scope != .code
        return code || desk ? (code, desk) : (canCode, canDesk)
    }
}

// The request behind a switch sheet: which entry, which sides, and whether the sheet offers the choice.
struct ClaudeSwitchRequest: Identifiable {
    let entryID: String
    let code: Bool
    let desk: Bool
    let choice: Bool
    var id: String { "\(entryID)-\(code)-\(desk)-\(choice)" }
}

enum ClaudeSheet: Identifiable {
    case account(AccountSheet)
    case desktop(DesktopSheet)
    case switching(ClaudeSwitchRequest)
    case tokenQuota
    // A Claude Code login for an account Claude 桌面 knows (用 … 登 Code): its email.
    case codeLogin(String)
    case desktopLoginHelp
    case codeRelay
    case codeRelayUninstall
    case chromeSync
    case chromeSyncUninstall

    var id: String {
        switch self {
        case .account(let sheet): "account-\(sheet.id)"
        case .desktop(let sheet): "desktop-\(sheet.id)"
        case .switching(let request): "switch-\(request.id)"
        case .tokenQuota: "token-quota"
        case .codeLogin(let email): "code-login-\(email)"
        case .desktopLoginHelp: "desktop-login-help"
        case .codeRelay: "code-relay"
        case .codeRelayUninstall: "code-relay-uninstall"
        case .chromeSync: "chrome-sync"
        case .chromeSyncUninstall: "chrome-sync-uninstall"
        }
    }
}

// MARK: 页面

struct ClaudeHomePage: View {
    @EnvironmentObject private var service: ServiceController
    @ObservedObject private var nav = AppNavigation.shared
    @AppStorage(ClaudeUse.key) private var useSetting = "auto"
    @AppStorage(ClaudeUse.scopeKey) private var scopeSetting = ""
    @AppStorage(ClaudeUse.driftKey) private var driftDismissed = ""
    @AppStorage(Onboarding.claudeKey) private var onboarding = ""
    @AppStorage(Onboarding.relayOfferKey) private var relayOffer = ""
    @State private var sheet: ClaudeSheet?

    var body: some View {
        Group {
            if let directory = service.directories.claude {
                let use = ClaudeUse.resolve(useSetting, directory)
                let entries = ClaudeEntry.all(directory, use: use)
                // An external source's account has a page of its own once it is in the relay; before that its
                // source looks after everything about it.
                let own = entries.filter { $0.cli?.hasPage != false }
                if let detail = nav.claudeDetail, let entry = ClaudeEntry.find(detail, in: own) {
                    ClaudeAccountPage(entry: entry, entries: own, use: use, directory: directory, open: present,
                                      switchTo: { perform($0, $1, directory: directory, use: use) })
                } else {
                    overview(directory, use: use, entries: entries)
                        .onAppear(perform: settle)
                        .onChange(of: directory.relay("claude").count) { _, _ in settle() }
                        .onChange(of: ClaudeGuide.offerDue(directory, state: onboarding, offer: relayOffer)) { _, _ in settle() }
                }
            } else {
                Color.clear
            }
        }
        .task { await service.refreshQuotaIfNeeded() }
        .onAppear(perform: takeCodeLogin)
        .onChange(of: nav.codeLogin) { _, _ in takeCodeLogin() }
        .overlay(alignment: .bottom) { RelayUndoToast(provider: "claude") }
        .sheet(item: $sheet) { item in
            Group {
                switch item {
                case .account(let sheet): AccountSheetView(item: sheet, close: { self.sheet = nil })
                case .desktop(let sheet): DesktopSheetView(item: sheet, close: { self.sheet = nil })
                case .switching(let request): ClaudeSwitchSheet(request: request, close: { self.sheet = nil },
                                                                login: { self.sheet = .account(.login(provider: "claude", accountID: nil)) })
                case .tokenQuota: TokenQuotaSheet(close: { self.sheet = nil })
                case .codeLogin(let email): LoginView(provider: "claude", expect: email)
                case .desktopLoginHelp: DesktopLoginGuide()
                case .codeRelay: CodeRelaySheet(close: { self.sheet = nil })
                case .codeRelayUninstall: CodeRelayUninstallSheet(close: { self.sheet = nil })
                case .chromeSync: ChromeSyncSheet(close: { self.sheet = nil }, openUninstall: { self.sheet = .chromeSyncUninstall })
                case .chromeSyncUninstall: ChromeSyncUninstallSheet(close: { self.sheet = nil })
                }
            }
            .environmentObject(service)
        }
    }

    private var scope: SwitchScope { SwitchScope.remembered(scopeSetting, service.directories.claude) }

    // Sheets from cards, rows and the desktop's bar.
    private func present(_ item: ClaudeSheet) {
        sheet = item
    }

    // First sight starts the guide or not; past it, 无感换号 is offered once when two Code accounts meet Claude 桌面.
    // Reads the directory now: onChange's closure holds the one from before the change.
    private func settle() {
        guard let directory = service.directories.claude else { return }
        onboarding = Onboarding.settleClaude(onboarding, noCode: directory.relay("claude").isEmpty)
        guard sheet == nil, ClaudeGuide.offerDue(directory, state: onboarding, offer: relayOffer) else { return }
        relayOffer = Onboarding.asked
        sheet = .codeRelay
    }

    private func takeCodeLogin() {
        guard let route = nav.codeLogin else { return }
        nav.codeLogin = nil
        switch route {
        case .add(let email): sheet = .codeLogin(email)
        case .renew(let id):
            guard let current = service.directories.claude?.current("claude"),
                  current.id == id, current.codeLoginDays != nil else { return }
            sheet = .account(.login(provider: "claude", accountID: id))
        case .desktop: sheet = .desktopLoginHelp
        }
    }

    // 换上 with the remembered scope, or the scope picked from the ▾ menu (which becomes the new default).
    private func perform(_ entry: ClaudeEntry, _ picked: SwitchScope?, directory: AccountDirectory, use: ClaudeUse) {
        let plan = ClaudeSwitchPlan(entry, use: use, directory: directory, service: service)
        if let picked { scopeSetting = picked.rawValue }
        let targets = plan.targets(picked ?? scope)
        guard targets.code || targets.desk else { return }
        if targets.code && !targets.desk, let cli = entry.cli {
            // Claude Code switches in place within 30 s; nothing to confirm beyond the click.
            Task { await service.accountOperation("accounts.activate", params: LoginParams(id: cli.id, confirm: true)) }
        } else {
            sheet = .switching(ClaudeSwitchRequest(entryID: entry.id, code: targets.code, desk: targets.desk,
                                                   choice: plan.choice && picked == nil && targets.code && targets.desk))
        }
    }

    private func overview(_ directory: AccountDirectory, use: ClaudeUse, entries: [ClaudeEntry]) -> some View {
        let status = directory.claudeDesktop
        let codeNow = entries.first { $0.inCode }
        let deskNow = entries.first { $0.inDesk }
        // While the guide is up it is the page; only 添加账号 stays in the header, and it adds a Code account.
        let starting = Onboarding.guiding(onboarding)
        let codeRelayOn = status?.codeRelay?.enabled == true
        // Accounts another Mac just handed to the centre show up here on their own.
        let fresh = entries.compactMap { $0.cli?.cloud?.fresh == true ? $0.name : nil }
        let lead = Text(starting ? ClaudeGuide.subtitle(directory) : subtitle(use, entries: entries, code: codeNow, desk: deskNow, codeRelayOn: codeRelayOn))
        return PageScaffold(title: "Claude", subtitle: starting || fresh.isEmpty ? lead
                                : lead + Text(" · ") + Text("刚同步 " + fresh.joined(separator: "、")).fontWeight(.semibold).foregroundStyle(Palette.ink),
                            provider: "claude", spacing: 14) {
            if !starting {
                modeMenu(use)
                RefreshPill(checkedAt: entries.compactMap { $0.cli?.usage?.checkedAt }.max(), busy: service.isRefreshing) {
                    Task {
                        await service.refresh()
                        await service.refreshQuotaIfNeeded()
                    }
                }
                .fixedSize()
            }
            addButton(starting ? .code : use, directory: directory).fixedSize()
        } content: {
            if (use.code || codeRelayOn) && directory.recoveryNeeded { RecoveryBanner() }
            if let error = service.accountError, service.accountErrorID == nil {
                Banner(text: error) { Button("知道了") { service.clearAccountError() }.buttonStyle(.pill(.onAttention)) }
            }
            // An outdated 无感换号 plugin shows on the page itself, not only inside 换号与设置 (12-02).
            if let relay = status?.codeRelay, relay.needsUpdate {
                Banner(glyph: .relay, title: "无感换号插件要更新", text: "插件有新版本，更新要输一次管理员密码") {
                    Button("更新插件") { Task { await service.claudeDesktop("code_relay_install", confirm: true) } }
                        .buttonStyle(.pill(.onAttention))
                        .disabled(relay.busy || relay.state == "installing")
                }
            }
            if !starting, use == .both, scope == .both, status?.codeRelay?.enabled != true, let code = codeNow, let desk = deskNow, code.id != desk.id,
               ClaudeSwitchPlan(code, use: use, directory: directory, service: service).canDesk, driftDismissed != "\(code.id)|\(desk.id)" {
                Banner(glyph: .relay, text: "Claude Code 在用 \(code.name)，Claude 桌面还在用 \(desk.name)。") {
                    Button("桌面也换上") { sheet = .switching(ClaudeSwitchRequest(entryID: code.id, code: false, desk: true, choice: false)) }
                        .buttonStyle(.pill(.onAttention))
                    Button("不用") { driftDismissed = "\(code.id)|\(desk.id)" }.buttonStyle(.pill(.link))
                }
            }
            if starting {
                ClaudeGuide(directory: directory, open: { sheet = $0 })
            } else if entries.isEmpty {
                AddCard(provider: "claude", open: { sheet = .account($0) }, lead: "还没有 Claude 账号", detail: "登录一个，或导入这台 Mac 上已有的登录。")
            } else {
                layers(directory, use: use, entries: entries)
            }
            if !starting {
                hints(use, directory: directory)
                footer(use, status: status, managed: entries.contains { $0.cli != nil }, deck: ClaudeUse.sides(use, directory).code && entries.count > 1)
            }
        }
    }

    private func deskLocked(_ status: ClaudeDesktopStatus) -> Bool {
        service.accountBusy || status.busy || !status.installed
    }

    private func subtitle(_ use: ClaudeUse, entries all: [ClaudeEntry], code: ClaudeEntry?, desk: ClaudeEntry?, codeRelayOn: Bool) -> String {
        // External sources' accounts are not counted (they have a group of their own); one in use says so.
        let entries = all.filter { $0.cli?.external == nil }
        let codeName = code.map { $0.name + ($0.cli?.external != nil ? "（外部）" : "") }
        switch use {
        case .code: return "\(entries.count) 个账号 · " + (codeName.map { "在用 \($0)" } ?? "还没有在用的账号")
        case .desktop:
            if codeRelayOn, let code, let codeName {
                if let desk, code.id == desk.id { return "\(entries.count) 个账号 · 在用 \(codeName)" }
                return "\(entries.count) 个账号 · Code 在用 \(codeName) · Chat 在用 \(desk?.name ?? "—")"
            }
            let count = entries.filter { $0.desk != nil }.count
            return "\(count) 个桌面账号 · " + (desk.map { "在用 \($0.desk?.number.map { "#\($0) " } ?? "")\($0.name)" } ?? "桌面还没认出在用的账号")
        case .both:
            // Only Claude 桌面's sign-ins (12-01, C1): Code's slot below says what a Code login adds.
            if !entries.isEmpty, entries.allSatisfy({ $0.cli == nil }) {
                return "\(entries.count) 个桌面账号 · " + (desk.map { (codeRelayOn ? "Chat 在用 " : "桌面在用 ") + $0.name } ?? "桌面还没认出在用的账号") + " · 尚无 Code 账号"
            }
            if let code, let desk, let codeName, code.id == desk.id { return "\(entries.count) 个账号 · 在用 \(codeName)" }
            // With 无感换号 on the desktop's login is only Chat / Cowork's (11-26); without it, its Code tab's too.
            return "\(entries.count) 个账号 · Code 在用 \(codeName ?? "—") · " + (codeRelayOn ? "Chat 在用" : "桌面在用") + " \(desk?.name ?? "—")"
        }
    }

    private func modeMenu(_ use: ClaudeUse) -> some View {
        Menu {
            ForEach(ClaudeUse.allCases, id: \.self) { option in
                Button { useSetting = option.rawValue } label: {
                    if useSetting == option.rawValue { Label(option.menuTitle, systemImage: "checkmark") } else { Text(option.menuTitle) }
                }
            }
            Divider()
            Button { useSetting = "auto" } label: {
                if ClaudeUse(rawValue: useSetting) == nil { Label("按这台 Mac 自动判断", systemImage: "checkmark") } else { Text("按这台 Mac 自动判断") }
            }
        } label: { UseMenuLabel(title: use.title) }
        .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
        .help("只用一边时，页面只显示那一边；两边都用时，换上可以一起换或只换一边")
        .accessibilityLabel("使用方式：\(use.menuTitle)")
    }

    // In use on top, the relay queue below, the accounts outside it in a drawer at the bottom.
    @ViewBuilder private func layers(_ directory: AccountDirectory, use: ClaudeUse, entries: [ClaudeEntry]) -> some View {
        let sides = ClaudeUse.sides(use, directory)
        let switchTo = { (entry: ClaudeEntry, scope: SwitchScope?) in perform(entry, scope, directory: directory, use: use) }
        // Claude 桌面's chat / work stays on one account while Code relays: it is a bar of its own, not a slot (11-25).
        if sides.desk && sides.code, let status = directory.claudeDesktop {
            ClaudeDeskBar(status: status, entries: entries, use: use, directory: directory, present: present)
        }
        if sides.code { RelayStatusSlot(directory: directory, provider: "claude", present: { sheet = .account($0) }) }
        ClaudeStage(entries: entries, use: use, directory: directory, present: present, switchTo: switchTo)
        if !sides.code {
            // Only Claude 桌面: it never switches by itself, so its numbered list stands in for the relay.
            ClaudeDeskRotation(entries: entries, use: use, directory: directory, present: present, switchTo: switchTo)
            // Outside the numbered list: sitting out of 下一个, or never signed in to Claude 桌面 (去桌面登录). An external
            // source's accounts are only Code's.
            let out = entries.filter { $0.cli?.external == nil && ($0.desk == nil || ($0.desk?.participates != true && !$0.inDesk)) }
            if !out.isEmpty {
                ClaudeDrawer(title: "不参与「下一个」", entries: out, use: use, directory: directory, present: present, switchTo: switchTo) { entry in
                    guard let desk = entry.desk, desk.known else { return nil }
                    return ("+ 参与「下一个」", { Task { await service.claudeDesktop("enable", account: desk.handle) } })
                }
            }
        } else if entries.count == 1 {
            ClaudeSecondAccount { sheet = .account(.login(provider: "claude", accountID: nil)) }
        } else {
            ClaudeRelayDeck(entries: entries, use: use, directory: directory, present: present, switchTo: switchTo)
            // The drawer and the queue partition this Mac's accounts by membership. Which account
            // Code or Chat is using only affects its badge. External accounts have their own group.
            let out = entries.filter { entry in
                guard let cli = entry.cli else { return sides.desk }
                return cli.external == nil && directory.rule(for: cli.id)?.participate != true
            }
            if !out.isEmpty {
                ClaudeDrawer(title: "不参与自动接力", entries: out, use: use, directory: directory, present: present, switchTo: switchTo) { entry in
                    guard let cli = entry.cli, let config = directory.relayConfig(cli.id, participate: true) else { return nil }
                    // Joining takes effect at once, as a drop in the queue does.
                    return ("加入接力", { Task { await RelayRules.save(config, service) } })
                }
            }
        }
        if sides.code {
            // Switching an external row moves Claude Code only, as 只换 Code does: nothing to confirm beyond the click.
            ExternalGroups(provider: "claude", directory: directory, switchTitle: "换到 Code", switchTo: { account in
                Task { await service.accountOperation("accounts.activate", params: LoginParams(id: account.id, confirm: true)) }
            }, open: { sheet = .account($0) })
        }
    }

    @ViewBuilder private func addButton(_ use: ClaudeUse, directory: AccountDirectory) -> some View {
        let codeLocked = service.accountBusy || directory.busy || directory.recoveryNeeded
        let deskLocked = directory.claudeDesktop.map { self.deskLocked($0) || !$0.switchSupported } ?? true
        let codeRelayOn = directory.claudeDesktop?.codeRelay?.enabled == true
        let label = HStack(spacing: 5) {
            Icon(.plus, size: 12, color: .white, weight: 2)
            Text("添加账号")
        }
        // A menu's label does not take a button style: the primary pill, drawn by hand.
        let menuLabel = label.font(.system(size: 12, weight: .semibold)).foregroundStyle(.white)
            .padding(.horizontal, 12).frame(height: 27)
            .background(Capsule().fill(Palette.solid))
            .contentShape(Capsule())
        switch use {
        case .code:
            Button { sheet = .account(.login(provider: "claude", accountID: nil)) } label: { label }
                .buttonStyle(.pill(.primary, height: 27)).disabled(codeLocked)
        case .desktop:
            if codeRelayOn {
                Menu {
                    Button("添加 Code 模式账号（无感换号 / CLI 共用）…") { sheet = .account(.login(provider: "claude", accountID: nil)) }.disabled(codeLocked)
                    Button("在 Claude 桌面登录新账号（Chat / Cowork）…") { sheet = .desktop(.add) }.disabled(deskLocked)
                } label: { menuLabel }
                .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
            } else {
                Button { sheet = .desktop(.add) } label: { label }
                    .buttonStyle(.pill(.primary, height: 27)).disabled(deskLocked)
                    .help("Claude 桌面会退出并打开登录页，当前登录会先存好")
            }
        case .both:
            Menu {
                Button("登录到 AuthBaton（Code 模式 / CLI 共用）…") { sheet = .account(.login(provider: "claude", accountID: nil)) }.disabled(codeLocked)
                Button("在 Claude 桌面登录新账号…") { sheet = .desktop(.add) }.disabled(deskLocked)
            } label: { menuLabel }
            .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
        }
    }

    @ViewBuilder private func hints(_ use: ClaudeUse, directory: AccountDirectory) -> some View {
        let status = directory.claudeDesktop
        if use == .code, let status {
            let relay = directory.relay("claude")
            let deskOnly = status.known.filter { desk in desk.linkedAccount.map { id in !relay.contains { $0.id == id } } ?? true }
            if !deskOnly.isEmpty {
                HStack(spacing: 10) {
                    AccountText("另有 \(deskOnly.count) 个只存了桌面登录的账号（\(deskOnly.map(\.display).joined(separator: "、"))），补登后可用于 Claude Code")
                        .font(.system(size: 11)).foregroundStyle(Palette.ink3).frame(maxWidth: .infinity, alignment: .leading)
                    Button("补登") { sheet = .account(.login(provider: "claude", accountID: nil)) }.buttonStyle(.pill(.soft))
                }
                .padding(.horizontal, 12).padding(.vertical, 7)
                .loopCard(radius: 10)
            }
        }
        if use.desk, let status, !status.onlyFolders.isEmpty {
            AccountText("Claude 桌面里还有 \(status.onlyFolders.count) 个只有会话、没保存登录的旧账号（\(status.onlyFolders.map(\.display).joined(separator: "、"))）；在 Claude 桌面登录一次就会保存。")
                .font(.system(size: 11)).foregroundStyle(Palette.ink3).fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 3.5)
        }
    }

    // managed: some account is signed in to AuthBaton, so its page has 预热 and 续期 to show.
    private func footer(_ use: ClaudeUse, status: ClaudeDesktopStatus?, managed: Bool, deck: Bool) -> some View {
        let showCode = use.code || status?.codeRelay?.enabled == true
        return VStack(alignment: .leading, spacing: 5) {
            if deck || showCode || managed {
                Text("点卡片看 5 小时窗口预热与续期。")
            }
            if use.desk, let feature = status?.tokenQuota, feature.enabled {
                HStack(spacing: 5) {
                    Text("只在桌面登录过的账号用 Claude 桌面的登录查额度。")
                    Button("关掉") { Task { await service.claudeDesktop("token_quota", enabled: false) } }.buttonStyle(.pill(.link))
                }
            }
            if use.desk, let relay = status?.codeRelay, relay.isInstalled {
                HStack(spacing: 5) {
                    Text("Claude 桌面 Code 无感换号已安装系统插件。")
                    Button("卸载插件…") { sheet = .codeRelayUninstall }.buttonStyle(.pill(.link))
                        .disabled(relay.busy || service.accountBusy)
                }
            }
            if use.desk, let chrome = status?.chromeSync, chrome.isInstalled {
                HStack(spacing: 5) {
                    Text("Chrome 登录同步扩展已配置。")
                    Button("管理…") { sheet = .chromeSync }.buttonStyle(.pill(.link))
                        .disabled(chrome.busy || service.accountBusy)
                    Button("卸载扩展…") { sheet = .chromeSyncUninstall }.buttonStyle(.pill(.link))
                        .disabled(chrome.busy || service.accountBusy)
                }
            }
            if use.desk {
                if let retention = status?.retention, retention.kept {
                    HStack(spacing: 5) {
                        Text("桌面会话的对话原文已改为一直保留。")
                        if retention.canUndo {
                            Button("撤销") { Task { await service.claudeDesktop("retention_undo") } }.buttonStyle(.pill(.link))
                        }
                    }
                }
                Text("同步的是 Claude 桌面自己的会话列表和登录文件；对话原文本来就在 ~/.claude/projects，CLI 和桌面共用。连接器、远程控制、置顶和侧栏分组按账号各自保留。会话同步与桌面换号移植自 cc-same（MIT）。")
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .font(.system(size: 11)).foregroundStyle(Palette.ink3)
        .padding(.horizontal, 3.5)
    }
}

// MARK: 桌面会话

// Claude 桌面's own problems, each with the one thing that fixes it: inside the desktop's slot, one line each under
// the card, not banners over the page (11-22).
struct DesktopNotices: View {
    @EnvironmentObject private var service: ServiceController
    let status: ClaudeDesktopStatus
    let locked: Bool
    let open: (DesktopSheet) -> Void

    var body: some View {
        if let operation = status.operation, ["switch", "add"].contains(operation.kind), operation.running {
            notice(.sync, operation.kind == "add" ? "正在添加 Claude 桌面账号…" : "Claude 桌面正在换上 \(operation.target ?? "账号")…", progress: true) {
                Button("查看") { open(.progress) }.buttonStyle(.pill(.soft))
            }
        } else if let operation = status.operation, !operation.running, operation.ok == false, let message = operation.message {
            notice(.alert, message) {
                Button("知道了") { Task { await service.claudeDesktop("dismiss") } }.buttonStyle(.pill(.onAttention))
            }
        }
        if status.codeLogin != .normal && !status.busy {
            DesktopLoginStrip(login: status.codeLogin)
        }
        if !status.installed {
            notice(.info, "这台 Mac 上没找到 Claude 桌面。装好并登录以后，会话同步才能用。") { EmptyView() }
        } else if !status.switchSupported {
            notice(.info, "这一版 Claude 桌面不能在 AuthBaton 里换号；会话同步照常。") { EmptyView() }
        }
        if let retention = status.retention, retention.atRisk {
            notice(.clock, retention.days.map { "Claude Code 会在 \($0) 天后清掉桌面会话的对话原文，清掉的会话打开是空的。" }
                   ?? "Claude Code 会定期清掉桌面会话的对话原文，清掉的会话打开是空的。") {
                if retention.canKeep {
                    Button("一直保留") { Task { await service.claudeDesktop("retention_keep") } }
                        .buttonStyle(.pill(.onAttention)).disabled(locked)
                }
            }
        }
        if status.symlinks > 0 {
            notice(.alert, "有 \(status.symlinks) 个会话文件夹是软链，Claude 桌面会存不住会话。") {
                Button("改回真文件夹") { Task { await service.claudeDesktop("fix_symlinks", confirm: true) } }
                    .buttonStyle(.pill(.onAttention)).disabled(locked)
            }
        }
    }

    private func notice<Actions: View>(_ glyph: Glyph, _ text: String, progress: Bool = false,
                                       @ViewBuilder actions: () -> Actions) -> some View {
        line(glyph, progress: progress) {
            Text(text).font(.system(size: 11)).foregroundStyle(progress ? Palette.deep : Palette.attentionInk)
                .fixedSize(horizontal: false, vertical: true)
        } actions: {
            actions()
        }
    }

    // One line under the card: its glyph, what it says, its buttons on the right.
    private func line<Content: View, Actions: View>(_ glyph: Glyph, progress: Bool = false, @ViewBuilder content: () -> Content,
                                                    @ViewBuilder actions: () -> Actions) -> some View {
        HStack(spacing: 8) {
            if progress { ProgressView().controlSize(.mini) } else { Icon(glyph, size: 13, color: Palette.attention) }
            content().frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 5) { actions() }
        }
        .padding(.horizontal, 14).padding(.vertical, 8)
        .background(progress ? Palette.wash.opacity(0.6) : Palette.attentionWash)
        .overlay(alignment: .top) { Rectangle().fill(Palette.divider).frame(height: 1) }
    }
}

private struct DesktopLoginStrip: View {
    let login: ClaudeDesktopStatus.CodeLogin
    @State private var help = false

    var body: some View {
        ClaudeLoginStrip(topic: .desktop(login)) {
            if login == .blocked {
                Button("打开 Claude") { ClaudeDesktopStatus.bringToFront() }.buttonStyle(.pill(.onAttention))
            } else {
                Button("如何更新") { help = true }.buttonStyle(.pill(.secondary))
                    .sheet(isPresented: $help) { DesktopLoginGuide() }
            }
        }
    }
}

private struct DesktopLoginGuide: View {
    @EnvironmentObject private var service: ServiceController
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let desktop = service.directories.claude?.claudeDesktop
        VStack(alignment: .leading, spacing: 13) {
            Text("如何更新桌面登录").font(.system(size: 16, weight: .bold))
            if let current = desktop?.current {
                HStack {
                    Seal(current.display, style: .inUse, size: 22)
                    AccountText(current.title).font(.system(size: 13, weight: .semibold))
                }
            }
            if desktop?.codeLogin == .available {
                Text("当前 Code 仍可使用，可以等 Claude 提示时再登录。")
                    .foregroundStyle(Palette.deep)
            }
            Text("打开 Claude 桌面的 Code 标签。如果看到「重新登录」，点它并选择原来的账号和团队。")
            Text("如果没有提示，想现在更新，请先保存工作并等任务结束，再从 Claude 的账号菜单退出登录，然后登录同一账号和团队。")
            Text("这只会更新桌面登录。Claude Code 账号的登录期限单独计算。")
                .foregroundStyle(Palette.ink3)
            HStack {
                Spacer()
                Button("稍后处理") { dismiss() }.buttonStyle(.pill(.secondary)).keyboardShortcut(.cancelAction)
                Button("打开 Claude") {
                    dismiss()
                    ClaudeDesktopStatus.bringToFront()
                }
                .buttonStyle(.pill(.primary)).disabled(desktop?.running != true || desktop?.busy == true)
            }
        }
        .font(.system(size: 12)).foregroundStyle(Palette.ink).lineSpacing(3)
        .fixedSize(horizontal: false, vertical: true).padding(21).frame(width: 442, alignment: .leading)
        .background(Palette.card)
    }
}

enum ClaudeLoginTopic: Equatable {
    case desktop(ClaudeDesktopStatus.CodeLogin)
    case deadline(Int)

    var info: Bool {
        if case .desktop(let state) = self { return state.advisory }
        return false
    }
    var glyph: Glyph {
        if case .deadline = self { return .clock }
        return info ? .info : .alert
    }
    var title: String {
        switch self {
        case .deadline: "Claude Code 登录即将到期"
        case .desktop(.blocked): "Claude 桌面需重新登录"
        case .desktop: "桌面登录需要更新"
        }
    }
    var detail: String {
        switch self {
        case .deadline(let days): "还剩约 \(days) 天，请尽快重新登录"
        case .desktop(.blocked): "Code 暂时无法启动新会话"
        case .desktop(.available): "当前 Code 仍可使用"
        case .desktop: "尚未确认 Code 能否启动新会话"
        }
    }
    var question: String {
        switch self {
        case .deadline(let days): "为什么显示约 \(days) 天？"
        case .desktop(.available): "为什么还能使用 Code？"
        case .desktop: "为什么需要更新桌面登录？"
        }
    }
    var explanation: String {
        switch self {
        case .deadline:
            "按本机记录的登录期限向上取整，实际可能更早到期。日常续期能更新短期凭据，不能保证延长登录期限。"
        case .desktop(.available):
            "桌面申请新授权时发现登录时间较久，已有授权仍然可用。如果没有「重新登录」按钮，可以等 Claude 提示时再处理。"
        case .desktop(.blocked):
            "桌面启动 Code 会话需要近期登录。请在 Claude 里点「重新登录」。若没有按钮，先保存工作并等任务结束，再从账号菜单退出登录，登录原账号和团队。"
        case .desktop:
            "Claude 桌面记录了登录过旧，尚未看到启动 Code 会话的结果。可先查看桌面是否提示重新登录。"
        }
    }
}

struct ClaudeLoginStrip<Actions: View>: View {
    let topic: ClaudeLoginTopic
    @ViewBuilder var actions: Actions

    var body: some View {
        HStack(spacing: 8) {
            Icon(topic.glyph, size: 13, color: topic.info ? Palette.brand : Palette.attention)
            HStack(spacing: 4) {
                Text("\(Text(topic.title).fontWeight(.semibold))  ·  \(topic.detail)")
                    .font(.system(size: 11)).foregroundStyle(topic.info ? Palette.deep : Palette.attentionText)
                    .fixedSize(horizontal: false, vertical: true)
                ReloginWhy(topic: topic)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            actions.fixedSize()
        }
        .padding(.horizontal, 14).padding(.vertical, 8)
        .background(topic.info ? Palette.wash : Palette.attentionWash)
        .overlay(alignment: .top) { Rectangle().fill(Palette.divider).frame(height: 1) }
    }
}

// Hover temporarily, click to pin the explanation.
private struct ReloginWhy: View {
    let topic: ClaudeLoginTopic
    @State private var showing = false
    @State private var pinned = false
    @State private var overButton = false
    @State private var overBubble = false
    @State private var pending: Task<Void, Never>?

    var body: some View {
        Button {
            pending?.cancel()
            if showing && pinned {
                showing = false
            } else {
                pinned = true
                showing = true
            }
        } label: {
            Icon(.info, size: 13, color: (topic.info ? Palette.deep : Palette.attention).opacity(0.85), weight: 1.6)
                .frame(width: 20, height: 20)
                .background(Circle().fill(showing || overButton ? (topic.info ? Palette.brandLine : Palette.attentionFill) : Color.clear))
                .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(topic.question)
        .onHover { inside in
            overButton = inside
            settle()
        }
        .popover(isPresented: $showing, arrowEdge: .bottom) {
            bubble.onHover { inside in
                overBubble = inside
                settle()
            }
        }
        .onChange(of: showing) { _, now in
            if !now {
                pinned = false
                overBubble = false
            }
        }
    }

    private var bubble: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(topic.question).font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.ink)
            Group {
                Text(topic.explanation)
                Text("Claude 桌面和 AuthBaton 的 Code 登录分别维护。即使邮箱相同，更新其中一份也不会更新另一份。")
            }
            .font(.system(size: 11)).foregroundStyle(Palette.ink2).lineSpacing(3)
            .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, 14).padding(.vertical, 12)
        .frame(width: 386, alignment: .leading)
    }

    // Opening waits a moment so passing over ⓘ does nothing; closing waits so the pointer can cross into the bubble.
    private func settle() {
        pending?.cancel()
        guard !pinned else { return }
        let inside = overButton || overBubble
        guard inside != showing else { return }
        pending = Task {
            try? await Task.sleep(for: .milliseconds(inside ? 180 : 250))
            guard !Task.isCancelled, !pinned else { return }
            showing = overButton || overBubble
        }
    }
}

extension ClaudeDesktopStatus {
    // Claude 桌面's bundle ID (its Info.plist), as the service opens it.
    static let bundleID = "com.anthropic.claudefordesktop"

    // Brings the running Claude 桌面 to the front; never starts it from the window's process.
    @MainActor static func bringToFront() {
        NSRunningApplication.runningApplications(withBundleIdentifier: bundleID).first?.activate()
    }
}

// The session sync, folded to one quiet line at the bottom of the desktop's slot: how many sessions, whether every
// account matches, and its controls.
struct SyncStrip: View {
    @EnvironmentObject private var service: ServiceController
    let status: ClaudeDesktopStatus
    let locked: Bool
    let open: (DesktopSheet) -> Void

    var body: some View {
        // Half a window wide there is no room for the state beside the controls: it gets its own line.
        VStack(alignment: .leading, spacing: 3) {
            controls
            stateLine.padding(.leading, 32)
        }
        .padding(.horizontal, 14).padding(.vertical, 8)
        .overlay(alignment: .top) { Rectangle().fill(Palette.divider).frame(height: 1) }
    }

    private var controls: some View {
        HStack(spacing: 12) {
            ZStack {
                Circle().strokeBorder(Palette.soft, lineWidth: 2.4).frame(width: 13, height: 13).offset(x: -2)
                Circle().strokeBorder(Palette.brand, lineWidth: 2.4).frame(width: 13, height: 13).offset(x: 2)
            }
            .frame(width: 20, height: 20)
            .accessibilityHidden(true)
            HStack(alignment: .firstTextBaseline, spacing: 3) {
                Text("\(status.sessions)").font(.system(size: 13, weight: .bold, design: .rounded)).monospacedDigit()
                Text("个桌面会话").font(.system(size: 12, weight: .semibold))
            }
            .fixedSize()
            Spacer(minLength: 6)
            Toggle("后台同步", isOn: Binding(get: { status.background }, set: { value in
                Task { await service.claudeDesktop("background", enabled: value) }
            }))
            .labelsHidden().toggleStyle(.switch).controlSize(.small)
            .disabled(service.accountBusy || !status.installed)
            .help("AuthBaton 开着时，每个账号的桌面会话列表一直保持一样")
            Button(status.syncing ? "同步中" : "立即同步") { Task { await service.claudeDesktop("sync") } }
                .buttonStyle(.pill(.secondary))
                .disabled(locked || status.syncing)
            Button("快照 ›") { open(.snapshots) }.buttonStyle(.pill(.link))
                .help("快照与恢复")
        }
    }

    @ViewBuilder private var stateLine: some View {
        Group {
            if !status.installed {
                Text("没找到 Claude 桌面").foregroundStyle(Palette.ink3)
            } else if status.syncing {
                HStack(spacing: 5) { ProgressView().controlSize(.mini); Text("正在同步…") }.foregroundStyle(Palette.ink2)
            } else if status.restartNeeded {
                Text("要重启一次 Claude 才看得到新会话").foregroundStyle(Palette.attentionText)
            } else if let behind = status.known.first(where: { $0.behind > 0 }) {
                AccountText("\(behind.display) 差 \(behind.behind) 个" + (status.background ? "，马上补上" : "；打开后台同步或立即同步"))
                    .foregroundStyle(Palette.ink2)
            } else if status.pending > 0 {
                Text("还有 \(status.pending) 处没同步" + (status.background ? "，马上补上" : "；打开后台同步或立即同步"))
                    .foregroundStyle(Palette.ink2)
            } else if let last = status.lastSync {
                if last.ok {
                    Text("各账号一样 · \(When.text(last.at)) 同步").foregroundStyle(Palette.ink3).help(When.exact(last.at))
                } else {
                    Text(last.message).foregroundStyle(Palette.attentionText).help(When.exact(last.at))
                }
            } else {
                Text("还没同步过").foregroundStyle(Palette.ink3)
            }
        }
        .font(.system(size: 12)).lineLimit(1)
    }
}

// Claude Desktop Code tab seamless same-Team account switching, folded to one quiet row beside SyncStrip: the bottom
// line of the Code slot.
struct CodeRelayStrip: View {
    @EnvironmentObject private var service: ServiceController
    let relay: ClaudeDesktopStatus.CodeRelayStatus
    let locked: Bool
    let open: (ClaudeSheet) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            controls
            stateLine.padding(.leading, 32)
        }
        .padding(.horizontal, 14).padding(.vertical, 8)
        .overlay(alignment: .top) { Rectangle().fill(Palette.divider).frame(height: 1) }
    }

    private var controls: some View {
        HStack(spacing: 12) {
            ZStack {
                Circle()
                    .fill(relay.state == "active" ? Palette.wash : Palette.chip)
                    .frame(width: 20, height: 20)
                Icon(.relay, size: 11, color: relay.state == "active" ? Palette.brand : Palette.ink3, weight: 2)
            }
            .accessibilityHidden(true)
            Text("Code 无感换号")
                .font(.system(size: 12, weight: .semibold))
                .fixedSize()
            Spacer(minLength: 6)
            if relay.enabled && relay.state == "waiting_account" && service.directories.claude?.relay("claude").isEmpty == true {
                Button("登录 Code 账号") {
                    open(.account(.login(provider: "claude", accountID: nil)))
                }
                .buttonStyle(.pill(.primary))
                .disabled(locked || service.directories.claude?.busy == true)
            }
            if relay.needsUpdate {
                Button("更新插件") {
                    Task { await service.claudeDesktop("code_relay_install", confirm: true) }
                }
                .buttonStyle(.pill(.attention))
                .disabled(locked)
            }
            if relay.installState == "blocked_remote" {
                Text("组织策略限制").font(.system(size: 11)).foregroundStyle(Palette.ink3)
            } else if relay.enabled {
                Toggle("Code 无感换号", isOn: Binding(get: { relay.enabled }, set: { value in
                    if !value {
                        Task { await service.claudeDesktop("code_relay", enabled: false) }
                    }
                }))
                .labelsHidden().toggleStyle(.switch).controlSize(.small)
                .disabled(locked)
                .help("关闭后立即回退为 Claude 桌面默认登录")
            } else if relay.installState == "installed" {
                Toggle("Code 无感换号", isOn: Binding(get: { relay.enabled }, set: { value in
                    if value {
                        Task { await service.claudeDesktop("code_relay", enabled: true, confirm: true) }
                    }
                }))
                .labelsHidden().toggleStyle(.switch).controlSize(.small)
                .disabled(locked)
                .help("在同 Team 账号间无感切换，不重启 Claude 桌面、不中断 Code 对话")
            } else {
                Button("开启…") { open(.codeRelay) }
                    .buttonStyle(.pill(.secondary))
                    .disabled(locked)
                    .help("首次开启会说明原理并请求一次系统管理员授权")
            }
        }
    }

    @ViewBuilder private var stateLine: some View {
        Group {
            if relay.state == "installing" {
                HStack(spacing: 5) {
                    ProgressView().controlSize(.mini)
                    Text("正在安装系统插件，请在弹窗输入管理员密码…")
                }.foregroundStyle(Palette.ink2)
            } else if relay.state == "uninstalling" {
                HStack(spacing: 5) {
                    ProgressView().controlSize(.mini)
                    Text("正在卸载系统插件，请在弹窗输入管理员密码…")
                }.foregroundStyle(Palette.ink2)
            } else if relay.state == "active" {
                let countNote = relay.relayedCount > 0 ? " · 已发 \(relay.relayedCount) 次请求" : ""
                AccountText("当前账号 \(relay.activeLabel ?? "—")\(countNote)")
                    .foregroundStyle(Palette.ink2)
                    .help("切 Claude Code 账号时，桌面 Code 对话会立即切过去，无需重启桌面")
            } else if ["team_mismatch", "blocked_remote", "error"].contains(relay.state) {
                Text(relay.message).foregroundStyle(Palette.attentionText).help(relay.message)
            } else {
                Text(relay.message).foregroundStyle(Palette.ink3).help(relay.message)
            }
        }
        .font(.system(size: 12)).lineLimit(1)
    }
}

// MARK: 账号卡

struct ClaudeEntryCard: View {
    @EnvironmentObject private var service: ServiceController
    @ObservedObject private var nav = AppNavigation.shared
    let entry: ClaudeEntry
    let use: ClaudeUse
    let directory: AccountDirectory
    let open: (ClaudeSheet) -> Void
    let switchTo: (SwitchScope?) -> Void
    // Inside a slot the slot draws the card.
    var inSlot = false
    // Where the rules take Code next.
    var next = false
    // Opened in place from a queue row: folds back into the row.
    var collapse: (() -> Void)? = nil
    var codeHeader = false

    var body: some View {
        let rule = entry.cli.flatMap { directory.rule(for: $0.id) }
        let codeRelayOn = directory.claudeDesktop?.codeRelay?.enabled == true
        let showCode = use.code || codeRelayOn
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                if codeHeader {
                    ClaudeChannel(side: .code, relayOn: codeRelayOn)
                    Rectangle().fill(Palette.brandLine).frame(width: 1, height: 20)
                }
                if let cli = entry.cli, cli.external != nil {
                    // An external source's account has no detail page here: its source looks after it. Its tag opens
                    // what this Mac may do with it.
                    identity(rule: rule, codeRelayOn: codeRelayOn) {
                        ExternalModeButton(account: cli, directory: directory, asTag: true, large: true)
                    }
                } else {
                    AccountButton { nav.claudeDetail = entry.id } label: {
                        identity(rule: rule, codeRelayOn: codeRelayOn) { EmptyView() }.contentShape(Rectangle())
                    }
                    .help("\(entry.name) · 点开看账号详情")
                }
                if let collapse { FoldButton(open: true, label: entry.name, action: collapse) }
                ClaudeEntryMenu(entry: entry, use: use, directory: directory, open: open)
            }
            .padding(.horizontal, 14).padding(.top, codeHeader ? 0 : 15)
            .frame(minHeight: codeHeader ? 46 : nil)
            .background {
                if codeHeader {
                    UnevenRoundedRectangle(topLeadingRadius: 17, topTrailingRadius: 17, style: .continuous)
                        .fill(Palette.wash.opacity(0.55))
                }
            }
            .overlay(alignment: .bottom) {
                if codeHeader { Rectangle().fill(Palette.divider).frame(height: 1) }
            }
            VStack(alignment: .leading, spacing: 0) {
                if let cli = entry.cli {
                    QuotaFigures(account: cli, notch: directory.notch(for: cli), size: 36, providerCard: true,
                                 refillStyle: inSlot ? .current : .compact, extras: cli.extraWindows, packExtras: codeHeader) {
                        ChancesTicket(account: cli)
                        if let warmup = cli.warmup, warmup.enabled {
                            // Auto names today's start; on purpose not warming, or a fixed hour, it stays 预热 (12-01).
                            HStack(spacing: 4) {
                                Icon(.sun, size: 11, color: Palette.ink2)
                                Text(warmup.startClock.map { "自动预热 · \($0)" } ?? "预热").monospacedDigit()
                            }
                            .font(.system(size: 11)).foregroundStyle(Palette.ink2)
                            .padding(.horizontal, 7).frame(height: 19)
                            .background(Palette.chip, in: Capsule())
                            .help(warmup.automatic ? (warmup.paused ? "自动预热：暂不预热" : "按使用习惯自动预热")
                                  : "开着 5 小时窗口预热，每天 \(warmup.hourClock) 起")
                        }
                        if use.desk && entry.desk == nil && cli.external == nil {
                            if directory.claudeDesktop?.codeRelay?.state == "active" {
                                Text("Code 无感可用").font(.system(size: 11)).foregroundStyle(Palette.deep).lineLimit(1)
                                    .help(entry.inCode ? "已开启 Code 无感换号：桌面 Code 对话已经在用这个账号，无需在桌面重复登录"
                                          : "已开启 Code 无感换号：同 Team 账号无需在桌面重复登录，点「换上」即可在桌面 Code 对话里直接切换")
                            } else {
                                Text("还没在桌面登录过").font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
                            }
                        }
                    }
                    .padding(.top, 14)
                } else if let desk = entry.desk {
                    DeskOnlyQuota(desk: desk, refillStyle: inSlot ? .current : .compact,
                                  login: { open(.account(.login(provider: "claude", accountID: nil))) }, turnOn: { open(.tokenQuota) })
                        .padding(.top, 14)
                    if use.desk && !desk.participates {
                        Text("不参与「下一个」").font(.system(size: 11)).foregroundStyle(Palette.ink3).padding(.top, 9)
                    }
                }
            }
            .padding(.horizontal, 14).padding(.bottom, 14)
            Spacer(minLength: 0)
            if let cli = entry.cli, cli.transferFailed != nil { TransferBox(account: cli).padding(.horizontal, 14).padding(.bottom, 10) }
            if hasFooter(rule, codeRelayOn: codeRelayOn) { footer(rule, showCode: showCode) }
            if let cli = entry.cli, showCode {
                AccountStrips(account: cli, directory: directory, open: { open(.account($0)) }, cardInset: 14)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .modifier(CardChrome(on: !inSlot, raised: entry.inUse, muted: entry.cli?.mutedWeek == true))
        .overlay {
            if !inSlot, entry.cli?.transferFailed != nil {
                RoundedRectangle(cornerRadius: 17, style: .continuous).strokeBorder(Palette.attention, lineWidth: 1.5)
            }
        }
        .entryMenu(entry, use, directory, open: open)
    }

    private func identity<Tag: View>(rule: CodexStrategyConfig.Rule?, codeRelayOn: Bool, @ViewBuilder tag: () -> Tag) -> some View {
        HStack(spacing: 10) {
            let inlinePlan = codeHeader && !subtitle.contains("@")
            ClaudeSeal(entry: entry, size: codeHeader ? 24 : 31, rule: rule)
                .relayPart(.avatar)
            VStack(alignment: .leading, spacing: 1) {
                HStack(spacing: 6) {
                    AccountText(name: entry.name).font(.system(size: 13, weight: .semibold)).lineLimit(1)
                        .foregroundStyle(entry.cli?.mutedWeek == true ? Palette.Low.time : Palette.ink)
                    if let cli = entry.cli { CloudBadge(account: cli) }
                    if inlinePlan { plan }
                    InUsePill(entry: entry, use: use, codeRelayOn: codeRelayOn)
                    tag()
                    if let cli = entry.cli { LowPill(account: cli, notch: directory.notch(for: cli)) }
                }
                if !inlinePlan { plan }
            }
            .relayPart(.identity)
            Spacer(minLength: 0)
        }
    }

    private var plan: some View {
        AccountText(subtitle).font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
    }

    // The desktop's number, the relay rank, a reset card or a way to switch; without any of them no empty row.
    private func hasFooter(_ rule: CodexStrategyConfig.Rule?, codeRelayOn: Bool) -> Bool {
        let plan = ClaudeSwitchPlan(entry, use: use, directory: directory, service: service)
        let showCode = use.code || codeRelayOn
        return (use.desk && entry.desk != nil) || (showCode && rule != nil && entry.cli.flatMap(directory.rank(of:)) != nil)
            || entry.cli?.nextReset != nil || plan.any || (use == .desktop && !codeRelayOn && entry.desk == nil) || entry.cli?.external != nil
    }

    private func footer(_ rule: CodexStrategyConfig.Rule?, showCode: Bool) -> some View {
            HStack(spacing: 5) {
                if use.desk, let desk = entry.desk { DeskNumber(desk: desk) }
                if showCode, let cli = entry.cli, let rule {
                    if let rank = directory.rank(of: cli) {
                        let order = "自动接力：≤ \(rule.below)% · \(rule.order.label)"
                        if next && rule.participate {
                            PointerRank(text: "第 \(rank) 位", small: false, help: PointerRank.meaning + "\n" + order)
                        } else {
                            Pill("第 \(rank) 位", style: rule.participate ? .neutral : .dashed)
                                .help(order + (rule.participate ? "" : " · 不参与"))
                        }
                    }
                }
                Spacer(minLength: 7)
                if let external = entry.cli?.external {
                    ExternalWebLink(title: "去来源网页", address: external.manageUrl ?? entry.cli.flatMap(directory.source(of:))?.manageUrl)
                }
                if let cli = entry.cli { AccountActions(account: cli, directory: directory, open: { open(.account($0)) }, showSwitch: false) }
                ClaudeSwitchControl(entry: entry, use: use, directory: directory, switchTo: switchTo,
                                    login: { open(.desktop(.add)) })
            }
            .padding(.horizontal, 14).padding(.vertical, 10)
            .overlay(alignment: .top) { Rectangle().fill(Palette.divider).frame(height: 1) }
    }

    private var subtitle: String {
        if let cli = entry.cli { return cli.subtitle.isEmpty ? " " : cli.subtitle }
        return entry.desk?.email ?? "只在 Claude 桌面登录过"
    }
}

struct CardChrome: ViewModifier {
    let on: Bool
    let raised: Bool
    let muted: Bool

    func body(content: Content) -> some View {
        if on { content.loopCard(radius: 17, raised: raised, muted: muted) } else { content }
    }
}

// Seal: in use on either side is solid; an account with only a desktop login is dashed.
struct ClaudeSeal: View {
    let entry: ClaudeEntry
    var size: CGFloat = 31
    var rule: CodexStrategyConfig.Rule? = nil

    var body: some View {
        Seal(entry.name, style: .relay(entry.cli, inUse: entry.inUse, rule: rule), size: size)
    }
}

// 在用, with the client's glyph when both are in use on this Mac (or Code seamless switching is on).
struct InUsePill: View {
    let entry: ClaudeEntry
    let use: ClaudeUse
    var codeRelayOn: Bool = false

    var body: some View {
        let showCode = use.code || codeRelayOn
        let dual = use == .both || codeRelayOn
        let code = showCode && entry.inCode
        let desk = use.desk && entry.inDesk
        if code || desk {
            HStack(spacing: 3) {
                if dual && code { Icon(.terminal, size: 10, color: Palette.deep, weight: 2.2) }
                if dual && desk { Icon(.chat, size: 10, color: Palette.deep, weight: 2) }
                Text("在用")
            }
            .font(.system(size: 10, weight: .semibold)).foregroundStyle(Palette.deep)
            .padding(.horizontal, 7).frame(height: 17)
            .background(Palette.wash, in: Capsule())
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(dual ? [code ? "Claude Code" : nil, desk ? "Claude 桌面" : nil].compactMap { $0 }.joined(separator: "和") + "在用" : "在用")
        }
    }
}

// 已见底: a main window is at or under the account's 见底线, so the rules will not switch to it.
struct LowPill: View {
    let account: ManagedAccount
    let notch: Int?

    var body: some View {
        let windows = Array(account.primaryWindows.prefix(2))
        if let notch, let last = windows.indexRefillingLast(below: notch) {
            Pill("已见底", style: .low, small: true).fixedSize()
                .help(help(windows.filter { $0.remaining <= notch }, waited: windows[last], notch: notch))
        }
    }

    private func help(_ low: [AccountQuota], waited: AccountQuota, notch: Int) -> String {
        let name = { (window: AccountQuota) in window.shortLabel.trimmingCharacters(in: .whitespaces) }
        if low.count > 1 {
            return low.map { "\(name($0))剩 \($0.remaining)%" }.joined(separator: "、") + "，都到了见底线 \(notch)%："
                + (account.native ? "" : "自动换号不会换到它；两个都回满才能再用，")
                + "最晚回满的是 \(name(waited))额度，\(waited.refill())。"
        }
        return "\(name(waited))剩 \(waited.remaining)%，到了见底线 \(notch)%：" + (account.native ? "" : "自动换号不会换到它，") + "\(waited.refill())。"
    }
}

// The desktop's number for 下一个账号; dashed when the account sits out.
struct DeskNumber: View {
    let desk: ClaudeDesktopStatus.Account

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 5, style: .continuous)
        Text(desk.number.map { "#\($0)" } ?? "–")
            .font(.system(size: 11, weight: .semibold, design: .rounded)).monospacedDigit()
            .foregroundStyle(desk.participates ? Palette.ink2 : Palette.ink3)
            .padding(.horizontal, 5).frame(minWidth: 19, minHeight: 19)
            .background { if desk.participates { shape.fill(Palette.chip) } }
            .overlay { if !desk.participates { shape.strokeBorder(Palette.dashStrong, style: StrokeStyle(lineWidth: 1, dash: [3, 2])) } }
            .help(desk.participates ? "Claude 桌面的「下一个账号」按这个编号轮换" : "不参与「下一个」，仍可直接换上")
    }
}

// An account only Claude 桌面 knows: AuthBaton has no login to ask for its quota with.
struct DeskOnlyQuota: View {
    @EnvironmentObject private var service: ServiceController
    let desk: ClaudeDesktopStatus.Account
    var refillStyle: RefillStyle = .detail
    let login: () -> Void
    let turnOn: () -> Void

    private var feature: ClaudeDesktopStatus.TokenQuotaStatus? { service.directories.claudeDesktop?.tokenQuota }

    var body: some View {
        if let quota = desk.tokenQuota, !quota.primary.isEmpty {
            figures(quota)
        } else {
            placeholder
        }
    }

    // Quota read through Claude 桌面's sign-in: the same figures an AuthBaton login gets, and where they came from.
    private func figures(_ quota: ClaudeDesktopStatus.DeskQuota) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            EqualColumns(spacing: 20) {
                ForEach(Array(quota.primary.enumerated()), id: \.offset) { _, window in
                    VStack(alignment: .leading, spacing: 0) {
                        HStack(alignment: .firstTextBaseline, spacing: 7) {
                            Figure(value: window.remaining, size: 36)
                            ViewThatFits(in: .horizontal) {
                                Text(window.remainingCaption)
                                Text(window.shortLabel.trimmingCharacters(in: .whitespaces))
                            }
                            .font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
                        }
                        QuotaBar(remaining: window.remaining).padding(.top, 10)
                        RefillText(window: window, style: refillStyle).padding(.top, 7)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            HStack(spacing: 6) {
                Icon(.desktop, size: 11, color: Palette.ink3)
                Text("用 Claude 桌面的登录查" + (quota.checkedAt.map { " · \(When.text($0))" } ?? ""))
                    .font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
                    .help(quota.message)
                Spacer(minLength: 6)
                Button("补登", action: login).buttonStyle(.pill(.soft))
                    .help("用这个账号登录 AuthBaton，之后还能用重置卡、预热和自动换号")
            }
        }
    }

    private var placeholder: some View {
        let enabled = feature?.enabled == true
        let message = desk.tokenQuota?.message ?? (enabled ? feature?.message : nil)
        let stuck = feature?.state == "key_denied" || ["unauthorized", "error"].contains(desk.tokenQuota?.state ?? "")
        return HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                Text(message ?? seen ?? "只在桌面登录过，读不到额度").font(.system(size: 12, weight: .medium)).foregroundStyle(Palette.ink2)
                    .fixedSize(horizontal: false, vertical: true)
                Group {
                    if enabled && desk.tokenQuota?.state == "no_token" {
                        // A new account has no Claude Code login in Claude 桌面 until its first Code-mode
                        // conversation; the service reads again every 5 minutes. Too narrow for one line, it
                        // breaks at the comma rather than leaving 刷新 alone.
                        ViewThatFits(in: .horizontal) {
                            Text("去 Claude 桌面用 Code 模式聊一次，5 分钟内自动刷新")
                            Text("去 Claude 桌面用 Code 模式聊一次，\n5 分钟内自动刷新")
                        }
                    } else {
                        Text(enabled ? "补登一次就能用重置卡和预热" : "用桌面登录查，或补登")
                    }
                }
                .font(.system(size: 11)).foregroundStyle(Palette.ink3)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if !enabled {
                Button("用桌面登录查", action: turnOn).buttonStyle(.pill(.secondary))
                    .help("用 Claude 桌面的登录查这个账号的额度；打开前会说明做什么")
            } else if stuck {
                Button("重试") { Task { await service.claudeDesktop("token_quota_retry") } }.buttonStyle(.pill(.secondary))
            }
            Button("补登", action: login).buttonStyle(.pill(.soft))
                .help("用这个账号登录 AuthBaton，之后就能按账号查额度、用重置卡和预热")
        }
        .padding(.horizontal, 12).padding(.vertical, 10)
        .frame(minHeight: 68)
        .loopPanel(radius: 11)
    }

    // What Claude 桌面 itself last read, when it could tell this account's usage apart.
    private var seen: String? {
        let parts = [desk.fiveHour.map { "5 小时 \($0.remaining)%" }, desk.weekly.map { "每周 \($0.remaining)%" }].compactMap { $0 }
        return parts.isEmpty ? nil : "Claude 桌面上次读到：" + parts.joined(separator: " · ")
    }
}

// Turning on quota through Claude 桌面's sign-in: what AuthBaton will read and send, and what it never does.
struct TokenQuotaSheet: View {
    @EnvironmentObject private var service: ServiceController
    let close: () -> Void
    @State private var working = false

    var body: some View {
        SheetScaffold(title: "用 Claude 桌面的登录查额度？", lead: "给只在 Claude 桌面登录过的账号查额度，不用补登。", width: 442) {
            VStack(alignment: .leading, spacing: 7) {
                CheckItem(kind: .you, text: "macOS 会问能不能让 AuthBaton 使用「Claude Safe Storage」，点「允许」。AuthBaton 重启或更新后会再问一次")
                CheckItem(kind: .system, text: "用这把钥匙读出 Claude 桌面登录里的令牌，每 5 分钟查一次额度；钥匙只在内存里，不存盘")
                CheckItem(kind: .info, text: "只查额度：不续期、不用重置卡、不发模型请求，也不改 Claude 的任何文件")
                CheckItem(kind: .info, text: "已经补登过的账号照旧用自己的登录；随时可以在 Claude 页底部关掉")
            }
            ErrorNote(text: service.accountError)
        } actions: {
            Button("取消", action: close).keyboardShortcut(.cancelAction).buttonStyle(.pill(.secondary, height: 27))
            Button(working ? "正在打开…" : "打开") {
                working = true
                Task {
                    await service.claudeDesktop("token_quota", enabled: true, confirm: true)
                    working = false
                    if service.accountError == nil { close() }
                }
            }
            .keyboardShortcut(.defaultAction).buttonStyle(.pill(.primary, height: 27))
            .disabled(working || service.accountBusy)
        }
        .onAppear { service.clearAccountError() }
    }
}

// Turning on Claude 桌面's Code 无感换号 (12-01, Gemini 稿 B): three points instead of four paragraphs, the same three
// the guide's second step makes. Opened by 开启… and, once on this Mac, by the page itself when two Code accounts meet
// Claude 桌面 with it off. 暂不开启 changes nothing; the password prompt says one line of its own (claude_desktop_relay).
struct CodeRelaySheet: View {
    @EnvironmentObject private var service: ServiceController
    let close: () -> Void
    @State private var working = false

    private var relay: ClaudeDesktopStatus.CodeRelayStatus? { service.directories.claudeDesktop?.codeRelay }
    private var needsAdmin: Bool { relay?.installState != "installed" }

    var body: some View {
        let code = service.directories.claude?.relay("claude").count ?? 0
        VStack(alignment: .leading, spacing: 14) {
            VStack(alignment: .leading, spacing: 7) {
                HStack(spacing: 10) {
                    Icon(.relay, size: 15, color: Palette.solid, weight: 1.9)
                        .frame(width: 30, height: 30)
                        .background(Palette.wash, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Palette.brand.opacity(0.2), lineWidth: 1))
                    Text("开启 Claude 桌面 Code 无感换号").font(.system(size: 14, weight: .bold)).foregroundStyle(Palette.ink)
                    Spacer(minLength: 8)
                    if code >= 2 { Pill("已有 \(code) 个 Code 账号", style: .brand, small: true).fixedSize() }
                }
                Text("在同 Team 的 Code 账号间切换时，不用重启 Claude 桌面，正在进行的 Code 对话不会中断。")
                    .font(.system(size: 12)).foregroundStyle(Palette.ink2).fixedSize(horizontal: false, vertical: true)
            }
            RelayAuthPoints()
                .padding(.horizontal, 14).padding(.vertical, 13)
                .frame(maxWidth: .infinity, alignment: .leading)
                .loopPanel(radius: 12)
                .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Palette.ring, lineWidth: 1))
            ErrorNote(text: service.accountError)
            HStack(spacing: 9) {
                Spacer(minLength: 0)
                Button("暂不开启", action: close).keyboardShortcut(.cancelAction).buttonStyle(.pill(.secondary, height: 27))
                Button {
                    working = true
                    Task {
                        await service.claudeDesktop("code_relay", enabled: true, confirm: true)
                        working = false
                        if service.accountError == nil { close() }
                    }
                } label: {
                    HStack(spacing: 5) {
                        if needsAdmin && !working { Icon(.lock, size: 11, color: .white, weight: 2) }
                        Text(working ? "正在开启…" : needsAdmin ? "授权并开启" : "开启")
                    }
                }
                .keyboardShortcut(.defaultAction).buttonStyle(.pill(.primary, height: 27))
                .disabled(working || service.accountBusy)
            }
            .padding(.top, 3.5)
        }
        .padding(20)
        .frame(width: 480)
        .background(Palette.card)
        .onAppear { service.clearAccountError() }
    }
}

struct CodeRelayUninstallSheet: View {
    @EnvironmentObject private var service: ServiceController
    let close: () -> Void
    @State private var working = false

    var body: some View {
        SheetScaffold(title: "卸载 Code 无感换号插件？",
                      lead: "会关闭无感换号，并清除 AuthBaton 写入系统目录的插件与登记项。",
                      width: 442) {
            VStack(alignment: .leading, spacing: 7) {
                CheckItem(kind: .you, text: "会弹出一次 macOS 管理员密码框，用来清理 /Library/Application Support/ClaudeCode/ 里的 AuthBaton 插件")
                CheckItem(kind: .info, text: "managed-settings.json 里你自己的其他设置会原样保留；若没有其他设置，文件会被一并清理，Claude 桌面的托管配置提示也会消失")
                CheckItem(kind: .info, text: "卸载后 Claude 桌面立即恢复默认直连，不影响已有的聊天记录和账号登录")
            }
            ErrorNote(text: service.accountError)
        } actions: {
            Button("取消", action: close).keyboardShortcut(.cancelAction).buttonStyle(.pill(.secondary, height: 27))
            Button(working ? "正在卸载…" : "授权并卸载") {
                working = true
                Task {
                    await service.claudeDesktop("code_relay_uninstall", confirm: true)
                    working = false
                    if service.accountError == nil { close() }
                }
            }
            .keyboardShortcut(.defaultAction).buttonStyle(.pill(.primary, height: 27))
            .disabled(working || service.accountBusy)
        }
        .onAppear { service.clearAccountError() }
    }
}

// MARK: 换上

// 换上 on a card. One client in use: a plain button. Both: the left half switches with the remembered
// choice, ▾ picks 一起换 / 只换 Code / 只换桌面 (and remembers it).
struct ClaudeSwitchControl: View {
    @EnvironmentObject private var service: ServiceController
    let entry: ClaudeEntry
    let use: ClaudeUse
    let directory: AccountDirectory
    let switchTo: (SwitchScope?) -> Void
    let login: () -> Void

    var body: some View {
        let plan = ClaudeSwitchPlan(entry, use: use, directory: directory, service: service)
        let codeRelayOn = directory.claudeDesktop?.codeRelay?.enabled == true
        if use == .desktop && !codeRelayOn && entry.desk == nil {
            Button("去桌面登录", action: login).buttonStyle(.pill(.soft))
                .help("Claude 桌面会退出并打开登录页，用这个账号登录一次")
                .disabled(service.accountBusy || directory.claudeDesktop?.busy == true)
        } else if (use == .both || codeRelayOn) && plan.choice {
            HStack(spacing: 0) {
                Button { switchTo(nil) } label: { Text(title(plan.targets(remembered), codeRelayOn: codeRelayOn)).padding(.leading, 11).padding(.trailing, 9).frame(height: 24).contentShape(Rectangle()) }
                    .buttonStyle(.plain)
                    .help(help(plan, codeRelayOn: codeRelayOn))
                Rectangle().fill(Palette.edge).frame(width: 1, height: 24)
                Menu {
                    ForEach(SwitchScope.allCases, id: \.self) { option in
                        Button(menuTitle(option, codeRelayOn: codeRelayOn)) { switchTo(option) }
                    }
                } label: {
                    Icon(.chevronDown, size: 9, color: Palette.ink3, weight: 2.4).frame(width: 24, height: 24).contentShape(Rectangle())
                }
                .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
                .accessibilityLabel("换到哪里")
            }
            .font(.system(size: 11, weight: .semibold)).foregroundStyle(Palette.ink)
            .background(Capsule().fill(Palette.card))
            .overlay(Capsule().strokeBorder(Palette.edge, lineWidth: 1))
        } else if plan.any {
            let targets = plan.targets(.both)
            Button(title(targets, codeRelayOn: codeRelayOn)) { switchTo(nil) }
                .buttonStyle(.pill(.secondary))
                .help(targets.code && targets.desk ? "Claude Code 和 Claude 桌面一起换" : targets.code ? (codeRelayOn ? "无感换给桌面 Code 与 Claude Code：不重启桌面，下一轮立即生效" : "换给 Claude Code：不用退出，约 30 秒生效") : "换给 Claude 桌面：会退出再打开")
        }
    }

    private var remembered: SwitchScope { SwitchScope.remembered(UserDefaults.standard.string(forKey: ClaudeUse.scopeKey), directory) }

    // Where a click goes, said on the button (11-22): 换到 Code (the desktop's Code tab follows), 换到 CLI,
    // 换到桌面… (换到 Chat… with 无感换号 on) or 一起换…. With one client on this Mac there is nowhere else to say, so it stays 换上.
    private func title(_ targets: (code: Bool, desk: Bool), codeRelayOn: Bool) -> String {
        guard use.desk && (use.code || codeRelayOn) else { return targets.desk ? "换上…" : "换上" }
        if targets.code && targets.desk { return "一起换…" }
        if targets.desk { return codeRelayOn ? "换到 Chat…" : "换到桌面…" }
        return codeRelayOn ? "换到 Code" : "换到 CLI"
    }

    private func menuTitle(_ scope: SwitchScope, codeRelayOn: Bool) -> String {
        switch scope {
        case .both: "一起换…"
        case .code: codeRelayOn ? "只换 Code（无感）" : "只换 Claude Code"
        case .desktop: codeRelayOn ? "只换 Chat…" : "只换 Claude 桌面…"
        }
    }

    private func help(_ plan: ClaudeSwitchPlan, codeRelayOn: Bool) -> String {
        let targets = plan.targets(remembered)
        return targets.code && targets.desk ? "按上次的选择：Code 和桌面一起换" : targets.code ? (codeRelayOn ? "按上次的选择：只换 Code（无感，不重启桌面）" : "按上次的选择：只换 Claude Code") : codeRelayOn ? "按上次的选择：只换 Chat" : "按上次的选择：只换 Claude 桌面"
    }
}

// An entry's own actions, then the desktop's: what the … on its card opens, and a right-click anywhere on its card
// or row (12-08).
struct ClaudeEntryMenuItems: View {
    let service: ServiceController
    let entry: ClaudeEntry
    let use: ClaudeUse
    let directory: AccountDirectory
    let open: (ClaudeSheet) -> Void

    // While these hold, the entry's menus do not open.
    static func locked(_ service: ServiceController, _ entry: ClaudeEntry, _ directory: AccountDirectory) -> Bool {
        if let cli = entry.cli, cli.external != nil { return AccountMenuItems.locked(service, cli, directory) }
        return service.accountBusy || directory.busy || directory.recoveryNeeded || directory.claudeDesktop?.busy == true
            || entry.cli?.transferRunning == true
    }

    var body: some View {
        if let cli = entry.cli, cli.external != nil {
            AccountMenuItems(service: service, account: cli, directory: directory, open: { open(.account($0)) })
        } else {
            own
        }
    }

    @ViewBuilder private var own: some View {
        let count = directory.claudeDesktop?.known.count ?? 0
        Button("账号详情") { AppNavigation.shared.claudeDetail = entry.id }
        if let cli = entry.cli {
            quotaRefreshItem(cli, service)
            if cli.cloudRenewed {
                Button("云端状态检查") { Task { await service.cloudAction("refresh") } }.disabled(directory.cloud?.busy == true)
            }
            relayMembershipItem(cli.id, directory, service)
        }
        if use.desk, let desk = entry.desk {
            Divider()
            Button(desk.participates ? "不参与「下一个」" : "参与「下一个」") {
                Task { await service.claudeDesktop(desk.participates ? "disable" : "enable", account: desk.handle) }
            }
            if count > 1 {
                Menu("移到第几位") {
                    ForEach(1...count, id: \.self) { number in
                        Button("第 \(number) 位") { Task { await service.claudeDesktop("move", account: desk.handle, number: number) } }
                            .disabled(number == desk.number)
                    }
                }
            }
        }
        Divider()
        if let cli = entry.cli {
            renewalItems(cli) { open(.account($0)) }
        } else if let desk = entry.desk {
            // Claude 桌面's own sign-in files never leave this Mac.
            Button {} label: {
                Text("转到云端续期…")
                Text("仅在 Claude 桌面登录，无法交由云端续期")
            }
            .disabled(true)
            Button("重命名…") { open(.desktop(.rename(desk.handle))) }
        }
        Divider()
        if let cli = entry.cli { removalItem(cli, directory) { open(.account($0)) } }
        if use.desk, let desk = entry.desk {
            Button("移除桌面登录…", role: .destructive) { open(.desktop(.remove(desk.handle))) }.disabled(desk.inUse)
        }
    }
}

struct ClaudeEntryMenu: View {
    @EnvironmentObject private var service: ServiceController
    let entry: ClaudeEntry
    let use: ClaudeUse
    let directory: AccountDirectory
    let open: (ClaudeSheet) -> Void

    var body: some View {
        if let cli = entry.cli, cli.external != nil {
            AccountMenu(account: cli, directory: directory, open: { open(.account($0)) })
        } else {
            Menu {
                ClaudeEntryMenuItems(service: service, entry: entry, use: use, directory: directory, open: open)
            } label: {
                MoreDots(color: Palette.ink3).frame(width: 26, height: 26).contentShape(Circle())
            }
            .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
            .disabled(ClaudeEntryMenuItems.locked(service, entry, directory))
            .accessibilityLabel("\(entry.name) 的更多操作")
        }
    }
}

private struct ClaudeEntryContextMenu: ViewModifier {
    @EnvironmentObject private var service: ServiceController
    let entry: ClaudeEntry?
    let use: ClaudeUse
    let directory: AccountDirectory
    let open: (ClaudeSheet) -> Void

    func body(content: Content) -> some View {
        content.overlay { AccountMenuHitArea() }.contextMenu {
            if let entry, !ClaudeEntryMenuItems.locked(service, entry, directory) {
                ClaudeEntryMenuItems(service: service, entry: entry, use: use, directory: directory, open: open)
            }
        }
    }
}

extension View {
    // A right-click anywhere on an entry's card or row opens what its … holds.
    func entryMenu(_ entry: ClaudeEntry?, _ use: ClaudeUse, _ directory: AccountDirectory, open: @escaping (ClaudeSheet) -> Void) -> some View {
        modifier(ClaudeEntryContextMenu(entry: entry, use: use, directory: directory, open: open))
    }
}

// MARK: 换号确认

// Claude 桌面 is involved, so the switch is confirmed. When both sides can move the sheet offers the
// choice and remembers it; otherwise it says which side catches up.
struct ClaudeSwitchSheet: View {
    @EnvironmentObject private var service: ServiceController
    @AppStorage(ClaudeUse.scopeKey) private var scopeSetting = ""
    let request: ClaudeSwitchRequest
    let close: () -> Void
    let login: () -> Void
    @State private var picked: SwitchScope?
    @State private var working = false
    @State private var started = false

    private var directory: AccountDirectory? { service.directories.claude }
    private var entry: ClaudeEntry? {
        guard let directory else { return nil }
        return ClaudeEntry.find(request.entryID, in: ClaudeEntry.all(directory, use: .both))
    }
    private var scope: SwitchScope { picked ?? SwitchScope.remembered(scopeSetting, directory) }
    private var moves: (code: Bool, desk: Bool) {
        guard request.choice else { return (request.code, request.desk) }
        return (scope != .desktop, scope != .code)
    }

    var body: some View {
        if started {
            DesktopSheetView(item: .progress, close: close)
        } else {
            confirm
        }
    }

    private var confirm: some View {
        let name = entry?.name ?? "这个账号"
        let status = directory?.claudeDesktop
        let codeFrom = directory?.current("claude")?.displayName
        let deskFrom = status?.current?.display
        return SheetScaffold(title: "换上 \(name)", lead: entry?.cli?.subtitle ?? entry?.desk?.email) {
            if request.choice {
                VStack(alignment: .leading, spacing: 6) {
                    PillSegments(segments: SwitchScope.allCases.map { .init(value: $0, title: $0.title) },
                                 selection: scope, select: { picked = $0 }, fill: true)
                    Text("下次点「换上」默认按这次的选择来").font(.system(size: 11)).foregroundStyle(Palette.ink3)
                }
            } else if request.desk && !request.code, entry?.inCode == true {
                AccountText("Claude Code 已在用 \(name)，这次把桌面也换过来。").font(.system(size: 12)).foregroundStyle(Palette.ink2)
            }
            VStack(alignment: .leading, spacing: 10) {
                if moves.code {
                    let note = status?.codeRelay?.enabled == true && !moves.desk
                        ? "不用退出客户端：同 Team 的 Claude 桌面 Code 对话下一轮立即生效，终端 CLI 约 30 秒生效。"
                        : "不用退出 CLI，约 30 秒生效；被额度打断的会话按一次回车继续。"
                    impact(.terminal, "Claude Code", from: codeFrom, to: name, note: note)
                }
                if moves.code && moves.desk { Rectangle().fill(Palette.divider).frame(height: 1) }
                if moves.desk {
                    impact(.desktop, "Claude 桌面", from: deskFrom, to: name, note: "会退出再打开 Claude 桌面；有任务在跑时 Claude 会先问你。现在的登录会原样存好，随时能换回来。")
                }
            }
            .padding(.horizontal, 14).padding(.vertical, 12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .loopPanel()
            if moves.desk, let status, status.turnsOnBypass(entry?.desk) {
                Banner(glyph: .info, text: "换过去会顺带给这个账号打开 Bypass 权限模式。")
            }
            if moves.desk, status?.codeRelay?.enabled == true {
                if entry?.cli == nil {
                    // Only signed in to Claude 桌面: 无感换号 has no Code login to lend, so this switch restarts.
                    Banner(glyph: .relay, text: "\(name) 还没登录 Code 账号，这次只能重启 Claude 桌面。") {
                        Button("登录 Code 账号", action: login)
                            .buttonStyle(.pill(.onAttention, height: 20))
                            .disabled(working || service.accountBusy || directory?.busy == true)
                    }
                } else if entry?.inCode != true {
                    Banner(glyph: .relay, text: "你已开启 Code 无感换号：若与桌面在同一 Team，只换 Claude Code 即可让桌面 Code 对话立即切换，无需重启桌面。")
                }
            }
            ErrorNote(text: service.accountError)
        } actions: {
            Button("取消", action: close).keyboardShortcut(.cancelAction).buttonStyle(.pill(.secondary, height: 27))
            Button(working ? "正在换…" : moves.desk ? "换上" : "立即换上") { go() }
                .keyboardShortcut(.defaultAction).buttonStyle(.pill(.primary, height: 27))
                .disabled(working || service.accountBusy || entry == nil || !(moves.code || moves.desk))
        }
        .onAppear { service.clearAccountError() }
    }

    private func impact(_ glyph: Glyph, _ title: String, from: String?, to: String, note: String) -> some View {
        HStack(alignment: .top, spacing: 10) {
            Icon(glyph, size: 14, color: Palette.ink2).padding(.top, 1.5)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 5) {
                    Text(title).font(.system(size: 12, weight: .semibold))
                    if let from, from != to { AccountText("\(from) → \(to)").font(.system(size: 11)).foregroundStyle(Palette.ink3) }
                }
                Text(note).font(.system(size: 11)).foregroundStyle(Palette.ink3).fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private func go() {
        guard let entry else { return }
        let moves = self.moves
        if request.choice { scopeSetting = scope.rawValue }
        working = true
        Task {
            // Claude Code first: it takes a second and needs nothing from Claude 桌面.
            if moves.code, let cli = entry.cli {
                await service.accountOperation("accounts.activate", params: LoginParams(id: cli.id, confirm: true))
                guard service.accountError == nil else { working = false; return }
            }
            if moves.desk, let desk = entry.desk {
                await service.claudeDesktop("switch", account: desk.handle, confirm: true)
                working = false
                if service.accountError == nil { started = true }
            } else {
                working = false
                if service.accountError == nil { close() }
            }
        }
    }
}
