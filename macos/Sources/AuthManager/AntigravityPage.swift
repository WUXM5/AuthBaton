import SwiftUI

// Antigravity 桌面 (v0.43, Gemini neon 稿 12-07): the account in use with its model groups stacked, the next account
// as a frosted wing, the relay queue and the accounts that sit out. Only the desktop: agy is never switched, and
// while it runs nothing is.
struct AntigravityPage: View {
    @EnvironmentObject private var service: ServiceController
    @State private var sheet: AgSheet?
    @State private var editing: String?
    @State private var dragging: String?
    // The queue as a drag leaves it, until the service sends the order back.
    @State private var dragged: [String]?

    var body: some View {
        let status = service.directory?.antigravity
        PageScaffold(title: "Antigravity", subtitle: subtitle(status), provider: "antigravity") {
            if let status, status.installed || !status.accounts.isEmpty {
                RefreshPill(checkedAt: status.checkedAt, busy: status.running && status.operation?.kind == "refresh") {
                    Task { await service.antigravity("refresh") }
                }
                .disabled(status.accounts.isEmpty || status.running)
                Button { addAccount() } label: {
                    HStack(spacing: 5) {
                        Icon(.plus, size: 12, color: .white)
                        Text("添加账号")
                    }
                }
                .buttonStyle(.pill(.primary, height: 27))
                .disabled(!status.installed || status.running)
                .help("在浏览器里登录一个 Google 账号；桌面在用的账号不变")
            }
        } content: {
            if let status { content(status) } else { Text("正在载入…").font(.system(size: 12)).foregroundStyle(Palette.ink3) }
        }
        .sheet(item: $sheet) { item in
            AgSheetView(item: item, close: { sheet = nil }, present: { sheet = $0 }).environmentObject(service)
        }
        .onChange(of: service.directory?.antigravity?.relay.queue) { dragged = nil }
    }

    private func subtitle(_ status: AntigravityStatus?) -> Text? {
        guard let status else { return nil }
        if !status.installed && status.accounts.isEmpty { return Text("这台 Mac 上没有 Antigravity 桌面版") }
        let count = "\(status.accounts.count) 个账号"
        if !status.desktopRunning {
            // Not running is normal: a switch still writes the sign-in, and the desktop takes it when it opens.
            let written = status.currentAccount.map { " · 已写入 \($0.label)，打开桌面就用这个号" } ?? ""
            return Text(count + " · 桌面未开" + written)
        }
        return Text(count + (status.currentAccount.map { " · 桌面在用 \($0.label)" } ?? ""))
    }

    // The sheet opens once the service has the new sign-in under way (or said why not), so it never shows the last one's end.
    private func addAccount() {
        service.clearAccountError()
        Task {
            await service.antigravity("login")
            sheet = .add
        }
    }

