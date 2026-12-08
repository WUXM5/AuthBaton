import SwiftUI

// One Claude account in full: quota, reset cards, warmup, checks and rules on the left and right; the row of
// seals at the top moves between accounts without going back to the overview.
struct ClaudeAccountPage: View {
    @EnvironmentObject private var service: ServiceController
    @ObservedObject private var nav = AppNavigation.shared
    let entry: ClaudeEntry
    let entries: [ClaudeEntry]
    let use: ClaudeUse
    let directory: AccountDirectory
    let open: (ClaudeSheet) -> Void
    let switchTo: (ClaudeEntry, SwitchScope?) -> Void

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                HStack(spacing: 12) {
                    Button { nav.claudeDetail = nil } label: {
                        HStack(spacing: 4) {
                            Icon(.chevronLeft, size: 10, color: Palette.ink2, weight: 2.4)
                            Text("Claude")
                        }
                    }
                    .buttonStyle(.pill(.secondary, height: 27))
                    .keyboardShortcut("[", modifiers: .command)
                    if entries.count > 1 { picker }
                    Spacer(minLength: 7)
                    RefreshPill(checkedAt: entry.cli?.usage?.checkedAt, busy: service.isRefreshing) {
                        Task {
                            await service.refresh()
                            await service.refreshQuotaIfNeeded()
                        }
                    }
                }
                .padding(.top, 34)
                if (use.code || directory.claudeDesktop?.codeRelay?.enabled == true) && directory.recoveryNeeded { RecoveryBanner() }
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .top, spacing: 14) {
                        main.frame(minWidth: 323, idealWidth: 323, maxWidth: .infinity)
                        side.frame(minWidth: 255, idealWidth: 255, maxWidth: 306)
                    }
                    VStack(spacing: 14) {
                        main
                        side
                    }
                }
            }
            .pageColumn()
        }
    }

    @ViewBuilder private var main: some View {
        if let account = entry.cli {
            ClaudeMain(account: account, entry: entry, use: use, directory: directory, open: { open(.account($0)) },
                       switchTo: { switchTo(entry, $0) }, deskLogin: { open(.desktop(.add)) })
        } else if let desk = entry.desk {
            DeskOnlyMain(entry: entry, desk: desk, use: use, directory: directory, open: open, switchTo: { switchTo(entry, $0) })
        }
    }

    @ViewBuilder private var side: some View {
        if let account = entry.cli {
            ClaudeSide(account: account, entry: entry, use: use, directory: directory, open: open)
        } else if let desk = entry.desk {
            DeskOnlySide(desk: desk, open: open)
        }
    }

    private var picker: some View {
        let codeRelayOn = directory.claudeDesktop?.codeRelay?.enabled == true
        let dual = use == .both || codeRelayOn
        return HStack(spacing: 3.5) {
            ForEach(entries) { item in
                let on = item.id == entry.id
                Button { nav.claudeDetail = item.id } label: {
                    HStack(spacing: 6) {
                        ClaudeSeal(entry: item, size: 19, rule: item.cli.flatMap { directory.rule(for: $0.id) })
                        Text(item.name).font(.system(size: 12, weight: on ? .semibold : .regular)).lineLimit(1)
                        if dual && (use.code || codeRelayOn) && item.inCode { Icon(.terminal, size: 10, color: Palette.deep, weight: 2.2) }
                        if dual && item.inDesk { Icon(.desktop, size: 10, color: Palette.deep, weight: 2) }
                        if item.cli?.needsAction == true { Circle().fill(Palette.attentionDot).frame(width: 6, height: 6) }
                    }
                    .padding(.leading, 5).padding(.trailing, 10).frame(height: 27)
                    .background {
                        if on { Capsule().fill(Palette.card).shadow(color: .black.opacity(0.1), radius: 1, y: 1) }
                    }
                    .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(item.inUse ? "\(item.name)，在用" : item.name)
                .accessibilityAddTraits(on ? .isSelected : [])
            }
        }
        .padding(3)
        .background(Palette.rail, in: Capsule())
    }
}

// MARK: 左栏

