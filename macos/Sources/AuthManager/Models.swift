import Combine
import Foundation
import Observation

struct ProviderStatus: Decodable, Equatable, Identifiable, Sendable {
    let id: String
    let name: String
    let state: String
    let authKind: String
    let summary: String
    let source: String
    let expiresAt: Double?

    // pi takes its Codex login from AuthBaton only through the AuthBaton plugin; with its own sign-in it
    // does not follow the account in use.
    var viaAuthBaton: Bool { authKind == "AuthBaton 本机服务" }

    var stateLabel: String {
        switch state {
        case "configured": "已配置"
        case "expired": "已到期"
        case "missing": "未配置"
        case "unavailable": "未安装"
        default: "需检查"
        }
    }
}

struct Snapshot: Decodable, Equatable, Sendable {
    let checkedAt: Double
    let serviceVersion: String
    let providers: [ProviderStatus]
    let verification: String

    // Whether pi's new tasks follow the Codex account in use.
    var piFollows: Bool { providers.contains { $0.id == "pi" && $0.state == "configured" && $0.viaAuthBaton } }
}

struct RPCRequest: Encodable {
    let version = 1
    let id: String
    let method: String
    var params: LoginParams? = nil
}

struct LoginParams: Encodable, Sendable {
    var provider: String? = nil
    var attempt_id: String? = nil
    var code: String? = nil
    var id: String? = nil
    var label: String? = nil
    var online: Bool? = nil
    var confirm: Bool? = nil
    var automatic: Bool? = nil
    var enabled: Bool? = nil
    var credit_id: String? = nil
    var next_grant: Bool? = nil
    var reset_kind: String? = nil
    var reset_id: String? = nil
    var cloud_action: String? = nil
    var endpoint: String? = nil
    var cloud_account_id: String? = nil
    var strategy: CodexStrategyInput? = nil
    var leave_token: String? = nil
    var before: String? = nil
    var limit: Int? = nil
    var hour: Int? = nil
    // accounts.warmup: true picks the start from this Mac's usage (no hour); false keeps the hour (12-01).
    var auto: Bool? = nil
    // accounts.claude_desktop: what to do, which Claude desktop account (its handle), and for that.
    var desktop_action: String? = nil
    var account: String? = nil
    var number: Int? = nil
    var snapshot: String? = nil
    // accounts.network: watch, switch, cancel, forget; the target; a Wi-Fi password typed once.
    var network_action: String? = nil
    var phone: String? = nil
    var ssid: String? = nil
    var password: String? = nil
    // accounts.external: connect, sync, disconnect, set_mode, set_default; the pairing string once, a row's mode.
    var external_action: String? = nil
    var enrollment: String? = nil
    var mode: String? = nil
    var switch_back: Bool? = nil
    // accounts.auto_order: on, off, resume (end the hold now) or dismiss (the one-time notice).
    var order_action: String? = nil
    // accounts.strategy with provider: a drag of that tool's queue holds the person's order for 10 hours; after an undone
    // drag, hold_until puts the hold back as it was (0 for none).
    var drag: Bool? = nil
    var hold_until: Int? = nil
    // accounts.antigravity (v0.43): what to do; a whole order (every account's ID) or one account's rule.
    var antigravity_action: String? = nil
    var ids: [String]? = nil
    var rule: AntigravityAccount.Rule? = nil
    var grok: GrokRequest? = nil
}

// What the views ask for, as the account operation and parameters the service takes. Written once here, where the
// app's controller and the preview's stand-in both get it: the preview's checks read the parameters the app sends.
extension ServiceController {
    // Claude desktop sessions and sign-ins; account is the handle the service published.
    func claudeDesktop(_ action: String, account: String? = nil, label: String? = nil, enabled: Bool? = nil, number: Int? = nil,
                       snapshot: String? = nil, confirm: Bool? = nil) async {
        await accountOperation("accounts.claude_desktop", params: LoginParams(
            label: label, confirm: confirm, enabled: enabled, desktop_action: action, account: account, number: number,
            snapshot: snapshot))
    }