    @ViewBuilder private func content(_ status: AntigravityStatus) -> some View {
        strips(status)
        if status.accounts.isEmpty {
            if status.installed { empty(status) }
        } else {
            if let current = status.currentAccount {
                VStack(alignment: .leading, spacing: 9) {
                    Text("在用").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.ink)
                    AgInUse(status: status, account: current, present: { sheet = $0 })
                }
            }
            let rows = order(status)
            if !rows.isEmpty {
                VStack(alignment: .leading, spacing: 7) {
                    AgQueueHeader(status: status, present: { sheet = $0 })
                    ForEach(Array(rows.enumerated()), id: \.element.id) { index, account in
                        Group {
                            if account.current {
                                AgAnchorRow(status: status, account: account, rank: index + 1, editing: $editing)
                            } else {
                                AgQueueRow(status: status, account: account, rank: index + 1, editing: $editing, present: { sheet = $0 })
                            }
                        }
                        .modifier(RowDrag(id: account.id, enabled: !status.running, dragging: $dragging))
                        .onDrop(of: [.text], delegate: RowDrop(target: account.id, dragging: $dragging, move: move, dropped: { _ in drop(status) }))
                    }
                }
            }
            if !status.apart.isEmpty {
                AgDrawer(status: status, present: { sheet = $0 }, relogin: addAccount)
            }
        }
    }

    // Above everything: what keeps a switch from happening, and a sign-in AuthBaton has not saved.
    @ViewBuilder private func strips(_ status: AntigravityStatus) -> some View {
        if status.agyRunning {
            Banner(text: "agy 正在运行，暂时不能换号。关掉终端里的 agy 后再换，免得它把旧登录写回去。")
        }
        if let email = status.unknownLogin {
            IssueStrip(glyph: .accounts, text: email.isEmpty ? "桌面正在用一个还没存到 AuthBaton 的登录。" : "桌面正在用 \(email)，还没存到 AuthBaton。",
                       tone: .active) {
                Button("保存这个登录") { Task { await service.antigravity("import") } }
                    .buttonStyle(.pill(.primary, height: 24))
                    .disabled(status.running)
                    .help("存成一个新账号；直接换到别的号时也会先这样存好")
            }
        } else if status.unreadable {
            IssueStrip(text: "读不出 Antigravity 桌面现在的登录，暂时不能换号。")
        } else if status.signedOut && !status.accounts.isEmpty {
            IssueStrip(glyph: .info, text: "Antigravity 桌面没有登录。换上一个账号，桌面就用它。", tone: .neutral)
        }
        if let notice = status.notice { IssueStrip(glyph: .info, text: notice, tone: .neutral) }
        // How the person's last action ended, when it did not go through (a sign-in reports in its own sheet).
        if let operation = status.operation, operation.ok == false, operation.kind != "login", sheet == nil, let message = operation.message {
            IssueStrip(text: message) {
                Button("知道了") { Task { await service.antigravity("dismiss") } }.buttonStyle(.pill(.onAttention, height: 20))
            }
        }
        if let error = service.accountError { IssueStrip(text: error) }
    }

    private func empty(_ status: AntigravityStatus) -> some View {
        VStack(alignment: .leading, spacing: 9) {
            Text("还没有 Antigravity 账号").font(.system(size: 13, weight: .semibold))
            Text("添加时在浏览器里登录，登录留在 AuthBaton 里，桌面在用的号不受影响。之后在这里一键换号，桌面不用退出。")
                .font(.system(size: 12)).foregroundStyle(Palette.ink2).fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 7) {
                Button("添加账号") { addAccount() }.buttonStyle(.pill(.primary, height: 27)).disabled(status.running)
                if status.unknownLogin == nil, status.current == nil, !status.signedOut, !status.unreadable {
                    Button("导入桌面现在的登录") { Task { await service.antigravity("import") } }
                        .buttonStyle(.pill(.secondary, height: 27)).disabled(status.running)
                }
            }
            .padding(.top, 3)
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .loopCard()
    }

    // MARK: Order

    private func order(_ status: AntigravityStatus) -> [AntigravityAccount] {
        guard let dragged else { return status.queued }
        return dragged.compactMap { status.account($0) }
    }

    private func move(_ from: String, _ to: String) {
        guard let status = service.directory?.antigravity else { return }
        var ids = dragged ?? status.queued.map(\.id)
        guard let source = ids.firstIndex(of: from), let target = ids.firstIndex(of: to) else { return }
        withAnimation(.easeOut(duration: 0.15)) {
            ids.move(fromOffsets: IndexSet(integer: source), toOffset: target > source ? target + 1 : target)
            dragged = ids
        }
    }

    // The service takes the whole order: the queue as dragged, then everyone else as they were. A drag holds it 10 hours.
    private func drop(_ status: AntigravityStatus) {
        guard let dragged, dragged != status.queued.map(\.id) else { self.dragged = nil; return }
        let rest = status.accounts.map(\.id).filter { !dragged.contains($0) }
        service.clearAccountError()
        Task { await service.antigravity("order", ids: dragged + rest, drag: true) }
    }
}

// MARK: 在用

// 在用 and, when the relay is on, its wing: one tinted card, the account itself on white inside.
struct AgInUse: View {
    let status: AntigravityStatus
    let account: AntigravityAccount
    let present: (AgSheet) -> Void

    var body: some View {
        let next = status.relay.enabled ? status.account(status.relay.next) : nil
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 7) {
                    Icon(.desktop, size: 13, color: Palette.solid)
                    Text("Antigravity 桌面").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.deep)
                    if !status.desktopRunning { Pill("未开", small: true).help("换号照样写入登录，桌面打开时就用这个号") }
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 14).frame(height: 36)
                AgAccountCard(status: status, account: account, present: present)
                    .padding(.horizontal, 10).padding(.bottom, 10)
            }
            if let next, let rank = status.rank(next.id) {
                Rectangle().fill(Palette.ring).frame(width: 1)
                AgNextWing(status: status, account: next, rank: rank) { present(.switchTo(next.id)) }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .background(Palette.wash.opacity(0.55), in: RoundedRectangle(cornerRadius: 15, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 15, style: .continuous).strokeBorder(Palette.ring, lineWidth: 1))
    }
}

