import SwiftUI

// MARK: 自动接力队列

// The queue's title line: how many take part, the order it follows, the switch (asked first) and 执行记录.
struct AgQueueHeader: View {
    @EnvironmentObject private var service: ServiceController
    let status: AntigravityStatus
    let present: (AgSheet) -> Void

    var body: some View {
        let enabled = status.relay.enabled
        HStack(spacing: 7) {
            Icon(.relay, size: 13, color: Palette.brand, weight: 1.9)
            Text("自动接力队列").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.ink)
            Text(enabled ? "\(status.queued.count) 个参与" : "\(status.queued.count) 个参与 · 自动接力关着")
                .font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
            if enabled { AgOrderMenu(status: status) }
            Spacer(minLength: 8)
            HStack(spacing: 6) {
                Text("自动接力").font(.system(size: 11, weight: .semibold)).foregroundStyle(Palette.ink2)
                Toggle("自动接力", isOn: Binding(get: { enabled }, set: { on in
                    service.clearAccountError()
                    present(.relay(on))
                }))
                .labelsHidden().toggleStyle(.switch).controlSize(.mini)
                .disabled(service.accountBusy)
                .help(enabled ? "关闭前会再确认一次" : "开启前会再确认一次")
            }
            .padding(.leading, 9).padding(.trailing, 6).frame(height: 26)
            .background(Capsule().fill(Palette.card))
            .overlay(Capsule().strokeBorder(Palette.ring, lineWidth: 1))
            Button { present(.records) } label: {
                HStack(spacing: 5) {
                    Icon(.clock, size: 12, color: Palette.ink2)
                    Text("执行记录")
                }
            }
            .buttonStyle(.pill(.secondary, height: 26))
        }
        .padding(.horizontal, 3.5)
    }
}

// ⇅ 自动排序 / 固定顺序: the queue follows how long each account's quota lasts, or the order dragged.
struct AgOrderMenu: View {
    @EnvironmentObject private var service: ServiceController
    let status: AntigravityStatus

    var body: some View {
        let auto = status.relay.autoOrder
        let held = auto && status.relay.holdUntil != nil
        let title = auto ? (held ? "自动排序（已暂停）" : "自动排序") : "固定顺序"
        Menu {
            Button { set(true) } label: { item("自动排序：额度用得久的排前面", auto) }
            Button { set(false) } label: { item("固定顺序：按拖好的顺序", !auto) }
            if held, let until = status.relay.holdUntil {
                Divider()
                Button("现在恢复自动排序（拖动后暂停到 \(When.clock(Date(timeIntervalSince1970: until)))）") {
                    Task { await service.antigravity("resume") }
                }
            }
        } label: {
            HStack(spacing: 4) {
                Icon(.sort, size: 11, color: auto ? Palette.deep : Palette.ink2, weight: 2)
                Text(title)
                Icon(.chevronDown, size: 8, color: auto ? Palette.deep : Palette.ink3, weight: 2.4)
            }
            .font(.system(size: 11, weight: .semibold)).foregroundStyle(auto ? Palette.deep : Palette.ink2)
            .padding(.leading, 8).padding(.trailing, 7).frame(height: 22)
            .background(auto ? Palette.wash : Palette.chip, in: Capsule())
            .overlay(Capsule().strokeBorder(auto ? Palette.brand.opacity(0.45) : Palette.ring, lineWidth: 1))
            .contentShape(Capsule())
        }
        .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
        .disabled(service.accountBusy)
        .accessibilityLabel("队列顺序：\(title)")
    }

    private func item(_ title: String, _ selected: Bool) -> some View {
        Group { if selected { Label(title, systemImage: "checkmark") } else { Text(title) } }
    }

    private func set(_ on: Bool) {
        service.clearAccountError()
        Task { await service.antigravity("auto_order", enabled: on) }
    }
}

// 第 N 位, with the pointer where the relay goes next.
struct AgRank: View {
    let rank: Int
    let next: Bool