    // Antigravity 桌面 (v0.43): account is the service's ID for an Antigravity account.
    func antigravity(_ action: String, account: String? = nil, label: String? = nil, enabled: Bool? = nil, auto: Bool? = nil,
                     hour: Int? = nil, ids: [String]? = nil, rule: AntigravityAccount.Rule? = nil, resetID: String? = nil,
                     drag: Bool? = nil, confirm: Bool? = nil) async {
        await accountOperation("accounts.antigravity", params: LoginParams(
            label: label, confirm: confirm, enabled: enabled, reset_id: resetID, hour: hour, auto: auto, account: account, drag: drag,
            antigravity_action: action, ids: ids, rule: rule))
    }

    // Safe network switching. The password, when there is one, goes to the service once and never comes back.
    func network(_ action: String, phone: String? = nil, ssid: String? = nil, password: String? = nil) async {
        await accountOperation("accounts.network", params: LoginParams(network_action: action, phone: phone, ssid: ssid, password: password))
    }

    // External account sources: pairing, syncing, letting go, and what this Mac may do with each row (contract 2.6).
    func external(_ action: String, id: String? = nil, mode: String? = nil, enrollment: String? = nil, confirm: Bool? = nil,
                  switchBack: Bool? = nil) async {
        await accountOperation("accounts.external", params: LoginParams(
            id: id, confirm: confirm, external_action: action, enrollment: enrollment, mode: mode, switch_back: switchBack))
    }

    // The authentication centre: pairing, and moving an account's renewal to it or back (id is the account's own).
    func cloudAction(_ action: String, id: String? = nil, endpoint: String? = nil, label: String? = nil, confirm: Bool? = nil) async {
        await accountOperation("accounts.cloud", params: LoginParams(id: id, label: label, confirm: confirm, cloud_action: action, endpoint: endpoint))
    }
}

struct LoginResult: Decodable, Sendable { let attempt: LoginAttempt? }

// Who a login was started for: an existing account, a cloud account, or (both nil) a new account.
struct LoginTarget: Equatable, Sendable {
    var accountID: String?
    var cloudAccountID: String?
}

struct LoginAttempt: Decodable, Equatable, Sendable {
    let attemptId: String
    let provider: String
    let phase: String
    let message: String
    let verificationUrl: String?
    let userCode: String?
    // Claude: the sign-in link that returns to this Mac; the service keeps the CLI from opening it.
    var browserUrl: String? = nil
    // A new account's login once it is saved, so the sheet can rename it there and then.
    var accountId: String? = nil
    var isActive: Bool { ["starting", "waiting", "cancelling"].contains(phase) }
    var phaseLabel: String {
        switch phase {
        case "starting": "正在准备"
        case "waiting": "等待浏览器授权"
        case "cancelling": "正在停止"
        case "succeeded": "官方登录已完成"
        case "cancelled": "已取消等待授权"
        case "stopped": "已停止等待登录"
        default: "未确认登录成功"
        }
    }
}

struct RPCError: Decodable, Sendable {
    let code: String
    let message: String
}

struct ServiceInfo: Decodable, Sendable {
    let serviceVersion: String
}

struct RPCResponse<Result: Decodable & Sendable>: Decodable, Sendable {
    let version: Int
    let id: String?
    let result: Result?
    let error: RPCError?
}

enum ServiceError: LocalizedError {
    case connection
    case invalidResponse
    case pathTooLong
    case missingExecutable
    case requestFailed(String)

    var errorDescription: String? {
        switch self {
        case .connection: "无法连接本地认证服务。请重新打开应用再试。"
        case .invalidResponse: "认证服务返回了无法识别的状态。"
        case .pathTooLong: "本地服务目录路径过长。"
        case .missingExecutable: "应用中缺少后台服务，请使用完整的 AuthManager.app。"
        case .requestFailed(let message): message
        }
    }
}

// Keep the wire format a value type. Each page observes only the pieces it
// presents. Sheets and commands can still read the complete, current directory.
@MainActor @Observable
final class DirectoryState {
    let changes = PassthroughSubject<Void, Never>()
    private(set) var codex: AccountDirectory?
    private(set) var claudeDesktop: ClaudeDesktopStatus?
    private(set) var grok: GrokStatus?
    private(set) var antigravity: AntigravityStatus?
    private(set) var network: NetworkStatus?