// The account in use: each model group with its five hours and week; the bar on the left is teal for a group used in
// the last 2 hours, the only ones that count for 见底.
struct AgAccountCard: View {
    @EnvironmentObject private var service: ServiceController
    let status: AntigravityStatus
    let account: AntigravityAccount
    let present: (AgSheet) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 9) {
                Seal(account.label, style: .inUse, size: 26)
                Text(accountName: account.label).font(.system(size: 13, weight: .bold)).foregroundStyle(Palette.ink).lineLimit(1)
                    .help(account.email)
                Pill("在用", style: .brand, small: true)
                if !status.lowGroups(account).isEmpty { Pill("已见底", style: .attention, small: true) }
                Spacer(minLength: 8)
                AgMoreMenu(status: status, account: account, present: present)
            }
            if account.groups.isEmpty {
                Text(account.quotaError ?? "还没查到额度").font(.system(size: 11)).foregroundStyle(Palette.ink3)
            }
            ForEach(Array(account.groups.enumerated()), id: \.element.id) { index, group in
                if index > 0 { Rectangle().fill(Palette.divider).frame(height: 1) }
                AgGroupBlock(group: group, used: account.inUse.contains(group.key), line: account.rule.below)
            }
            if account.cardCount > 0 || account.canWarm {
                HStack(spacing: 7) {
                    if account.cardCount > 0 { AgCardsTicket(account: account) { present(.card(account.id)) } }
                    if account.canWarm { AgWarmMenu(status: status, account: account) }
                }
            }
            Rectangle().fill(Palette.divider).frame(height: 1)
            HStack(spacing: 7) {
                if !account.rule.participate {
                    Pill("不参与接力", style: .dashed, small: true)
                } else if status.relay.enabled, let rank = status.rank(account.id) {
                    Pill("第 \(rank) 位", small: true)
                }
                Spacer(minLength: 8)
                if account.canWarm {
                    Button("立即预热") { Task { await service.antigravity("warm", account: account.id) } }
                        .buttonStyle(.pill(.secondary, height: 24)).disabled(status.running)
                        .help("发一句短话，让空着的 5 小时窗口现在开始计时；已经在计时的组不发")
                }
                if !account.usableCards.isEmpty {
                    Button("用重置卡…") { present(.card(account.id)) }.buttonStyle(.pill(.secondary, height: 24)).disabled(status.running)
                }
            }
        }
        .padding(14)
        .loopCard(radius: 12)
    }
}

// One model group: 5 小时 and 周额度 side by side, or the week alone. A week at its line puts its refill time in the
// middle, in amber; the five hours read 不适用 only once Google pauses them (the week used up).
struct AgGroupBlock: View {
    let group: AntigravityAccount.Group
    let used: Bool
    let line: Int

