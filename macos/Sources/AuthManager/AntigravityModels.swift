import Foundation

// Antigravity 桌面 (v0.43): the service's `antigravity` snapshot. AuthBaton never sends Google anything with these
// sign-ins itself; every number here came through an official Antigravity server.
struct AntigravityStatus: Decodable, Equatable, Sendable {
    let looked: Bool
    let installed: Bool
    let desktopRunning: Bool
    // agy writes its old sign-in back when it renews, so nothing switches while it runs.
    let agyRunning: Bool
    let signedOut: Bool
    let unreadable: Bool
    let current: String?
    // The model group the relay, the queue's order and warm-up go by (Gemini); the others are only shown (12-08).
    let main: String
    // The desktop is signed in to an account AuthBaton has not saved; its email, or "" when unknown.
    let unknownLogin: String?
    let accounts: [AntigravityAccount]
    let relay: Relay
    let operation: Operation?
    let records: [Record]
    let busy: Bool
    let notice: String?
    // An external source's accounts no account here stands for: 只看, a sign-in not taken yet, or one this Mac has.
    var external: [ExternalRow]? = nil

    struct ExternalRow: Decodable, Equatable, Sendable, Identifiable {
        let key: String
        let source: String
        var sourceLabel: String? = nil
        let accountRef: String
        var email: String? = nil
        let label: String
        // view, or reset / switch while its sign-in is not here yet.
        let mode: String
        let status: String
        var manageUrl: String? = nil
        let trouble: Bool
        // The source's own latest reading of Gemini.
        var quota: Reading? = nil
        // This Mac has its own account of the same person: only that one is shown.
        let merged: Bool
        // Why the source did not give its sign-in.
        var error: String? = nil
        var id: String { key }

        struct Reading: Decodable, Equatable, Sendable {
            let observedAt: Double
            let windows: [Window]

            struct Window: Decodable, Equatable, Sendable {
                var name: String? = nil
                let remainingPercent: Double
                var resetsAt: Double? = nil
                var durationMinutes: Double? = nil
            }
        }
    }

    struct Relay: Decodable, Equatable, Sendable {
        let enabled: Bool
        let autoOrder: Bool
        let holdUntil: Double?
        // Participating accounts in the order the relay goes through them now.
        let queue: [String]
        // Where the rules would switch to now (ready, fresh, every group in use above its line).
        let next: String?
        // A switch would have nowhere to go now: every other account in the queue is at its line.
        var depleted: Bool? = nil
    }

    // The person's last action, kept until dismissed; a sign-in carries the page to open and, once done, the account.
    struct Operation: Decodable, Equatable, Sendable {
        let kind: String
        let account: String?
        let running: Bool
        let ok: Bool?
        let message: String?
        let loginUrl: String?
    }

    struct Record: Decodable, Equatable, Sendable {
        let at: Double
        let kind: String
        let account: String?
        let ok: Bool
        let message: String
    }
}

struct AntigravityAccount: Decodable, Equatable, Sendable, Identifiable {
    let id: String
    let email: String
    let name: String?
    // The name, or the email when none.
    let label: String
    let addedAt: Double
    let current: Bool
    let needsLogin: Bool
    let rule: Rule
    let latch: String?
    let quota: Quota?
    let quotaError: String?
    let warmup: Warmup
    // Kept in the personal cloud too; nil when only this Mac has it.
    var cloud: Cloud? = nil
    // An external source's account set to 可用重置卡 or 可换上本机: its whole sign-in is kept here (12-09).
    var external: External? = nil

    struct External: Decodable, Equatable, Sendable {
        let key: String
        let source: String
        let accountRef: String
        // "reset" or "switch".
        let mode: String
        var sourceLabel: String? = nil
        // ready, needs_reauthorization or disabled as the source says; gone once it no longer lists it.
        let status: String
        var manageUrl: String? = nil
        let trouble: Bool
    }

    // The cloud only keeps the sign-in: every Mac's Antigravity renews its own copy.
    struct Cloud: Decodable, Equatable, Sendable {
        let id: String
        // "this": sent up from this Mac; "other": came from another Mac.
        let origin: String
    }

    struct Rule: Codable, Equatable, Sendable {
        var participate: Bool
        var order: CodexStrategyOrder
        var below: Int
    }

