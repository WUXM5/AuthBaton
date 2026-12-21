import CryptoKit
import Foundation

struct GrokRequest: Encodable, Sendable {
    let action: String
    var account: String?
    var enabled: Bool?
    var confirm: Bool?
    var number: Int?
    var ids: [String]?
    var expected: String?
}

struct GrokStatus: Decodable, Equatable, Sendable {
    struct Reading: Decodable, Equatable, Sendable {
        let remaining: Double
        let checked: Double
        let end: Double
        let period: String
        let prepaid: Int?
        let used: Int?
        let cap: Int?
        var fresh: Reading? {
            let now = Date().timeIntervalSince1970
            return end > now && now >= checked && now - checked < 600 ? self : nil
        }
        var prepaidBalance: Int? {
            guard let prepaid, prepaid > 0 else { return nil }
            return prepaid
        }
        var percent: Int { Int(ceil(min(100, max(0, remaining)))) }
    }
    struct DashboardIdentity: Decodable, Equatable, Sendable {
        let subject, owner: String
    }
    struct Account: Decodable, Equatable, Sendable, Identifiable {
        let id: String
        let label: String
        let team: String
        let quota: Reading?
        let expires: Double?
        let error: String?
        let participate: Bool
        let eligible: Bool
        let slack: Double?
        let dashboard: DashboardIdentity?
        let cloudRenewal: Bool?
        var cloud: Bool { cloudRenewal != nil }
        var renewalText: String {
            guard let cloudRenewal else { return "官方 CLI 续期" }
            return cloudRenewal ? "云端续期" : "已暂停续期"
        }
        var usable: Reading? { error == nil ? quota?.fresh : nil }
    }
    struct Review: Decodable, Equatable, Sendable {
        let id, label: String
        let team: String?
    }
    let review: Review?
    struct Pending: Decodable, Equatable, Sendable {
        let target: String
        let at: Double
        let auto: Bool
    }
    struct Record: Decodable, Equatable, Sendable {
        let time: Double
        let group: Int
        let message: String
        let ok: Bool
    }
    struct Device: Decodable, Equatable, Sendable, Identifiable {
        let id, label: String
        let pending, permitted: Bool
        let last: Double?
    }
    struct CloudRow: Decodable, Equatable, Sendable, Identifiable {
        let id, label, state: String
        let creator, granted, requested, automatic: Bool
        let devices: [Device]?
        let expires, lastUsed: Double?
        let quota: Reading?
        let error: String?
        var usable: Reading? { granted && state == "ready" && error == nil ? quota?.fresh : nil }
        var status: String {
            if state == "directory" { return "仅同步目录" }
            if state == "verifying" || state == "rotating" { return "正在核对续期" }
            if state == "uncertain" { return "需要重新授权" }
            if state == "importing" || state == "exporting" { return "正在交接" }
            if !granted { return requested ? "等待批准" : "仅同步目录" }
            return automatic ? "云端续期" : "已暂停续期"
        }
    }
    struct External: Decodable, Equatable, Sendable, Identifiable {
        let id, label, source: String
        let sourceId: String?
        let allowed, granted, joined: Bool
        let checked, remaining, reset: Double?
    }
    struct Remote: Decodable, Equatable, Sendable {
        let paired, enabled, custody, transfer: Bool
        let rows: [CloudRow]
        let external: [External]
        let sources: Int
        let binding: String?
        let leaseStatus: String?
        var renewingCount: Int {
            guard paired, enabled, custody else { return 0 }
            return rows.filter { $0.automatic && ["ready", "verifying", "rotating"].contains($0.state) }.count
        }
    }
    let installed, busy, edited, managed, smart, automatic: Bool
    let accounts: [Account]
    let cli, version, login, team, active, message, userCode: String?
    let group, limit: Int
    let hold, checked: Double
    let dir: String
    let windows: Int?
    let leader: Bool?
    let records: [Record]
    let remote: Remote
    let pending: Pending?
    let next: String?
    var groupName: String { group == 0 ? "默认组" : "独立组" }
    var bound: Bool { group == 1 && remote.binding != nil }
    var needsStartupOffer: Bool { !bound && leader != true && current != nil && !managed }
    var current: Account? { accounts.first { $0.id == active } }
    // The service knows which accounts actually have independent, included
    // quota. A pending manual switch remains actionable with automation off.
    var target: Account? {
        guard let id = pending?.target ?? (automatic ? next : nil) else { return nil }
        return accounts.first { $0.id == id }
    }
    var relayOrder: QueueStatus {
        QueueStatus(on: smart, holdUntil: smart && hold > Date().timeIntervalSince1970 ? hold : nil, accounts: [])
    }
    func notch(_ account: Account) -> Int? { automatic && account.participate ? limit : nil }