    var body: some View {
        Group {
            if next { PointerRank(text: "第 \(rank) 位", help: "在用的号见底后换到这个号") } else { Pill("第 \(rank) 位", small: true) }
        }
        .frame(width: 56, alignment: .leading)
    }
}

// The account in use keeps its place in the queue as a thin line, so the order reads 1 to N.
struct AgAnchorRow: View {
    let status: AntigravityStatus
    let account: AntigravityAccount
    let rank: Int
    @Binding var editing: String?

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 9) {
                DragGrip(active: !status.running)
                AgRank(rank: rank, next: false)
                Seal(account.label, style: .inUse, size: 18)
                Text(accountName: account.label).font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.ink).lineLimit(1)
                Pill("在用", style: .brand, small: true)
                Spacer(minLength: 8)
                AgRuleChip(rule: account.rule, open: open)
                HStack(spacing: 3) {
                    Text("↑")
                    Text("在上方")
                }
                .font(.system(size: 11)).foregroundStyle(Palette.ink3)
            }
            .padding(.leading, 8).padding(.trailing, 12).frame(height: 34)
            if editing == account.id { AgRuleEditor(status: status, account: account) }
        }
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Palette.dash, style: StrokeStyle(lineWidth: 1, dash: [4, 3])))
        .contentShape(Rectangle())
    }

    private var open: Binding<Bool> {
        Binding(get: { editing == account.id }, set: { editing = $0 ? account.id : nil })
    }
}

// An account waiting its turn. Amber when a group the account in use needs is at its line: then the way back is a
// card, when it has one.
struct AgQueueRow: View {
    @EnvironmentObject private var service: ServiceController
    let status: AntigravityStatus
    let account: AntigravityAccount
    let rank: Int
    @Binding var editing: String?
    let present: (AgSheet) -> Void

    var body: some View {
        let low = !status.lowGroups(account).isEmpty
        let next = status.relay.enabled && status.relay.next == account.id
        let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
        VStack(spacing: 0) {
            HStack(spacing: 9) {
                DragGrip(active: !status.running)
                AgRank(rank: rank, next: next)
                Seal(account.label, style: low ? .out : .standby, size: 24)
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 6) {
                        Text(accountName: account.label).font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.ink).lineLimit(1)
                            .help(account.email)
                        if low { Pill("已见底", style: .attention, small: true).fixedSize() }
                    }
                    AgRuleChip(rule: account.rule, open: open)
                }
                .frame(width: 200, alignment: .leading)
                AgGroupMinis(status: status, account: account)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if account.cardCount > 0 {
                    Button { present(.card(account.id)) } label: {
                        Pill("\(account.cardCount) 张", style: low ? .attention : .neutral, small: true)
                    }
                    .buttonStyle(.plain).disabled(account.usableCards.isEmpty || status.running)
                    .help(account.usableCards.isEmpty ? "\(account.cardCount) 张重置卡，现在都不能用" : "\(account.cardCount) 张重置卡 · 点一下选一张用")
                }
                if low && !account.usableCards.isEmpty {
                    Button("用重置卡") { present(.card(account.id)) }.buttonStyle(.pill(.attention, height: 24)).disabled(status.running)
                } else {
                    Button("换上") { present(.switchTo(account.id)) }.buttonStyle(.pill(.secondary, height: 24))
                        .disabled(!status.canSwitch)
                        .help(status.agyRunning ? "agy 正在运行，暂时不能换号" : "换上后桌面马上用这个号，不用退出")
                }
                AgMoreMenu(status: status, account: account, present: present)
            }
            .padding(.leading, 8).padding(.trailing, 8).padding(.vertical, 8)
            if editing == account.id { AgRuleEditor(status: status, account: account) }
        }
        .background(low ? Palette.attentionWash : Palette.card, in: shape)
        .clipShape(shape)
        .overlay(shape.strokeBorder(low ? Palette.attentionDash.opacity(0.6) : next ? Palette.brand.opacity(0.4) : Palette.ring, lineWidth: 1))
    }

    private var open: Binding<Bool> {
        Binding(get: { editing == account.id }, set: { editing = $0 ? account.id : nil })
    }
}