    var claude: AccountDirectory? {
        var result = codex
        result?.claudeDesktop = claudeDesktop
        return result
    }

    var accounts: AccountDirectory? {
        var result = claude
        result?.grok = grok
        result?.antigravity = antigravity
        return result
    }

    var directory: AccountDirectory? {
        get {
            var result = accounts
            result?.network = network
            return result
        }
        set {
            var base = newValue
            base?.claudeDesktop = nil
            base?.grok = nil
            base?.antigravity = nil
            base?.network = nil
            var changed = false
            if base != codex { codex = base; changed = true }
            if newValue?.claudeDesktop != claudeDesktop { claudeDesktop = newValue?.claudeDesktop; changed = true }
            if newValue?.grok != grok { grok = newValue?.grok; changed = true }
            if newValue?.antigravity != antigravity { antigravity = newValue?.antigravity; changed = true }
            if newValue?.network != network { network = newValue?.network; changed = true }
            if changed { changes.send() }
        }
    }
}

// Relative labels need occasional invalidation, even with no data changes.
// Reads always use the real clock; no timer, cached date or per-row task.
final class DisplayClock: Observable, Sendable {
    static let shared = DisplayClock()
    // The AppKit status item also shows the reset-card expiry badge.
    @MainActor static let changes = PassthroughSubject<Void, Never>()
    private let observation = ObservationRegistrar()
    private var instant: Date {
        observation.access(self, keyPath: \.instant)
        return Date()
    }
    static var now: Date { shared.instant }
    @MainActor func refresh() {
        observation.withMutation(of: self, keyPath: \.instant) {}
        Self.changes.send()
    }
}

struct AccountDirectory: Decodable, Equatable, Sendable {
    let accounts: [ManagedAccount]
    let busy: Bool
    let checksBlocked: Bool?
    let recoveryNeeded: Bool
    let notice: String?
    let maintenanceRunning: Bool
    let desktop: DesktopConnection?
    var cloud: CloudStatus? = nil
    var strategy: CodexStrategyStatus? = nil
    var claudeDesktop: ClaudeDesktopStatus? = nil
    var network: NetworkStatus? = nil
    // Who each client's default sign-in belongs to, as the service last read it (「导入」 names the account after it).
    var clients: [ClientSource]? = nil
    // External account sources (a credential centre this Mac is paired with as an account viewer); empty when none.
    var external: ExternalStatus? = nil
    // Antigravity 桌面 (v0.43); nil while the service has not started it.
    var grok: GrokStatus? = nil
    var antigravity: AntigravityStatus? = nil
}

// The service's word on external sources (contract 2.7). Every field may be missing from an older service.
struct ExternalStatus: Decodable, Equatable, Sendable {
    var sources: [ExternalSource]? = nil
}
struct ExternalSource: Decodable, Equatable, Identifiable, Sendable {
    let id: String
    var label: String? = nil
    var siteUrl: String? = nil
    var manageUrl: String? = nil
    // "connected" or "error"; "connecting" while a pairing runs, when nothing from it is usable yet.
    var state: String? = nil
    var error: String? = nil
    var readAt: Double? = nil
    var counts: [String: Int]? = nil
    var defaultMode: String? = nil
    // This Mac's own accounts the source also lists: shown once, as this Mac's.
    var merged: [Merged]? = nil
    // "connecting" or "syncing" while the service talks to the source.
    var job: String? = nil
    struct Merged: Decodable, Equatable, Sendable {
        let provider: String
        var email: String? = nil
    }
}
// What an account row the source keeps carries; nil on this Mac's own accounts.
struct AccountExternal: Decodable, Equatable, Sendable {
    var source: String? = nil
    var sourceLabel: String? = nil
    var accountRef: String? = nil
    // "view", "reset" or "switch": what this Mac may do with it.
    var mode: String? = nil
    // May be switched to and takes part in the relay: used as this Mac's own accounts are (12-05).
    var joined: Bool? = nil
    var quotaReadable: Bool? = nil
    // "ready", "needs_reauthorization", "disabled" or "gone".
    var status: String? = nil
    var sourceState: String? = nil
    var manageUrl: String? = nil
    // The service's fixed sentence when the row can not be read or used.
    var reason: String? = nil
}

