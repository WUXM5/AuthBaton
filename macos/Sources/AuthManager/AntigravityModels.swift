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
    // The desktop is signed in to an account AuthBaton has not saved; its email, or "" when unknown.
    let unknownLogin: String?
    let accounts: [AntigravityAccount]
    let relay: Relay
    let operation: Operation?
    let records: [Record]
    let busy: Bool
    let notice: String?

    struct Relay: Decodable, Equatable, Sendable {
        let enabled: Bool
        let autoOrder: Bool
        let holdUntil: Double?
        // Participating accounts in the order the relay goes through them now.
        let queue: [String]
        // Where the rules would switch to now (ready, fresh, every group in use above its line).
        let next: String?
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
    // Model groups this account used in the last 2 hours: only they count for 见底.
    let inUse: [String]
    let quotaError: String?
    let warmup: Warmup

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
    var least: Double? { live.map(\.remaining).min() }

    // Google names the groups in English; the two seen so far get Chinese names, short ones for the queue.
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
    var percent: Int { Int(remaining.rounded()) }
    var spanLabel: String { span == "five" ? "5 小时" : span == "week" ? "周额度" : "额度" }
}

extension AntigravityAccount {
    var groups: [Group] { quota?.groups ?? [] }

    // The groups that count for 见底: those used lately, or all of them when none was.
    var watched: [Group] {
        let used = groups.filter { inUse.contains($0.key) }
        return used.isEmpty ? groups : used
    }

    // The number the sidebar and the menu bar show.
    var lowest: Int? { watched.compactMap(\.least).min().map { Int($0.rounded()) } }

    func low(_ group: Group) -> Bool { group.live.contains { $0.remaining <= Double(rule.below) } }

    var cards: [Card] { quota?.resets ?? [] }
    var cardCount: Int { cards.reduce(0) { $0 + $1.count } }
    var usableCards: [Card] { cards.filter { $0.claimable && $0.count > 0 } }
    var soonestExpiry: Double? { usableCards.compactMap(\.expiresAt).min() }
    var canWarm: Bool { groups.contains { $0.five != nil } }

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

    // The relay's queue; an account that has to sign in again sits in the drawer instead.
    var queued: [AntigravityAccount] { relay.queue.compactMap { account($0) }.filter { !$0.needsLogin } }
    var apart: [AntigravityAccount] { accounts.filter { !$0.rule.participate || $0.needsLogin } }
    func rank(_ id: String) -> Int? { queued.firstIndex { $0.id == id }.map { $0 + 1 } }

    // Nothing switches while agy runs, while another Antigravity job runs, or while the desktop's sign-in is unread.
    var canSwitch: Bool { !agyRunning && operation?.running != true }
    var running: Bool { operation?.running == true }

    // The groups the account in use needs from whoever takes over.
    var needed: [String] { currentAccount?.watched.map(\.key) ?? [] }

    // The groups that matter for this account: its own in use, or for another, the ones the account in use needs.
    private func concern(_ account: AntigravityAccount) -> [String] {
        account.current || needed.isEmpty ? account.watched.map(\.key) : needed
    }

    // Of those, the ones at the account's line: 已见底.
    func lowGroups(_ account: AntigravityAccount) -> [String] {
        concern(account).filter { key in account.groups.first { $0.key == key }.map(account.low) ?? false }
    }

    // The ones its plan does not have (once read): the relay skips it, as it cannot take over every group in use.
    func missing(_ account: AntigravityAccount) -> [AntigravityAccount.Group] {
        guard !account.current, account.quota != nil, let current = currentAccount else { return [] }
        return current.watched.filter { group in !account.groups.contains { $0.key == group.key } }
    }

    var checkedAt: Double? { accounts.compactMap { $0.quota?.checkedAt }.max() }
    var loginsToRedo: [AntigravityAccount] { accounts.filter(\.needsLogin) }

    // Which card fills which window, in words: "Gemini 周额度", "所有额度".
    func fills(_ card: AntigravityAccount.Card, of account: AntigravityAccount) -> [String] {
        guard !card.buckets.isEmpty else { return ["所有额度"] }
        var names: [String] = []
        for bucket in card.buckets {
            guard let group = account.groups.first(where: { $0.windows.contains { $0.id == bucket } }),
                  let window = group.windows.first(where: { $0.id == bucket }) else { continue }
            let name = "\(group.short) \(window.spanLabel)"
            if !names.contains(name) { names.append(name) }
        }
        return names.isEmpty ? card.buckets : names
    }
}
