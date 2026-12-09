import SwiftUI

// Antigravity on the cards and rows it shares with Codex and Claude (12-08). Its accounts are drawn by the same views;
// here is only where they differ: the "…" menu, the reset cards (several kinds, picked in a sheet), warm-up, and the
// model groups beside Gemini, which are shown folded and decide nothing.

extension AccountSheet {
    // Antigravity's reset cards are picked in their own sheet; nothing here names one.
    static func cards(_ id: String) -> AccountSheet { .reset(accountID: id, creditID: nil, requestID: "", expiresAt: nil, retry: false) }
}

extension AntigravityStatus {
    // A card the account can use now that fills Gemini: at its line, the way back.
    func refills(_ account: AntigravityAccount) -> Bool {
        let windows = Set(gemini(account)?.windows.map(\.id) ?? [])
        return account.usableCards.contains { $0.buckets.isEmpty || !windows.isDisjoint(with: $0.buckets) }
    }
}

extension AccountDirectory {
    // The Antigravity account behind one the shared cards and rows draw; nil for any other tool's.
    func ag(_ account: ManagedAccount) -> AntigravityAccount? {
        account.provider == "antigravity" ? antigravity?.account(account.id) : nil
    }

    func agRefill(_ account: ManagedAccount) -> Bool {
        guard let status = antigravity, let own = ag(account) else { return false }
        return status.refills(own)
    }

    // The desktop is being switched to this account: it takes a few seconds (12-09).
    func agSwitching(_ account: ManagedAccount) -> Bool {
        account.provider == "antigravity" && antigravity?.operation.map { $0.running && $0.kind == "switch" && $0.account == account.id } == true
    }
}

// MARK: 更多操作

// What an Antigravity account's … and a right-click on it hold.
struct AgMenuItems: View {
    let service: ServiceController
    let account: ManagedAccount
    let directory: AccountDirectory
    let open: (AccountSheet) -> Void

    var body: some View {
        if let status = directory.antigravity, let own = status.account(account.id) {
            let querying = account.usage?.refreshing == true
            Button(querying ? "正在查询额度…" : "查询额度") { Task { await service.antigravity("refresh", account: account.id) } }
                .disabled(status.running || own.needsLogin)
            if status.canWarm(own) {
                Button("立即预热") { Task { await service.antigravity("warm", account: account.id) } }.disabled(status.running || own.needsLogin)
            }
            let joined = own.rule.participate
            Button(joined ? "移出自动接力" : "加入自动接力") {
                service.clearAccountError()
                Task { await RelayRules.save(directory.relayConfig(account.id, participate: !joined), service) }
            }
            Divider()
            Button("重新登录…") { open(.login(provider: account.provider, accountID: account.id)) }.disabled(!status.installed)
            if own.cloud == nil {
                Button("同步到云端…") { open(.toCloud(account.id)) }.disabled(own.needsLogin)
            }
            Button("重命名…") { open(.rename(account.id)) }
            Button("执行记录") { open(.history(account.id)) }
            Divider()
            // Kept in the cloud, it would come back from there: it goes from there, as Codex's and Claude's do.
            if own.cloud != nil {
                Button("从认证中心移除…", role: .destructive) { open(.cloudRemove(account.id)) }
            } else {
                Button("从 AuthBaton 移除…", role: .destructive) { open(.remove(account.id)) }
            }
        }
    }
}

// MARK: 换上 / 重置卡

// A card's footer and a row at its line: 用 1 张重置卡 opens the picker, 换上 the confirmation.
struct AgActions: View {
    @EnvironmentObject private var service: ServiceController
    let account: ManagedAccount
    let directory: AccountDirectory
    let open: (AccountSheet) -> Void
    var showSwitch = true
    var prominent = false

    var body: some View {
        HStack(spacing: 5) {
            if directory.ag(account)?.usableCards.isEmpty == false {
                Button("用 1 张重置卡") { open(.cards(account.id)) }
                    .buttonStyle(.pill(prominent ? .attention : .secondary))
                    .disabled(service.accountBusy || directory.busy)
                    .help("选一张用；会列出每张补哪些额度")
            }
            if showSwitch, directory.primaryAction(for: account) == .switchTo {
                Button("换上") { open(.switchTo(account.id)) }
                    .buttonStyle(.pill(.secondary))
                    .disabled(service.accountBusy || directory.switchDisabled(for: account))
                    .help(directory.antigravity?.agyRunning == true ? "agy 正在运行，暂时不能换号" : "")
            }
        }
    }
}

// A row's reset-card count; a click opens the picker, as Codex's and Claude's count spends one.
struct AgCardCount: View {
    @EnvironmentObject private var service: ServiceController
    let account: ManagedAccount
    let directory: AccountDirectory
    let open: (AccountSheet) -> Void
    @State private var hovering = false

    var body: some View {
        if let own = directory.ag(account), own.cardCount > 0 {
            let usable = !own.usableCards.isEmpty
            let blocked = !usable || service.accountBusy || directory.busy
            let style: Pill.Style = own.expiringSoon ? .attention : .neutral
            Button { open(.cards(account.id)) } label: {
                Pill("\(own.cardCount) 张", style: style, small: true)
                    .overlay(Capsule().strokeBorder(style == .attention ? Palette.attention.opacity(0.6) : Palette.dashStrong, lineWidth: 1)
                        .opacity(hovering && !blocked ? 1 : 0))
                    .contentShape(Capsule())
            }
            .buttonStyle(ChipPress())
            .disabled(blocked)
            .onHover { hovering = $0 }
            .help(usable ? "\(own.cardCount) 张重置卡\n点击选一张用" : "\(own.cardCount) 张重置卡，现在都不能用")
            .accessibilityLabel("\(account.displayName) 有 \(own.cardCount) 张重置卡")
        }
    }
}