// Each group on one line: its windows small, or once the week is spent, when it is back.
struct AgGroupMinis: View {
    let status: AntigravityStatus
    let account: AntigravityAccount

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            if account.groups.isEmpty {
                Text(account.needsLogin ? "需要重新登录" : account.quotaError ?? "还没查到额度")
                    .font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
            }
            ForEach(account.groups) { group in line(group) }
            // A group the account in use needs that this plan lacks: the relay passes it over.
            ForEach(status.missing(account)) { group in
                HStack(spacing: 6) {
                    AgDot(on: false)
                    Text("没有 \(group.short) 额度").font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
                }
                .help("在用的号近 2 小时用了 \(group.title)，这个号没有这组，自动接力不会换到它")
            }
        }
    }

    private func line(_ group: AntigravityAccount.Group) -> some View {
        let used = account.current ? account.inUse.contains(group.key) : status.needed.contains(group.key)
        let line = Double(account.rule.below)
        let windows = group.windows.filter { !$0.disabled }
        return HStack(spacing: 6) {
            AgDot(on: used)
            Text(group.short).font(.system(size: 11, weight: used ? .semibold : .regular)).foregroundStyle(Palette.ink2)
                .lineLimit(1).frame(width: 66, alignment: .leading)
            if let week = group.week, week.remaining <= line {
                Text(AgTime.refill(week) ?? "周额度用完").font(.system(size: 11, weight: .semibold)).monospacedDigit()
                    .foregroundStyle(Palette.attentionText).lineLimit(1)
                    .help(AgTime.refillHelp(week) ?? "")
                if group.five?.disabled == true { Pill("5 小时不适用", small: true).fixedSize() }
            } else {
                ForEach(windows, id: \.id) { window in
                    HStack(spacing: 4) {
                        Text("\(window.percent)%").font(.system(size: 11, weight: .semibold)).monospacedDigit()
                            .frame(minWidth: 30, alignment: .trailing)
                        Text(window.span == "five" ? "5h" : window.span == "week" ? "周" : "").font(.system(size: 10)).foregroundStyle(Palette.ink3)
                        AgBar(remaining: window.remaining, amber: window.remaining <= line, height: 4).frame(width: 44)
                    }
                    .help(AgTime.refillHelp(window).map { "\(window.spanLabel)：\($0)" } ?? window.spanLabel)
                }
                if windows.count == 1, let window = windows.first, let refill = AgTime.refill(window) {
                    Text(refill).font(.system(size: 10)).foregroundStyle(Palette.ink3).monospacedDigit().lineLimit(1)
                }
            }
        }
    }
}

// MARK: 见底规则

// ≤2% · 先重置 on a row; open, the row grows a line to change it.
struct AgRuleChip: View {
    let rule: AntigravityAccount.Rule
    @Binding var open: Bool

    var body: some View {
        Button { withAnimation(.easeOut(duration: 0.18)) { open.toggle() } } label: {
            HStack(spacing: 4) {
                Text(rule.participate ? "≤\(rule.below)% · \(rule.order.label)" : "不参与").monospacedDigit()
                Icon(.chevronDown, size: 8, color: open ? Palette.deep : Palette.ink3, weight: 2.4).rotationEffect(.degrees(open ? 180 : 0))
            }
            .font(.system(size: 11, weight: .semibold)).foregroundStyle(open ? Palette.deep : Palette.ink2)
            .padding(.leading, 8).padding(.trailing, 7).frame(height: 22)
            .background(open ? Palette.wash : Palette.chip, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 7, style: .continuous).strokeBorder(open ? Palette.brand.opacity(0.5) : Color.clear, lineWidth: 1))
            .contentShape(Rectangle())
            .fixedSize()
        }
        .buttonStyle(.plain)
        .help(AgRules.explain(rule.order))
        .accessibilityLabel("见底规则：剩余 \(rule.below)% 时\(rule.order.label)")
    }
}

