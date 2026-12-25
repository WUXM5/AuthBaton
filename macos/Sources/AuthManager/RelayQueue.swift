import AppKit
import SwiftUI

// The relay that 换号与重置 used to hold, now on each tool's own page (11-25, Gemini 稿): the queue's header
// with this tool's switch (11-28: Codex and Claude no longer share one) and the run history, each row's line and 见底时 opened in place, a drop that takes effect
// as it lands, and the account that takes over beside 在用. Leaving is a service decision, never a bulk rewrite.

// MARK: 规则

enum RelayRules {
    // automation.rs validate(): the service refuses a strategy with more rules than this.
    static let limit = 32

    // A drag names its tool (drag: true) so the service holds the person's order for 10 hours; its undo sends the hold
    // back as it was before (holdUntil, 0 for none).
    @MainActor static func save(_ config: CodexStrategyConfig?, _ service: ServiceController, provider: String? = nil, drag: Bool? = nil,
                                holdUntil: Int? = nil) async {
        guard let config else { return }
        // Antigravity keeps its own rules and takes a changed rule or a new order one at a time; an undone drag ends
        // the hold the drag began.
        if config.tool == "antigravity" {
            guard let changes = service.directory?.antigravity?.changes(to: config) else { return }
            for change in changes.rules { await service.antigravity("rule", account: change.id, rule: change.rule) }
            // A drag onto the order saved before is still one: the service holds the person's order from it.
            if let order = changes.order ?? (drag == true ? config.accounts.map(\.id) : nil) {
                await service.antigravity("order", ids: order, drag: drag)
            }
            if holdUntil == 0 { await service.antigravity("resume") }
            return
        }
        if provider == nil, let old = service.directory?.strategy?.config,
           let leaving = config.accounts.first(where: { rule in
               !rule.participate && old.accounts.contains { $0.id == rule.id && $0.participate }
           }) {
            await service.accountOperation("accounts.relay_leave", params: LoginParams(id: leaving.id))
            return
        }
        await service.accountOperation("accounts.strategy", params: LoginParams(
            provider: provider, confirm: true, strategy: config.input, drag: drag, hold_until: holdUntil))
    }

    // 加入接力: the account takes part at once, with the rule it had or a new one at the end of the queue.
    @MainActor static func join(_ id: String, _ directory: AccountDirectory, _ service: ServiceController) {
        service.clearAccountError()
        Task { await save(directory.relayConfig(id, participate: true), service) }
    }

    // Turning a tool's auto order on or off, resuming it now, or reading Claude's one-time notice: no confirmation.
    @MainActor static func order(_ action: String, _ provider: String, _ service: ServiceController) async {
        service.clearAccountError()
        if provider == "grokbuild" {
            // Re-enabling smart order also clears Grok's manual hold.
            await service.grok(.init(action: "smart", enabled: action == "on" || action == "resume"))
            return
        }
        if provider == "antigravity" {
            if action == "resume" { await service.antigravity("resume") } else { await service.antigravity("auto_order", enabled: action == "on") }
            return
        }
        await service.accountOperation("accounts.auto_order", params: LoginParams(provider: provider, order_action: action))
    }

    // What turning these rules on allows, and nothing they cannot do: each point is there only when a rule that
    // takes part makes it true.
    static func confirmation(_ rules: [CodexStrategyConfig.Rule], tool: (String) -> String?) -> [String] {
        let joined = rules.filter(\.participate)
        guard !joined.isEmpty else { return ["现在没有账号参与：不会自动换号，也不会自动用重置卡。把账号加入接力后才生效。"] }
        var points = ["在用的账号降到自己的见底线时，按它的「见底时」处理。"]
        var switching: [String] = []
        if joined.contains(where: { $0.order.switches && tool($0.id) == "codex" }) {
            switching.append("Codex 见底换号前先暂停桌面里正在跑的任务，换完逐个接续")
        }
        if joined.contains(where: { $0.prioritizesCredits && tool($0.id) == "codex" }) {
            points.append("开启积分优先的 Codex 账号有可用积分时，见底后继续用这个账号。套餐额度用完后，Codex 会自动扣积分。")
        }
        if joined.contains(where: { $0.order.switches && tool($0.id) == "claude" }) {
            switching.append("Claude 直接换默认登录，运行中的会话约 30 秒内改用新账号，被额度打断的会话要在原会话按一次回车继续；从不自动换 Claude 桌面对话")
        }
        if !switching.isEmpty { points.append("见底换号时，从第 1 位往下找第一个没见底、能换的同类账号。" + switching.joined(separator: "；") + "。") }
        if joined.contains(where: \.order.resets) {
            points.append("设成先重置、先换号或只重置的账号会自动用掉重置卡，不逐次弹窗：见底时用；卡离到期不到 30 分钟、额度用过时也会用。卡快到期时，见底会先用卡、不换号。"
                          + (joined.contains { $0.order.resets && tool($0.id) == "codex" } ? "快到期的 Codex 卡如果用了反而少额度，就让它过期。" : "")
                          + (joined.contains { $0.order.resets && tool($0.id) == "claude" } ? "Claude 账号用的是官方排的下一张，不能选类别。" : ""))
        } else {
            points.append("没有账号会自动用重置卡。")
        }
        if joined.contains(where: { $0.order.switches && tool($0.id) == "claude" }) {
            points.append("Claude Code 正在用 Fable 时，在用的 Claude 账号的 Fable 额度到了见底线也会换号，只换到 Fable 额度也高于见底线的账号。")
        }
        points.append("结果不明确时会停下并留下记录；随时可以关闭。")
        return points
    }
}

extension AccountDirectory {
    // Whether this tool's relay is on; each page has its own switch.
    func relayOn(_ provider: String) -> Bool {
        provider == "antigravity" ? antigravity?.relay.enabled == true : strategy?.config.enabled.on(provider) == true
    }

    // The directory that holds a tool's rules: Antigravity keeps its own.
    func rules(of provider: String) -> AccountDirectory? { provider == "antigravity" ? antigravity?.directory : self }

    // One tool's rules in relay order; each one's place is its 第 N 位.
    func relayRules(_ provider: String) -> [CodexStrategyConfig.Rule] {
        (strategy?.config.accounts ?? []).filter { rule in accounts.contains { $0.id == rule.id && $0.provider == provider } }
    }

    // One tool's queue as the service ranks it; nil from a service without auto order.
    func queue(_ provider: String) -> QueueStatus? {
        // Antigravity says whether its order is automatic and held; its queue already comes ranked.
        if provider == "antigravity" { return antigravity.map { QueueStatus(on: $0.relay.autoOrder, holdUntil: $0.relay.holdUntil, accounts: []) } }
        return provider == "claude" ? strategy?.queue?.claude : provider == "codex" ? strategy?.queue?.codex : nil
    }

    // The queue follows weekly slack now: this tool's relay and its auto order on, and the person's order not held.
    func autoOrdering(_ provider: String) -> Bool {
        relayOn(provider) && queue(provider)?.on == true && queue(provider)?.holdUntil == nil
    }

    // One tool's rules in the order the relay goes through them now. While its relay is on, the accounts that take
    // part follow the service's order, each in a place one of them had; the rest keep theirs. Nothing is ranked here.
    func relayOrder(_ provider: String) -> [String] {
        let saved = relayRules(provider).map(\.id)
        // Antigravity's queue comes ranked, its relay on or off; the accounts that sit out follow it.
        if provider == "antigravity", let queue = antigravity?.relay.queue { return queue + saved.filter { !queue.contains($0) } }
        guard relayOn(provider), let ranked = queue(provider)?.accounts.map(\.id) else { return saved }
        let joined = saved.filter { rule(for: $0)?.participate == true }
        guard Set(ranked) == Set(joined), ranked.count == joined.count else { return saved }
        var next = ranked.makeIterator()
        return saved.map { joined.contains($0) ? next.next()! : $0 }
    }

    // Where the service put an account and why, while the queue follows the week resets.
    func place(_ id: String, _ provider: String) -> QueueStatus.Place? {
        autoOrdering(provider) ? queue(provider)?.accounts.first { $0.id == id } : nil
    }

