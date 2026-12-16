import AppKit
import SwiftUI

// The relay that 换号与重置 used to hold, now on each tool's own page (11-25, Gemini 稿): the queue's header
// with this tool's switch (11-28: Codex and Claude no longer share one) and the run history, each row's line and 见底时 opened in place, a drop that takes effect
// as it lands, and the account that takes over beside 在用. Every change sends the whole config, confirm=true.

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
            switching.append("Codex 换号前先暂停桌面里正在跑的任务，换完逐个接续")
        }
        if joined.contains(where: { $0.prioritizesCredits && tool($0.id) == "codex" }) {
            points.append("开启积分优先的 Codex 账号有可用积分时，见底后继续用这个账号。套餐额度用完后，Codex 会自动扣积分。")
        }
        if joined.contains(where: { $0.order.switches && tool($0.id) == "claude" }) {
            switching.append("Claude 直接换默认登录，运行中的会话约 30 秒内改用新账号，被额度打断的会话要在原会话按一次回车继续；从不自动换 Claude 桌面对话")
        }
        if !switching.isEmpty { points.append("换号从第 1 位往下找第一个没见底、能换的同类账号。" + switching.joined(separator: "；") + "。") }
        if joined.contains(where: \.order.resets) {
            points.append("设成先重置、先换号或只重置的账号会自动用掉重置卡，不逐次弹窗：见底时用；卡离到期不到 30 分钟、额度用过时也会用。"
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

    // The queue follows the week resets now: this tool's relay and its auto order on, and the person's order not held.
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
    // One waiting for its five hours to refill leaves the wing on the account that takes over at the line (Gemini 稿).
    func switchBack(_ provider: String) -> QueueStatus.SwitchBack? {
        guard autoOrdering(provider), let back = queue(provider)?.switchBack, back.waiting != "refill" else { return nil }
        return back
    }

    // While the person's order holds, the accounts whose week resets before they could use it up: the menu bar
    // counts them among what needs a hand and opens the queue's page.
    var orderIssues: [Issue] {
        ["codex", "claude"].flatMap { provider -> [Issue] in
            guard relayOn(provider), let queue = queue(provider), queue.on, queue.holdUntil != nil else { return [] }
            return (queue.urgent ?? []).compactMap { id in
                accounts.first { $0.id == id }.map {
                    Issue(id: "order-\(id)", summary: "\($0.displayName) 周额度快过期", account: nil, page: provider == "claude" ? .claude : .codex)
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
        if let item = undo.item, item.provider == provider {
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

// MARK: 队列标题

// 自动接力队列 · N 个参与, and on the right this tool's own switch, the run history and, where rows can open
// into cards, 紧凑 / 展开.
struct RelayQueueHeader: View {
    @EnvironmentObject private var service: ServiceController
    let directory: AccountDirectory
    let provider: String
    let count: Int
    var expanded: Binding<Bool>? = nil
    let present: (AccountSheet) -> Void

    var body: some View {
        let enabled = directory.relayOn(provider)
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
            if enabled, let queue = directory.queue(provider) { RelayOrderMenu(provider: provider, queue: queue) }
            Spacer(minLength: 8)
            HStack(spacing: 6) {
                Text("自动接力").font(.system(size: 11, weight: .semibold)).foregroundStyle(Palette.ink2).fixedSize()
                Toggle("自动接力", isOn: Binding(get: { enabled }, set: { on in
                    service.clearAccountError()
                    present(on ? .strategyStart(provider) : .strategyStop(provider))
                }))
                .labelsHidden().toggleStyle(.switch).controlSize(.mini)
                // A Codex switch waiting to be checked keeps Codex's relay off; Claude's is its own.
                .disabled(service.accountBusy || directory.strategy == nil || (!enabled && provider == "codex" && directory.strategy?.run != nil))
                .help(enabled ? "关闭前会再确认一次" : "开启前会再确认一次")
            }
            .padding(.leading, 9).padding(.trailing, 6).frame(height: 26)
            .background(Capsule().fill(Palette.card))
            .overlay(Capsule().strokeBorder(Palette.ring, lineWidth: 1))
            Button { present(.history(nil)) } label: {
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

// MARK: 排序

// ⇅ 按周额度 ⌄ or 固定顺序 ⌄ beside the queue's title (12-01, Gemini 稿): the order the queue follows, and in its popover
// the switch with what it does for this tool. Turning it on or off takes effect at once.
struct RelayOrderMenu: View {
    let provider: String
    let queue: QueueStatus
    @State private var open = false

    var body: some View {
        let held = queue.on && queue.holdUntil != nil
        let title = queue.on ? (held ? "按周额度（已暂停）" : "按周额度") : "固定顺序"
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
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 12) {
                Text("按周额度到期自动排序").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.ink)
                Spacer(minLength: 0)
                Toggle("按周额度到期自动排序", isOn: Binding(get: { on }, set: { value in
                    Task { await RelayRules.order(value ? "on" : "off", provider, service) }
                }))
                .labelsHidden().toggleStyle(.switch).controlSize(.mini)
                .disabled(service.accountBusy)
            }
            Text(provider == "codex"
                 ? "快重置且用不完的号排前面；只在 Codex 没有任务在跑时换回，不暂停任何对话。关掉时按固定顺序、见底才换。"
                 : provider == "antigravity" ? "快重置且用不完的号排前面，见底时先换到它。手动改顺序后保持 10 小时。"
                 : "快重置且用不完的号排前面；5 小时回满后自动换回第 1 位。手动改顺序后保持 10 小时。")
                .font(.system(size: 11)).foregroundStyle(Palette.ink2).fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, 14).padding(.vertical, 12)
        .frame(width: 300, alignment: .leading)
        .background(Palette.card)
    }
}

// Under the queue's title, only when there is something to say (12-01, Gemini 稿): Claude's one-time word that the
// queue now follows the week resets, and the person's order holding, amber when an account's week runs out unused.
struct RelayOrderNotes: View {
    @EnvironmentObject private var service: ServiceController
    let directory: AccountDirectory
    let provider: String

    var body: some View {
        if directory.relayOn(provider), let queue = directory.queue(provider), queue.on {
            if provider == "claude", queue.notice == true { notice }
            if let until = queue.holdUntil { hold(until, urgent: (queue.urgent ?? []).compactMap { id in directory.accounts.first { $0.id == id } }, queue: queue) }
        }
    }

    private var notice: some View {
        HStack(spacing: 9) {
            Icon(.sort, size: 13, color: Palette.brand, weight: 2)
            Text("队列现在默认按周额度到期自动排序：快重置的号排前面，5 小时回满后自动换回第 1 位。")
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

    private func hold(_ until: Double, urgent: [ManagedAccount], queue: QueueStatus) -> some View {
        let left = When.span(to: Date(timeIntervalSince1970: until))
        let text: String
        if let first = urgent.first {
            let week = first.primaryWindows.first(where: \.isWeek)
            let resets = queue.accounts.first { $0.id == first.id }?.weekResetsAt
                .flatMap { When.due(Date(timeIntervalSince1970: $0)) }.map { " \($0.text("重置"))，" } ?? ""
            let who = urgent.count > 1 ? "\(first.displayName) 等 \(urgent.count) 个号周额度用不完。"
                : "\(first.displayName) 周额度\(resets)" + (week.map { "还剩 \($0.remaining)% " } ?? "") + "用不完。"
            text = who + "按你的顺序保持中，剩 \(left)恢复。"
        } else {
            text = "按你的顺序保持中，\(left)后恢复自动排序"
        }
        let amber = !urgent.isEmpty
        return HStack(spacing: 9) {
            Icon(amber ? .alert : .clock, size: 13, color: amber ? Palette.attention : Palette.ink3)
            Text(text).font(.system(size: 11)).foregroundStyle(amber ? Palette.attentionText : Palette.ink2)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button("现在恢复") { Task { await RelayRules.order("resume", provider, service) } }
                .buttonStyle(.pill(amber ? .onAttention : .soft)).disabled(service.accountBusy)
                .help("不再保持你的顺序，马上按周额度重新排")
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
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let rule: CodexStrategyConfig.Rule
    @Binding var open: Bool

    var body: some View {
        Button { withAnimation(reduceMotion ? nil : .easeOut(duration: 0.18)) { open.toggle() } } label: {
            HStack(spacing: 4) {
                Text("≤\(rule.below)% · \(rule.order.label)").monospacedDigit()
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
        .help(rule.explanation)
        .accessibilityLabel("见底规则：剩余 \(rule.below)% 时\(rule.order.label)" + (rule.prioritizesCredits ? "，积分优先" : ""))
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
                .help("关掉就移出接力：见底时不会自动换走，也不会自动用重置卡")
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

// What sits beside 在用: the account the rules would switch to, or word that none in the queue can.
// With auto order (12-01) the account may be one the queue waits to switch back to.
enum RelayWingKind {
    case next(ManagedAccount, rank: Int, back: QueueStatus.SwitchBack? = nil)
    case empty
}

extension AccountDirectory {
    // What sits beside 在用 while a tool's rules are on and `current`, its account in use, takes part and switches:
    // the account the rules would switch to now, or the service's word that the queue has nobody left. With neither
    // there is no wing: where no switch can happen (Codex 桌面 not connected, only the CLI) the page's band says why.
    func relayWing(_ provider: String, current: ManagedAccount?) -> RelayWingKind? {
        guard let current, let rule = rule(for: current.id), relayOn(provider), rule.participate, rule.order.switches else { return nil }
        let order = relayOrder(provider)
        // A switch back the queue waits to make (12-01): the wing turns to the account it goes back to.
        if let back = switchBack(provider), let account = accounts.first(where: { $0.id == back.target }) {
            return .next(account, rank: (order.firstIndex(of: back.target) ?? 0) + 1, back: back)
        }
        if let id = relayNext(provider), let account = accounts.first(where: { $0.id == id }) {
            return .next(account, rank: (order.firstIndex(of: id) ?? 0) + 1)
        }
        return relayDepleted(provider) ? .empty : nil
    }

    // For the wing with nobody left: of a tool's accounts, the one outside the relay that can be switched to and has
    // the most left of what it has least of; the first of equals.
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

// The wing that is open, so its queue row is outlined with it.
@MainActor final class RelayWing: ObservableObject {
    static let shared = RelayWing()
    @Published var open: String?
    // Preview renders and checks only: every wing drawn open.
    @Published var previewOpen = false
}

// The account the rules would switch Code to now, as 在用's wing (11-26, Gemini 方案 B). At rest it is a frosted
// sleeve with ▶ and its place, the account tucked in blurred, so it does not pull the eye from 在用. The pointer on
// it, or Tab, lifts the card out over the sleeve with its numbers and 提前换; nothing beside or below it moves.
struct RelayNextCard: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    static let width: CGFloat = 306
    @EnvironmentObject private var service: ServiceController
    @ObservedObject private var wing = RelayWing.shared
    let account: ManagedAccount
    let rank: Int
    let directory: AccountDirectory
    // A switch back the queue waits to make (12-01, Gemini 稿): ↺ instead of ▶, what it waits for, and why.
    var back: QueueStatus.SwitchBack? = nil
    // 在用's corner, which the wing closes on the right.
    var radius: CGFloat = 17
    // 提前换: what switching to it by hand does on this page.
    let switchNow: () -> Void
    @State private var hovering = false
    @State private var leaving: Task<Void, Never>?
    // Esc folds the card back while the keyboard is still on it.
    @State private var dismissed = false
    @FocusState private var focus: Part?

    private enum Part: Hashable { case wing, button }

    private var open: Bool { wing.previewOpen || ((hovering || focus != nil) && !dismissed) }

    var body: some View {
        let shape = UnevenRoundedRectangle(bottomTrailingRadius: radius, topTrailingRadius: radius, style: .continuous)
        sleeve
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            .background(shape.fill(Palette.slot))
            .overlay(shape.strokeBorder(Palette.ring, lineWidth: 1))
            .background(alignment: .bottom) { deck }
            .overlay { card }
            .contentShape(shape)
            .onHover(perform: hover)
            .focusable(interactions: .activate)
            .focused($focus, equals: .wing)
            .onKeyPress(.escape) {
                guard open else { return .ignored }
                dismissed = true
                return .handled
            }
            .onChange(of: focus) { dismissed = false }
            .onChange(of: open, initial: true) { _, now in mark(now) }
            .onChange(of: account.id) { mark(open) }
            .onDisappear { if wing.open == account.id { wing.open = nil } }
            .animation(reduceMotion ? nil : .snappy(duration: 0.18, extraBounce: 0), value: open)
    }

    private func mark(_ now: Bool) {
        if now { wing.open = account.id } else if wing.open == account.id { wing.open = nil }
    }

    // A short grace on the way out, so crossing the lifted card's edge or reaching 提前换 does not shut it.
    private func hover(_ inside: Bool) {
        leaving?.cancel()
        if inside {
            hovering = true
            dismissed = false
            return
        }
        leaving = Task {
            try? await Task.sleep(for: .milliseconds(75))
            if !Task.isCancelled { hovering = false }
        }
    }

    // At rest: the pointer and the place on top, the account blurred in a frosted sleeve below.
    private var sleeve: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                if let back {
                    BackBadge()
                    Text(Self.waiting(back).short).font(.system(size: 11, weight: .semibold)).monospacedDigit().foregroundStyle(Palette.deep)
                        .lineLimit(1)
                } else {
                    PointerBadge()
                }
                Spacer(minLength: 6)
                Text("第 \(rank) 位").font(.system(size: 11, weight: .semibold)).monospacedDigit().foregroundStyle(Palette.ink2)
                    .padding(.horizontal, 8).frame(height: 21)
                    .background(Palette.card.opacity(0.88), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(Palette.ring, lineWidth: 1))
            }
            .padding(.horizontal, 14).frame(height: 42)
            .opacity(open ? 0 : 1)
            ZStack(alignment: .top) {
                tucked.padding(.horizontal, 12).padding(.top, 2).padding(.bottom, -8)
                glass.padding(.top, 15).opacity(open ? 0.25 : 1)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            .clipShape(UnevenRoundedRectangle(bottomTrailingRadius: radius - 1, style: .continuous))
        }
        .accessibilityHidden(true)
    }

    private var tucked: some View {
        let shape = UnevenRoundedRectangle(topLeadingRadius: 12, topTrailingRadius: 12, style: .continuous)
        return VStack(alignment: .leading, spacing: 13) {
            identity(pip: false)
            quotas
        }
        .padding(.horizontal, 13).padding(.top, 15)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .blur(radius: 4.5)
        .background(shape.fill(Palette.card).shadow(color: .black.opacity(0.055), radius: 4, y: -2))
        .overlay(shape.strokeBorder(Palette.edge.opacity(0.85), lineWidth: 1))
        .allowsHitTesting(false)
    }

    private var glass: some View {
        let shape = UnevenRoundedRectangle(topLeadingRadius: 11, bottomTrailingRadius: radius - 1, topTrailingRadius: 11, style: .continuous)
        return shape
            .fill(LinearGradient(stops: [.init(color: Palette.card.opacity(0.36), location: 0),
                                         .init(color: Palette.panel.opacity(0.5), location: 0.44),
                                         .init(color: Palette.slot.opacity(0.74), location: 1)],
                                 startPoint: .top, endPoint: .bottom))
            .overlay(shape.fill(RadialGradient(colors: [Palette.card.opacity(0.5), Palette.card.opacity(0)],
                                               center: UnitPoint(x: 0.2, y: 0), startRadius: 0, endRadius: 170)))
            .overlay(alignment: .top) { Rectangle().fill(Palette.sheen).frame(height: 1).padding(.horizontal, 10) }
            .shadow(color: .black.opacity(0.055), radius: 5, y: -3)
    }

    // Lifted: who it is, its numbers and 提前换, over the sleeve.
    private var card: some View {
        let shape = RoundedRectangle(cornerRadius: 16, style: .continuous)
        return VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                if let back {
                    BackBadge(lit: true)
                    Text(Self.waiting(back).title).font(.system(size: 12, weight: .semibold)).monospacedDigit().foregroundStyle(Palette.deep)
                        .lineLimit(1)
                } else {
                    PointerBadge(lit: true)
                }
                Spacer(minLength: 6)
                if let plan = account.plan { Pill(plan.uppercased(), small: true) }
            }
            .padding(.horizontal, 14).frame(height: 42)
            .overlay(alignment: .bottom) { Rectangle().fill(Palette.divider).frame(height: 1) }
            if let back {
                // Why it goes back, as the service says it.
                Text(back.reason).font(.system(size: 11)).foregroundStyle(Palette.ink2)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 15).padding(.vertical, 8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Palette.wash.opacity(0.45))
                    .overlay(alignment: .bottom) { Rectangle().fill(Palette.divider).frame(height: 1) }
            }
            VStack(alignment: .leading, spacing: back == nil ? 15 : 11) {
                identity(pip: true)
                quotas
            }
            .padding(.horizontal, 15).padding(.top, back == nil ? 13 : 10).padding(.bottom, back == nil ? 12 : 8)
            Spacer(minLength: 0)
            HStack(spacing: 8) {
                let cards = directory.ag(account)?.cardCount ?? account.creditCount ?? 0
                Pill(cards > 0 ? "\(cards) 张重置卡" : "没有重置卡", small: true)
                Spacer(minLength: 6)
                Button(action: switchNow) {
                    HStack(spacing: 5) {
                        SkipAheadMark()
                        Text("提前换")
                    }
                }
                .buttonStyle(.pill(.soft))
                .disabled(service.accountBusy || directory.primaryAction(for: account) != .switchTo || directory.switchDisabled(for: account))
                .help(back == nil ? "现在就换到第 \(rank) 位 \(account.displayName)，不等见底" : "现在就换回 \(account.displayName)，不等了")
                .accessibilityLabel("提前换到 \(account.displayName)")
                .focused($focus, equals: .button)
            }
            .padding(.horizontal, 14).frame(height: 42)
            .overlay(alignment: .top) { Rectangle().fill(Palette.divider).frame(height: 1) }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(shape.fill(Palette.card).shadow(color: .black.opacity(0.13), radius: 16, y: 8))
        .overlay(shape.strokeBorder(Palette.brand.opacity(0.34), lineWidth: 1))
        .scaleEffect(open ? 1.016 : 0.97)
        .offset(y: open ? -5 : 4)
        .blur(radius: open ? 0 : 4)
        .opacity(open ? 1 : 0)
        .allowsHitTesting(open)
    }

    // What a switch back waits for: short on the sleeve, whole on the lifted card. Under an hour in minutes, from an
    // hour on the clock, as refill times are written (11-26).
    static func waiting(_ back: QueueStatus.SwitchBack, now: Date = Date()) -> (short: String, title: String) {
        switch back.waiting {
        case "stay":
            guard let at = back.at, let due = When.due(Date(timeIntervalSince1970: at), now: now) else { return ("马上", "马上换回") }
            return due.minutes ? ("\(due.time) 分钟", "\(due.time) 分钟后换回")
                : ([due.day, due.time].compactMap { $0 }.joined(separator: " "), due.text("换回"))
        case "codex_tasks": return ("等任务", "Codex 任务结束后换回")
        case "codex_blocked": return ("暂缓", "Codex 桌面现在换不了，能换时换回")
        case "reading": return ("等最新额度", "拿到最新额度后换回")
        default: return ("马上", "马上换回")
        }
    }

    private func identity(pip: Bool) -> some View {
        HStack(spacing: 9) {
            Seal(account.displayName, style: .standby, size: 28)
                .overlay(alignment: .bottomTrailing) {
                    // Its place rides on the seal once the card is out; the sleeve says it in words.
                    if pip {
                        Text("\(rank)").font(.system(size: 9.5, weight: .bold)).monospacedDigit().foregroundStyle(Palette.ink)
                            .frame(minWidth: 15, minHeight: 15).padding(.horizontal, rank > 9 ? 2 : 0)
                            .background(Palette.card, in: RoundedRectangle(cornerRadius: 4.5, style: .continuous))
                            .overlay(RoundedRectangle(cornerRadius: 4.5, style: .continuous).strokeBorder(Palette.edge, lineWidth: 1))
                            .shadow(color: .black.opacity(0.08), radius: 1, y: 1)
                            .offset(x: 4, y: 3)
                    }
                }
            VStack(alignment: .leading, spacing: 1) {
                HStack(spacing: 5) {
                    AccountText(name: account.displayName).font(.system(size: 13, weight: .semibold)).lineLimit(1)
                    CloudBadge(account: account, size: 11)
                }
                if pip, back?.sameOrg == false {
                    // Switching back across organisations starts the prompt cache over (Gemini 稿).
                    Text("不同 Team · 换过去要重建缓存").font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
                } else if !account.subtitle.isEmpty {
                    AccountText(account.subtitle).font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
                }
            }
        }
    }

    @ViewBuilder private var quotas: some View {
        if let week = account.weekSpent {
            Text(week.refill()).font(.system(size: 12)).foregroundStyle(Palette.attentionText)
        } else {
            HStack(alignment: .top, spacing: 14) {
                ForEach(Array(account.primaryWindows.prefix(2).enumerated()), id: \.offset) { _, window in
                    VStack(alignment: .leading, spacing: 5) {
                        HStack(alignment: .firstTextBaseline, spacing: 2) {
                            Text("\(window.remaining)").font(.system(size: 18, weight: .bold, design: .rounded)).monospacedDigit()
                            Text("%").font(.system(size: 11, weight: .semibold)).foregroundStyle(Palette.ink2)
                            Text(window.shortLabel).font(.system(size: 11)).foregroundStyle(Palette.ink3).padding(.leading, 3)
                        }
                        MiniBar(remaining: window.remaining)
                        Text(window.remaining >= 100 ? "未使用" : window.refill()).font(.system(size: 11)).monospacedDigit().foregroundStyle(Palette.ink3).lineLimit(1)
                            .help(window.refillHelp())
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }
    }

    // Two card edges under the wing: more accounts wait behind this one.
    private var deck: some View {
        let first = UnevenRoundedRectangle(bottomLeadingRadius: 11, bottomTrailingRadius: 11, style: .continuous)
        let second = UnevenRoundedRectangle(bottomLeadingRadius: 10, bottomTrailingRadius: 10, style: .continuous)
        return ZStack(alignment: .top) {
            second.fill(Palette.rail).overlay(second.strokeBorder(Palette.ring, lineWidth: 1))
                .frame(height: 7).padding(.horizontal, 24).offset(y: 4)
            first.fill(Palette.panel).overlay(first.strokeBorder(Palette.ring, lineWidth: 1))
                .frame(height: 7).padding(.horizontal, 12).offset(y: -2)
        }
        .frame(height: 11, alignment: .top)
        .offset(y: 11)
        .accessibilityHidden(true)
    }
}

// ↺ in the pointer's box: the queue waits to switch back to this account (12-01, Gemini 稿).
struct BackBadge: View {
    var lit = false

    var body: some View {
        Icon(.back, size: 12, color: Palette.brand, weight: 2)
            .frame(width: 24, height: 22)
            .background(lit ? Palette.wash : Palette.card, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(Palette.brand, lineWidth: 1.5))
            .help(Self.meaning)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Self.meaning)
    }

    static let meaning = "自动排序会把 Code 换回这个号"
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

// The service's sentence; one whose five hours are used up adds, in amber, when they are back.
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
                    Circle().fill(Palette.attention).frame(width: 5, height: 5)
                    Text("5 小时额度 \(due.text("回满"))").font(.system(size: 11, weight: .semibold)).foregroundStyle(Palette.attentionText)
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

// The open wing's account: its queue row is outlined with it, so the two read as one.
private struct RelayLinked: ViewModifier {
    @ObservedObject private var wing = RelayWing.shared
    let id: String?
    var radius: CGFloat = 12

    func body(content: Content) -> some View {
        content.overlay {
            if let id, wing.open == id {
                let shape = RoundedRectangle(cornerRadius: radius, style: .continuous)
                shape.strokeBorder(Palette.brand, lineWidth: 1.5)
                    .background(shape.stroke(Palette.brand.opacity(0.12), lineWidth: 3).padding(-1.5))
                    .allowsHitTesting(false)
            }
        }
    }
}

extension View {
    func relayLinked(_ id: String?) -> some View { modifier(RelayLinked(id: id)) }
}

// No account in the queue can take over: say so, when the first one is back, and the best one outside it.
struct RelayNoneCard: View {
    @EnvironmentObject private var service: ServiceController
    let directory: AccountDirectory
    let provider: String
    // Outside the relay, switchable and with the most left; the page knows how to switch to it.
    let spare: ManagedAccount?
    // 在用's corner, which the wing closes on the right.
    var radius: CGFloat = 17
    let switchTo: (ManagedAccount) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 7) {
                Icon(.alert, size: 14, color: Palette.attention)
                Text("队列里都见底了").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.attentionText)
            }
            if let first = earliest {
                // Which window it waits for: the 5-hour one of one account and the week of another read alike (11-28).
                AccountText("最早回满：\(first.account.displayName)，\(first.window.shortLabel)额度 \(first.window.refill())")
                    .font(.system(size: 11)).foregroundStyle(Palette.attentionInk)
                    .fixedSize(horizontal: false, vertical: true)
                    .help(first.window.refillHelp())
            }
            Spacer(minLength: 0)
            if let spare {
                HStack(spacing: 8) {
                    Seal(spare.displayName, style: .out, size: 22)
                    VStack(alignment: .leading, spacing: 1) {
                        AccountText(name: spare.displayName).font(.system(size: 12, weight: .semibold)).lineLimit(1)
                        Text("不参与 · 还剩 \(spare.lowestPrimary ?? 0)%").font(.system(size: 11)).foregroundStyle(Palette.ink3)
                    }
                    Spacer(minLength: 4)
                    Button("换上") { switchTo(spare) }
                        .buttonStyle(.pill(.onAttention))
                        .disabled(service.accountBusy || directory.switchDisabled(for: spare))
                }
                .padding(.horizontal, 10).padding(.vertical, 8)
                .background(Palette.card, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(Palette.attentionWash, in: UnevenRoundedRectangle(bottomTrailingRadius: radius, topTrailingRadius: radius, style: .continuous))
        .overlay(UnevenRoundedRectangle(bottomTrailingRadius: radius, topTrailingRadius: radius, style: .continuous)
            .strokeBorder(Palette.attentionDash.opacity(0.45), lineWidth: 1))
    }

    // The queue account that is back first: each waits for the last of its windows at or below its line.
    private var earliest: (account: ManagedAccount, window: AccountQuota)? {
        let ids = directory.relayRules(provider).filter(\.participate).map(\.id)
        return directory.accounts.filter { ids.contains($0.id) && !$0.native }
            .compactMap { account -> (ManagedAccount, Double, AccountQuota)? in
                guard let window = account.primaryWindows.filter({ $0.remaining <= (directory.notch(for: account) ?? 0) })
                        .max(by: { ($0.resetDate ?? .distantPast) < ($1.resetDate ?? .distantPast) }),
                      let date = window.resetDate else { return nil }
                return (account, date.timeIntervalSince1970, window)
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
        VStack(alignment: .leading, spacing: 9) {
            HStack(spacing: 9) {
                if stuck { Icon(.alert, size: 14, color: Palette.attention) } else { ProgressView().controlSize(.small) }
                AccountText((stuck ? "上次换号没确认完：" : "正在自动换号：") + "\(name(run.source)) → \(name(run.target))")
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
                            Text(task.label).font(.system(size: 11)).foregroundStyle(Palette.ink3)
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