// 见底线, 见底时 and 参与; each change takes effect at once, the line steps after a short pause.
struct AgRuleEditor: View {
    @EnvironmentObject private var service: ServiceController
    let status: AntigravityStatus
    let account: AntigravityAccount
    @State private var below: Int

    init(status: AntigravityStatus, account: AntigravityAccount) {
        self.status = status
        self.account = account
        _below = State(initialValue: account.rule.below)
    }

    var body: some View {
        HStack(spacing: 12) {
            Text("见底线").font(.system(size: 11)).foregroundStyle(Palette.ink2)
            HStack(spacing: 0) {
                step("−", label: "调低见底线") { below = max(0, below - 1) }.disabled(below == 0)
                Text("剩余 \(below)%").font(.system(size: 12, weight: .semibold)).monospacedDigit().frame(minWidth: 58)
                step("+", label: "调高见底线") { below = min(99, below + 1) }.disabled(below == 99)
            }
            .background(Palette.card, in: Capsule())
            .overlay(Capsule().strokeBorder(Palette.edge, lineWidth: 1))
            Spacer(minLength: 10)
            Text("见底时").font(.system(size: 11)).foregroundStyle(Palette.ink2)
            HStack(spacing: 0) {
                ForEach(CodexStrategyOrder.ruleOrder) { order in
                    let on = order == account.rule.order
                    Button { change { $0.order = order } } label: {
                        Text(order.label)
                            .font(.system(size: 11, weight: on ? .semibold : .regular))
                            .foregroundStyle(on ? Palette.ink : Palette.ink2)
                            .padding(.horizontal, 10).frame(height: 22)
                            .background { if on { Capsule().fill(Palette.card).shadow(color: .black.opacity(0.12), radius: 1, y: 1) } }
                            .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                    .help(AgRules.explain(order))
                    .accessibilityAddTraits(on ? .isSelected : [])
                }
            }
            .padding(2)
            .background(Palette.rail, in: Capsule())
            Spacer(minLength: 10)
            Text("参与").font(.system(size: 11)).foregroundStyle(Palette.ink2)
            Toggle("参与", isOn: Binding(get: { account.rule.participate }, set: { on in change { $0.participate = on } }))
                .labelsHidden().toggleStyle(.switch).controlSize(.mini)
                .help("关掉就移出接力：见底时不会自动换走，也不会自动用重置卡")
        }
        .disabled(service.accountBusy)
        .padding(.horizontal, 12).frame(height: 40)
        .background(Palette.panel)
        .overlay(alignment: .top) { Rectangle().fill(Palette.divider).frame(height: 1) }
        .onChange(of: account.rule.below) { _, value in below = value }
        .task(id: below) {
            guard below != account.rule.below else { return }
            try? await Task.sleep(nanoseconds: 600_000_000)
            guard !Task.isCancelled, below != account.rule.below else { return }
            change { $0.below = below }
        }
    }

    private func change(_ edit: (inout AntigravityAccount.Rule) -> Void) {
        var rule = account.rule
        edit(&rule)
        service.clearAccountError()
        Task { await service.antigravity("rule", account: account.id, rule: rule) }
    }

    private func step(_ symbol: String, label: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(symbol).font(.system(size: 13, weight: .medium)).foregroundStyle(Palette.ink2)
                .frame(width: 26, height: 24).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }
}

enum AgRules {
    static func explain(_ order: CodexStrategyOrder) -> String {
        switch order {
        case .resetFirst: "见底时先用 1 张重置卡；没有能用的卡，或用了仍见底，再换号。"
        case .switchFirst: "见底时先换号；没有能换的账号，再用 1 张重置卡。"
        case .resetOnly: "见底时只用重置卡，不会从这个账号换走。"
        case .switchOnly: "见底时只换号，不用重置卡。"
        }
    }
}

// MARK: 不参与

// The accounts the rules never switch to: their own choice, or a sign-in Google no longer takes. Collapsed, one line.
struct AgDrawer: View {
    @EnvironmentObject private var service: ServiceController
    @AppStorage("antigravity.drawerOpen") private var opened = true
    let status: AntigravityStatus
    let present: (AgSheet) -> Void
    let relogin: () -> Void