    // A switch back the queue only waits on its timing for: the shortest stay, Codex's tasks, a fresh reading, or none.
    // While waiting for a refill, keep previewing the account that can take over at the line.
    func switchBack(_ provider: String) -> QueueStatus.SwitchBack? {
        guard autoOrdering(provider), let back = queue(provider)?.switchBack, back.waiting != "refill" else { return nil }
        return back
    }

    // While the person's order holds, the accounts with little weekly slack: the menu bar
    // counts them among what needs a hand and opens the queue's page.
    var orderIssues: [Issue] {
        ["codex", "claude"].flatMap { provider -> [Issue] in
            guard relayOn(provider), let queue = queue(provider), queue.on, queue.holdUntil != nil else { return [] }
            return (queue.urgent ?? []).compactMap { id in
                accounts.first { $0.id == id }.map {
                    Issue(id: "order-\(id)", summary: "\($0.displayName) 周额度富余时间紧张", account: nil, page: provider == "claude" ? .claude : .codex)
                }
            }
        }
    }

    // Where the rules would move this tool's login if its account reached its line now. The service's own
    // relay_target decides it, the same rule the switch uses; nothing is worked out here.
    func relayNext(_ provider: String) -> String? {
        guard relayOn(provider) else { return nil }
        if provider == "antigravity" { return antigravity?.relay.next }
        return provider == "claude" ? strategy?.nextClaude : strategy?.nextCodex
    }

    // The service's word that a switch from this tool's account has nowhere to go because the rest of its queue is
    // at the line. No next account alone does not say so: the switch may be blocked, or a reading not fresh.
    func relayDepleted(_ provider: String) -> Bool {
        if provider == "antigravity" { return antigravity?.relay.depleted == true }
        return (provider == "claude" ? strategy?.depletedClaude : strategy?.depletedCodex) == true
    }

    // The saved rules with one account's changed; every other rule keeps its place. An account with no rule
    // yet gets one at the end of the relay (only switching, 2%), unless the limit is reached.
    func relayConfig(_ id: String, change: (inout CodexStrategyConfig.Rule) -> Void) -> CodexStrategyConfig? {
        guard var config = strategy?.config else { return nil }
        if let index = config.accounts.firstIndex(where: { $0.id == id }) {
            change(&config.accounts[index])
        } else {
            guard config.accounts.count < RelayRules.limit else { return nil }
            var rule = CodexStrategyConfig.Rule(id: id, participate: true)
            change(&rule)
            config.accounts.append(rule)
        }
        config.accounts.removeAll { rule in !accounts.contains { $0.id == rule.id } }
        return config
    }

    // The saved rules with one tool's in a new order; every other rule keeps its place.
    func relayConfig(_ provider: String, order: [String]) -> CodexStrategyConfig? {
        guard var config = strategy?.config else { return nil }
        let ids = Set(relayRules(provider).map(\.id))
        guard Set(order) == ids, order.count == ids.count else { return nil }
        let rules = Dictionary(config.accounts.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let places = config.accounts.indices.filter { ids.contains(config.accounts[$0].id) }
        for (offset, index) in places.enumerated() {
            guard let rule = rules[order[offset]] else { return nil }
            config.accounts[index] = rule
        }
        config.accounts.removeAll { rule in !accounts.contains { $0.id == rule.id } }
        return config
    }
}

// MARK: 撤销

// A drop takes effect at once; for three seconds a note at the foot of the page (and ⌘Z) puts the old order back.
@MainActor
final class RelayUndo: ObservableObject {
    static let shared = RelayUndo()
    struct Item: Identifiable, Equatable {
        let id = UUID()
        let text: String
        let provider: String
        let order: [String]
        // The hold before the drag, which the undo puts back.
        let holdUntil: Double?
    }
    @Published private(set) var item: Item?
    private var expiry: Task<Void, Never>?

    func offer(_ text: String, provider: String, order: [String], holdUntil: Double? = nil) {
        withAnimation(.easeOut(duration: 0.18)) { item = Item(text: text, provider: provider, order: order, holdUntil: holdUntil) }
        expiry?.cancel()
        expiry = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 3_000_000_000)
            if !Task.isCancelled { withAnimation(.easeOut(duration: 0.18)) { self?.item = nil } }
        }
    }

    func undo(_ service: ServiceController) {
        guard let item, let config = service.directory?.rules(of: item.provider)?.relayConfig(item.provider, order: item.order) else { return }
        self.item = nil
        expiry?.cancel()
        Task { await RelayRules.save(config, service, provider: item.provider, holdUntil: Int(item.holdUntil ?? 0)) }
    }
}

struct RelayUndoToast: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @EnvironmentObject private var service: ServiceController
    @ObservedObject private var undo = RelayUndo.shared
    let provider: String

    var body: some View {
        if let notice = service.relayNotice, notice.provider == provider {
            Text(notice.text)
                .font(.system(size: 12, weight: .medium)).foregroundStyle(Palette.ink)
                .padding(.horizontal, 14).padding(.vertical, 9)
                .background(.regularMaterial, in: Capsule()).shadow(color: .black.opacity(0.12), radius: 9, y: 3)
                .padding(.bottom, 14).allowsHitTesting(false)
        } else if let item = undo.item, item.provider == provider {
            HStack(spacing: 9) {
                Circle().fill(Palette.brand).frame(width: 6, height: 6)
                AccountText(item.text).font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.ink).lineLimit(1)
                Button { undo.undo(service) } label: {
                    HStack(spacing: 5) {
                        Text("撤销")
                        Text("⌘Z").font(.system(size: 10, weight: .semibold)).foregroundStyle(Palette.deep.opacity(0.7))
                    }
                    .font(.system(size: 11, weight: .semibold)).foregroundStyle(Palette.deep)
                    .padding(.horizontal, 8).frame(height: 22)
                    .background(Palette.wash, in: Capsule())
                    .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .keyboardShortcut("z", modifiers: .command)
                .disabled(service.accountBusy)
            }
            .padding(.leading, 12).padding(.trailing, 5).frame(height: 32)
            .background(Capsule().fill(Palette.card).shadow(color: .black.opacity(0.12), radius: 10, y: 4))
            .overlay(Capsule().strokeBorder(Palette.ring, lineWidth: 1))
            .padding(.bottom, 14)
            .transition(reduceMotion ? .opacity : .move(edge: .bottom).combined(with: .opacity))
        }
    }
}

// Keep a single ForEach across presentation changes. SwiftUI can then place each
// account from its current position, even if the user changes back mid-flight.
struct RelayCollection<Item: Identifiable, Row: View>: View {
    let items: [Item]
    let active: KeyPath<Item, Bool>
    let expanded: Bool
    let movable: Bool
    let move: (String, String) -> Void
    @ViewBuilder let row: (Item, QueueDrag?) -> Row
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let anchors = expanded ? items.filter { $0[keyPath: active] } : []
        let displayed = expanded ? anchors + items.filter { !$0[keyPath: active] } : items
        QueueRows(enabled: movable, move: move,
                  layout: expanded ? AnyLayout(CardGrid(anchors: anchors.count)) : nil) { drag in
            ForEach(displayed) { item in
                row(item, drag)
                    .background {
                        // The dashed marker crosses the first card on its way to the top.
                        if item[keyPath: active] { RoundedRectangle(cornerRadius: 12).fill(Palette.ground) }
                    }
            }
        }
        .animation(reduceMotion ? nil : .smooth(duration: 0.18), value: items.map(\.id))
        .animation(reduceMotion ? nil : Motion.disclosure, value: expanded)
    }
}

// Keep account names, rules and buttons readable when the window is narrow.
// In that case the quota gets its own line, with room for the wide bars.
struct RelayColumns<Identity: View, Quota: View, Actions: View>: View {
    var wide = false
    @ViewBuilder let identity: Identity
    @ViewBuilder let quota: (Bool) -> Quota
    @ViewBuilder let actions: Actions

    var body: some View {
        if wide {
            HStack(spacing: 9) {
                identity.frame(width: 300, alignment: .leading)
                quota(true).frame(width: 452, alignment: .leading)
                Spacer(minLength: 0)
                actions.fixedSize().frame(minWidth: 186, alignment: .trailing)
            }
        } else {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 9) {
                    identity.frame(minWidth: 160, idealWidth: 160, maxWidth: .infinity, alignment: .leading)
                    quota(false).frame(width: 298, alignment: .leading)
                    actions.fixedSize().frame(minWidth: 186, alignment: .trailing)
                }
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 9) {
                        identity.frame(maxWidth: .infinity, alignment: .leading)
                        actions.fixedSize()
                    }
                    quota(true).frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }
    }
}