    // Read-only presentation for the shared quota cards and relay strip.
    // Grok actions still go through accounts.grok and its group confirmation.
    func managed(_ account: Account) -> ManagedAccount {
        let usage = account.usable.map { q in
            let window = AccountQuota(label: q.period + "额度", usedPercent: Double(100 - q.percent), resetsAt: q.end,
                                      resetsAtIso: nil, scope: nil, kind: nil, expires: nil)
            return QuotaStatus(state: "ready", message: "", windows: [window], checkedAt: q.checked,
                               refreshing: false, resetCredits: nil, claudeResets: nil)
        }
        let cloud = account.cloudRenewal.map { automatic in
            AccountCloud(id: account.id, maintainer: "cloud", origin: remote.rows.first(where: { $0.id == account.id })?.creator == true ? "this" : "other",
                         state: automatic ? "ready" : "paused", accessExpiresAt: account.expires)
        }
        return ManagedAccount(
            id: account.id, provider: "grokbuild", label: account.label, identity: account.team, plan: nil, expiresAt: account.expires,
            refreshExpiresAt: nil, native: account.id == active, automatic: false,
            state: account.error == nil ? "healthy" : "retry", message: account.error ?? "",
            staged: nil, lastLocal: nil, lastOnline: nil, lastRefresh: nil, nextCheck: 0, usage: usage, reset: nil,
            renewalMode: nil, loginNotice: nil, checkStatus: nil, checkOnline: nil, warmup: nil, cloud: cloud)
    }
    var connection: String {
        if let windows { return "Leader 已连接 · \(windows) 个客户端" }
        return leader == true ? "下次启动时检查连接" : "尚未连接 Leader"
    }
}

extension ServiceController {
    func grok(_ request: GrokRequest) async {
        await accountOperation("accounts.grok", params: LoginParams(grok: request))
    }
}

// The web dashboard's weekly included budget is separate from CLI costs,
// prepaid top-ups and the monthly pay-as-you-go limit. All amounts are cents.
struct GrokWeek: Equatable, Sendable {
    let used: Int
    let budget: Int
    var remaining: Int { max(0, budget - used) }

    struct Request: Equatable, Sendable, Identifiable {
        let identity: GrokStatus.DashboardIdentity
        let account: String
        let end, checked, remaining: Double
        var id: String { identity.owner }

        init?(_ row: GrokStatus.Account) {
            guard let identity = row.dashboard, let q = row.usable, q.period == "周" else { return nil }
            self.identity = identity
            account = row.id
            end = q.end
            checked = q.checked
            remaining = q.remaining
        }
    }

    enum Failure: String, Error {
        case login = "请在 Grok 网页登录并打开用量页，再核对账号。"
        case account = "网页登录与当前 Grok 账号不符，请切换网页账号。"
        case team = "网页所选团队已变化，请重新连接并核对团队。"
        case unavailable = "网页暂未提供周额度金额，仍显示套餐百分比。"
        case period = "网页和 CLI 的额度周期或读数不一致，暂不显示金额。"
    }

    static func digest(_ text: String) -> String {
        SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    static func verify(_ data: Data, for request: Request) throws {
        struct Profile: Decodable {
            struct Session: Decodable { let userId: String }
            let session: Session
        }
        guard let user = try? JSONDecoder().decode(Profile.self, from: data).session.userId,
              !user.isEmpty else { throw Failure.login }
        guard digest(user) == request.identity.subject else { throw Failure.account }
    }

    static func read(_ data: Data, for request: Request, now: Double = Date().timeIntervalSince1970) throws -> Self {
        struct Reply: Decodable {
            struct Week: Decodable {
                let usedCents, budgetCents: Int
                let resetsAt: String
            }
            let availability: String
            let weeklyIncludedUsage: Week
        }
        guard let reply = try? JSONDecoder().decode(Reply.self, from: data),
              reply.availability == "available" else { throw Failure.unavailable }
        let w = reply.weeklyIncludedUsage
        guard w.usedCents >= 0, w.budgetCents > 0 else { throw Failure.unavailable }
        let end = (try? Date(w.resetsAt, strategy: .iso8601))
            ?? (try? Date(w.resetsAt, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true)))
        let week = Self(used: w.usedCents, budget: w.budgetCents)
        // The CLI rounds its percentage and stores whole seconds. Never
        // splice another period or a lagging dashboard into the active card.
        let percent = 100 * Double(week.remaining) / Double(week.budget)
        guard let end, floor(end.timeIntervalSince1970) == request.end,
              request.end > now, request.checked <= now, now - request.checked < 600,
              abs(request.remaining - percent) < 1 else { throw Failure.period }
        return week
    }
}