private struct ClaudeMain: View {
    @EnvironmentObject private var service: ServiceController
    let account: ManagedAccount
    let entry: ClaudeEntry
    let use: ClaudeUse
    let directory: AccountDirectory
    let open: (AccountSheet) -> Void
    let switchTo: (SwitchScope?) -> Void
    let deskLogin: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            hero
            if !account.extraWindows.isEmpty { extra }
            resets
        }
    }

    private var hero: some View {
        let rule = directory.rule(for: account.id)
        return VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 10) {
                    ClaudeSeal(entry: entry, size: 34, rule: rule)
                    VStack(alignment: .leading, spacing: 1) {
                        HStack(spacing: 7) {
                            Text(accountName: account.displayName).font(.system(size: 14, weight: .semibold)).lineLimit(1)
                            CloudBadge(account: account)
                            // An external source's account: its source, which opens what this Mac may do with it.
                            if account.external != nil { ExternalModeButton(account: account, directory: directory, asTag: true) }
                            InUsePill(entry: entry, use: use, codeRelayOn: directory.claudeDesktop?.codeRelay?.enabled == true)
                        }
                        Text(subtitle).font(.system(size: 11)).foregroundStyle(Palette.ink3)
                            .textSelection(.enabled).lineLimit(1)
                    }
                    Spacer(minLength: 7)
                    AccountMenu(account: account, directory: directory, open: open, filled: true)
                }
                QuotaFigures(account: account, notch: directory.notch(for: account), size: 44, exact: true) {
                    Spacer(minLength: 0)
                    if let lag { Text(lag).font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1) }
                    AccountActions(account: account, directory: directory, open: open, showSwitch: false)
                    ClaudeSwitchControl(entry: entry, use: use, directory: directory, switchTo: switchTo, login: deskLogin)
                }
                .padding(.top, 17)
            }
            .padding(.horizontal, 19).padding(.top, 17).padding(.bottom, 15)
            AccountStrips(account: account, directory: directory, open: open).padding(.horizontal, 19)
        }
        .loopCard(radius: 19, raised: true)
        .accountMenu(account, directory, open: open)
    }

    private var subtitle: String {
        let desk = use.desk ? entry.desk.map { desk in "桌面登录已保存" + (desk.number.map { "（#\($0)）" } ?? "") } : nil
        let parts = [account.subtitle, desk].compactMap { $0 }.filter { !$0.isEmpty }
        return parts.isEmpty ? " " : parts.joined(separator: " · ")
    }

    // Both clients in use and only Claude Code on this account: say where Claude 桌面 still is.
    private var lag: String? {
        guard use == .both, entry.inCode, !entry.inDesk, entry.desk != nil,
              let other = directory.claudeDesktop?.current?.display else { return nil }
        return "桌面还在用 \(other)"
    }

    // Model or feature windows of their own; they never decide a switch.
    private var extra: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 5) {
                Text("独立额度").font(.system(size: 13, weight: .semibold))
                Icon(.info, size: 12, color: Palette.ink3).help("模型或功能单独的额度，不参与自动换号判断；Fable 例外：Claude Code 正在用 Fable 时，它也按见底线换号")
            }
            .padding(.bottom, 3.5)
            ForEach(Array(account.extraWindows.enumerated()), id: \.offset) { index, window in
                HStack(spacing: 12) {
                    (Text(window.scope ?? window.label) + Text(window.scope == nil ? "" : " · \(window.label)").foregroundStyle(Palette.ink3))
                        .font(.system(size: 12)).lineLimit(1)
                        .frame(minWidth: 102, maxWidth: .infinity, alignment: .leading)
                    QuotaBar(remaining: window.remaining, height: 4.5).frame(minWidth: 68, maxWidth: 136)
                    Text("\(window.remaining)%").font(.system(size: 12, weight: .semibold, design: .rounded)).monospacedDigit()
                        .lineLimit(1).frame(width: 40, alignment: .trailing)
                    Text(window.refill()).font(.system(size: 11)).monospacedDigit().foregroundStyle(Palette.ink3).lineLimit(1)
                        .frame(width: 99, alignment: .leading)
                        .help(window.refillHelp())
                }
                .frame(minHeight: 37)
                .overlay(alignment: .top) { if index > 0 { Rectangle().fill(Palette.divider).frame(height: 1) } }
            }
        }
        .padding(.horizontal, 17).padding(.vertical, 15)
        .loopCard()
    }

    // Official reset cards by kind; a rule spends the official next one, the card's button the kind chosen.
    private var resets: some View {
        let status = account.usage?.claudeResets
        return VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("重置卡").font(.system(size: 13, weight: .semibold))
                Spacer()
                Button("执行记录 ›") { open(.history(account.id)) }.buttonStyle(.pill(.link))
            }
            if let grants = status?.grants {
                if !grants.eligible { Text(grants.message).font(.system(size: 11)).foregroundStyle(Palette.ink3) }
                if grants.eligible, grants.remaining == nil {
                    Text("这次没返回剩余张数，不能按 0 张算。").font(.system(size: 11)).foregroundStyle(Palette.ink3)
                }
                ForEach(Array(grants.items.enumerated()), id: \.offset) { _, grant in
                    let soon = QuotaResetCredit.date(grant.endsAt).map { $0.timeIntervalSinceNow <= ExpiryReminder.window } ?? false
                    HStack(spacing: 12) {
                        // Kinds differ in name length; a common width keeps the dates in one column.
                        Ticket(text: ClaudeResetKind.counted(grant.remaining, grant.kind), soon: soon && grant.remaining > 0, large: true)
                            .frame(minWidth: 124, alignment: .leading)
                        VStack(alignment: .leading, spacing: 0) {
                            Text((QuotaResetCredit.date(grant.endsAt) == nil ? "" : "有效期至 ") + QuotaResetCredit.expiryLabel(grant.endsAt)).font(.system(size: 12)).foregroundStyle(Palette.ink2)
                            Text(usage(grant, eligible: grants.eligible)).font(.system(size: 11)).foregroundStyle(Palette.ink3)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    .help(grant.label)
                }
                if grants.items.isEmpty, let remaining = grants.remaining {
                    Ticket(text: remaining > 0 ? "\(remaining) 张重置卡" : "没有重置卡", large: true)
                }
                if let until = grants.cooldownUntil {
                    Text("冷却到 \(QuotaResetCredit.expiryLabel(until))").font(.system(size: 11)).foregroundStyle(Palette.ink3)
                }
            }
            if let weekly = status?.weekly {
                VStack(alignment: .leading, spacing: 2) {
                    Text("每周会话额度重置").font(.system(size: 12, weight: .semibold))
                    // Without the entitlement the official answer carries a reason, not counts.
                    Text(weekly.eligible ? [weekly.perWeek.map { "每周 \($0) 次" } ?? "每周次数没返回",
                                            weekly.available.map { $0 ? "现在可用" : "现在不可用" } ?? "可用状态没返回"].joined(separator: " · ")
                         : weekly.message)
                        .font(.system(size: 11)).foregroundStyle(Palette.ink3)
                    if let next = weekly.nextAvailableAt {
                        Text("下次可用：\(QuotaResetCredit.expiryLabel(next))").font(.system(size: 11)).foregroundStyle(Palette.ink3)
                    }
                }
            }
            if status?.grants == nil && status?.weekly == nil {
                Text("官方还没返回重置信息，查询额度后再看。").font(.system(size: 11)).foregroundStyle(Palette.ink3)
            }
            if let reset = account.reset, !reset.unresolved, let when = reset.finishedAt ?? reset.startedAt,
               Date().timeIntervalSince1970 - when >= 600 {
                Text("上次重置：\(ResetHistoryEntry.outcomeText(reset.outcome)) · \(When.text(when))")
                    .font(.system(size: 11)).foregroundStyle(Palette.ink3)
            }
        }
        .padding(.horizontal, 17).padding(.vertical, 15)
        .frame(maxWidth: .infinity, alignment: .leading)
        .loopCard()
    }

    private func usage(_ grant: ClaudeResetGrant, eligible: Bool) -> String {
        var parts = [grant.limits.isEmpty ? "适用额度没返回" : "适用 \(grant.limits.joined(separator: "、"))"]
        if let requires = grant.requiresLimit { parts.append(requires ? "到上限后才能用" : "可以提前用") }
        parts.append(grant.availability(eligible: eligible))
        return parts.joined(separator: " · ")
    }
}

