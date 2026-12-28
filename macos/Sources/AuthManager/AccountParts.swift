import SwiftUI

// Pieces every account surface shares: the numbers, the reset ticket, the "…" menu, the actions,
// and the strips that say what is wrong with this account and what fixes it.

// MARK: 账号文字

// A login can be the name itself or part of the line underneath. Keep both selectable,
// including across the change of weight and colour at the @ in Text(accountName:).
struct AccountText: View {
    private let text: Text
    private let hasAddress: Bool
    @Environment(\.accountTap) private var tap

    init(_ value: String) {
        text = Text(verbatim: value)
        hasAddress = value.contains("@")
    }

    init(name: String) {
        text = Text(accountName: name)
        hasAddress = name.contains("@")
    }

    var body: some View {
        if !hasAddress {
            text
        } else if let tap {
            text.textSelection(.enabled).simultaneousGesture(TapGesture().onEnded { tap() })
        } else {
            text.textSelection(.enabled)
        }
    }
}

private enum AccountTapKey: EnvironmentKey {
    static var defaultValue: (() -> Void)? { nil }
}

private extension EnvironmentValues {
    var accountTap: (() -> Void)? {
        get { self[AccountTapKey.self] }
        set { self[AccountTapKey.self] = newValue }
    }
}

extension View {
    func onAccountTap(_ action: @escaping () -> Void) -> some View {
        environment(\.accountTap, action).onTapGesture(perform: action)
    }
}

// SwiftUI disables text selection inside Button labels. Only the account text needs
// a simultaneous tap: a tap on a nested rule or source control must stay with it.
struct AccountButton<Label: View>: View {
    let action: () -> Void
    @ViewBuilder var label: Label

    var body: some View {
        label
            .onAccountTap(action)
            .focusable(interactions: .activate)
            .onKeyPress(.space) { action(); return .handled }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isButton)
            .accessibilityAction { action() }
    }
}

// A native Menu can open on mouse-down inside its label, before the user
// finishes selecting an email. Keep the chevron as the menu target in that case.
struct AccountPicker<Items: View, Label: View>: View {
    let name: String
    let height: CGFloat
    @ViewBuilder let items: Items
    @ViewBuilder let label: Label

    var body: some View {
        let separate = name.contains("@")
        HStack(spacing: 0) {
            if separate { label }
            Menu {
                items
            } label: {
                HStack(spacing: 0) {
                    if !separate { label }
                    Icon(.chevronDown, size: 9, color: Palette.ink3, weight: 2.4)
                        .padding(.leading, 7).padding(.trailing, 9)
                }
                .frame(height: height)
                .contentShape(Capsule())
            }
            .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden)
            .accessibilityLabel(name)
        }
        .fixedSize()
    }
}

// MARK: 额度数字

// Keep the clock in place. Lose the note before wrapping the line.
struct RefillText: View {
    let window: AccountQuota
    let style: RefillStyle

    var body: some View {
        let now = DisplayClock.now
        let parts = window.refillParts(style, now: now)
        let main = Text(parts.main).font(.system(size: 12, weight: style == .current ? .medium : .regular))
        ViewThatFits(in: .horizontal) {
            if let note = parts.note {
                HStack(alignment: .firstTextBaseline, spacing: 5) {
                    main
                    Text("· \(note)").font(.system(size: 11)).foregroundStyle(Palette.ink3)
                }
                // Leave some separation between adjacent countdowns on small two-column cards.
                .frame(minWidth: style == .current ? 178 : nil, alignment: .leading)
                .fixedSize()
            }
            main
        }
        .foregroundStyle(Palette.ink2).monospacedDigit().lineLimit(1)
        .help(window.refillHelp(now: now))
    }
}