struct ClientSource: Decodable, Equatable, Sendable {
    let id: String
    var identity: String? = nil
}

// Each tool's relay has its own switch, on its own page.
struct RelaySwitches: Codable, Equatable, Sendable {
    var codex = false
    var claude = false
    func on(_ provider: String) -> Bool { provider == "claude" ? claude : provider == "codex" ? codex : false }
    mutating func set(_ provider: String, _ on: Bool) {
        if provider == "claude" { claude = on } else if provider == "codex" { codex = on }
    }
}
struct CodexStrategyInput: Encodable, Sendable {
    let enabled: RelaySwitches
    let accounts: [Rule]
    struct Rule: Encodable, Sendable {
        let id: String
        let order: CodexStrategyOrder
        let participate: Bool
        let below: Int
        let prefer_credits: Bool?
    }
}
// What an account does once its remaining primary quota reaches its own line.
enum CodexStrategyOrder: String, Codable, CaseIterable, Identifiable, Sendable {
    case resetFirst = "reset_first"
    case switchFirst = "switch_first"
    case resetOnly = "reset_only"
    case switchOnly = "switch_only"
    var id: Self { self }
    var label: String {
        switch self {
        case .resetFirst: "先重置"
        case .switchFirst: "先换号"
        case .resetOnly: "只重置"
        case .switchOnly: "只换号"
        }
    }
    // Spends a reset card at the line. One about to expire is spent under any order.
    var resets: Bool { self != .switchOnly }
    var switches: Bool { self != .resetOnly }
    var explanation: String {
        switch self {
        case .resetFirst: "见底时先用 1 张重置卡；没有卡，或重置后仍见底，再换号。"
        case .switchFirst: "见底时先换号；换不了（不在用、没有候选，或 Codex 桌面没连上），再用 1 张重置卡。"
        case .resetOnly: "见底时只用重置卡，不会从这个账号换走。"
        case .switchOnly: "见底时只换号；重置卡快到期时才会用。"
        }
    }
}
struct CodexStrategyConfig: Decodable, Equatable, Sendable {
    var enabled = RelaySwitches()
    var accounts: [Rule] = []
    // Whose rules these are when not Codex and Claude's shared ones: "antigravity", which keeps its own and takes
    // changes its own way (AntigravityStatus.directory). The service never sends this.
    var tool: String? = nil
    struct Rule: Decodable, Identifiable, Equatable, Sendable {
        let id: String
        // New accounts spend a reset card only when it is about to expire, and have no credit preference.
        var order: CodexStrategyOrder = .switchOnly
        var participate: Bool
        var below: Int = 2
        var preferCredits: Bool? = nil
        var prioritizesCredits: Bool { preferCredits == true && order.switches }
        var explanation: String {
            guard prioritizesCredits else { return order.explanation }
            switch order {
            case .resetFirst: return "先用重置卡，再用积分，最后换号。"
            case .switchFirst: return "先用积分，再换号，换不了再用重置卡。"
            case .switchOnly: return "用完积分再换号；重置卡快到期时才会用。"
            case .resetOnly: return order.explanation
            }
        }
    }
    var input: CodexStrategyInput {
        CodexStrategyInput(enabled: enabled,
            accounts: accounts.map { .init(id: $0.id, order: $0.order, participate: $0.participate,
                                           below: $0.below, prefer_credits: $0.preferCredits == true ? true : nil) })
    }
}
struct CodexStrategyStatus: Decodable, Equatable, Sendable {
    let config: CodexStrategyConfig
    let phase: String?
    let busy: Bool
    let message: String
    let run: Run?
    var accountStates: [AccountState]? = nil
    // Where the rules would move each tool's login if its account reached its line now; the account each page
    // marks with ▶ 第 N 位 beside 在用.
    var nextClaude: String? = nil
    // Set only for an explicitly selected Code login which will hand off at zero.
    var manualCode: String? = nil
    var nextCodex: String? = nil
    // A switch from the tool's account would have nowhere to go now: every other account in its queue that could
    // take over is at its line. Missing from an older service, which says nothing.
    var depletedClaude: Bool? = nil
    var depletedCodex: Bool? = nil
    // Each tool's queue as the relay goes through it now (12-01, auto order).
    var queue: Queues? = nil
    struct Queues: Decodable, Equatable, Sendable {
        var claude: QueueStatus? = nil
        var codex: QueueStatus? = nil
    }
    struct AccountState: Decodable, Equatable, Identifiable, Sendable { let id: String; let message: String }
    struct Run: Decodable, Equatable, Sendable {
        let id: String; let source: String; let target: String; let createdAt: Double
        let tasks: [TaskState]
    }
    struct TaskState: Decodable, Equatable, Sendable {
        let threadId: String; let state: String
        var label: String {
            switch state {
            case "planned": "等待暂停"
            case "interrupt_sent": "正在确认暂停"
            case "paused": "已暂停"
            case "resume_sent": "正在确认接续"
            case "resumed": "已接续"
            case "skipped": "状态有变，已跳过"
            default: "待核对"
            }
        }
    }
}

