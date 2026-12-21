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
        var percent: Int { Int(ceil(min(100, max(0, remaining)))) }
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