    struct Quota: Decodable, Equatable, Sendable {
        let checkedAt: Double
        let groups: [Group]
        let resets: [Card]
    }

    struct Group: Decodable, Equatable, Sendable, Identifiable {
        let key: String
        let name: String
        let models: [String]
        let windows: [Window]
        var id: String { key }
    }

    struct Window: Decodable, Equatable, Sendable {
        let id: String
        // five, week or other.
        let span: String
        let remaining: Double
        let resetsAt: Double?
        // Does not apply now: the five hours while the week is spent.
        let disabled: Bool
    }

    // Banked resets: one kind, how many, until when, and the windows it fills.
    struct Card: Decodable, Equatable, Sendable, Identifiable {
        let id: String
        let label: String
        let count: Int
        let expiresAt: Double?
        let claimable: Bool
        let ineligible: String?
        let buckets: [String]
    }

    struct Warmup: Decodable, Equatable, Sendable {
        // off, hour or auto.
        let mode: String
        let hour: Int
        let next: Double?
        let explain: String?
        let last: Last?

        struct Last: Decodable, Equatable, Sendable {
            let at: Double?
            let ok: Bool?
            let message: String?
        }
    }
}

extension AntigravityAccount.Group {
    var five: AntigravityAccount.Window? { windows.first { $0.span == "five" } }
    var week: AntigravityAccount.Window? { windows.first { $0.span == "week" } }
    var live: [AntigravityAccount.Window] { windows.filter { !$0.disabled } }

    // Google names the groups in English; the two seen so far get Chinese names, short ones where room is tight.
    var title: String { known?.title ?? name }
    var short: String { known?.short ?? name }

    private var known: (title: String, short: String)? {
        let lower = name.lowercased()
        if key == "gemini" || (lower.contains("gemini") && !lower.contains("claude")) { return ("Gemini 模型", "Gemini") }
        if key == "3p" || lower.contains("claude") || lower.contains("gpt") { return ("Claude 与 GPT 模型", "Claude/GPT") }
        return nil
    }
}

extension AntigravityAccount.Window {
    // Whole percent left, rounded down as the shared cards round. Anything still left reads as 1, never 0: the shared
    // cards take a week at 0 for used up and leave the 5 小时 window out, and Google still serves a week at 0.4%.
    var percent: Int { remaining <= 0 ? 0 : max(1, Int(remaining.rounded(.down))) }

    // The window as the shared cards and rows read one: 5 小时 and 7 天, as Claude's are named.
    func quota(kind: String? = nil) -> AccountQuota? {
        guard span == "five" || span == "week" else { return nil }
        return AccountQuota(label: span == "five" ? "5 小时窗口" : "7 天窗口", usedPercent: Double(100 - percent), resetsAt: resetsAt, resetsAtIso: nil,
                            scope: nil, kind: kind, expires: nil)
    }
}

extension AntigravityAccount {
    var groups: [Group] { quota?.groups ?? [] }

    var cards: [Card] { quota?.resets ?? [] }
    var cardCount: Int { cards.reduce(0) { $0 + $1.count } }
    var usableCards: [Card] { cards.filter { $0.claimable && $0.count > 0 } }
    var soonestExpiry: Double? { usableCards.compactMap(\.expiresAt).min() }

    // 每天 9 点 / 自动 / 关, for the warm-up chip.
    var warmupTitle: String {
        switch warmup.mode {
        case "auto": "预热 · 自动"
        case "hour": "预热 · 每天 \(warmup.hour) 点"
        default: "预热 · 关"
        }
    }
}

extension AntigravityStatus {
    func account(_ id: String?) -> AntigravityAccount? { id.flatMap { id in accounts.first { $0.id == id } } }
    var currentAccount: AntigravityAccount? { account(current) }

    // Gemini's group on an account, and the ones beside it.
    func gemini(_ account: AntigravityAccount) -> AntigravityAccount.Group? { account.groups.first { $0.key == main } }
    func others(_ account: AntigravityAccount) -> [AntigravityAccount.Group] { account.groups.filter { $0.key != main } }

    // What is left of Gemini, least first of its windows: the number the sidebar, the menu bar and a switch show.
    func lowest(_ account: AntigravityAccount) -> Int? { gemini(account)?.live.map(\.percent).min() }
    var lowest: Int? { currentAccount.flatMap(lowest) }