// The account's main windows as big numbers. One window gets one figure; two sit side by side.
struct QuotaFigures<Trailing: View>: View {
    let account: ManagedAccount
    var notch: Int? = nil
    var size: CGFloat = 49
    // Provider cards put the caption beside the number and promote the clock at the threshold.
    // The overview and detail keep their stacked percentage and caption in both columns.
    var providerCard = false
    var refillStyle: RefillStyle = .current
    // Model or feature windows of their own, as thin bars under the last column.
    var extras: [AccountQuota] = []
    // In the full-width Code card, use the space opposite Fable for the ticket and warmup.
    var packExtras = false
    var remainingAmount: String? = nil
    @ViewBuilder var trailing: Trailing

    var body: some View {
        let windows = Array(account.primaryWindows.prefix(2))
        let waiting = providerCard ? notch.flatMap { windows.indexRefillingLast(below: $0) } : nil
        VStack(alignment: .leading, spacing: 10) {
            if let credits = account.prominentCredits {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(credits.amount ?? "有积分")
                        .font(.system(size: size, weight: .semibold, design: .rounded)).monospacedDigit()
                        .foregroundStyle(Palette.ink).lineLimit(1).minimumScaleFactor(0.6)
                    if credits.amount != nil {
                        Text("可用积分").font(.system(size: 12)).foregroundStyle(Palette.ink3).fixedSize()
                    }
                }
                if let index = windows.indexRefillingLast(below: 0) {
                    let window = windows[index]
                    trailingRow(text: "\(window.shortLabel)额度已用完 · \(window.refill())", window: window)
                } else {
                    // A desktop event can be ahead of the window times from the latest full query.
                    trailingRow(text: credits.subscriptionExhausted ? "套餐额度已用完" : nil)
                }
                extraRows
            } else if windows.isEmpty {
                Figure(value: nil, size: size)
                Text(account.quotaCaption ?? "额度暂不可查").font(.system(size: 12)).foregroundStyle(Palette.ink3)
                trailingRow(text: nil)
            } else if providerCard, account.provider != "codex", let week = account.weekSpent {
                // Claude and Gemini stop the other windows when the week is spent.
                VStack(alignment: .leading, spacing: 0) {
                    if let due = RefillDue(week) {
                        DueFigure(due: due, size: size)
                    } else {
                        Text(week.refill()).font(.system(size: 13, weight: .semibold)).foregroundStyle(Palette.Low.time)
                    }
                    QuotaBar(remaining: 0, below: notch).padding(.top, 10)
                }
                .help(week.refillHelp())
                trailingRow(text: "7 天剩 0%" + (notch.map { " · 见底线 \($0)%" } ?? ""), window: week)
            } else if windows.count == 1 {
                let window = windows[0]
                let due = waiting == 0 ? RefillDue(window) : nil
                column(window, due: due)
                extraRows
                trailingRow(text: due != nil ? "\(window.shortLabel) \(leftText(window))" : nil, window: window)
            } else {
                // On a card (caption beside the number) the two windows sit 12 apart, so two 100% fit a 384 card.
                let paired = packExtras && !extras.isEmpty && account.quotaCaption == nil
                EqualColumns(spacing: providerCard ? 12 : 20) {
                    ForEach(Array(windows.enumerated()), id: \.offset) { index, window in
                        let due = index == waiting ? RefillDue(window) : nil
                        VStack(alignment: .leading, spacing: paired ? 7 : 10) {
                            column(window, due: due)
                            if due != nil {
                                Text(leftText(window)).font(.system(size: 12)).foregroundStyle(Palette.ink3).lineLimit(1)
                                    .help(window.refillHelp())
                            } else {
                                refillLine(window)
                            }
                            if index == 0 && paired { HStack(spacing: 7) { trailing } }
                            if index == windows.count - 1 { extraRows }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                if let caption = account.quotaCaption { Text(caption).font(.system(size: 11)).foregroundStyle(Palette.ink3) }
                if !paired { HStack(spacing: 7) { trailing } }
            }
            if let credits = account.usageCredits, account.prominentCredits == nil {
                Label(credits.summary, systemImage: "diamond")
                    .font(.system(size: 12, weight: .medium)).monospacedDigit()
                    .foregroundStyle(credits.state == .available ? Palette.deep : Palette.ink2)
                    .help("套餐额度用完后，Codex 会自动使用可用积分。积分和重置卡分别计算。")
            }
        }
    }

    private func refillLine(_ window: AccountQuota) -> some View {
        let low = window.remaining <= (notch ?? 0)
        return RefillText(window: window, style: low && refillStyle == .current ? .compact : refillStyle)
    }

    // "剩 2% · 见底线 4%" under the bar of the window shown as a refill time.
    private func leftText(_ window: AccountQuota) -> String {
        "剩 \(window.remaining)%" + (notch.map { " · 见底线 \($0)%" } ?? "")
    }

    @ViewBuilder private var extraRows: some View {
        ForEach(Array(extras.enumerated()), id: \.offset) { _, window in
            ExtraQuotaRow(window: window, notch: window.isFable ? notch : nil)
        }
    }

    private func column(_ window: AccountQuota, due: RefillDue? = nil) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            if let due {
                HStack(alignment: .firstTextBaseline) {
                    DueFigure(due: due, size: size).help(window.refillHelp())
                    balance
                }
            } else if providerCard {
                HStack(alignment: .firstTextBaseline, spacing: 5) {
                    Figure(value: window.remaining, size: size, below: notch)
                    // Two windows side by side at 100% leave no room: the caption shortens to the window's name, never wraps.
                    ViewThatFits(in: .horizontal) {
                        Text(window.remainingCaption)
                        Text(window.shortLabel.trimmingCharacters(in: .whitespaces))
                    }
                    .font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
                    balance
                }
            } else {
                Figure(value: window.remaining, size: size, below: notch)
                Text(window.remainingCaption).font(.system(size: 11)).foregroundStyle(Palette.ink3).padding(.top, 2)
            }
            QuotaBar(remaining: window.remaining, below: notch).padding(.top, providerCard ? 10 : 14)
        }
    }

