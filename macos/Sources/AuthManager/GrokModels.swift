import Foundation

// Grok Build: the service's `grok` snapshot. The official CLI renews an account kept on this Mac, which the plain
// `grok` uses; the personal cloud renews one moved there, which a directory of its own (~/.grok-authbaton) uses.
struct GrokRequest: Encodable, Sendable {
    let action: String
    var account: String? = nil
    var enabled: Bool? = nil
    var confirm: Bool? = nil
    // For a switch: the account in use when it was confirmed, and that open windows were named there.
    var expected: String? = nil
    var live: Bool? = nil
}

struct GrokStatus: Decodable, Equatable, Sendable {
    let installed: Bool
    let busy: Bool
    let cli: String?
    let version: String?
    // ~/.grok, its clients when they share one leader, and whether the CLI starts with one.
    let dir: String
    let windows: Int?
    let leader: Bool?
    // AuthBaton wrote that setting and can put back what was there.
    let edited: Bool
    // Another sign-in helper or a key of the person's own is set up there: AuthBaton leaves it alone.
    let managed: Bool
    // Who ~/.grok is signed in as, as last looked at, and when.
    let login: String?
    let team: String?
    let checked: Double
    // The separate directory: its open windows and how its sign-in stands.
    let boundWindows: Int?
    let helper: String?
    let paired: Bool
    let accounts: [Account]
    let transfer: Transfer?
    let review: Review?
    let records: [Record]
    let message: String?
    let userCode: String?

    struct Account: Decodable, Equatable, Sendable, Identifiable {
        let id: String
        let label: String
        let team: String
        let expires: Double?
        let quota: Reading?
        let error: String?
        // xAI no longer takes the login this Mac keeps.
        let reauth: Bool
        // In use by the plain `grok`, or by the separate directory.
        let active: Bool
        let bound: Bool
        // Nil for an account this Mac renews.
        let cloud: Cloud?
    }
    struct Cloud: Decodable, Equatable, Sendable {
        let id: String
        // Moved there from this Mac, which can take it back.
        let here: Bool
        let state: String?
        let error: String?
        let usedBy: [AccountCloud.Use]
        let lastRefresh: Double?
        let expiresAt: Double?
    }
    struct Reading: Decodable, Equatable, Sendable {
        let remaining: Double
        let checked: Double
        let end: Double
        // 周 or 月.
        let period: String
        // Cents.
        let prepaid: Int?
        let used: Int?
        let cap: Int?
        var percent: Int { Int(min(100, max(0, remaining)).rounded(.up)) }
    }
    struct Transfer: Decodable, Equatable, Sendable {
        let account: String?
        let direction: String
        let running: Bool
        let error: String?
    }
    // A new sign-in waiting to be confirmed.
    struct Review: Decodable, Equatable, Sendable {
        let id: String
        let label: String
        let team: String?
    }
    struct Record: Decodable, Equatable, Sendable {
        let time: Double
        let message: String
        let ok: Bool
    }
}

extension GrokStatus {
    func account(_ id: String?) -> Account? { id.flatMap { id in accounts.first { $0.id == id } } }
    var active: Account? { accounts.first(where: \.active) }
    var bound: Account? { accounts.first(where: \.bound) }
    // The one the sidebar and the menu bar show: what the plain `grok` uses first.
    var current: Account? { active ?? bound }
    var checkedAt: Double? { accounts.compactMap { $0.quota?.checked }.max() }
    // ~/.grok is signed in, but to no account here.
    var unsaved: String? { active == nil && !managed ? login : nil }
}

// MARK: As the shared cards and rows read an account

extension GrokStatus {
    func managed(_ account: Account) -> ManagedAccount {
        let (state, message) = condition(account)
        let window = account.quota.map {
            AccountQuota(label: $0.period == "周" ? "7 天窗口" : "月窗口", usedPercent: Double(100 - $0.percent), resetsAt: $0.end,
                         resetsAtIso: nil, scope: nil, kind: nil, expires: nil)
        }
        let usage = QuotaStatus(state: state == "healthy" && ready(account) ? "ready" : "retry", message: "", windows: window.map { [$0] } ?? [],
                                checkedAt: account.quota?.checked, refreshing: false, resetCredits: nil, claudeResets: nil)
        return ManagedAccount(
            id: account.id, provider: "grokbuild", label: account.label, identity: account.team, plan: nil, expiresAt: account.expires,
            refreshExpiresAt: nil, native: account.active || account.bound, automatic: false, state: state, message: message,
            staged: nil, lastLocal: nil, lastOnline: nil, lastRefresh: nil, nextCheck: 0,
            usage: account.quota == nil && account.error == nil ? nil : usage, reset: nil,
            renewalMode: nil, loginNotice: nil, checkStatus: nil, checkOnline: nil, warmup: nil, cloud: cloud(account))
    }

    private func ready(_ account: Account) -> Bool { account.cloud.map { $0.state == "ready" } ?? true }

    private func condition(_ account: Account) -> (String, String) {
        if account.reauth { return ("reauth", "xAI 不再接受这个登录，重新登录前不能使用。") }
        // The cloud tries again on its own. Once the last access ran out, nothing works until it gets through.
        if let cloud = account.cloud, ["uncertain", "verification_pending"].contains(cloud.state),
           let until = cloud.expiresAt, until <= DisplayClock.now.timeIntervalSince1970 {
            return ("attention", "登录已过期。" + (cloud.error ?? "云端稍后自动重试。") + "也可以现在重新登录。")
        }
        return account.error.map { ("retry", $0) } ?? ("healthy", "")
    }

    private func cloud(_ account: Account) -> AccountCloud? {
        let move = transfer.flatMap { $0.account == account.id ? AccountCloud.Transfer(direction: $0.direction, running: $0.running, error: $0.error) : nil }
        guard let cloud = account.cloud else {
            return move.map { AccountCloud(id: nil, maintainer: "local", origin: "this", transfer: $0) }
        }
        return AccountCloud(id: cloud.id, maintainer: "cloud", origin: cloud.here ? "this" : "other", transfer: move, state: cloud.state,
                            error: cloud.error, usedBy: cloud.usedBy, lastRefresh: cloud.lastRefresh, accessExpiresAt: cloud.expiresAt)
    }

    // This snapshot as the shared views read a tool. Grok has no relay, so there are no rules in it.
    var directory: AccountDirectory {
        AccountDirectory(accounts: accounts.map { managed($0) }, busy: busy, checksBlocked: nil, recoveryNeeded: false, notice: nil,
                         maintenanceRunning: true, desktop: nil, grok: self)
    }
}

extension ServiceController {
    func grok(_ request: GrokRequest) async {
        await accountOperation("accounts.grok", params: LoginParams(grok: request))
    }
}