// One tool's queue as the service ranks it (12-01, auto order): the order the relay goes through now, each account's
// place and why, the hold on the person's order, a switch back in view, accounts pressed while held, and Claude's
// one-time notice. The page shows these as they are; it ranks nothing itself.
struct QueueStatus: Decodable, Equatable, Sendable {
    // Auto order switched on for this tool.
    let on: Bool
    // Only while the person's order holds.
    var holdUntil: Double? = nil
    var notice: Bool? = nil
    // The accounts that take part, in the order the relay goes through them now.
    let accounts: [Place]
    var switchBack: SwitchBack? = nil
    // While held: accounts whose week resets before they could use it up.
    var urgent: [String]? = nil
    struct Place: Decodable, Equatable, Sendable {
        let id: String
        var weekResetsAt: Double? = nil
        // Only while the queue goes by a card that lapses before the week resets.
        var cardLapsesAt: Double? = nil
        // One sentence on why it sits there, for the row's hover.
        let reason: String
        // "up" or "down" on an account the last reordering moved.
        var move: String? = nil
        // Its five hours are used up; refillAt is when they are back.
        let cooling: Bool
        var refillAt: Double? = nil
    }
    struct SwitchBack: Decodable, Equatable, Sendable {
        let target: String
        // nil: now; "stay" (at: the shortest stay since the last switch is over), "refill" (at: its five hours are back),
        // "reading", "codex_tasks", "codex_blocked".
        var waiting: String? = nil
        var at: Double? = nil
        let reason: String
        // Whether the target is in the same organisation as the account in use; missing counts as the same.
        var sameOrg: Bool? = nil
    }
}

// The pairing with the user's own authentication centre. Which accounts it renews is on each account (`cloud`).
struct CloudStatus: Decodable, Equatable, Sendable {
    let endpoint: String
    let label: String
    let paired: Bool
    let pair: CloudPair?
    let devices: [CloudDevice]
    let busy: Bool
    let error: String?
    let checkedAt: Double?
    // The centre's admin page, where an authorised device is revoked; devices cannot revoke each other.
    var adminUrl: String? = nil
}
struct CloudPair: Decodable, Equatable, Sendable { let id: String; let code: String; let url: String; let expiresAt: Double }
struct CloudDevice: Decodable, Equatable, Identifiable, Sendable {
    let id: String
    let label: String
    let lastSeen: Double?
    var this: Bool? = nil
}
// Who renews an account, while that is the authentication centre or a transfer between the two is under way.
struct AccountCloud: Decodable, Equatable, Sendable {
    let id: String?
    // "local" or "cloud": who renews it now.
    let maintainer: String
    // "this": handed to the centre from this Mac; "other": came from another Mac.
    let origin: String
    // From another Mac, with no relay rule yet and never switched to here.
    var fresh: Bool? = nil
    var transfer: Transfer? = nil
    var state: String? = nil
    // The centre's fixed sentence when renewing failed.
    var error: String? = nil
    var usedBy: [Use]? = nil
    var lastRefresh: Double? = nil
    var nextRefresh: Double? = nil
    var accessExpiresAt: Double? = nil