    @ViewBuilder private var balance: some View {
        if let remainingAmount {
            Spacer(minLength: 4)
            Text("剩余").font(.system(size: 12)).foregroundStyle(Palette.ink3)
            Text(remainingAmount).font(.system(size: 19, weight: .semibold)).monospacedDigit()
                .foregroundStyle(Palette.ink).lineLimit(1).minimumScaleFactor(0.7)
        }
    }

    private func trailingRow(text: String?, window: AccountQuota? = nil) -> some View {
        HStack(spacing: 7) {
            if let text {
                Text(text).font(.system(size: 12)).foregroundStyle(Palette.ink2).monospacedDigit()
                    .help(window?.refillHelp() ?? "")
            } else if let window {
                refillLine(window)
            }
            if let caption = account.quotaCaption, !account.primaryWindows.isEmpty {
                Text("· \(caption)").font(.system(size: 11)).foregroundStyle(Palette.ink3)
            }
            Spacer(minLength: 7)
            trailing
        }
    }
}

extension QuotaFigures where Trailing == EmptyView {
    init(account: ManagedAccount, notch: Int? = nil, size: CGFloat = 49, providerCard: Bool = false, refillStyle: RefillStyle = .current) {
        self.init(account: account, notch: notch, size: size, providerCard: providerCard, refillStyle: refillStyle) { EmptyView() }
    }
}

extension Array where Element == AccountQuota {
    // Of the windows at or under the 见底线, the one the account waits on: it is usable again only once
    // every one of them is back, so the one that refills last (an unknown time counts as last).
    func indexRefillingLast(below notch: Int) -> Int? {
        indices.filter { self[$0].remaining <= notch }
            .max { (self[$0].resetDate ?? .distantFuture) < (self[$1].resetDate ?? .distantFuture) }
    }
}