// The in-use account stays anchored to its full card above the queue.
struct RelayAnchorLine<Threshold: View>: View {
    let account: ManagedAccount
    let place: String
    let next: Bool
    let movable: Bool
    var order: QueueStatus.Place? = nil
    var wideRank = false
    @ViewBuilder let threshold: Threshold

    var body: some View {
        HStack(spacing: 9) {
            DragGrip(active: movable)
            RankMark(place: place, next: next, order: order, wide: wideRank)
            Seal(account.displayName, style: account.external != nil ? .external : .inUse, size: 18)
            AccountText(name: account.displayName).font(.system(size: 12, weight: .semibold)).lineLimit(1)
            CloudBadge(account: account, size: 11)
            Pill("在用", style: .brand, small: true)
            if let credits = account.usageCredits, credits.state == .available {
                CodexCreditBadge(credits: credits)
            }
            Spacer(minLength: 8)
            threshold
            HStack(spacing: 3) {
                Text("↑")
                Text("在上方")
            }
            .font(.system(size: 11)).foregroundStyle(Palette.ink3)
        }
        .padding(.leading, 8).padding(.trailing, 12).frame(height: 34)
    }
}

extension View {
    func relayRowStyle(active: Bool, next: Bool, muted: Bool = false, failed: Bool = false) -> some View {
        self
            .background(active ? (next ? Palette.wash.opacity(0.5) : Color.clear) : muted ? Palette.Low.card : Palette.card, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay {
                let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
                if active {
                    shape.strokeBorder(Palette.dash, style: StrokeStyle(lineWidth: 1, dash: [4, 3]))
                } else if failed {
                    shape.strokeBorder(Palette.attention, lineWidth: 1.2)
                } else {
                    shape.strokeBorder(muted ? Palette.Low.edge : next ? Palette.brandLine : Palette.ring, lineWidth: 1)
                }
            }
            .contentShape(Rectangle())
    }
}

struct RelayQueueEmpty: View {
    var body: some View {
        Text("还没有账号参与自动接力").font(.system(size: 12)).foregroundStyle(Palette.ink2)
            .padding(.horizontal, 14).frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Palette.dash, style: StrokeStyle(lineWidth: 1, dash: [4, 3])))
    }
}

// MARK: 队列标题

// 自动接力队列 · N 个参与, and on the right this tool's own switch, the run history and, where rows can open
// into cards, 紧凑 / 展开.
struct RelayQueueHeader: View {
    @EnvironmentObject private var service: ServiceController
    let provider: String
    let count: Int
    let expanded: Binding<Bool>?
    let enabled: Bool
    let queue: QueueStatus?
    let locked: Bool
    let toggle: (Bool) -> Void
    let history: () -> Void

    var body: some View {
        let title = Text("自动接力队列").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.ink)
        let participation = Text(enabled ? "\(count) 个参与" : "\(count) 个参与 · 自动接力关着")
            .font(.system(size: 11)).foregroundStyle(Palette.ink3)
        HStack(spacing: 7) {
            Icon(.relay, size: 13, color: Palette.brand, weight: 1.9)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 7) { title; participation }
                VStack(alignment: .leading, spacing: 1) { title; participation }
            }
            // Which order the queue follows; with the relay off no order applies, so it is not there (12-01, Gemini 稿).
            if enabled, let queue { RelayOrderMenu(provider: provider, queue: queue) }
            Spacer(minLength: 8)
            RelayActivitySwitch(provider: provider, enabled: enabled) { on in
                service.clearAccountError()
                toggle(on)
            }
            .disabled(service.accountBusy || locked)
            Button(action: history) {
                HStack(spacing: 5) {
                    Icon(.clock, size: 12, color: Palette.ink2)
                    Text("执行记录")
                }
            }
            .buttonStyle(.pill(.secondary, height: 26))
            .fixedSize()
            if let expanded {
                PillSegments(segments: [.init(value: false, title: "紧凑"), .init(value: true, title: "展开")],
                             selection: expanded.wrappedValue, select: { expanded.wrappedValue = $0 })
                    .fixedSize()
            }
        }
        .padding(.horizontal, 3.5)
    }
}

extension RelayQueueHeader {
    init(directory: AccountDirectory, provider: String, count: Int, expanded: Binding<Bool>? = nil,
         present: @escaping (AccountSheet) -> Void) {
        let enabled = directory.relayOn(provider)
        // A pending Codex switch keeps only that tool's relay off.
        let locked = directory.strategy == nil || (!enabled && provider == "codex" && directory.strategy?.run != nil)
        self.init(provider: provider, count: count, expanded: expanded, enabled: enabled, queue: directory.queue(provider),
                  locked: locked, toggle: { present($0 ? .strategyStart(provider) : .strategyStop(provider)) },
                  history: { present(.history(nil)) })
    }
}

// MARK: 排序

enum RelayOrderCopy {
    static let title = "按周额度富余时间自动排序"
    static let early = "当前账号未见底也可能提前切换。"

    static func priority(_ provider: String) -> String {
        if provider == "grokbuild" {
            return "见底时优先排入富余时间更少的独立额度池。消耗样本不足时按手动顺序。换号前需确认同组任务已结束。"
        }
        if provider == "antigravity" {
            return "根据 Gemini 额度的消耗速度和重置时间，优先使用富余时间更少的账号。见底时才按队列换号。"
        }
        if provider == "claude" {
            return early + "通常优先用富余时间少的账号，重置卡快到期也算。备用容量不足且周额度来得及用完时，优先用周余量多的账号。"
        }
        return "根据消耗速度、重置时间和重置卡到期时间，优先使用富余时间更少的账号。"
            + "只有在 Codex 没有任务运行时，才可能在见底前换号。"
    }

    static func explanation(_ provider: String) -> String {
        switch provider {
        case "antigravity": priority(provider) + "拖动调整顺序后，自动排序暂停 10 小时。"
        case "codex": priority(provider) + "手动调整顺序或另选账号后，自动排序暂停 10 小时。"
        default: priority(provider) + "手动调整后保持 10 小时。"
        }
    }
}

// ⇅ 按富余时间 ⌄ or 固定顺序 ⌄ beside the queue's title (12-01, Gemini 稿): the order the queue follows, and in its popover
// the switch with what it does for this tool. Turning it on or off takes effect at once.
struct RelayOrderMenu: View {
    let provider: String
    let queue: QueueStatus
    @State private var open = false

    var body: some View {
        let held = queue.on && queue.holdUntil != nil
        let title = queue.on ? (held ? "按富余时间（已暂停）" : "按富余时间") : "固定顺序"
        Button { open.toggle() } label: {
            HStack(spacing: 4) {
                Icon(.sort, size: 11, color: queue.on ? Palette.deep : Palette.ink2, weight: 2)
                Text(title)
                Icon(.chevronDown, size: 8, color: queue.on ? Palette.deep : Palette.ink3, weight: 2.4).rotationEffect(.degrees(open ? 180 : 0))
            }
            .font(.system(size: 11, weight: .semibold)).foregroundStyle(queue.on ? Palette.deep : Palette.ink2)
            .padding(.leading, 8).padding(.trailing, 7).frame(height: 22)
            .background(queue.on ? Palette.wash : Palette.chip, in: Capsule())
            .overlay(Capsule().strokeBorder(queue.on ? Palette.brand.opacity(0.45) : Palette.ring, lineWidth: 1))
            .contentShape(Capsule())
            .fixedSize()
        }
        .buttonStyle(.plain)
        .popover(isPresented: $open, arrowEdge: .bottom) { RelayOrderPanel(provider: provider, on: queue.on) }
        .accessibilityLabel("队列顺序：\(title)")
    }
}

// The popover: the switch, and what it does for this tool in one or two sentences.
struct RelayOrderPanel: View {
    @EnvironmentObject private var service: ServiceController
    let provider: String
    let on: Bool