    // Only Gemini's five hours are warmed.
    func canWarm(_ account: AntigravityAccount) -> Bool { gemini(account)?.five != nil }

    // Nothing switches while agy runs, while another Antigravity job runs, or while the desktop's sign-in is unread.
    var canSwitch: Bool { !agyRunning && operation?.running != true }
    var running: Bool { operation?.running == true }

    var checkedAt: Double? { accounts.compactMap { $0.quota?.checkedAt }.max() }
    var loginsToRedo: [AntigravityAccount] { accounts.filter(\.needsLogin) }

    // Which card fills which window, in words: "Gemini 7 天", "所有额度".
    func fills(_ card: AntigravityAccount.Card, of account: AntigravityAccount) -> [String] {
        guard !card.buckets.isEmpty else { return ["所有额度"] }
        var names: [String] = []
        for bucket in card.buckets {
            guard let group = account.groups.first(where: { $0.windows.contains { $0.id == bucket } }),
                  let window = group.windows.first(where: { $0.id == bucket }) else { continue }
            let name = "\(group.short) \(window.span == "five" ? "5 小时" : window.span == "week" ? "7 天" : "额度")"
            if !names.contains(name) { names.append(name) }
        }
        return names.isEmpty ? card.buckets : names
    }
}

// MARK: As the Codex and Claude pages read an account

extension AntigravityStatus {
    // An account as the shared cards and rows read one: Gemini's five hours and week are its quota (a window Google
    // pauses, the five hours while the week is spent, is left out); the other groups are not in it. Nothing the
    // service decides is worked out here.
    func managed(_ account: AntigravityAccount) -> ManagedAccount {
        var managed = own(account)
        // A source's: its tag and mode on the shared rows. This Mac's copy renews itself, so a source that wants a new
        // sign-in does not stop it here.
        if let x = account.external {
            managed.external = AccountExternal(source: x.source, sourceLabel: x.sourceLabel, accountRef: x.accountRef, mode: x.mode,
                                               joined: x.mode == "switch" && account.rule.participate, quotaReadable: true,
                                               status: x.status == "needs_reauthorization" ? "ready" : x.status,
                                               sourceState: x.trouble ? "error" : "connected", manageUrl: x.manageUrl)
        }
        return managed
    }

    // An external source's account no account here stands for, with the source's reading of Gemini as its numbers.
    func managed(_ row: ExternalRow) -> ManagedAccount {
        let windows = (row.quota?.windows ?? []).compactMap { w -> AccountQuota? in
            let span = w.durationMinutes == 300 ? "five" : w.durationMinutes == 10080 ? "week" : "other"
            return AntigravityAccount.Window(id: w.name ?? span, span: span, remaining: w.remainingPercent, resetsAt: w.resetsAt, disabled: false).quota()
        }.sorted { $0.label < $1.label }
        let usage = QuotaStatus(state: row.quota == nil ? "unavailable" : "ready", message: "", windows: windows, checkedAt: row.quota?.observedAt,
                                attemptedAt: nil, nextUpdate: 0, refreshing: false, resetCredits: nil, claudeResets: nil)
        var managed = ManagedAccount(
            id: row.key, provider: "antigravity", label: row.label, identity: row.email, plan: nil, expiresAt: nil, refreshExpiresAt: nil,
            native: false, automatic: false, state: "external",
            message: row.mode == "view" ? "额度是 \(row.sourceLabel ?? "来源") 读的" : "正在从 \(row.sourceLabel ?? "来源") 领取登录…",
            staged: nil, lastLocal: nil, lastOnline: nil, lastRefresh: nil, nextCheck: 0, quota: windows, usage: usage, reset: nil,
            renewalMode: nil, loginNotice: nil, checkStatus: nil, checkOnline: nil, warmup: nil)
        managed.external = AccountExternal(source: row.source, sourceLabel: row.sourceLabel, accountRef: row.accountRef, mode: row.mode,
                                           joined: false, quotaReadable: row.error == nil, status: row.status,
                                           sourceState: row.trouble ? "error" : "connected", manageUrl: row.manageUrl,
                                           reason: row.error.map { "没能领到登录：\($0)" })
        return managed
    }