// Keep the clock large while letting the day and caption fit a narrow column.
struct RefillDue {
    private let due: When.Due
    let caption: String

    init?(_ window: AccountQuota, now: Date = DisplayClock.now) {
        guard let date = window.resetDate, let due = When.due(date, now: now) else { return nil }
        self.due = due
        caption = window.verb
    }

    var day: String? { due.day }
    var time: String { due.time }
    var label: String { due.clock }
    var text: String { due.clockText(caption) }
}

// Reduce the day to the size of "%" before dropping the caption.
struct DueFigure: View {
    let due: RefillDue
    var size: CGFloat = 36

    var body: some View {
        ViewThatFits(in: .horizontal) {
            line(daySize: size, caption: true)
            line(daySize: size * 0.42, caption: true)
            line(daySize: size * 0.42, caption: false)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(due.text)
    }

    private func line(daySize: CGFloat, caption: Bool) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 5) {
            HStack(alignment: .firstTextBaseline, spacing: daySize == size ? size * 0.2 : 2) {
                if let day = due.day { Text(day).font(.system(size: daySize, weight: .semibold, design: .rounded)) }
                Text(due.time).font(.system(size: size, weight: .semibold, design: .rounded)).monospacedDigit()
                    .kerning(-size * 0.02)
            }
            .foregroundStyle(Palette.Low.time)
            if caption {
                Text(due.caption).font(.system(size: 13, weight: .semibold)).foregroundStyle(Palette.Low.text)
            }
        }
        .lineLimit(1)
        .fixedSize()
    }
}

// A model or feature window of its own as a thin bar. Only Fable carries the 见底线: while Claude Code
// uses Fable its week counts against the line (v0.26); other windows never decide a switch.
struct ExtraQuotaRow: View {
    let window: AccountQuota
    var notch: Int? = nil
    // Rows under one another line their bars up.
    var labelWidth: CGFloat? = nil

    var body: some View {
        HStack(spacing: 7) {
            Text(window.scope ?? window.shortLabel).font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
                .frame(width: labelWidth, alignment: .leading)
            QuotaBar(remaining: window.remaining, below: notch, height: 4)
            Text("\(window.remaining)%").font(.system(size: 11, weight: .semibold, design: .rounded)).monospacedDigit()
                .foregroundStyle(QuotaTint(window.remaining, below: notch).number)
                .lineLimit(1).frame(minWidth: 30, alignment: .trailing)
        }
        .help(window.isFable
              ? "Fable 每周额度，\(window.refill())；用 Fable 时也按见底线换号"
              : "\(window.title)：模型或功能单独的额度，\(window.refill())，不参与自动换号判断")
    }
}

extension AccountQuota {
    // Claude's Fable week, as the service picks it for the Fable line.
    var isFable: Bool { kind == "model" && scope?.caseInsensitiveCompare("fable") == .orderedSame }
}

// MARK: 重置卡

// The ticket says how many reset cards are left; a click lists their expiry, and lets an amber one be acknowledged.
struct ChancesTicket: View {
    let account: ManagedAccount
    var large = false
    @ObservedObject private var reminders = ReminderModel.shared
    @State private var showing = false

    var body: some View {
        if let chances = account.chances(dismissed: reminders.dismissed) {
            Button { showing = true } label: { Ticket(text: chances.text, soon: chances.soon, large: large) }
                .buttonStyle(.plain)
                .help(chances.help)
                .popover(isPresented: $showing, arrowEdge: .bottom) { detail(chances) }
        }
    }