    var body: some View {
        let title = provider == "grokbuild" ? "按额度富余时间自动排序" : RelayOrderCopy.title
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 12) {
                Text(title).font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.ink)
                Spacer(minLength: 0)
                Toggle(title, isOn: Binding(get: { on }, set: { value in
                    Task { await RelayRules.order(value ? "on" : "off", provider, service) }
                }))
                .labelsHidden().toggleStyle(.switch).controlSize(.mini)
                .disabled(service.accountBusy)
            }
            Text(RelayOrderCopy.explanation(provider))
                .font(.system(size: 11)).foregroundStyle(Palette.ink2).fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, 14).padding(.vertical, 12)
        .frame(width: 300, alignment: .leading)
        .background(Palette.card)
    }
}

// Under the queue's title, only when there is something to say (12-01, Gemini 稿): Claude's one-time word that the
// queue now follows weekly slack, and the person's order holding, amber when an account has little slack.
struct RelayOrderNotes: View {
    @EnvironmentObject private var service: ServiceController
    let directory: AccountDirectory
    let provider: String

    var body: some View {
        if directory.relayOn(provider), let queue = directory.queue(provider), queue.on {
            if provider == "claude", queue.notice == true { notice }
            if let until = queue.holdUntil {
                RelayOrderHold(provider: provider, until: until, queue: queue,
                               urgent: (queue.urgent ?? []).compactMap { id in directory.accounts.first { $0.id == id } })
            }
        }
    }

    private var notice: some View {
        HStack(spacing: 9) {
            Icon(.sort, size: 13, color: Palette.brand, weight: 2)
            Text("Claude 队列现在默认\(RelayOrderCopy.title)。\(RelayOrderCopy.priority("claude"))")
                .font(.system(size: 11)).foregroundStyle(Palette.deep).fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button("关掉自动排序") { Task { await RelayRules.order("off", provider, service) } }
                .buttonStyle(.pill(.link)).disabled(service.accountBusy)
            Button("知道了") { Task { await RelayRules.order("dismiss", provider, service) } }
                .buttonStyle(.pill(.soft)).disabled(service.accountBusy)
        }
        .padding(.leading, 12).padding(.trailing, 8).padding(.vertical, 7)
        .background(Palette.wash.opacity(0.7), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Palette.brand.opacity(0.3), lineWidth: 1))
    }
}

struct RelayOrderHold: View {
    @EnvironmentObject private var service: ServiceController
    let provider: String
    let until: Double
    let queue: QueueStatus
    var urgent: [ManagedAccount] = []

    var body: some View {
        let left = When.span(to: Date(timeIntervalSince1970: until))
        let resume = "已保留你的顺序，\(left)后恢复自动排序"
        let text: String
        if let first = urgent.first {
            let week = first.primaryWindows.first(where: \.isWeek)
            let place = queue.accounts.first { $0.id == first.id }
            let resets = (place?.cardLapsesAt ?? place?.weekResetsAt)
                .flatMap { When.due(Date(timeIntervalSince1970: $0)) }
                .map { place?.cardLapsesAt == nil ? " \($0.clockText("重置"))，" : "重置卡 \($0.clockText("到期"))，" } ?? ""
            let who = urgent.count > 1 ? "\(first.displayName) 等 \(urgent.count) 个账号的周额度"
                : "\(first.displayName) 周额度" + (week.map { "还剩 \($0.remaining)%，" } ?? "") + resets
            text = who + "富余时间紧张。" + resume
        } else {
            text = resume
        }
        let amber = !urgent.isEmpty
        return HStack(spacing: 9) {
            Icon(amber ? .alert : .clock, size: 13, color: amber ? Palette.attention : Palette.ink3)
            Text(text).font(.system(size: 11)).foregroundStyle(amber ? Palette.attentionText : Palette.ink2)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button("现在恢复") { Task { await RelayRules.order("resume", provider, service) } }
                .buttonStyle(.pill(amber ? .onAttention : .soft)).disabled(service.accountBusy)
                .help(provider == "grokbuild" ? "立即恢复按额度富余时间排序" : "立即恢复按周额度富余时间排序")
        }
        .padding(.leading, 12).padding(.trailing, 8).padding(.vertical, 7)
        .background(amber ? Palette.attentionWash : Palette.card, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous)
            .strokeBorder(amber ? Palette.attentionDash.opacity(0.5) : Palette.ring, lineWidth: 1))
    }
}

// MARK: 见底规则

// ≤3% · 先换号 on a row; open, the row grows a line to change it.
struct RelayRuleChip: View {
    let rule: CodexStrategyConfig.Rule
    @Binding var open: Bool
    var muted = false

    var body: some View {
        RelayThresholdChip(title: "≤\(rule.below)% · \(rule.order.label)", open: $open, muted: muted)
        .help(rule.explanation)
        .accessibilityLabel("见底规则：剩余 \(rule.below)% 时\(rule.order.label)" + (rule.prioritizesCredits ? "，积分优先" : ""))
    }
}

struct RelayThresholdChip: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let title: String
    @Binding var open: Bool
    var muted = false

    var body: some View {
        Button { withAnimation(reduceMotion ? nil : .easeOut(duration: 0.18)) { open.toggle() } } label: {
            HStack(spacing: 4) {
                Text(title).monospacedDigit()
                Icon(.chevronDown, size: 8, color: open ? Palette.deep : Palette.ink3, weight: 2.4).rotationEffect(.degrees(open ? 180 : 0))
            }
            .font(.system(size: 11, weight: .semibold)).foregroundStyle(open ? Palette.deep : muted ? Palette.Low.text : Palette.ink2)
            .padding(.leading, 8).padding(.trailing, 7).frame(height: 22)
            .background(open ? Palette.wash : muted ? Palette.Low.chip : Palette.chip, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 7, style: .continuous).strokeBorder(open ? Palette.brand.opacity(0.5) : Color.clear, lineWidth: 1))
            .contentShape(Rectangle())
            .fixedSize()
        }
        .buttonStyle(.plain)
    }
}

// A row's reset-card count, which spends one (the user, 11-29): the same confirmation as 用 1 张重置卡, where
// Claude's kinds are chosen. It keeps the tag's look; the pointer outlines it while a card can be used.
struct ResetCountChip: View {
    @EnvironmentObject private var service: ServiceController
    let account: ManagedAccount
    let directory: AccountDirectory
    let count: Int
    var style: Pill.Style = .neutral
    let help: String
    let open: (AccountSheet) -> Void
    @State private var hovering = false

    var body: some View {
        if let next = account.nextReset {
            let blocked = directory.resetBlocked(account, busy: service.accountBusy)
            Button {
                open(.reset(accountID: account.id, creditID: next.creditID, requestID: UUID().uuidString, expiresAt: next.expiresAt, retry: false))
            } label: {
                Pill("\(count) 张", style: style, small: true)
                    .overlay(Capsule().strokeBorder(style == .attention ? Palette.attention.opacity(0.6) : Palette.dashStrong, lineWidth: 1)
                        .opacity(hovering && !blocked ? 1 : 0))
                    .contentShape(Capsule())
            }
            .buttonStyle(ChipPress())
            .disabled(blocked)
            .onHover { hovering = $0 }
            .help(blocked ? help : help + "\n点击用 1 张")
            .accessibilityLabel("\(account.displayName) 剩 \(count) 张重置卡，用 1 张")
        } else {
            Pill("\(count) 张", style: style, small: true).help(help)
        }
    }
}

// Pressing dims the chip; one that cannot be used keeps its look, where .plain would grey it out.
struct ChipPress: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.opacity(configuration.isPressed ? 0.72 : 1)
    }
}

// The chevron at the end of a queue row that opens its card where it stands, and the one on that card that folds it back.
struct FoldButton: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let open: Bool
    let label: String
    let action: () -> Void

    var body: some View {
        Button {
            withAnimation(reduceMotion ? nil : Motion.disclosure, action)
        } label: {
            if open {
                Icon(.chevronDown, size: 11, color: Palette.ink3, weight: 2).rotationEffect(.degrees(180))
                    .frame(width: 26, height: 26).contentShape(Circle())
            } else {
                Icon(.chevronRight, size: 11, color: Palette.ink3, weight: 2).frame(width: 22, height: 24).contentShape(Rectangle())
            }
        }
        .buttonStyle(.plain)
        .relayPart(.disclosure)
        .help(open ? "收起" : "在这里展开")
        .accessibilityLabel((open ? "收起 " : "展开 ") + label)
    }
}