    // The sources as the page's external groups read them: each one's accounts this Mac already has are its merged ones.
    func sources(_ external: ExternalStatus?) -> ExternalStatus? {
        guard var external else { return nil }
        external.sources = external.sources?.map { source in
            var source = source
            source.merged = (self.external ?? []).filter { $0.merged && $0.source == source.id }
                .map { ExternalSource.Merged(provider: "antigravity", email: $0.email) }
            return source
        }
        return external
    }

    private func own(_ account: AntigravityAccount) -> ManagedAccount {
        let windows = (gemini(account)?.live ?? []).sorted { $0.span == "five" && $1.span != "five" }.compactMap { $0.quota() }
        let refreshing = operation.map { $0.running && $0.kind == "refresh" && ($0.account == nil || $0.account == account.id) } ?? false
        // Never read yet but being read now: 正在查额度 rather than 还没查额度.
        let usage = account.quota.map {
            QuotaStatus(state: "ready", message: "", windows: windows, checkedAt: $0.checkedAt, attemptedAt: nil, nextUpdate: 0,
                        refreshing: refreshing, resetCredits: nil, claudeResets: nil)
        } ?? (refreshing ? QuotaStatus(state: "pending", message: "", windows: [], checkedAt: nil, attemptedAt: nil, nextUpdate: 0,
                                       refreshing: true, resetCredits: nil, claudeResets: nil) : nil)
        return ManagedAccount(
            id: account.id, provider: "antigravity", label: account.label, identity: account.email, plan: nil, expiresAt: nil,
            refreshExpiresAt: nil, native: account.current, automatic: false,
            // A sign-in Google no longer takes asks for a new one; a reading that failed is tried again on its own.
            state: account.needsLogin ? "reauth" : account.quotaError != nil ? "retry" : "healthy",
            message: account.needsLogin ? "Google 不再接受这个账号的登录，重新登录前不能换上，也不参与接力。" : account.quotaError ?? "",
            staged: nil, lastLocal: nil, lastOnline: nil, lastRefresh: nil, nextCheck: 0, quota: windows, usage: usage, reset: nil,
            renewalMode: nil, loginNotice: nil, checkStatus: nil, checkOnline: nil, warmup: nil,
            // "synced", not "cloud": nothing renews it there, and nothing the cards say about cloud renewal applies.
            cloud: account.cloud.map {
                AccountCloud(id: $0.id, maintainer: "synced", origin: $0.origin,
                             fresh: $0.origin == "other" && !account.rule.participate && !account.current)
            })
    }

    // This snapshot as the relay's shared views read a tool (CodexStage, CodexRelayDeck, CodexDrawer): its accounts,
    // and their rules in the order the relay goes through them now, then the accounts that sit out. Its switch, its
    // order and its next account stay in `antigravity`, where AccountDirectory's relay readings look for them.
    var directory: AccountDirectory {
        let order = relay.queue + accounts.map(\.id).filter { !relay.queue.contains($0) }
        let rules = order.compactMap { account($0) }.map {
            CodexStrategyConfig.Rule(id: $0.id, order: $0.rule.order, participate: $0.rule.participate, below: $0.rule.below)
        }
        let strategy = CodexStrategyStatus(config: CodexStrategyConfig(accounts: rules, tool: "antigravity"), phase: nil, busy: running,
                                           message: "", lastAt: nil, run: nil)
        let rows = (external ?? []).filter { !$0.merged }.map { managed($0) }
        return AccountDirectory(accounts: accounts.map { managed($0) } + rows, busy: running, checksBlocked: nil, recoveryNeeded: false, notice: nil,
                                maintenanceRunning: true, desktop: nil, strategy: strategy, antigravity: self)
    }

    // The rules a change left, sent the way the service takes them: each account's rule that differs, then the order.
    // Every account is in `config`, as `directory` lists them.
    func changes(to config: CodexStrategyConfig) -> (rules: [(id: String, rule: AntigravityAccount.Rule)], order: [String]?) {
        let rules = config.accounts.compactMap { rule -> (id: String, rule: AntigravityAccount.Rule)? in
            let next = AntigravityAccount.Rule(participate: rule.participate, order: rule.order, below: rule.below)
            return account(rule.id)?.rule == next ? nil : (rule.id, next)
        }
        let order = config.accounts.map(\.id)
        return (rules, order == directory.strategy?.config.accounts.map(\.id) ? nil : order)
    }
}