    private func detail(_ chances: ResetChances) -> some View {
        VStack(alignment: .leading, spacing: 7) {
            Text(chances.total > 0 ? "\(account.displayName) 有 \(chances.total) 张重置卡" : "\(account.displayName) 没有重置卡")
                .font(.system(size: 12, weight: .semibold))
            ForEach(chances.expiries, id: \.self) { Text($0).font(.system(size: 11)).foregroundStyle(Palette.ink2).monospacedDigit() }
            if chances.total > 0 && chances.expiries.isEmpty {
                Text("官方这次没有返回到期时间，下次查询后显示。").font(.system(size: 11)).foregroundStyle(Palette.ink3)
            }
            if chances.soon {
                HStack {
                    Text("\(ExpiryReminder.days) 天内到期的会标成橙色。").font(.system(size: 11)).foregroundStyle(Palette.ink3)
                    Spacer(minLength: 10)
                    Button("知道了") {
                        let ids = ExpiryReminder.all([account]).flatMap(\.itemIDs)
                        reminders.dismiss(ids)
                        showing = false
                    }
                    .buttonStyle(.pill(.secondary, height: 20))
                }
            }
        }
        .padding(12)
        .frame(width: 238, alignment: .leading)
    }
}

// MARK: 更多操作

// An account's own actions: what the … on its card or row opens, and a right-click anywhere on it (12-08).
struct AccountMenuItems: View {
    let service: ServiceController
    let account: ManagedAccount
    let directory: AccountDirectory
    let open: (AccountSheet) -> Void

    // While these hold, the account's menus do not open.
    static func locked(_ service: ServiceController, _ account: ManagedAccount, _ directory: AccountDirectory) -> Bool {
        if account.external != nil { return service.accountBusy || directory.busy }
        // A move to the centre or back holds the account until it finishes.
        return service.accountBusy || directory.busy || directory.recoveryNeeded || account.transferRunning
    }

    var body: some View {
        if account.external != nil {
            // An external source's account: signing in, renewing and removing happen at its source.
            ExternalMenuItems(service: service, account: account, directory: directory, open: open)
        } else if account.provider == "antigravity" {
            AgMenuItems(service: service, account: account, directory: directory, open: open)
        } else {
            own
        }
    }

    @ViewBuilder private var own: some View {
        let checkDisabled = service.accountBusy || (directory.checksBlocked ?? true) || account.checkStatus != nil
        quotaRefreshItem(account, service)
        // Two sets: an account this Mac renews, and one the authentication centre renews.
        if account.cloudRenewed {
            Button("云端状态检查") { Task { await service.cloudAction("refresh") } }.disabled(directory.cloud?.busy == true)
            Button("认证检查") { Task { await service.cloudAction("check", id: account.id, confirm: true) } }.disabled(directory.cloud?.busy == true)
        } else {
            Button("本地检查") { check(online: false) }.disabled(checkDisabled)
            Button("认证检查") { check(online: true) }.disabled(checkDisabled || account.state == "unsaved")
        }
        Divider()
        renewalItems(account, open: open)
        Divider()
        removalItem(account, directory, open: open)
    }

    private func check(online: Bool) {
        Task { await service.accountOperation("accounts.check", params: LoginParams(id: account.id, online: online)) }
    }
}

// Items an account's menu and a Claude entry's have alike; the sets of items themselves stay apart (12-08).

@MainActor @ViewBuilder func quotaRefreshItem(_ account: ManagedAccount, _ service: ServiceController) -> some View {
    let querying = service.quotaRequests.contains(account.id) || account.usage?.refreshing == true
    Button(querying ? "正在查询额度…" : account.limitedNote ?? "查询额度") { Task { await service.checkQuota(id: account.id) } }
        .disabled(querying || account.limitedNote != nil)
}

// For an account the centre renews, logging in again updates the centre's login.
@MainActor @ViewBuilder func renewalItems(_ account: ManagedAccount, open: @escaping (AccountSheet) -> Void) -> some View {
    if account.cloudRenewed {
        Button("更新云端登录…") { open(.login(provider: account.provider, accountID: account.id)) }
        Button("转回本机续期…") { open(.toLocal(account.id)) }
    } else {
        Button("重新登录…") { open(.login(provider: account.provider, accountID: account.id)) }
        Button("转到云端续期…") { open(.toCloud(account.id)) }
    }
    Button("重命名…") { open(.rename(account.id)) }
    Button("执行记录") { open(.history(account.id)) }
}