// The opened line: 见底线, 见底时 and 参与. Each change takes effect at once; the line steps wait a moment so a few
// clicks send one change.
struct RelayRuleEditor: View {
    @EnvironmentObject private var service: ServiceController
    let rule: CodexStrategyConfig.Rule
    let directory: AccountDirectory
    @State private var below: Int

    init(rule: CodexStrategyConfig.Rule, directory: AccountDirectory) {
        self.rule = rule
        self.directory = directory
        _below = State(initialValue: rule.below)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            controls.frame(height: 40)
            if let account = directory.accounts.first(where: { $0.id == rule.id && $0.provider == "codex" }) {
                creditPreference(account)
            }
        }
        .disabled(service.accountBusy || directory.strategy?.busy == true || directory.strategy?.run != nil)
        .padding(.horizontal, 12)
        .background(Palette.panel)
        .overlay(alignment: .top) { Rectangle().fill(Palette.divider).frame(height: 1) }
        .onChange(of: rule.below) { _, value in below = value }
        .task(id: below) {
            guard below != rule.below else { return }
            try? await Task.sleep(nanoseconds: 600_000_000)
            guard !Task.isCancelled, let line = saved?.rule(for: rule.id)?.below, below != line else { return }
            change { $0.below = below }
        }
    }

    private var controls: some View {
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
                    let on = order == rule.order
                    Button { change { $0.order = order } } label: {
                        Text(order.label)
                            .font(.system(size: 11, weight: on ? .semibold : .regular))
                            .foregroundStyle(on ? Palette.ink : Palette.ink2)
                            .padding(.horizontal, 10).frame(height: 22)
                            .selectionBounds(on)
                            .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                    .help(order.explanation)
                    .accessibilityAddTraits(on ? .isSelected : [])
                }
            }
            .selectionTrack(rule.order)
            .padding(2)
            .background(Palette.rail, in: Capsule())
            Spacer(minLength: 10)
            Text("参与").font(.system(size: 11)).foregroundStyle(Palette.ink2)
            Toggle("参与", isOn: Binding(get: { rule.participate }, set: { on in change { $0.participate = on } }))
                .labelsHidden().toggleStyle(.switch).controlSize(.mini)
                .help("自动接力开启时，移出在用账号会先尝试换到队内可用账号。移出后只能手动换上。")
        }
    }

    private func creditPreference(_ account: ManagedAccount) -> some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 8) {
                    Text("换号前优先使用积分").font(.system(size: 12, weight: .medium))
                    Text(account.usageCredits?.summary ?? "积分余额暂不可查")
                        .font(.system(size: 11)).monospacedDigit().foregroundStyle(Palette.ink2)
                }
                Text(creditHint).font(.system(size: 11)).foregroundStyle(Palette.ink2)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 8)
            Toggle("换号前优先使用积分", isOn: Binding(get: { rule.prioritizesCredits }, set: { on in
                change { $0.preferCredits = on }
            }))
            .labelsHidden().toggleStyle(.switch).controlSize(.mini)
            .disabled(!rule.order.switches)
            .help("只影响自动换号。关闭后，如果继续使用已用完套餐额度的账号，Codex 仍可能扣积分。")
        }
        .padding(.vertical, 10)
        .overlay(alignment: .top) { Rectangle().fill(Palette.divider).frame(height: 1) }
    }

    private var creditHint: String {
        guard rule.order.switches else { return "选了「只重置」，不会自动换号，积分优先不生效。" }
        return (rule.prioritizesCredits ? rule.explanation : "开启后，有可用积分时暂不换号。")
            + "套餐额度用完后，继续使用可能会扣积分。"
    }

    // The rules as the service has them now: the line's wait runs the closure from before it, which holds the
    // directory of that moment, and a change made from it would undo whatever was saved since.
    private var saved: AccountDirectory? {
        directory.strategy?.config.tool == "antigravity" ? service.directory?.antigravity?.directory : service.directory
    }

    private func change(_ edit: (inout CodexStrategyConfig.Rule) -> Void) {
        guard let config = saved?.relayConfig(rule.id, change: edit) else { return }
        service.clearAccountError()
        Task {
            await RelayRules.save(config, service)
            // A change the service did not take leaves its own line; the one waiting here goes back to it.
            if service.accountError != nil, let line = saved?.rule(for: rule.id)?.below { below = line }
        }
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

extension CodexStrategyOrder {
    // The four ways in the order the editor shows them: switching first, as most rules do.
    static let ruleOrder: [CodexStrategyOrder] = [.switchFirst, .resetFirst, .switchOnly, .resetOnly]
}

// MARK: 下一个

// A pending switch back takes precedence over the next account selected for depletion.
enum RelayPreview {
    // A manual Code source has no active rule, even if it still has a saved one.
    case next(ManagedAccount, rank: Int, rule: CodexStrategyConfig.Rule?, back: QueueStatus.SwitchBack? = nil)
    case empty
}

extension AccountDirectory {
    func relayPreview(for current: ManagedAccount) -> RelayPreview? {
        let provider = current.provider
        guard relayOn(provider) else { return nil }
        let manual = provider == "claude" && strategy?.manualCode == current.id
        let rule = manual ? nil : rule(for: current.id)
        guard manual || (rule?.participate == true && rule?.order.switches == true) else { return nil }
        let order = relayOrder(provider)
        if !manual, let back = switchBack(provider), let account = accounts.first(where: { $0.id == back.target }) {
            return .next(account, rank: (order.firstIndex(of: back.target) ?? 0) + 1, rule: rule, back: back)
        }
        if let id = relayNext(provider), let account = accounts.first(where: { $0.id == id }) {
            return .next(account, rank: (order.firstIndex(of: id) ?? 0) + 1, rule: rule)
        }
        return relayDepleted(provider) ? .empty : nil
    }

    // Recommend the switchable spare with the largest minimum quota across its primary windows.
    func relaySpare(among candidates: [ManagedAccount]) -> ManagedAccount? {
        candidates.filter { account in
            !account.native && rule(for: account.id)?.participate != true && primaryAction(for: account) == .switchTo
                && (account.lowestPrimary ?? 0) > 0
        }
        .max { ($0.lowestPrimary ?? 0) < ($1.lowestPrimary ?? 0) }
    }
}

// The accounts outside a tool's relay, under one line that folds them away: folded, it names them.
struct RelayDrawer<Rows: View>: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let title: String
    let names: [String]
    @Binding var open: Bool
    // How many rules the relay holds, where the drawer is where accounts join it.
    var rules: Int? = nil
    @ViewBuilder let rows: () -> Rows

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            AccountButton { withAnimation(reduceMotion ? nil : .easeOut(duration: 0.18)) { open.toggle() } } label: {
                HStack(spacing: 7) {
                    Icon(.tray, size: 13, color: Palette.ink2)
                    Text(title).font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.ink)
                    AccountText("\(names.count) 个账号 · " + (open ? "只能手动换上" : names.joined(separator: "、")))
                        .font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
                    Spacer(minLength: 8)
                    // The service keeps at most 32 rules; near the limit, say how many are left.
                    if let rules, rules >= 24 {
                        Text("\(rules) / \(RelayRules.limit) 个账号").font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(rules >= RelayRules.limit ? Palette.attentionText : Palette.ink3)
                            .help(rules >= RelayRules.limit ? "接力最多 \(RelayRules.limit) 个账号；先移除不用的账号，再加入新的" : "接力最多 \(RelayRules.limit) 个账号")
                    }
                    HStack(spacing: 4) {
                        Text(open ? "收起" : "展开")
                        Icon(.chevronDown, size: 9, color: Palette.ink3, weight: 2.4).rotationEffect(.degrees(open ? 180 : 0))
                    }
                    .font(.system(size: 11, weight: .semibold)).foregroundStyle(Palette.ink2)
                }
                .padding(.horizontal, 4).frame(height: 26)
                .contentShape(Rectangle())
            }
            if open { rows() }
        }
        .padding(8)
        .background(Palette.panel, in: RoundedRectangle(cornerRadius: 15, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 15, style: .continuous).strokeBorder(Palette.ring, lineWidth: 1))
    }
}