extension AntigravityAccount {
    // A usable card runs out within the hour.
    var expiringSoon: Bool { soonestExpiry.map { $0 - Date().timeIntervalSince1970 <= 3600 } ?? false }
}

// Under a card's numbers: the reset cards and warm-up.
struct AgCardChips: View {
    let account: ManagedAccount
    let directory: AccountDirectory
    let open: (AccountSheet) -> Void

    var body: some View {
        if let status = directory.antigravity, let own = status.account(account.id) {
            if own.cardCount > 0 { AgCardsTicket(account: own) { open(.cards(account.id)) } }
            if status.canWarm(own) { AgWarmMenu(status: status, account: own) }
        }
    }
}

// "3 张重置卡 · 1 张 26 分钟后到期"; amber within the hour. Opens the card picker.
struct AgCardsTicket: View {
    let account: AntigravityAccount
    let open: () -> Void

    var body: some View {
        let soonest = account.soonestExpiry
        let soonCount = soonest.map { at in account.usableCards.filter { $0.expiresAt == at }.reduce(0) { $0 + $1.count } } ?? 0
        let expiry = soonest.flatMap { When.due(Date(timeIntervalSince1970: $0)) }.map { " · \(soonCount) 张 \($0.text("到期"))" } ?? ""
        Button(action: open) { Ticket(text: "\(account.cardCount) 张重置卡" + expiry, soon: account.expiringSoon).contentShape(Rectangle()) }
            .buttonStyle(.plain)
            .disabled(account.usableCards.isEmpty)
            .help(account.usableCards.isEmpty ? "这些卡现在都不能用" : "选一张用")
    }
}

// 预热 · 自动 / 每天 9 点 / 关, and the menu that changes it. Off by default (12-07). Only Gemini's five hours are warmed.
struct AgWarmMenu: View {
    @EnvironmentObject private var service: ServiceController
    let status: AntigravityStatus
    let account: AntigravityAccount

    var body: some View {
        let on = account.warmup.mode != "off"
        Menu {
            choice("关", selected: !on) { set(false) }
            choice("自动：按这台 Mac 的作息", selected: account.warmup.mode == "auto") { set(true, auto: true) }
            Menu("每天固定时间") {
                ForEach(0..<24, id: \.self) { hour in
                    choice(String(format: "%02d:00", hour), selected: account.warmup.mode == "hour" && account.warmup.hour == hour) {
                        set(true, auto: false, hour: hour)
                    }
                }
            }
        } label: {
            HStack(spacing: 5) {
                Icon(.sun, size: 11, color: on ? Palette.deep : Palette.ink3, weight: 1.9)
                Text(account.warmupTitle)
            }
            .font(.system(size: 11, weight: .semibold)).foregroundStyle(on ? Palette.deep : Palette.ink2).lineLimit(1)
            .padding(.horizontal, 9).frame(height: 20)
            .background(on ? Palette.wash : Palette.chip, in: Capsule())
            .contentShape(Capsule())
        }
        .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
        .disabled(service.accountBusy)
        .help(help)
    }

    private var help: String {
        var lines = ["预热：让 Gemini 的 5 小时窗口提前开始计时"]
        if let next = account.warmup.next, let due = When.due(Date(timeIntervalSince1970: next)) { lines.append("下次：\(due.text("预热"))") }
        if let explain = account.warmup.explain { lines.append(explain) }
        if let last = account.warmup.last, last.ok == false, let message = last.message { lines.append("上次没成：\(message)") }
        return lines.joined(separator: "\n")
    }

    private func choice(_ title: String, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) { if selected { Label(title, systemImage: "checkmark") } else { Text(title) } }
    }

    private func set(_ enabled: Bool, auto: Bool? = nil, hour: Int? = nil) {
        service.clearAccountError()
        Task { await service.antigravity("warmup", account: account.id, enabled: enabled, auto: auto, hour: hour) }
    }
}

// MARK: 其他模型

// The model groups beside Gemini (Claude and GPT so far), folded until asked for. They are only shown: the relay,
// the queue's order and warm-up go by Gemini alone (12-08).
struct AgOtherGroups: View {
    static let openKey = "antigravity.othersOpen"
    @AppStorage(AgOtherGroups.openKey) private var opened = false
    let account: ManagedAccount
    let directory: AccountDirectory

    var body: some View {
        if let status = directory.antigravity, let own = status.account(account.id) {
            let groups = status.others(own)
            if !groups.isEmpty {
                VStack(alignment: .leading, spacing: 7) {
                    Button { withAnimation(.easeOut(duration: 0.18)) { opened.toggle() } } label: {
                        HStack(spacing: 5) {
                            Icon(.chevronRight, size: 9, color: Palette.ink3, weight: 2.4).rotationEffect(.degrees(opened ? 90 : 0))
                            Text(groups.map(\.title).joined(separator: "、"))
                        }
                        .font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
                        .frame(height: 18)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .help("只显示，不参与自动接力、排序和预热")
                    .accessibilityLabel(groups.map(\.title).joined(separator: "、") + (opened ? "，收起" : "，展开"))
                    if opened {
                        ForEach(groups) { group in
                            if groups.count > 1 { Text(group.title).font(.system(size: 11)).foregroundStyle(Palette.ink3) }
                            ForEach(group.live.sorted { $0.span == "five" && $1.span != "five" }, id: \.id) { window in
                                if let quota = window.quota(kind: "group") { ExtraQuotaRow(window: quota, labelWidth: 40) }
                            }
                        }
                        .frame(maxWidth: 360)
                        .padding(.leading, 14)
                    }
                }
                .padding(.top, 10)
            }
        }
    }
}