@MainActor @ViewBuilder func removalItem(_ account: ManagedAccount, _ directory: AccountDirectory, open: @escaping (AccountSheet) -> Void) -> some View {
    if account.cloudRenewed {
        Button("从认证中心移除…", role: .destructive) { open(.cloudRemove(account.id)) }
            .disabled(account.removeBlocker(directory) != nil)
    } else {
        Button("从 AuthBaton 移除…", role: .destructive) { open(.remove(account.id)) }
            .disabled(account.removeBlocker(directory) != nil)
    }
}

@MainActor @ViewBuilder func relayMembershipItem(_ id: String, _ directory: AccountDirectory, _ service: ServiceController) -> some View {
    let joined = directory.rule(for: id)?.participate == true
    Button(joined ? "移出自动接力" : "加入自动接力") {
        if let config = directory.relayConfig(id, participate: !joined) { Task { await RelayRules.save(config, service) } }
    }
    .disabled(directory.strategy == nil)
}

struct AccountActionsMenu<Items: View>: View {
    var filled = false
    @ViewBuilder let items: Items

    var body: some View {
        Menu {
            items
        } label: {
            MoreDots(color: filled ? Palette.ink2 : Palette.ink3)
                .frame(width: 26, height: 26)
                .background(filled ? Palette.field : .clear, in: Circle())
                .contentShape(Circle())
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .fixedSize()
    }
}

struct AccountMenu: View {
    @EnvironmentObject private var service: ServiceController
    let account: ManagedAccount
    let directory: AccountDirectory
    let open: (AccountSheet) -> Void
    var filled = false

    var body: some View {
        AccountActionsMenu(filled: filled) {
            AccountMenuItems(service: service, account: account, directory: directory, open: open)
        }
        .disabled(AccountMenuItems.locked(service, account, directory))
        .help(help)
        .accessibilityLabel("\(account.displayName) 的更多操作")
    }

    private var help: String {
        if let external = account.external { return "查询额度、自动接力、执行记录；登录、续期和删号在 \(external.name) 网页" }
        if account.provider == "antigravity" { return "查询额度、自动接力、预热、重新登录、重命名、执行记录、移除" }
        return account.cloudRenewed ? "查询额度、检查、更新云端登录、转回本机、重命名、执行记录、移除" : "查询额度、检查、重新登录、转到云端、重命名、执行记录、移除"
    }
}

// An unfocused selectable label would open the text editing menu instead of the
// row's account menu. Leave an active text selection its native Copy menu.
struct AccountMenuHitArea: NSViewRepresentable {
    final class HitArea: NSView {
        override func hitTest(_ point: NSPoint) -> NSView? {
            guard let event = window?.currentEvent,
                  event.type == .rightMouseDown || (event.type == .leftMouseDown && event.modifierFlags.contains(.control))
            else { return nil }
            if let text = window?.firstResponder as? NSView, text.responds(to: #selector(NSText.copy(_:))),
               text.bounds.contains(text.convert(event.locationInWindow, from: nil)) { return nil }
            return super.hitTest(point)
        }
    }

    func makeNSView(context: Context) -> NSView { HitArea() }
    func updateNSView(_ nsView: NSView, context: Context) {}
}

private struct AccountContextMenu: ViewModifier {
    @EnvironmentObject private var service: ServiceController
    let account: ManagedAccount
    let directory: AccountDirectory
    let open: (AccountSheet) -> Void