// One fixed-footprint strip between the current account and its queue. Only the service
// chooses the next account. Advancing and using a spare follow the page's usual routes.
struct RelayStrip: View {
    let current: ManagedAccount
    let directory: AccountDirectory
    let candidates: [ManagedAccount]
    let advance: (ManagedAccount) -> Void
    let useSpare: (ManagedAccount) -> Void

    var body: some View {
        Group {
            switch directory.relayPreview(for: current) {
            case .next(let account, let rank, let rule, let back):
                RelayNextStrip(current: current, account: account, rank: rank, rule: rule, back: back,
                               notch: directory.notch(for: account), cards: directory.ag(account)?.cardCount ?? account.creditCount ?? 0,
                               available: directory.primaryAction(for: account) == .switchTo && !directory.switchDisabled(for: account),
                               switchNow: { advance(account) })
            case .empty:
                RelayEmptyStrip(directory: directory, provider: current.provider, spare: directory.relaySpare(among: candidates),
                                switchTo: useSpare)
            case nil:
                EmptyView()
            }
        }
        .padding(.top, 4)
    }
}

// The highlighted row follows the actual preview target, including a pending switch back.
@MainActor final class RelayHighlight: ObservableObject {
    static let shared = RelayHighlight()
    @Published var open: String?
    // Used by the synthetic preview to inspect the detail state without moving the system pointer.
    @Published var previewOpen = false
}

private extension CodexStrategyConfig.Rule {
    var relaySummary: String {
        if prioritizesCredits {
            return order == .resetFirst ? "先重置，再用积分" : "先用积分，再换号"
        }
        switch order {
        case .resetFirst: return "优先用重置卡"
        case .switchFirst: return "优先换号"
        case .switchOnly: return "只换号"
        case .resetOnly: return "只用重置卡"
        }
    }
}

// Fade the outgoing text away before the incoming labels reach full opacity.
// Both faces stay in the layout, so even a long switch-back reason reserves its space.
private struct StripFace: ViewModifier, Animatable {
    nonisolated var progress: CGFloat
    let detail: Bool
    let reduceMotion: Bool

    nonisolated var animatableData: CGFloat {
        get { progress }
        set { progress = newValue }
    }

    func body(content: Content) -> some View {
        let visibility = detail ? (progress - 0.41) / 0.59 : 1 - progress * 1.8
        content
            .opacity(max(0, min(1, visibility)))
            .offset(y: detail && !reduceMotion ? (1 - progress) * 7 : 0)
    }
}

struct RelayNextStrip: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @EnvironmentObject private var service: ServiceController
    @ObservedObject private var highlight = RelayHighlight.shared
    let current: ManagedAccount
    let account: ManagedAccount
    let rank: Int
    let rule: CodexStrategyConfig.Rule?
    let back: QueueStatus.SwitchBack?
    let notch: Int?
    let cards: Int?
    let available: Bool
    var queueBelow: Int? = nil
    let switchNow: () -> Void

    @State private var hovering = RelayHighlight.shared.previewOpen
    @State private var hoverChange: Task<Void, Never>?
    @FocusState private var focus: Part?
    private enum Part: Hashable { case strip, button }

    private var open: Bool { hovering || focus != nil }
    private var canAdvance: Bool {
        !service.accountBusy && available
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 14, style: .continuous)
        ZStack {
            // Give the first click after keyboard dismissal a native action.
            // The strip itself remains the only Tab stop while closed.
            Button(action: reveal) {
                summary.frame(maxWidth: .infinity, minHeight: 62).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .focusable(false)
            .modifier(StripFace(progress: open ? 1 : 0, detail: false, reduceMotion: reduceMotion))
            .allowsHitTesting(!open)
            .accessibilityHidden(open)
            details
                .modifier(StripFace(progress: open ? 1 : 0, detail: true, reduceMotion: reduceMotion))
                .disabled(!open)
                .allowsHitTesting(open)
                .accessibilityHidden(!open)
        }
        .padding(.horizontal, 16)
        .frame(maxWidth: .infinity, minHeight: 62)
        .background(open ? Palette.card : Palette.wash, in: shape)
        .background {
            if open { RelayStripDismissal(dismiss: dismiss).allowsHitTesting(false) }
        }
        .overlay(shape.strokeBorder(open ? Palette.brand : Palette.brandLine, lineWidth: open ? 1.2 : 1).allowsHitTesting(false))
        .contentShape(shape)
        // A click on either face can give the strip keyboard focus. Keep it a
        // pointer preview so leaving still collapses it, even over blank space.
        .onTapGesture(perform: reveal)
        .onHover(perform: hover)
        .onChange(of: highlight.previewOpen) { _, inside in hover(inside) }
        // The strip also reveals information. Tab must reach it with Keyboard Navigation off.
        .focusable(interactions: [.activate, .edit])
        .focused($focus, equals: .strip)
        .onKeyPress(.escape) {
            guard open else { return .ignored }
            dismiss()
            return .handled
        }
        .onChange(of: open, initial: true) { _, now in mark(now) }
        .onChange(of: account.id) { mark(open) }
        .onDisappear {
            dismiss()
            mark(false)
        }
        .animation(reduceMotion ? Motion.fade : .easeInOut(duration: open ? 0.235 : 0.218), value: open)
    }

    private func reveal() {
        hoverChange?.cancel()
        hovering = true
        focus = nil
    }

    private func mark(_ visible: Bool) {
        if visible { highlight.open = account.id }
        else if highlight.open == account.id { highlight.open = nil }
    }

    private func hover(_ inside: Bool) {
        // Only the pointer waits. A pass across the strip cancels the reveal;
        // crossing its edge and coming right back cancels the close.
        hoverChange?.cancel()
        guard hovering != inside else { return }
        if inside && open {
            hovering = true
            return
        }
        hoverChange = Task {
            try? await Task.sleep(for: .milliseconds(inside ? 300 : 150))
            guard !Task.isCancelled else { return }
            hovering = inside
        }
    }

    private func dismiss() {
        hoverChange?.cancel()
        hovering = false
        focus = nil
    }

    private var position: some View {
        let help = if back != nil { "自动排序正在等待换回这个账号" }
                   else if queueBelow != nil { "到见底线后排队，确认空闲后换号" }
                   else if rule == nil { "额度用完后换回队列" }
                   else { "当前账号见底时按规则接力" }
        return PointerRank(text: "第 \(rank) 位", small: false, help: help)
    }

    private var summary: some View {
        HStack(spacing: 16) {
            HStack(spacing: 9) {
                Icon(back == nil ? .relay : .back, size: 15, color: Palette.deep, weight: 2)
                Text(back == nil ? "下一个接力账号" : "等待换回")
                    .font(.system(size: 13, weight: .semibold)).foregroundStyle(Palette.deep)
            }
            .fixedSize()
            position
            Rectangle().fill(Palette.brandLine).frame(width: 1, height: 24)
            if let back {
                Text(Self.waiting(back).short).fontWeight(.semibold).monospacedDigit().foregroundStyle(Palette.deep)
            } else if let queueBelow {
                Text("额度降至 \(queueBelow)% 时排队，确认空闲后换号").fontWeight(.medium).foregroundStyle(Palette.ink2)
            } else if let rule {
                HStack(spacing: 4) {
                    AccountText(name: current.displayName).lineLimit(1).truncationMode(.middle)
                    Text("额度降至 \(rule.below)% 时\(rule.relaySummary)").fixedSize()
                }
                .fontWeight(.medium).foregroundStyle(Palette.ink2)
                .help(current.displayName + " · " + rule.explanation)
            } else {
                Text("额度用完后换回队列")
                    .fontWeight(.medium).foregroundStyle(Palette.ink2)
                    .help("手动换上的账号仍不参与接力。额度用完后，会自动换回队列里的可用账号。")
            }
            Spacer(minLength: 0)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 4) {
                    Image(systemName: "cursorarrow").imageScale(.small)
                    Text("悬停或按")
                    Text("Tab").font(.system(size: 10, weight: .medium)).foregroundStyle(Palette.ink2)
                        .padding(.horizontal, 5).frame(height: 18)
                        .background(Palette.card, in: RoundedRectangle(cornerRadius: 4))
                        .overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(Palette.edge, lineWidth: 1))
                    Text("查看详情")
                }
                .fixedSize()
                Text("悬停查看详情").fixedSize()
            }
            .font(.system(size: 11)).foregroundStyle(Palette.ink3)
        }
        .font(.system(size: 12))
    }

    private var details: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 12) {
                position
                // Both faces participate in sizing. Keep a long login inside its column even at rest.
                EqualColumns(spacing: 22) {
                    identity
                    quotas
                }
                .frame(maxWidth: .infinity)
                if let cards { Pill(cards > 0 ? "\(cards) 张重置卡" : "没有重置卡").fixedSize() }
                Button(action: switchNow) {
                    HStack(spacing: 5) {
                        SkipAheadMark()
                        Text("提前换")
                    }
                }
                .buttonStyle(.pill(.soft, height: 28))
                .fixedSize()
                .disabled(!canAdvance)
                .help(back == nil ? "现在就换到第 \(rank) 位 \(account.displayName)，不等见底" : "现在就换回 \(account.displayName)，不等了")
                .accessibilityLabel("提前换到 \(account.displayName)")
                .focusable(!NSApp.isFullKeyboardAccessEnabled, interactions: .edit)
                .focused($focus, equals: .button)
                .onKeyPress(.space) {
                    guard focus == .button, open, canAdvance else { return .ignored }
                    switchNow()
                    return .handled
                }
            }
            .frame(height: 62)
            if let back {
                HStack(alignment: .firstTextBaseline, spacing: 10) {
                    Text(Self.waiting(back).title).fontWeight(.semibold).monospacedDigit()
                        .foregroundStyle(Palette.deep).fixedSize()
                    AccountText(back.reason).foregroundStyle(Palette.ink2).fixedSize(horizontal: false, vertical: true)
                    if back.sameOrg == false {
                        Text("不同 Team · 换过去要重建缓存").foregroundStyle(Palette.ink2).fixedSize(horizontal: false, vertical: true)
                    }
                }
                .font(.system(size: 11))
                .padding(.bottom, 10)
            }
        }
    }

    private var identity: some View {
        HStack(spacing: 8) {
            Seal(account.displayName, style: .standby, size: 27)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 4) {
                    AccountText(name: account.displayName).font(.system(size: 13, weight: .semibold)).lineLimit(1)
                    CloudBadge(account: account, size: 11)
                }
                let subtitle = account.plan?.uppercased() ?? account.subtitle
                if !subtitle.isEmpty {
                    AccountText(subtitle).font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
                }
            }
        }
        .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
        .frame(height: 48)
        .overlay(alignment: .trailing) {
            Rectangle().fill(Palette.divider).frame(width: 1, height: 36).offset(x: 11)
        }
        .help(account.displayName)
    }

    @ViewBuilder private var quotas: some View {
        if let week = account.weekSpent {
            Text(week.refill()).font(.system(size: 12)).foregroundStyle(Palette.Low.time)
                .frame(height: 48)
                .help(week.refillHelp())
        } else {
            let windows = Array(account.primaryWindows.prefix(2))
            ForEach(Array(windows.enumerated()), id: \.offset) { _, window in
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 4) {
                        Text("\(window.remaining)%").font(.system(size: 14, weight: .semibold, design: .rounded))
                            .monospacedDigit().foregroundStyle(QuotaTint(window.remaining, below: notch).number)
                        Spacer(minLength: 2)
                        Text(queueBelow == nil ? window.shortLabel : window.title).font(.system(size: 11)).foregroundStyle(Palette.ink3)
                    }
                    MiniBar(remaining: window.remaining, below: notch)
                    Text(window.remaining == 100 && window.resetDate == nil ? "未使用" : window.refill())
                        .font(.system(size: 11)).monospacedDigit().foregroundStyle(Palette.ink3).lineLimit(1)
                }
                .frame(maxWidth: .infinity)
                .frame(height: 48)
                .help(window.refillHelp())
            }
        }
    }

    static func waiting(_ back: QueueStatus.SwitchBack, now: Date = DisplayClock.now) -> (short: String, title: String) {
        switch back.waiting {
        case "stay":
            if let at = back.at, let due = When.due(Date(timeIntervalSince1970: at), now: now) {
                return (due.soonMinutes.map { "\($0) 分钟" } ?? due.clock, due.text("再判断是否换回"))
            }
        case "codex_tasks": return ("等任务", "Codex 任务结束后再判断是否换回")
        case "codex_blocked": return ("暂缓", "Codex 桌面暂时无法换号")
        case "reading": return ("等最新额度", "等待最新额度读数")
        default: break
        }
        return ("待换回", "等待换回")
    }
}