// MARK: 右栏

private struct ClaudeSide: View {
    @EnvironmentObject private var service: ServiceController
    let account: ManagedAccount
    let entry: ClaudeEntry
    let use: ClaudeUse
    let directory: AccountDirectory
    let open: (ClaudeSheet) -> Void

    private var locked: Bool { service.accountBusy || directory.busy || directory.recoveryNeeded }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            warmup
            maintenance
            rules
            // An external source's account is removed at its source.
            if account.external == nil { removal }
        }
    }

    // MARK: 5 小时窗口预热

    private var warmup: some View {
        let plan = account.warmup
        let sending = plan?.running == true
        // Auto sends no hour; a fixed start sends its hour (12-01).
        let save: (Bool, Bool, Int) -> Void = { enabled, auto, hour in
            Task {
                await service.accountOperation("accounts.warmup", params: LoginParams(id: account.id, enabled: enabled, hour: auto ? nil : hour, auto: auto))
            }
        }
        // Rounded to the minute: a window resets a second before its 10-minute mark.
        let next = plan.flatMap { $0.enabled ? $0.next : nil }.map { Date(timeIntervalSince1970: ($0 / 60).rounded() * 60) }
        return VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 9) {
                Icon(.sun, size: 15, color: Palette.ink2)
                Text("5 小时窗口预热").font(.system(size: 13, weight: .semibold))
                    .help("用最小的模型发一条短消息，让 5 小时窗口提前开始计时，窗口一结束就接着发。自动：按这台 Mac 最近几周开始用 Claude 的时间，在开工前几小时开始，多个账号按接力顺序错开；7 天额度还没开始计时、到了见底线，或连续 3 天没用 Claude 时不发。也可以选一个整点，每天从那时开始。")
                Spacer(minLength: 7)
                Toggle("5 小时窗口预热", isOn: Binding(get: { plan?.enabled == true },
                                                   set: { save($0, plan?.automatic ?? true, plan?.hour ?? 6) }))
                    .labelsHidden().toggleStyle(.switch).controlSize(.small)
            }
            if let plan, plan.enabled {
                HStack(spacing: 9) {
                    Text("每天从几点开始").font(.system(size: 12)).foregroundStyle(Palette.ink2)
                    Spacer()
                    Menu {
                        // -1 is 自动; a fixed hour below the line.
                        Picker("预热时间", selection: Binding(get: { plan.automatic ? -1 : plan.hour }, set: { save(true, $0 < 0, max(0, $0)) })) {
                            Text("自动（按使用习惯）").tag(-1)
                            Divider()
                            ForEach(0..<24, id: \.self) { Text(String(format: "%02d:00", $0)).tag($0) }
                        }
                        .pickerStyle(.inline).labelsHidden()
                    } label: {
                        HStack(spacing: 7) {
                            Text(warmupChoice(plan)).font(.system(size: 12, weight: .semibold)).monospacedDigit()
                            Icon(.chevronDown, size: 9, color: Palette.ink3, weight: 2.4)
                        }
                        .padding(.leading, 10).padding(.trailing, 9).frame(height: 26)
                        .background(Palette.field, in: Capsule())
                        .contentShape(Capsule())
                    }
                    .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
                }
                .padding(.top, 10)
                // Why this time, in the service's words; a fixed hour needs none.
                if plan.automatic, let explain = plan.explain {
                    Text(explain).font(.system(size: 11)).foregroundStyle(Palette.ink3)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.top, 7)
                }
            } else {
                Text("按使用习惯在开工前发一条短消息，让窗口提前开始计时。").font(.system(size: 11)).foregroundStyle(Palette.ink3)
                    .padding(.top, 5)
            }
            VStack(alignment: .leading, spacing: 3) {
                if sending {
                    HStack(spacing: 5) {
                        ProgressView().controlSize(.mini)
                        Text("正在发送…")
                    }
                } else {
                    // Skipped on purpose, an earlier failure is no longer anything to act on: not shown (12-01 审查).
                    if let last = plan?.last, last.ok || plan?.paused != true {
                        Text("\(When.text(last.at)) · \(last.message)")
                            .foregroundStyle(last.ok ? Palette.ink3 : Palette.attentionText)
                            .help(When.exact(last.at))
                    }
                    if let next {
                        Text("下次约 \(When.text(next))").help(When.exact(next))
                    }
                }
            }
            .font(.system(size: 11)).foregroundStyle(Palette.ink3)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.top, 7)
            Button(sending ? "预热中" : "立即预热") {
                Task { await service.accountOperation("accounts.warmup_now", params: LoginParams(id: account.id)) }
            }
            .buttonStyle(.pill(.secondary))
            .help("现在发一条，不看窗口状态，失败不重试")
            .disabled(sending)
            .padding(.top, 12)
        }
        .disabled(service.accountBusy)
        .padding(.horizontal, 17).padding(.vertical, 15)
        .loopCard()
    }

    // 自动 · 07:30, 自动 · 暂不预热 (on purpose, not amber), or the fixed hour.
    private func warmupChoice(_ plan: ClaudeWarmup) -> String {
        guard plan.automatic else { return plan.hourClock }
        if plan.paused { return "自动 · 暂不预热" }
        return plan.startClock.map { "自动 · \($0)" } ?? "自动"
    }

    // MARK: 自动检查与续期

    @ViewBuilder private var maintenance: some View {
        if account.external != nil { sourceRenewal } else if account.cloudRenewed { cloudRenewal } else { localMaintenance }
    }

    // An external source signs this account in and renews it: when what it lends runs out, and the way to its page.
    private var sourceRenewal: some View {
        let external = account.external ?? AccountExternal()
        let stamps: [(String, Double?)] = [("Access 到期", account.expiresAt), ("登录期限", account.refreshExpiresAt)]
        return VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 9) {
                Icon(.link, size: 15, color: external.trouble ? Palette.attention : Palette.ink2, weight: 2)
                Text("来源续期").font(.system(size: 13, weight: .semibold))
            }
            Text("由 \(external.name) 登录和续期，这台 Mac 领取短期凭据；换上后要保持 AuthBaton 运行。")
                .font(.system(size: 11)).foregroundStyle(Palette.ink3)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.leading, 24).padding(.top, 3.5)
            Grid(alignment: .leading, horizontalSpacing: 10, verticalSpacing: 7) {
                ForEach(stamps, id: \.0) { stamp in
                    GridRow {
                        Text(stamp.0).foregroundStyle(Palette.ink3)
                        Text(stamp.1.map { When.text($0) } ?? "暂无记录").monospacedDigit()
                            .foregroundStyle(stamp.1 == nil ? Palette.ink3 : Palette.ink)
                            .frame(maxWidth: .infinity, alignment: .trailing)
                            .help(stamp.1.map(When.exact) ?? "")
                    }
                }
            }
            .font(.system(size: 11))
            .padding(.top, 10)
            ExternalWebLink(title: "去来源网页", address: external.manageUrl ?? directory.source(of: account)?.manageUrl)
                .padding(.top, 12)
            if let notice = account.loginNotice {
                Text(notice.message).font(.system(size: 11))
                    .foregroundStyle(notice.needsAttention ? Palette.attentionText : Palette.ink3)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 9)
            }
        }
        .padding(.horizontal, 17).padding(.vertical, 15)
        .loopCard()
    }

    private var localMaintenance: some View {
        let checked = [account.lastLocal, account.lastOnline].compactMap { $0 }.max()
        let paused = account.automatic && account.state == "reauth"
        let checkDisabled = service.accountBusy || (directory.checksBlocked ?? true) || account.checkStatus != nil
        var stamps: [(String, Double?, String)] = [
            ("最近检查", checked, [("本地检查", account.lastLocal), ("认证检查", account.lastOnline), ("最近续期", account.lastRefresh)]
                .map { "\($0.0) \($0.1.map(When.exact) ?? "暂无记录")" }.joined(separator: "\n")),
        ]
        if account.automatic && !["reauth", "attention", "pending"].contains(account.state) {
            stamps.append(("下次自动处理", account.nextCheck, When.exact(account.nextCheck)))
        }
        if let expiry = account.expiresAt { stamps.append(("Access 到期", expiry, When.exact(expiry))) }
        if let expiry = account.refreshExpiresAt { stamps.append(("登录期限", expiry, When.exact(expiry))) }
        return VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 9) {
                Icon(.shield, size: 15, color: Palette.ink2)
                Text("自动检查与续期").font(.system(size: 13, weight: .semibold))
                Spacer(minLength: 7)
                Toggle("自动检查与续期", isOn: Binding(get: { account.automatic }, set: { value in
                    Task { await service.accountOperation("accounts.update", params: LoginParams(id: account.id, automatic: value)) }
                }))
                .labelsHidden().toggleStyle(.switch).controlSize(.small)
                .disabled(locked)
            }
            Text(paused ? "开着，但要先处理上面的问题才会继续" : account.renewalLabel ?? "定期联网检查，快到期时续期")
                .font(.system(size: 11)).foregroundStyle(Palette.ink3)
                .padding(.leading, 24).padding(.top, 3.5)
            Grid(alignment: .leading, horizontalSpacing: 10, verticalSpacing: 7) {
                ForEach(stamps, id: \.0) { stamp in
                    GridRow {
                        Text(stamp.0).foregroundStyle(Palette.ink3)
                        Text(stamp.1.map { When.text($0) } ?? "暂无记录").monospacedDigit()
                            .foregroundStyle(stamp.1 == nil ? Palette.ink3 : Palette.ink)
                            .frame(maxWidth: .infinity, alignment: .trailing)
                            .help(stamp.2)
                    }
                }
            }
            .font(.system(size: 11))
            .padding(.top, 10)
            HStack(spacing: 7) {
                Button("本地检查") { check(online: false) }.buttonStyle(.pill(.secondary)).help("只查本机凭据，不联网")
                    .disabled(checkDisabled)
                Button("认证检查") { check(online: true) }.buttonStyle(.pill(.secondary)).help("联网验证，必要时和官方客户端协同续期")
                    .disabled(checkDisabled || account.state == "unsaved")
            }
            .padding(.top, 12)
            if let notice = account.loginNotice {
                Text(notice.message).font(.system(size: 11))
                    .foregroundStyle(notice.needsAttention ? Palette.attentionText : Palette.ink3)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 9)
            }
        }
        .padding(.horizontal, 17).padding(.vertical, 15)
        .loopCard()
    }

    // The centre renews this account: no switch to turn, only when it renewed and when it renews next.
    private var cloudRenewal: some View {
        let cloud = account.cloud
        let stamps: [(String, Double?)] = [("最近续期", cloud?.lastRefresh), ("下一次续期", cloud?.nextRefresh), ("Access 到期", cloud?.accessExpiresAt)]
        return VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 9) {
                CloudShape().fill(account.cloudTrouble != nil ? Palette.attention : Palette.ink2).frame(width: 15, height: 15)
                Text("云端续期").font(.system(size: 13, weight: .semibold))
            }
            // What went wrong is said once, on the account's card.
            Text("由认证中心续期，这台 Mac 领取短期凭据；换上后要保持 AuthBaton 运行。")
                .font(.system(size: 11)).foregroundStyle(Palette.ink3)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.leading, 24).padding(.top, 3.5)
            Grid(alignment: .leading, horizontalSpacing: 10, verticalSpacing: 7) {
                ForEach(stamps, id: \.0) { stamp in
                    GridRow {
                        Text(stamp.0).foregroundStyle(Palette.ink3)
                        Text(stamp.1.map { When.text($0) } ?? "暂无记录").monospacedDigit()
                            .foregroundStyle(stamp.1 == nil ? Palette.ink3 : Palette.ink)
                            .frame(maxWidth: .infinity, alignment: .trailing)
                            .help(stamp.1.map(When.exact) ?? "")
                    }
                }
            }
            .font(.system(size: 11))
            .padding(.top, 10)
            HStack(spacing: 7) {
                Button("云端状态检查") { Task { await service.cloudAction("refresh") } }.buttonStyle(.pill(.secondary))
                    .help("从认证中心同步这个账号的续期状态")
                Button("认证检查") { Task { await service.cloudAction("check", id: account.id, confirm: true) } }.buttonStyle(.pill(.secondary))
                    .help("让认证中心核对登录，再查一次额度")
            }
            .disabled(service.accountBusy || service.directory?.cloud?.busy == true || account.transferRunning)
            .padding(.top, 12)
        }
        .padding(.horizontal, 17).padding(.vertical, 15)
        .loopCard()
    }

    private func check(online: Bool) {
        Task { await service.accountOperation("accounts.check", params: LoginParams(id: account.id, online: online)) }
    }

    // MARK: 自动接力

    @ViewBuilder private var rules: some View {
        let desk = use.desk ? entry.desk : nil
        if let strategy = directory.strategy, use.code || directory.claudeDesktop?.codeRelay?.enabled == true {
            let rule = directory.rule(for: account.id)
            let joined = rule?.participate == true
            VStack(alignment: .leading, spacing: 9) {
                HStack {
                    Text("自动接力").font(.system(size: 13, weight: .semibold))
                    Spacer()
                    if rule != nil {
                        // Back to the queue with this account's line open.
                        Button("编辑规则 ›") {
                            AppNavigation.shared.show(.claude)
                            AppNavigation.shared.ruleEditor = account.id
                        }
                        .buttonStyle(.pill(.link))
                    }
                }
                if let rule {
                    HStack(spacing: 5) {
                        let style: Pill.Style = rule.participate ? .neutral : .dashed
                        if let rank = directory.rank(of: account) { Pill("第 \(rank) 位", style: style) }
                        Pill("≤ \(rule.below)%", style: style)
                        Pill(rule.order.label, style: style).help(rule.order.explanation)
                    }
                    if strategy.config.enabled.claude, let message = strategy.accountStates?.first(where: { $0.id == account.id })?.message {
                        Text(message).font(.system(size: 11)).foregroundStyle(Palette.ink3).fixedSize(horizontal: false, vertical: true)
                    }
                }
                if !strategy.config.enabled.claude {
                    Text("自动接力现在关着。").font(.system(size: 11)).foregroundStyle(Palette.ink3)
                }
                Rectangle().fill(Palette.divider).frame(height: 1).padding(.vertical, 2)
                // The card's own switch (12-08): this, not the desktop's 下一个 below, takes the account in and out of the relay.
                HStack(spacing: 9) {
                    Text("参与自动接力").font(.system(size: 12)).foregroundStyle(Palette.ink2)
                    Spacer(minLength: 7)
                    Toggle("参与自动接力", isOn: Binding(get: { joined }, set: { on in
                        service.clearAccountError()
                        Task { await RelayRules.save(directory.relayConfig(account.id, participate: on), service) }
                    }))
                    .labelsHidden().toggleStyle(.switch).controlSize(.small)
                    .disabled(service.accountBusy || strategy.busy || strategy.run != nil
                              || (rule == nil && strategy.config.accounts.count >= RelayRules.limit))
                }
                .help("关掉就移出接力：见底时不会自动换走，也不会自动用重置卡")
            }
            .padding(.horizontal, 17).padding(.vertical, 15)
            .loopCard()
            if let desk {
                // Claude 桌面's 下一个 is the desktop's own round, not the relay: in a card of its own, under the
                // desktop's name, so it is not taken for the relay's switch (12-08).
                VStack(alignment: .leading, spacing: 9) {
                    Text(directory.claudeDesktop?.codeRelay?.enabled == true ? "Claude Chat" : "Claude 桌面").font(.system(size: 13, weight: .semibold))
                    NextToggle(desk: desk)
                }
                .padding(.horizontal, 17).padding(.vertical, 15)
                .loopCard()
            }
        } else if let desk {
            NextToggle(desk: desk)
                .padding(.horizontal, 17).padding(.vertical, 13)
                .loopCard()
        }
    }

    // MARK: 移除

    private var removal: some View {
        let blocker = account.removeBlocker(directory)
        return VStack(alignment: .leading, spacing: 2) {
            // The centre renews it: removing it takes it out of the centre, for every paired Mac.
            Button(account.cloudRenewed ? "从认证中心移除…" : "从 AuthBaton 移除…", role: .destructive) {
                open(.account(account.cloudRenewed ? .cloudRemove(account.id) : .remove(account.id)))
            }
            .buttonStyle(.pill(.danger))
            .disabled(blocker != nil || locked)
            Text((blocker ?? "") + (account.cloudRenewed ? "认证中心删掉它的登录，所有已配对的 Mac 都不能再用。" : "只删 AuthBaton 保存的记录和凭据，不注销官方账号。"))
                .font(.system(size: 11)).foregroundStyle(Palette.ink3).fixedSize(horizontal: false, vertical: true)
            if use.desk, let desk = entry.desk {
                DeskRemoval(desk: desk, open: open).padding(.top, 9)
            }
        }
        .padding(.horizontal, 3.5)
    }
}