    func body(content: Content) -> some View {
        content.overlay { AccountMenuHitArea() }.contextMenu {
            if !AccountMenuItems.locked(service, account, directory) {
                AccountMenuItems(service: service, account: account, directory: directory, open: open)
            }
        }
    }
}

extension View {
    // A right-click anywhere on an account's card or row opens what its … holds.
    func accountMenu(_ account: ManagedAccount, _ directory: AccountDirectory, open: @escaping (AccountSheet) -> Void) -> some View {
        modifier(AccountContextMenu(account: account, directory: directory, open: open))
    }
}

// MARK: 换上 / 重置

// The buttons on a card's footer: switch to it, or spend one reset chance.
struct AccountActions: View {
    @EnvironmentObject private var service: ServiceController
    let account: ManagedAccount
    let directory: AccountDirectory
    let open: (AccountSheet) -> Void
    var showSwitch = true

    var body: some View {
        if account.provider == "antigravity" {
            AgActions(account: account, directory: directory, open: open, showSwitch: showSwitch)
        } else {
            actions
        }
    }

    private var actions: some View {
        HStack(spacing: 5) {
            if account.transferRunning {
                // The account waits for its move; the footer says so instead of offering anything.
                Text(account.health.title).font(.system(size: 12)).foregroundStyle(Palette.ink2).lineLimit(1)
            } else if let next = account.nextReset {
                Button("用 1 张重置卡") {
                    open(.reset(accountID: account.id, creditID: next.creditID, requestID: UUID().uuidString, expiresAt: next.expiresAt, retry: false))
                }
                .buttonStyle(.pill(.secondary))
                .disabled(directory.resetBlocked(account, busy: service.accountBusy))
                .help(help(next.expiresAt))
            }
            if showSwitch, directory.primaryAction(for: account) == .switchTo {
                Button(account.native ? "接管" : "换上") { open(.switchTo(account.id)) }
                    .buttonStyle(.pill(.secondary))
                    .disabled(service.accountBusy || directory.switchDisabled(for: account))
            }
        }
    }

    private func help(_ expiresAt: String?) -> String {
        // Without a date the label is already a whole phrase ("未提供到期时间").
        let expiry = QuotaResetCredit.expiryLabel(expiresAt) + (QuotaResetCredit.date(expiresAt) == nil ? "" : " 到期")
        guard account.provider == "claude" else { return "用最早到期的那张：\(expiry)" }
        let offers = account.claudeOffers
        if offers.count > 1 { return "有 \(offers.count) 类重置卡，确认时再选" }
        return "\(offers.first.map { ClaudeResetKind.name($0.kind) } ?? "重置卡")：\(expiry)"
    }
}

// MARK: 就地说问题

// An interrupted plain switch blocks every switch, so each page that offers one says why and how to finish it.
// Only a plain switch interrupted while writing the default login leaves this; desktop switches keep no record.
struct RecoveryBanner: View {
    @EnvironmentObject private var service: ServiceController

    var body: some View {
        Banner(glyph: .sync, title: "上次切换没确认", text: "写入默认登录时中断。结束相关任务后重试，AuthBaton 会按实际登录状态收尾。") {
            Button("重试切换") { Task { await service.accountOperation("accounts.recover") } }
                .buttonStyle(.pill(.onAttention, height: 20))
        }
    }
}

// What is wrong with this account right now, each with the one thing that fixes it.
struct AccountStrips: View {
    @EnvironmentObject private var service: ServiceController
    let account: ManagedAccount
    let directory: AccountDirectory
    let open: (AccountSheet) -> Void
    // What the in-use Codex account says about the desktop. The accounts page has no other place for it; the
    // Codex page says it once in its own band, so its cards pass false.
    var desktop = false
    // Regular messages are inset. A Code deadline fills the width of its host card.
    var cardInset: CGFloat = 0

    private var locked: Bool { service.accountBusy || directory.busy || directory.recoveryNeeded }