    struct Transfer: Decodable, Equatable, Sendable {
        // "to_cloud" or "to_local".
        let direction: String
        let running: Bool
        var error: String? = nil
    }
    // A Mac that took this account's short-lived login in the last 30 days, newest first.
    struct Use: Decodable, Equatable, Sendable {
        let label: String
        let at: Double
        var this: Bool? = nil
    }
}
struct LoginNotice: Decodable, Equatable, Sendable {
    let state: String
    var days: Int? = nil
    let message: String
    var needsAttention: Bool { ["soon", "expired"].contains(state) }
}
struct DesktopConnection: Decodable, Equatable, Sendable {
    let enabled: Bool
    let selected: String?
    let connected: Bool
    // Connected means that the desktop answered the identity probe, including signed out.
    let managed: Bool
    let autoTakeover: Bool
    let busy: Bool
    let message: String
    let issue: String?
    // selected survives disconnects and sign-ins outside AuthBaton.
    var managedAccountID: String? { enabled && connected && managed ? selected : nil }
    var canRelaunch: Bool { enabled && !connected && (issue == "closed" || issue == "reopen") }
    let action: Action?
    struct Action: Decodable, Sendable, Equatable {
        let id: String
        let state: String
        let message: String
        let at: Double?
        var pending: Bool { ["relaunching", "checking", "switching"].contains(state) }
    }
}
struct ManagedAccount: Decodable, Equatable, Identifiable, Sendable {
    let id: String
    let provider: String
    let label: String
    let identity: String?
    let plan: String?
    let expiresAt: Double?
    let refreshExpiresAt: Double?
    let native: Bool
    let automatic: Bool
    let state: String
    let message: String
    // A finished login the service could not save yet; 「本地检查」 saves it.
    let staged: Bool?
    let lastLocal: Double?
    let lastOnline: Double?
    let lastRefresh: Double?
    let nextCheck: Double
    let usage: QuotaStatus?
    let reset: QuotaResetAttempt?
    let renewalMode: String?
    let loginNotice: LoginNotice?
    let checkStatus: String?
    let checkOnline: Bool?
    let warmup: ClaudeWarmup?
    // Renewed by the authentication centre, or on its way there or back; nil for a plain local account.
    var cloud: AccountCloud? = nil
    // Listed by an external source and only used here with the access it lends; nil for this Mac's own accounts.
    var external: AccountExternal? = nil
    var checkLabel: String? {
        guard let checkStatus else { return nil }
        let kind = checkOnline == true ? "认证检查" : "本地检查"
        return checkStatus == "queued" ? "\(kind)排队中" : "正在\(kind)"
    }
    var renewalLabel: String? {
        switch renewalMode {
        case "claude_coordinated": automatic ? "续期方式：与 Claude 官方客户端协同" : "自动维护已关闭；手动检查仍使用协调锁"
        default: nil
        }
    }
    var stateLabel: String {
        switch state {
        case "healthy": "在线检查通过"
        case "saved": "本地已保存"
        case "pending": "等待登录"
        case "checking": "正在检查"
        case "delegated": "由官方客户端维护"
        case "retry": "等待重试"
        case "limited": "在线查询受限"
        case "reauth": "需重新登录"
        case "unsaved": "续期待保存"
        case "backup_pending": "原生凭据待同步备份"
        case "uncertain": "等待重新确认"
        default: "需要处理"
        }
    }
}
struct AccountQuota: Decodable, Equatable, Sendable {
    let label: String
    let usedPercent: Double
    let resetsAt: Double?
    let resetsAtIso: String?
    let scope: String?
    let kind: String?
    let expires: Bool?
    var resetDate: Date? { resetsAt.map(Date.init(timeIntervalSince1970:)) ?? QuotaResetCredit.date(resetsAtIso) }
    var remaining: Int { Int(max(0, 100 - usedPercent).rounded(.down)) }
}
struct ClaudeWarmup: Decodable, Equatable, Sendable {
    struct Record: Decodable, Equatable, Sendable {
        let at: Double
        let ok: Bool
        let message: String
    }
    let enabled: Bool
    let hour: Int
    let running: Bool
    let last: Record?
    let next: Double?
    // 自动预热 (12-01, Gemini 稿): the start is learned from when this Mac uses Claude. Missing from an older service:
    // the hour, as before. start is today's (or the next day's) first warmup; rank its place among the accounts warmed;
    // explain the one line on why, written by the service; skipped means not warming on purpose (not amber).
    var auto: Bool? = nil
    var start: Double? = nil
    var rank: Int? = nil
    var explain: String? = nil
    var skipped: Bool? = nil