// Clicking a non-focusable part of a macOS window does not move keyboard focus.
// Watch only while expanded and leave the outside click to its original target.
private struct RelayStripDismissal: NSViewRepresentable {
    let dismiss: () -> Void

    final class Area: NSView {
        var monitor: Any?
        var dismiss: (() -> Void)?
    }

    func makeNSView(context: Context) -> Area {
        let area = Area()
        area.monitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown, .otherMouseDown, .keyDown]) { [weak area] event in
            guard let area, let window = area.window, event.window === window else { return event }
            if event.type == .keyDown {
                // A pointer preview has no first responder to receive onKeyPress.
                guard event.keyCode == 53 else { return event }
                area.dismiss?()
                return nil
            }
            if !area.bounds.contains(area.convert(event.locationInWindow, from: nil)) { area.dismiss?() }
            return event
        }
        return area
    }

    func updateNSView(_ area: Area, context: Context) { area.dismiss = dismiss }

    static func dismantleNSView(_ area: Area, coordinator: ()) {
        if let monitor = area.monitor { NSEvent.removeMonitor(monitor) }
    }
}

// MARK: 排序原因

// The queue row the pointer rests on.
@MainActor final class RelayHint: ObservableObject {
    static let shared = RelayHint()
    @Published var id: String?
}

struct RelayReason: ViewModifier {
    @ObservedObject private var hint = RelayHint.shared
    let id: String
    let place: QueueStatus.Place?
    @State private var waiting: Task<Void, Never>?

    func body(content: Content) -> some View {
        let shown = hint.id == id
        content
            .onHover { inside in
                waiting?.cancel()
                if inside, place != nil {
                    waiting = Task {
                        try? await Task.sleep(for: .milliseconds(550))
                        if !Task.isCancelled { hint.id = id }
                    }
                } else if hint.id == id {
                    hint.id = nil
                }
            }
            .overlay {
                if shown, let place {
                    PageTip(position: .below(leading: 88)) { RelayReasonBubble(place: place) }
                }
            }
            .onDisappear {
                waiting?.cancel()
                if hint.id == id { hint.id = nil }
            }
    }
}

// The service's sentence; one whose five hours are used up adds when they are back.
struct RelayReasonBubble: View {
    let place: QueueStatus.Place

    var body: some View {
        // Keep ordinary reasons on one line. Wrap longer ones over two balanced lines.
        ViewThatFits(in: .horizontal) {
            bubble(lines.fixedSize())
            bubble(lines.frame(width: 340, alignment: .leading).fixedSize(horizontal: false, vertical: true))
        }
        .frame(width: 474, alignment: .leading)
    }

    private var lines: some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(place.reason).font(.system(size: 11)).foregroundStyle(Palette.ink)
            if place.cooling, let at = place.refillAt, let due = When.due(Date(timeIntervalSince1970: at)) {
                HStack(spacing: 6) {
                    Circle().fill(Palette.Low.mark).frame(width: 5, height: 5)
                    Text("5 小时额度 \(due.clockText("回满"))").font(.system(size: 11, weight: .semibold)).foregroundStyle(Palette.Low.text)
                }
            }
        }
    }

    private func bubble(_ content: some View) -> some View {
        content
            .padding(.horizontal, 11).padding(.vertical, 8)
            .background(RoundedRectangle(cornerRadius: 9, style: .continuous).fill(Palette.card).shadow(color: .black.opacity(0.14), radius: 10, y: 4))
            .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous).strokeBorder(Palette.ring, lineWidth: 1))
    }
}