    var body: some View {
        VStack(spacing: 0) {
            if desktop, account.provider == "codex", account.native, let connection = directory.desktop, connection.enabled {
                if !connection.connected {
                    let resets = directory.relayOn("codex")
                        && directory.rule(for: account.id).map { $0.participate && $0.order.resets } == true
                    IssueStrip(glyph: .desktop, text: connection.failureText(resets: resets)) {
                        Button("去连接") { AppNavigation.shared.showDesktopConnection() }.buttonStyle(.pill(.link))
                    }
                } else if !connection.managed && !connection.autoTakeover {
                    IssueStrip(glyph: .desktop, text: connection.message) {
                        Button("接管") { open(.switchTo(account.id)) }.buttonStyle(.pill(.primary, height: 22))
                            .disabled(service.accountBusy || directory.switchDisabled(for: account))
                    }
                }
            }
            health
            if let action = directory.recentDesktopAction(for: account.id) {
                // A finished attempt carries its time, so it reads as history rather than current state.
                IssueStrip(glyph: .desktop, busy: action.pending,
                           text: (action.pending ? "" : action.at.map { "\(When.text($0)) · " } ?? "") + action.message,
                           tone: action.state == "failed" ? .attention : .neutral)
            }
            if let reset = account.reset { resetStrip(reset) }
            if let error = service.quotaErrors[account.id] {
                IssueStrip(text: error)
            }
            if service.accountErrorID == account.id, let error = service.accountError {
                IssueStrip(text: error) {
                    Button("知道了") { service.clearAccountError() }.buttonStyle(.pill(.secondary, height: 22))
                }
            }
        }
        .padding(.horizontal, cardInset)
    }

    @ViewBuilder private var health: some View {
        let health = account.health
        let detail = health.detail ?? (account.message.isEmpty ? nil : account.message)
        let text = health.title + (detail.map { "。\($0)" } ?? "")
        switch directory.primaryAction(for: account) {
        case .capture:
            IssueStrip(glyph: .alert, text: text) {
                Button("本地检查") {
                    Task { await service.accountOperation("accounts.check", params: LoginParams(id: account.id, online: false)) }
                }
                .buttonStyle(.pill(.primary, height: 22)).disabled(locked)
            }
        case .recover:
            IssueStrip(glyph: .sync, text: text) {
                Button(account.recoverTitle) { open(.recover(account.id)) }.buttonStyle(.pill(.primary, height: 22)).disabled(locked)
            }
        case .relogin:
            let login = Button("重新登录") { open(.login(provider: account.provider, accountID: account.id)) }
                .disabled(locked)
            if let days = account.codeLoginDays {
                ClaudeLoginStrip(topic: .deadline(days)) { login.buttonStyle(.pill(.onAttention)) }
                    .padding(.horizontal, -cardInset)
            } else {
                IssueStrip(glyph: .alert, text: text) {
                    login.buttonStyle(.pill(.primary, height: 22))
                }
            }
        default:
            if account.checkLabel != nil {
                IssueStrip(busy: true, text: health.title, tone: .neutral)
            } else if !account.quietState {
                IssueStrip(glyph: health.tone == .attention ? .alert : .info, text: text, tone: health.tone == .attention ? .attention : .neutral)
            }
        }
    }

    // The last reset is a result, not an instruction; an unconfirmed one asks to be retried as the same operation.
    @ViewBuilder private func resetStrip(_ reset: QuotaResetAttempt) -> some View {
        if reset.unresolved {
            IssueStrip(glyph: .alert, text: reset.message) {
                if reset.outcome != "pending" {
                    Button("重试上次重置…") {
                        open(.reset(accountID: account.id, creditID: reset.creditId, requestID: reset.requestId, expiresAt: reset.expiresAt, retry: true))
                    }
                    .buttonStyle(.pill(.secondary, height: 22))
                    .disabled(locked || account.usage?.refreshing == true)
                }
            }
        } else if let when = reset.finishedAt ?? reset.startedAt, DisplayClock.now.timeIntervalSince1970 - when < 600 {
            IssueStrip(glyph: .check, text: reset.message, tone: .neutral)
        }
    }
}