    var automatic: Bool { auto == true }
    var paused: Bool { automatic && skipped == true }
    // Auto mode's start on the clock, "07:30"; nil while it is not warming or the service has not placed it yet.
    var startClock: String? {
        guard automatic, !paused, let start else { return nil }
        let parts = Calendar.current.dateComponents([.hour, .minute], from: Date(timeIntervalSince1970: start))
        return String(format: "%02d:%02d", parts.hour ?? 0, parts.minute ?? 0)
    }
    var hourClock: String { String(format: "%02d:00", hour) }
}

struct QuotaStatus: Decodable, Equatable, Sendable {
    let state: String
    let message: String
    let windows: [AccountQuota]
    let checkedAt: Double?
    let refreshing: Bool
    let resetCredits: QuotaResetCredits?
    let claudeResets: ClaudeResetStatus?
    var codexCredits: CodexUsageCredits? = nil
    // The usage endpoint limits this account's queries until then. The numbers may still be current: model
    // responses tell them too.
    var limitedUntil: Double? = nil
    // The connection to the usage endpoint failed (a 403, mostly the proxy's exit): asked again then.
    var retryAt: Double? = nil
}
struct CodexUsageCredits: Decodable, Equatable, Sendable {
    enum State: String, Decodable, Sendable { case available, empty, restricted }
    let state: State
    let unlimited: Bool
    let balance: String?
    let subscriptionExhausted: Bool
}
struct ClaudeResetStatus: Decodable, Equatable, Sendable {
    let grants: ClaudeResetGrants?
    let weekly: ClaudeWeeklyReset?
    // The grant a rule would claim now (the official next); the service keeps its ID.
    let next: ClaudeResetOffer?
    // One card per kind a person can choose, in the official order; the service keeps their IDs.
    let offers: [ClaudeResetOffer]
}
struct ClaudeResetOffer: Decodable, Equatable, Sendable {
    let kind: String
    let limits: [String]
    let remaining: Int
    let endsAt: String?
}
// The official reset kinds: session (5-hour), weekly, fable (gives back what Fable used this week), full.
enum ClaudeResetKind {
    static func name(_ kind: String) -> String {
        switch kind {
        case "session": return "5 小时重置卡"
        case "weekly": return "每周重置卡"
        case "fable": return "Fable 重置卡"
        case "full": return "完整重置卡"
        default: return "重置卡"
        }
    }
    // "用这张完整重置卡", "用这张 Fable 重置卡": a space only between Chinese and a Latin letter or digit.
    static func phrase(_ prefix: String, _ kind: String) -> String {
        let name = name(kind)
        return prefix + (name.first?.isASCII == true ? " " : "") + name
    }
    // "1 张完整重置卡", "没有 Fable 重置卡".
    static func counted(_ count: Int, _ kind: String) -> String { phrase(count > 0 ? "\(count) 张" : "没有", kind) }
}
struct ClaudeResetGrants: Decodable, Equatable, Sendable {
    let eligible: Bool
    let message: String
    let remaining: Int?
    let items: [ClaudeResetGrant]
    let cooldownUntil: String?
}
struct ClaudeResetGrant: Decodable, Equatable, Sendable {
    let label: String
    let kind: String
    let remaining: Int
    let total: Int?
    let startsAt: String?
    let endsAt: String?
    let limits: [String]
    let paused: Bool
    let usableNow: Bool?
    let requiresLimit: Bool?
    func availability(eligible: Bool, now: Date = DisplayClock.now) -> String {
        if remaining == 0 { return "已用完" }
        if let end = QuotaResetCredit.date(endsAt), end <= now { return "已到期" }
        if let start = QuotaResetCredit.date(startsAt), start > now { return "尚未开始" }
        if paused { return "已暂停" }
        if !eligible { return "当前不可用" }
        switch usableNow { case true: return "当前可用"; case false: return "当前不可用"; default: return "未提供可用状态" }
    }
}
struct ClaudeWeeklyReset: Decodable, Equatable, Sendable {
    let eligible: Bool
    let message: String
    let available: Bool?
    let perWeek: Int?
    let nextAvailableAt: String?
}
struct QuotaResetCredits: Decodable, Equatable, Sendable {
    let availableCount: Int
    let details: [QuotaResetCredit]?
}
struct QuotaResetCredit: Decodable, Equatable, Identifiable, Sendable {
    let id: String
    let resetType: String
    let status: String
    let expiresAt: String?