    var body: some View {
        let entries = status.apart
        VStack(alignment: .leading, spacing: 6) {
            Button { withAnimation(.easeOut(duration: 0.18)) { opened.toggle() } } label: {
                HStack(spacing: 7) {
                    Icon(.tray, size: 13, color: Palette.ink2)
                    Text("不参与自动接力").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.ink)
                    Text("\(entries.count) 个账号" + (opened ? "" : " · " + entries.map(\.label).joined(separator: "、")))
                        .font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
                    Spacer(minLength: 8)
                    HStack(spacing: 4) {
                        Text(opened ? "收起" : "展开")
                        Icon(.chevronDown, size: 9, color: Palette.ink3, weight: 2.4).rotationEffect(.degrees(opened ? 180 : 0))
                    }
                    .font(.system(size: 11, weight: .semibold)).foregroundStyle(Palette.ink2)
                }
                .padding(.horizontal, 4).frame(height: 26)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            if opened {
                ForEach(entries) { account in row(account) }
            }
        }
        .padding(8)
        .background(Palette.panel, in: RoundedRectangle(cornerRadius: 15, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 15, style: .continuous).strokeBorder(Palette.ring, lineWidth: 1))
    }

    @ViewBuilder private func row(_ account: AntigravityAccount) -> some View {
        let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
        if account.needsLogin {
            HStack(spacing: 10) {
                Seal(account.label, style: .out, size: 26)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(accountName: account.label).font(.system(size: 12, weight: .semibold)).lineLimit(1)
                        Pill("需要重新登录", style: .attention, small: true).fixedSize()
                    }
                    Text("Google 不再接受这个账号的登录，重新登录前不能换上，也不参与接力。")
                        .font(.system(size: 11)).foregroundStyle(Palette.attentionText).fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 8)
                Button("重新登录", action: relogin).buttonStyle(.pill(.soft, height: 24)).disabled(status.running || !status.installed)
                    .help("在浏览器里用 \(account.email) 再登录一次")
                AgMoreMenu(status: status, account: account, present: present)
            }
            .padding(.horizontal, 12).padding(.vertical, 10)
            .background(Palette.card, in: shape)
            .overlay(shape.strokeBorder(Palette.attentionDash.opacity(0.6), lineWidth: 1))
        } else {
            HStack(spacing: 10) {
                Seal(account.label, style: account.current ? .inUse : .standby, size: 24)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(accountName: account.label).font(.system(size: 12, weight: .semibold)).lineLimit(1)
                        if account.current { Pill("在用", style: .brand, small: true) }
                    }
                }
                .frame(width: 200, alignment: .leading)
                AgGroupMinis(status: status, account: account).frame(maxWidth: .infinity, alignment: .leading)
                Button("加入接力") {
                    var rule = account.rule
                    rule.participate = true
                    service.clearAccountError()
                    Task { await service.antigravity("rule", account: account.id, rule: rule) }
                }
                .buttonStyle(.pill(.soft, height: 24)).disabled(service.accountBusy)
                if !account.current {
                    Button("换上") { present(.switchTo(account.id)) }.buttonStyle(.pill(.secondary, height: 24)).disabled(!status.canSwitch)
                }
                AgMoreMenu(status: status, account: account, present: present)
            }
            .padding(.horizontal, 12).padding(.vertical, 8)
            .background(Palette.card, in: shape)
            .overlay(shape.strokeBorder(Palette.ring, lineWidth: 1))
        }
    }
}