// MARK: 桌面这一端

// Whether 下一个账号 stops at this account in Claude 桌面.
private struct NextToggle: View {
    @EnvironmentObject private var service: ServiceController
    let desk: ClaudeDesktopStatus.Account

    var body: some View {
        HStack(spacing: 9) {
            Text("参与「下一个」").font(.system(size: 12)).foregroundStyle(Palette.ink2)
            if let number = desk.number {
                Text("#\(number)").font(.system(size: 11, weight: .semibold, design: .rounded)).monospacedDigit().foregroundStyle(Palette.ink3)
            }
            Spacer(minLength: 7)
            Toggle("参与「下一个」", isOn: Binding(get: { desk.participates }, set: { value in
                Task { await service.claudeDesktop(value ? "enable" : "disable", account: desk.handle) }
            }))
            .labelsHidden().toggleStyle(.switch).controlSize(.small)
            .disabled(service.accountBusy || service.directory?.claudeDesktop?.busy == true)
        }
        .help("Claude 桌面的「下一个账号」按编号轮换；关掉后跳过这个账号，仍可直接换上")
    }
}

private struct DeskRemoval: View {
    @EnvironmentObject private var service: ServiceController
    let desk: ClaudeDesktopStatus.Account
    let open: (ClaudeSheet) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Button("移除桌面登录…", role: .destructive) { open(.desktop(.remove(desk.handle))) }
                .buttonStyle(.pill(.danger))
                .disabled(desk.inUse || service.accountBusy || service.directory?.claudeDesktop?.busy == true)
            Text(desk.inUse ? "Claude 桌面正在用这个登录，先换到别的账号再移除。" : "只删 AuthBaton 存的这份桌面登录，会话不动。")
                .font(.system(size: 11)).foregroundStyle(Palette.ink3).fixedSize(horizontal: false, vertical: true)
        }
    }
}