    // Views ask for this on every update, for every card: the parse strategies cost a fraction of a
    // microsecond, an ISO8601DateFormatter built per call cost over a hundred.
    static func date(_ value: String?) -> Date? {
        guard let value else { return nil }
        return (try? Date(value, strategy: .iso8601))
            ?? (try? Date(value, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true)))
    }
    static func expiryLabel(_ value: String?) -> String {
        guard let value else { return "未提供到期时间" }
        guard let date = date(value) else { return "到期时间格式无法识别" }
        return date.formatted(date: .abbreviated, time: .shortened)
    }
    var available: Bool {
        status == "available" && resetType == "codex_rate_limits"
            && (expiresAt == nil || Self.date(expiresAt).map { $0 > DisplayClock.now } == true)
    }
}
struct QuotaResetAttempt: Decodable, Equatable, Sendable {
    let requestId: String
    let creditId: String?  // nil for Claude: grant IDs stay in the service, a retry names the operation
    let expiresAt: String?
    let outcome: String
    let message: String
    let unresolved: Bool
    var source: String? = nil
    var startedAt: Double? = nil
    var finishedAt: Double? = nil
}
struct ResetHistoryPage: Decodable, Sendable {
    let entries: [ResetHistoryEntry]
    let nextCursor: String?
    let total: Int
}
struct ResetHistoryEntry: Decodable, Identifiable, Sendable {
    let id: String
    let accountId: String
    let accountLabel: String
    let source: String
    let startedAt: Double
    let finishedAt: Double?
    let outcome: String
    let message: String
    let trigger: Trigger?
    let retry: Bool
    struct Trigger: Decodable, Sendable { let remainingPercent: Double; let thresholdPercent: Int; let expiring: Bool?; let early: Bool? }
    var sourceLabel: String {
        switch source { case "automatic": "自动"; case "manual": "手动"; default: "旧记录 · 来源未知" }
    }
    var outcomeLabel: String { Self.outcomeText(outcome) }
    static func outcomeText(_ outcome: String) -> String {
        switch outcome {
        case "reset": "重置成功"
        case "already_redeemed": "已确认重置"
        case "pending": "执行中"
        case "unknown": "结果待确认"
        case "nothing_to_reset": "无需重置"
        case "no_credit": "重置卡不可用"
        // Auto order (12-01): switched back before the account in use was at its line, or switched instead of a card.
        case "switch_back": "已换回"
        case "card_kept": "已换号"
        default: "未提交"
        }
    }
    // "2026/12/09 15:05:09", or the time alone. Put together from the calendar, as When's clocks are: a Mac set to
    // the 12-hour clock would format these digits without 上午 / 下午.
    static func time(_ value: Double, day: Bool = true) -> String {
        let parts = Calendar.current.dateComponents([.year, .month, .day, .hour, .minute, .second], from: Date(timeIntervalSince1970: value))
        let clock = String(format: "%02d:%02d:%02d", parts.hour ?? 0, parts.minute ?? 0, parts.second ?? 0)
        return day ? String(format: "%d/%02d/%02d ", parts.year ?? 0, parts.month ?? 0, parts.day ?? 0) + clock : clock
    }
}
struct AccountResult: Decodable, Sendable {
    // Absent when the service answers with a question instead, as a disconnect does while an external row is in use.
    let directory: AccountDirectory?
    let attempt: LoginAttempt?
    // accounts.external disconnect: the external row in use that has to be switched away from first.
    var needsSwitch: String? = nil
    var relayLeave: RelayLeave? = nil
}
struct RelayLeave: Decodable, Sendable {
    let state: String
    let count: Int?
    let token: String?
    let target: String?
}