// Link the strip to either representation of its queue row, including a card expanded in place.
private struct RelayLinked: ViewModifier {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @ObservedObject private var highlight = RelayHighlight.shared
    let id: String
    let radius: CGFloat

    func body(content: Content) -> some View {
        content.overlay {
            let shape = RoundedRectangle(cornerRadius: radius, style: .continuous)
            shape.strokeBorder(Palette.brand, lineWidth: 1.5)
                .background(shape.stroke(Palette.brand.opacity(0.12), lineWidth: 3).padding(-1.5))
                .opacity(highlight.open == id ? 1 : 0)
                .animation(reduceMotion ? nil : Motion.fade, value: highlight.open == id)
                .allowsHitTesting(false)
        }
    }
}

extension View {
    func relayLinked(_ id: String, radius: CGFloat) -> some View { modifier(RelayLinked(id: id, radius: radius)) }
}

// Only the service can declare a queue depleted. A refill estimate and a spare are independent.
private struct RelayEmptyStrip: View {
    @EnvironmentObject private var service: ServiceController
    let directory: AccountDirectory
    let provider: String
    let spare: ManagedAccount?
    let switchTo: (ManagedAccount) -> Void

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 14, style: .continuous)
        HStack(spacing: 12) {
            if let first = earliest, let due = RefillDue(first.window) {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 18) {
                        title
                        Rectangle().fill(Palette.RelayAlert.edge).frame(width: 1, height: 26)
                        refill(first.account, first.window, due, compact: false)
                    }
                    .fixedSize()
                    VStack(alignment: .leading, spacing: 4) {
                        title
                        refill(first.account, first.window, due, compact: true)
                    }
                }
                .help(first.account.displayName + " · " + first.window.refillHelp())
            } else {
                title
            }
            Spacer(minLength: 0)
            if let spare {
                HStack(spacing: 8) {
                    Seal(spare.displayName, style: .out, size: 23)
                    VStack(alignment: .leading, spacing: 2) {
                        AccountText(name: spare.displayName).font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(Palette.ink).lineLimit(1).help(spare.displayName)
                        Text("队列外 · 还剩 \(spare.lowestPrimary ?? 0)%").font(.system(size: 11))
                            .foregroundStyle(Palette.ink3).fixedSize()
                    }
                    Spacer(minLength: 2)
                    Button("手动换上") { switchTo(spare) }
                        .buttonStyle(.pill(.outlined, height: 28)).fixedSize()
                        .disabled(service.accountBusy || directory.switchDisabled(for: spare))
                        .help("换到 \(spare.displayName)，不加入接力队列")
                }
                .padding(.horizontal, 10)
                .frame(width: 248, height: 48)
                .background(Palette.card, in: RoundedRectangle(cornerRadius: 11, style: .continuous))
            }
        }
        .padding(.leading, 16).padding(.trailing, 7)
        .frame(maxWidth: .infinity, minHeight: 62, alignment: .leading)
        .background(Palette.RelayAlert.fill, in: shape)
        .overlay(shape.strokeBorder(Palette.RelayAlert.edge, lineWidth: 1).allowsHitTesting(false))
    }

    private var title: some View {
        HStack(spacing: 8) {
            Icon(.alert, size: 16, color: Palette.RelayAlert.icon)
            Text("暂无账号可接力").font(.system(size: 13, weight: .semibold)).foregroundStyle(Palette.RelayAlert.title)
        }
        .fixedSize()
    }

    private func refill(_ account: ManagedAccount, _ window: AccountQuota, _ due: RefillDue, compact: Bool) -> some View {
        HStack(spacing: compact ? 5 : 12) {
            Text("最早\(window.verb)").fontWeight(.medium).fixedSize()
            Text(due.label)
                .font(.system(size: compact ? 13 : 20, weight: .semibold, design: .rounded))
                .monospacedDigit().foregroundStyle(Palette.RelayAlert.title).fixedSize()
            AccountText(account.displayName).lineLimit(1).truncationMode(.middle)
            Text("· \(window.shortLabel)额度").fixedSize()
        }
        .font(.system(size: compact ? 11 : 12)).foregroundStyle(Palette.RelayAlert.text)
    }

    // The queue account that is back first: each waits for the last of its windows at or below its line.
    private var earliest: (account: ManagedAccount, window: AccountQuota)? {
        let now = DisplayClock.now
        return directory.accounts.filter { $0.provider == provider && !$0.native }
            .compactMap { account -> (ManagedAccount, Date, AccountQuota)? in
                let windows = account.primaryWindows
                guard let notch = directory.notch(for: account),
                      let index = windows.indexRefillingLast(below: notch) else { return nil }
                let window = windows[index]
                guard let date = window.resetDate, date > now else { return nil }
                return (account, date, window)
            }
            .min { $0.1 < $1.1 }
            .map { ($0.0, $0.2) }
    }
}

// MARK: 正在换号

// While a Codex switch pauses, switches and resumes the desktop's tasks, and when one stopped half way.
struct RelayRunCard: View {
    @EnvironmentObject private var service: ServiceController
    let run: CodexStrategyStatus.Run
    let status: CodexStrategyStatus
    let directory: AccountDirectory
    let present: (AccountSheet) -> Void
    @State private var confirmForget = false

    var body: some View {
        let stuck = status.phase == "attention"
        let stopping = run.source == run.target
        VStack(alignment: .leading, spacing: 9) {
            HStack(spacing: 9) {
                if stuck { Icon(.alert, size: 14, color: Palette.attention) } else { ProgressView().controlSize(.small) }
                AccountText(stopping
                            ? (stuck ? "请核对已停止的回合 · " : "正在停止当前回合 · ") + name(run.source)
                            : (stuck ? "上次换号没确认完：" : "正在自动换号：") + "\(name(run.source)) → \(name(run.target))")
                    .font(.system(size: 12, weight: .semibold)).foregroundStyle(stuck ? Palette.attentionText : Palette.deep).lineLimit(1)
                Spacer(minLength: 7)
                if stuck {
                    Button("忘掉这次") { confirmForget = true }.buttonStyle(.pill(.secondary)).disabled(status.busy)
                }
                Button(stuck ? "核对" : "停止并核对…") { present(.strategyStop("codex")) }.buttonStyle(.pill(stuck ? .attention : .secondary))
            }
            if stuck, !status.message.isEmpty {
                Text(status.message).font(.system(size: 11)).foregroundStyle(Palette.attentionText).fixedSize(horizontal: false, vertical: true)
            }
            if !run.tasks.isEmpty {
                VStack(spacing: 0) {
                    ForEach(run.tasks, id: \.threadId) { task in
                        HStack {
                            Text("会话 \(task.threadId.prefix(12))").font(.system(size: 11, design: .monospaced)).foregroundStyle(Palette.ink2)
                            Spacer()
                            Text(stopping && task.state == "paused" ? "已停止" : task.label)
                                .font(.system(size: 11)).foregroundStyle(Palette.ink3)
                        }
                        .frame(height: 24)
                    }
                }
                .padding(.horizontal, 12)
                .loopPanel(radius: 10)
            }
        }
        .padding(.horizontal, 15).padding(.vertical, 12)
        .background(stuck ? Palette.attentionWash : Palette.wash.opacity(0.6), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous)
            .strokeBorder(stuck ? Palette.attentionDash.opacity(0.45) : Palette.brand.opacity(0.25), lineWidth: 1))
        .alert("已在桌面核对这些会话？", isPresented: $confirmForget) {
            Button("返回", role: .cancel) {}
            Button("确认已核对") {
                Task { await service.accountOperation("accounts.strategy_forget", params: LoginParams(confirm: true)) }
            }
        } message: {
            Text("只清除这次换号的记录，自动接力保持关闭；不会启动或停止任何会话。")
        }
    }

    private func name(_ id: String) -> String { directory.accounts.first { $0.id == id }?.displayName ?? "账号" }
}

// This tool's run under way: the slot under the page header.
struct RelayStatusSlot: View {
    let directory: AccountDirectory
    let provider: String
    let present: (AccountSheet) -> Void

    var body: some View {
        if let status = directory.strategy, let run = status.run,
           directory.accounts.contains(where: { $0.id == run.target && $0.provider == provider }) {
            RelayRunCard(run: run, status: status, directory: directory, present: present)
        }
    }
}