// An account only Claude 桌面 knows: the hero says how to get its quota, the switch still works.
private struct DeskOnlyMain: View {
    let entry: ClaudeEntry
    let desk: ClaudeDesktopStatus.Account
    let use: ClaudeUse
    let directory: AccountDirectory
    let open: (ClaudeSheet) -> Void
    let switchTo: (SwitchScope?) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                ClaudeSeal(entry: entry, size: 34)
                VStack(alignment: .leading, spacing: 1) {
                    HStack(spacing: 7) {
                        Text(accountName: entry.name).font(.system(size: 14, weight: .semibold)).lineLimit(1)
                        InUsePill(entry: entry, use: use)
                    }
                    Text([desk.email, desk.number.map { "桌面登录已保存（#\($0)）" } ?? "桌面登录已保存"].compactMap { $0 }.joined(separator: " · "))
                        .font(.system(size: 11)).foregroundStyle(Palette.ink3).textSelection(.enabled).lineLimit(1)
                }
                Spacer(minLength: 7)
                Button("重命名…") { open(.desktop(.rename(desk.handle))) }.buttonStyle(.pill(.secondary))
            }
            DeskOnlyQuota(desk: desk, login: { open(.account(.login(provider: "claude", accountID: nil))) }, turnOn: { open(.tokenQuota) })
                .padding(.top, 17)
            HStack {
                Spacer()
                ClaudeSwitchControl(entry: entry, use: use, directory: directory, switchTo: switchTo, login: { open(.desktop(.add)) })
            }
            .padding(.top, 12)
        }
        .padding(.horizontal, 19).padding(.top, 17).padding(.bottom, 15)
        .loopCard(radius: 19, raised: entry.inUse)
    }
}

private struct DeskOnlySide: View {
    let desk: ClaudeDesktopStatus.Account
    let open: (ClaudeSheet) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            VStack(alignment: .leading, spacing: 7) {
                NextToggle(desk: desk)
                Text("预热、自动检查与续期、自动换号都要先补登到 AuthBaton。").font(.system(size: 11)).foregroundStyle(Palette.ink3)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(.horizontal, 17).padding(.vertical, 13)
            .loopCard()
            DeskRemoval(desk: desk, open: open).padding(.horizontal, 3.5)
        }
    }
}