    var body: some View {
        HStack(alignment: .top, spacing: 11) {
            Capsule().fill(used ? Palette.brand : Palette.dash).frame(width: 3)
                .help(used ? "近 2 小时用过这组模型：见底看它" : "近 2 小时没用这组模型")
            VStack(alignment: .leading, spacing: 9) {
                HStack(spacing: 6) {
                    AgDot(on: used)
                    Text(group.title).font(.system(size: 12, weight: .semibold)).foregroundStyle(used ? Palette.ink : Palette.ink2)
                        .help(group.models.joined(separator: "、"))
                }
                if let week = group.week, week.remaining <= Double(line) {
                    HStack(alignment: .top, spacing: 14) {
                        spent(week)
                        if group.five?.disabled == true { Pill("5 小时不适用", small: true).padding(.top, 4) }
                    }
                } else {
                    HStack(alignment: .top, spacing: 16) {
                        ForEach(group.windows, id: \.id) { window in column(window) }
                    }
                }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    private func column(_ window: AntigravityAccount.Window) -> some View {
        let low = !window.disabled && window.remaining <= Double(line)
        return VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Figure(value: window.disabled ? nil : window.percent, size: 26)
                Text(window.span == "five" ? "5 小时剩余" : window.span == "week" ? "周额度剩余" : "额度剩余")
                    .font(.system(size: 11)).foregroundStyle(Palette.ink3)
            }
            AgBar(remaining: window.disabled ? 0 : window.remaining, amber: low)
            Text(window.disabled ? "暂不适用" : AgTime.refill(window) ?? " ")
                .font(.system(size: 11)).foregroundStyle(low ? Palette.attentionText : Palette.ink2).monospacedDigit()
                .help(AgTime.refillHelp(window) ?? "")
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func spent(_ week: AntigravityAccount.Window) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline, spacing: 4) {
                Text(AgTime.dueTime(week) ?? "—").font(.system(size: 22, weight: .semibold, design: .rounded)).monospacedDigit()
                    .foregroundStyle(Palette.ink)
                Text("回满").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.attentionText)
            }
            .help(AgTime.refillHelp(week) ?? "")
            AgBar(remaining: week.remaining, amber: true)
            Text("周额度剩 \(week.percent)% · 见底线 \(line)%").font(.system(size: 11)).foregroundStyle(Palette.attentionText).monospacedDigit()
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

// MARK: 右翼

// The account the rules would switch to now (relay.next), as 在用's wing: a frosted sleeve with ▶ and its place; the
// pointer on it, or Tab, clears it to show the account and 换上.
struct AgNextWing: View {
    static let width: CGFloat = 236
    let status: AntigravityStatus
    let account: AntigravityAccount
    let rank: Int
    let switchTo: () -> Void
    @State private var hovering = false
    @FocusState private var focused: Bool

    var body: some View {
        let open = hovering || focused
        VStack(alignment: .leading, spacing: 9) {
            HStack(spacing: 8) {
                Button(action: switchTo) { AgPointerBadge(lit: open) }
                    .buttonStyle(.plain).disabled(!status.canSwitch)
                    .help("换上 \(account.label)")
                    .accessibilityLabel("换上 \(account.label)")
                Spacer(minLength: 6)
                Text("第 \(rank) 位").font(.system(size: 11, weight: .semibold)).monospacedDigit().foregroundStyle(Palette.ink2)
                    .padding(.horizontal, 8).frame(height: 21)
                    .background(Palette.card.opacity(0.88), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(Palette.ring, lineWidth: 1))
            }
            VStack(alignment: .leading, spacing: 11) {
                HStack(spacing: 7) {
                    Seal(account.label, size: 22)
                    Text(accountName: account.label).font(.system(size: 12, weight: .semibold)).lineLimit(1)
                }
                ForEach(account.groups) { group in
                    let least = group.least ?? 0
                    VStack(alignment: .leading, spacing: 5) {
                        HStack(spacing: 5) {
                            AgDot(on: status.needed.contains(group.key))
                            Text(group.short).font(.system(size: 11)).foregroundStyle(Palette.ink2).lineLimit(1)
                            Spacer(minLength: 4)
                            Text("\(Int(least.rounded()))%").font(.system(size: 12, weight: .semibold)).monospacedDigit()
                        }
                        AgBar(remaining: least, height: 5)
                    }
                }
                Spacer(minLength: 0)
                if open {
                    Button("换上", action: switchTo).buttonStyle(.pill(.primary, height: 24)).disabled(!status.canSwitch)
                        .frame(maxWidth: .infinity, alignment: .trailing)
                }
            }
            .padding(12)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(Palette.card, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Palette.edge.opacity(0.7), lineWidth: 1))
            .blur(radius: open ? 0 : 2.6)
            .opacity(open ? 1 : 0.52)
        }
        .padding(12)
        .frame(width: Self.width)
        .frame(maxHeight: .infinity, alignment: .top)
        .contentShape(Rectangle())
        .onHover { hovering = $0 }
        .focusable(interactions: .activate)
        .focused($focused)
        .animation(.easeOut(duration: 0.2), value: open)
    }
}

// ▶ in the pointer's box, saying what it points at on this page.
struct AgPointerBadge: View {
    var lit = false

    var body: some View {
        PointerMark().fill(Palette.brand).frame(width: 6.5, height: 8)
            .frame(width: 24, height: 22)
            .background(lit ? Palette.wash : Palette.card, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(Palette.brand, lineWidth: 1.5))
    }
}

// MARK: Pieces

// What remains of a window; amber at or under the account's line.
struct AgBar: View {
    let remaining: Double
    var amber = false
    var height: CGFloat = 7

    var body: some View {
        GeometryReader { proxy in
            let fraction = CGFloat(min(100, max(0, remaining))) / 100
            ZStack(alignment: .leading) {
                Capsule().fill(amber ? Palette.attentionFill : Palette.soft)
                Capsule().fill(amber ? Palette.attentionDot : Palette.brand)
                    .frame(width: fraction > 0 ? max(height, proxy.size.width * fraction) : 0)
            }
        }
        .frame(height: height)
        .accessibilityElement()
        .accessibilityLabel("剩余 \(Int(remaining.rounded()))%")
    }
}

// A group's dot: filled teal while it is in use, hollow grey when not.
struct AgDot: View {
    let on: Bool

    var body: some View {
        Circle().fill(on ? Palette.brand : Color.clear)
            .overlay(Circle().strokeBorder(on ? Palette.soft : Palette.dashStrong, lineWidth: on ? 0 : 1.2))
            .padding(on ? 0 : 0.5)
            .background { if on { Circle().fill(Palette.soft).padding(-2) } }
            .frame(width: 7, height: 7)
            .accessibilityHidden(true)
    }
}

// "3 张重置卡 · 1 张 26 分钟后到期"; amber within the hour. Opens the card picker.
struct AgCardsTicket: View {
    let account: AntigravityAccount
    let open: () -> Void

    var body: some View {
        let soonest = account.soonestExpiry
        let soonCount = soonest.map { at in account.usableCards.filter { $0.expiresAt == at }.reduce(0) { $0 + $1.count } } ?? 0
        let soon = soonest.map { $0 - Date().timeIntervalSince1970 <= 3600 } ?? false
        let expiry = soonest.flatMap { When.due(Date(timeIntervalSince1970: $0)) }.map { " · \(soonCount) 张 \($0.text("到期"))" } ?? ""
        Button(action: open) {
            HStack(spacing: 5) {
                Icon(.key, size: 11, color: soon ? Palette.attentionText : Palette.ink2, weight: 1.9)
                Text("\(account.cardCount) 张重置卡" + expiry)
            }
            .font(.system(size: 11, weight: .semibold)).monospacedDigit().lineLimit(1)
            .foregroundStyle(soon ? Palette.attentionText : Palette.ink2)
            .padding(.horizontal, 9).frame(height: 22)
            .background(soon ? Palette.attentionFill : Palette.chip, in: TicketShape(radius: 5, notch: 3.5))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(account.usableCards.isEmpty)
        .help(account.usableCards.isEmpty ? "这些卡现在都不能用" : "选一张用")
    }
}

// 预热 · 自动 / 每天 9 点 / 关, and the menu that changes it. Off by default (12-07).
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
            .padding(.horizontal, 9).frame(height: 22)
            .background(on ? Palette.wash : Palette.chip, in: Capsule())
            .contentShape(Capsule())
        }
        .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
        .disabled(service.accountBusy)
        .help(help)
    }

    private var help: String {
        var lines = ["预热：让 5 小时窗口提前开始计时"]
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

// 改名, 刷新额度, 立即预热, 移除.
struct AgMoreMenu: View {
    @EnvironmentObject private var service: ServiceController
    let status: AntigravityStatus
    let account: AntigravityAccount
    let present: (AgSheet) -> Void

    var body: some View {
        Menu {
            Button("改名…") { present(.rename(account.id)) }
            Button("刷新额度") { Task { await service.antigravity("refresh", account: account.id) } }.disabled(status.running || account.needsLogin)
            if account.canWarm && !account.current {
                Button("立即预热") { Task { await service.antigravity("warm", account: account.id) } }.disabled(status.running)
            }
            Divider()
            Button("移除…") { present(.remove(account.id)) }.disabled(account.current)
        } label: {
            MoreDots().frame(width: 26, height: 26).contentShape(Rectangle())
        }
        .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
        .accessibilityLabel("\(account.label) 的更多操作")
    }
}

enum AgTime {
    static func refill(_ window: AntigravityAccount.Window) -> String? {
        window.resetsAt.flatMap { When.due(Date(timeIntervalSince1970: $0)) }?.text("回满")
    }

    // The refill time alone, for the big figure of a spent week: "周四 20:34", "52 分钟后".
    static func dueTime(_ window: AntigravityAccount.Window) -> String? {
        guard let due = window.resetsAt.flatMap({ When.due(Date(timeIntervalSince1970: $0)) }) else { return nil }
        return due.minutes ? "\(due.time) 分钟后" : [due.day, due.time].compactMap { $0 }.joined(separator: " ")
    }

    static func refillHelp(_ window: AntigravityAccount.Window) -> String? {
        guard let at = window.resetsAt, at > Date().timeIntervalSince1970 else { return nil }
        let date = Date(timeIntervalSince1970: at)
        return "\(When.dayClock(date)) 回满，还有 \(When.span(to: date))"
    }
}
