// Compiles the production views against a stub service. The stub has no socket, process,
// network or credential access; every account, email and ID below is synthetic.
import AppKit
import SwiftUI
import Vision

// Sparkle is not linked here: the menu bar item's click only tells the updater someone is here.
@MainActor final class AppUpdater {
    static let shared = AppUpdater()
    static let enabled = true
    var automatic = true
    func personHere() {}
}

// The preview must not add itself to this Mac's login items.
@MainActor final class LoginItem: ObservableObject {
    enum State { case off, waiting, on }
    static let shared = LoginItem()
    @Published var state = State.off
    @Published var error: String?
    func reload() {}
    func set(_ on: Bool) { state = on ? .on : .off }
    func openSystemSettings() { ServiceController.shared.calls.append("login settings") }
}

@MainActor final class ServiceController: ObservableObject {
    static let shared = ServiceController()
    let directories = DirectoryState()
    var directory: AccountDirectory? {
        get { directories.directory }
        set { directories.directory = newValue }
    }
    @Published var snapshot: Snapshot?
    @Published var accountBusy = false
    @Published var quotaRequests: Set<String> = []
    @Published var quotaErrors: [String: String] = [:]
    @Published var accountError: String?
    @Published var accountErrorID: String?
    @Published var relayNotice: (provider: String, text: String)?
    @Published var errorText: String?
    @Published var login: LoginAttempt?
    @Published var loginTarget: LoginTarget?
    @Published var isConnected = true
    @Published var isConnecting = false
    let directoryError: String? = nil
    let loginBusy = false
    @Published var loginError: String?
    let isRefreshing = false
    var canRestart: Bool { !isConnecting }
    let socketPath = NSHomeDirectory() + "/Library/Application Support/AuthManager/service.sock"
    var watchingChromeSync = false
    // Recorded instead of sent: "method {json params}".
    var calls: [String] = []
    var failNext: String?

    func accountOperation(_ method: String, params: LoginParams = LoginParams()) async {
        let json = String(data: try! JSONEncoder().encode(params), encoding: .utf8)!
        calls.append("\(method) \(json)")
        if let failure = failNext {
            failNext = nil
            accountError = failure
            accountErrorID = params.id
        } else {
            accountError = nil
            accountErrorID = nil
        }
    }
    // Passive: keeps the service reading traffic. Not a request the checks count.
    func watchNetwork() async {}
    func clearAccountError() { accountError = nil; accountErrorID = nil }
    func refresh() async {}
    func restart() async { calls.append("restart {}") }
    func checkQuota(id: String? = nil) async { calls.append("accounts.quota \(id ?? "all")") }
    func refreshQuotaIfNeeded() async {}
    func refreshQuota(_ provider: String? = nil) async { calls.append("accounts.quota \(provider ?? "both")") }
    // Auto order's two records (12-01) on top: a switch back, and a switch that kept a card.
    var historyOrder = false
    func resetHistory(accountID: String?, before: String? = nil) async throws -> ResetHistoryPage {
        let page = try Fixture.decoder.decode(ResetHistoryPage.self, from: Data(#"{"entries":[{"id":"s-3:0","account_id":"synthetic-p","account_label":"Codex · 个人","source":"automatic","started_at":1790265600,"finished_at":1790265602,"outcome":"reset","message":"已用 1 张重置卡，将重新查询用量和剩余张数","trigger":{"remaining_percent":63.0,"threshold_percent":2,"expiring":true},"retry":false},{"id":"s-1:0","account_id":"synthetic-p","account_label":"Codex · 个人","source":"automatic","started_at":1790179200,"finished_at":1790179202,"outcome":"reset","message":"已用 1 张重置卡，将重新查询用量和剩余张数","trigger":{"remaining_percent":1.2,"threshold_percent":2},"retry":false},{"id":"s-2:0","account_id":"synthetic-p","account_label":"Codex · 个人","source":"legacy","started_at":1790089000,"finished_at":null,"outcome":"reset","message":"旧版本的记录没保存来源和结果时间","trigger":null,"retry":false}],"next_cursor":null,"total":3}"#.utf8))
        guard historyOrder else { return page }
        let order = try Fixture.decoder.decode(ResetHistoryPage.self, from: Data(#"{"entries":[{"id":"s-6:0","account_id":"c-b1","account_label":"beta-1","source":"automatic","started_at":1790393404,"finished_at":1790393406,"outcome":"reset","message":"已用 1 张重置卡，将重新查询用量和剩余张数","trigger":{"remaining_percent":2.0,"threshold_percent":3,"early":true},"retry":false},{"id":"s-5:0","account_id":"c-a","account_label":"a***@team.dev","source":"automatic","started_at":1790389804,"finished_at":1790389806,"outcome":"switch_back","message":"换回 a***@team.dev：周额度明天 14:00 重置，还剩 45%","trigger":null,"retry":false,"provider":"claude"},{"id":"s-4:0","account_id":"synthetic-p","account_label":"Codex · 12345678（个人）","source":"automatic","started_at":1790349322,"finished_at":1790349324,"outcome":"card_kept","message":"没用重置卡：周额度明天 11:00 自然重置，换到 Codex · nova","trigger":null,"retry":false,"provider":"codex"}],"next_cursor":null,"total":3}"#.utf8))
        return ResetHistoryPage(entries: order.entries + page.entries, nextCursor: nil, total: page.total + order.total)
    }
    func clearLogin() { login = nil; loginTarget = nil; loginError = nil }
    func cancelLogin() async {}
    func startLogin(provider: String, label: String, accountID: String? = nil, cloudAccountID: String? = nil) async {
        calls.append("accounts.login \(provider)")
        loginError = failNext
        failNext = nil
    }
    func readClientSignIns() async {}
    func submitLoginCode(_ code: String) async {}
}

@MainActor enum BrandArtwork {
    static func menuIcon(badge: NSColor?) -> NSImage { NSImage(systemSymbolName: "key", accessibilityDescription: nil)! }
}

// MARK: Synthetic state shaped like the 2026-09-29 live directory

enum Fixture {
    static let decoder: JSONDecoder = {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return decoder
    }()
    static let now = Date().timeIntervalSince1970
    static func iso(_ offset: Double) -> String { ISO8601DateFormatter().string(from: Date(timeIntervalSince1970: now + offset)) }
    static func credit(_ id: String, _ days: Double) -> [String: Any] {
        ["id": id, "reset_type": "codex_rate_limits", "status": "available", "expires_at": iso(days * 86400)]
    }
    // The relay's saved rules and switches, or one account by its ID: taken out of the directory, changed, put back.
    static func config(_ data: inout [String: Any], _ edit: (inout [String: Any]) -> Void) {
        var strategy = data["strategy"] as! [String: Any]
        var config = strategy["config"] as! [String: Any]
        edit(&config)
        strategy["config"] = config
        data["strategy"] = strategy
    }
    static func change(_ data: inout [String: Any], _ id: String, _ edit: (inout [String: Any]) -> Void) {
        var list = data["accounts"] as! [[String: Any]]
        if let index = list.firstIndex(where: { $0["id"] as? String == id }) { edit(&list[index]) }
        data["accounts"] = list
    }
    // Claude desktop with three signed-in accounts whose session lists match, one older folder.
    // The Claude page of the 11-22 redesign (canvas 待确认, Gemini 稿 A): a*** in Claude 桌面, beta-3 in Code,
    // beta-2 / beta-1 / beta-4 in the relay (beta-4's week used up), lab outside it, desk-only only in Claude 桌面.
    static func inUse(_ data: inout [String: Any], _ variant: String, now: Double) {
        let format = ISO8601DateFormatter()
        func at(_ seconds: Double) -> String { format.string(from: Date(timeIntervalSince1970: now + seconds)) }
        func claude(_ id: String, _ label: String, _ email: String, native: Bool = false, five: Double, week: Double, fable: Double? = nil,
                    fiveIn: Double = 3 * 3600, weekIn: Double = 3 * 86400, cards: [String] = [], state: String = "healthy",
                    usage: String = "ready") -> [String: Any] {
            var windows: [[String: Any]] = [["label": "5 小时窗口", "used_percent": 100 - five, "resets_at_iso": at(fiveIn)],
                                            ["label": "7 天窗口", "used_percent": 100 - week, "resets_at_iso": at(weekIn)]]
            if let fable { windows.append(["label": "7 天窗口", "used_percent": 100 - fable, "scope": "Fable", "kind": "model", "resets_at_iso": at(weekIn)]) }
            let limits: [String: [String]] = ["session": ["5 小时额度"], "weekly": ["每周额度"], "full": ["5 小时额度", "每周额度"], "fable": ["本周 Fable 用量"]]
            let offers: [[String: Any]] = cards.map { ["kind": $0, "limits": limits[$0] ?? [], "remaining": 1, "ends_at": at(12 * 86400)] }
            let items: [[String: Any]] = cards.map { ["label": "合成赠送", "kind": $0, "remaining": 1, "total": 1, "starts_at": at(-86400), "ends_at": at(12 * 86400),
                                                     "limits": limits[$0] ?? [], "paused": false, "usable_now": true, "requires_limit": false] }
            var resets: [String: Any] = ["offers": offers,
                                         "grants": ["eligible": true, "message": "官方提供的重置卡", "remaining": cards.count, "weekly_resets_at": at(weekIn), "items": items]]
            if let first = offers.first { resets["next"] = first }
            return ["id": id, "provider": "claude", "label": label, "identity": email, "plan": "team", "native": native, "automatic": true,
                    "state": state, "message": state == "reauth" ? "登录已过期，重新登录后才能换上" : "",
                    "last_local": now - 3600, "last_online": now - 3600, "last_refresh": now - 3600, "expires_at": now + 3600,
                    "refresh_expires_at": now + 20 * 86400, "next_check": now + 300, "quota": [], "renewal_mode": "claude_coordinated",
                    "warmup": ["enabled": id == "c-a" || id == "c-b3", "hour": 6, "running": false],
                    "login_notice": ["state": "normal", "expires_at": now + 20 * 86400, "message": "", "source": "本机登录记录"],
                    "usage": ["state": usage, "message": usage == "ready" ? "额度已检查" : "额度查不到，请检查网络或代理", "checked_at": now - 60,
                              "attempted_at": now - 60, "next_update": now + 240, "refreshing": false,
                              "windows": usage == "ready" ? windows : [], "claude_resets": resets]]
        }
        let codeOn = variant == "inusesame" ? "c-a" : "c-b3"
        let low = variant == "inuselow" || variant == "inusenone"
        var claudes = [
            claude("c-a", "a***@team.dev", "a***@team.dev", native: codeOn == "c-a", five: 99, week: variant == "inuselow" ? 0 : 48, fable: 94, fiveIn: 3600,
                   weekIn: variant == "inuselow" ? 2 * 86400 : 3 * 86400, cards: variant == "inuselow" ? ["weekly"] : ["session"]),
            claude("c-b3", "beta-3", "g***@team.dev", native: codeOn == "c-b3", five: low ? 2 : 95, week: variant == "inusesame" ? 2 : 83, fable: 77,
                   fiveIn: low ? 2 * 3600 : 3 * 3600, cards: ["session"]),
            claude("c-b2", "beta-2", "m***@team.dev", five: 100, week: variant == "inusenone" ? 0 : 78, fable: 95, weekIn: 2 * 86400,
                   cards: variant == "inusenone" ? [] : ["session", "weekly"], usage: variant == "inusestates" ? "error" : "ready"),
            claude("c-b1", "beta-1", "m***@team.dev", five: 100, week: variant == "inusenone" ? 1 : 74, fable: variant == "inusestates" ? 2 : 80, weekIn: 86400,
                   cards: ["session", "weekly"], state: variant == "inusestates" ? "reauth" : "healthy"),
            claude("c-b4", "beta-4", "k***@team.dev", five: 100, week: 0, weekIn: 2 * 86400, cards: ["weekly"]),
            claude("c-lab", "lab", "l***@team.dev", five: 100, week: 91, fable: 88, weekIn: 6 * 86400),
        ]
        if variant == "inuseone" { claudes = [claudes[1]] }
        data["accounts"] = (data["accounts"] as! [[String: Any]]).filter { $0["provider"] as? String != "claude" } + claudes
        var desktop = claudeDesktop(now)
        func row(_ handle: String, _ number: Int?, _ display: String, inUse: Bool = false, participates: Bool = true, linked: String?) -> [String: Any] {
            var row: [String: Any] = ["handle": handle, "display": display, "email": display, "in_use": inUse, "login_saved": true, "participates": participates,
                                      "sessions": 30, "behind": 0, "known": true, "bypass": false]
            if let number { row["number"] = number }
            if let linked { row["linked_account"] = linked }
            return row
        }
        var deskOnly = row("h-desk", 6, "desk-only", linked: nil)
        deskOnly["email"] = "d***@team.dev"
        desktop["accounts"] = variant == "inuseone" ? [row("h-b3", 1, "beta-3", inUse: true, linked: "c-b3")] : [
            row("h-a", 1, "a***@team.dev", inUse: true, linked: "c-a"),
            row("h-b3", 2, "beta-3", linked: "c-b3"),
            row("h-b2", 3, "beta-2", linked: "c-b2"),
            row("h-b4", 4, "beta-4", linked: "c-b4"),
            row("h-lab", 5, "lab", participates: false, linked: "c-lab"),
            deskOnly,
        ]
        desktop["sessions"] = 30
        desktop["picks"] = ["next": "h-b3", "next_available": "h-b3", "best": "h-b2"]
        desktop["code_relay"] = variant == "inuseoff" || variant == "inusedesk"
            ? ["enabled": false, "install_state": "installed", "state": "off", "message": "关着：桌面 Code 模式跟着桌面的登录", "busy": false, "relayed_count": 0]
            : ["enabled": true, "install_state": "installed", "state": "active", "message": "已开启", "active_label": variant == "inusesame" ? "a***@team.dev" : "beta-3",
               "same_team": true, "busy": false, "relayed_count": 3]
        data["claude_desktop"] = desktop
        var strategy = data["strategy"] as! [String: Any]
        var config = strategy["config"] as! [String: Any]
        let codex = (config["accounts"] as! [[String: Any]]).filter { rule in !(rule["id"] as! String).hasPrefix("c-") }
        func rule(_ id: String, _ participate: Bool = true) -> [String: Any] { ["id": id, "order": "switch_only", "participate": participate, "below": 3] }
        config["accounts"] = codex + (variant == "inuseone" ? [rule("c-b3")] : [rule("c-a"), rule("c-b3"), rule("c-b2"), rule("c-b1"), rule("c-b4"), rule("c-lab", false)])
        // Rules off here means Claude's switch; Codex keeps its own.
        var enabled = config["enabled"] as! [String: Bool]
        enabled["claude"] = variant != "inuserulesoff"
        config["enabled"] = enabled
        strategy["config"] = config
        strategy["next_claude"] = variant == "inusenone" || variant == "inuserulesoff" || variant == "inuseone" ? NSNull()
            : (variant == "inusesame" || variant == "inuselow" ? "c-b2" : "c-a")
        strategy["depleted_claude"] = variant == "inusenone"
        data["strategy"] = strategy
        switch variant {
        case "inusecode": UserDefaults.standard.set(ClaudeUse.code.rawValue, forKey: ClaudeUse.key)
        case "inuseexpanded":
            UserDefaults.standard.set(ClaudeUse.both.rawValue, forKey: ClaudeUse.key)
            UserDefaults.standard.set(true, forKey: ClaudeRelayDeck.expandedKey)
        case "inusedesk": UserDefaults.standard.set(ClaudeUse.desktop.rawValue, forKey: ClaudeUse.key)
        default: UserDefaults.standard.set(ClaudeUse.both.rawValue, forKey: ClaudeUse.key)
        }
        if variant != "inuseexpanded" { UserDefaults.standard.removeObject(forKey: ClaudeRelayDeck.expandedKey) }
    }

    // 自动预热 (12-01, Gemini 稿 PendingGemWarmUI) on the Claude page of "inuse": a*** first at 07:30 with its lunch break,
    // beta-3 (Code in use) 08:20 and beta-2 09:10 after it; beta-1 a fixed 08:00 whose warmup this morning did not go out;
    // beta-4 skipped on purpose (its week is at the line); lab switched off.
    static func warmAuto(_ data: inout [String: Any], now: Double) {
        let day = Calendar.current.startOfDay(for: Date(timeIntervalSince1970: now)).timeIntervalSince1970
        func plan(_ start: Double?, rank: Int?, explain: String, skipped: Bool = false) -> [String: Any] {
            var plan: [String: Any] = ["enabled": true, "auto": true, "hour": 6, "running": false, "explain": explain, "skipped": skipped]
            if let start { plan["start"] = day + start * 60 }
            if let rank { plan["rank"] = rank }
            return plan
        }
        let plans: [String: [String: Any]] = [
            "c-a": plan(450, rank: 0, explain: "工作日多在 10:30 开工、12:30 午休，排接力第 1 位，07:30 预热正好午休时回满。"),
            "c-b3": plan(500, rank: 1, explain: "工作日多在 10:30 开工，排接力第 2 位，比 #1 错开 50 分钟，避免同时见底。"),
            "c-b2": plan(550, rank: 2, explain: "工作日多在 10:30 开工，排接力第 3 位，比 #2 错开 50 分钟，避免同时见底。"),
            "c-b4": {
                // Yesterday's warmup did not go out; skipped today, that is nothing to act on any more.
                var skipped = plan(nil, rank: nil, explain: "7 天额度已到见底线（3%），已跳过自动预热。", skipped: true)
                skipped["last"] = ["at": day - 16 * 3600, "ok": false, "message": "预热没发出去（网络连不上），已跳过本窗口"]
                return skipped
            }(),
            "c-b1": ["enabled": true, "auto": false, "hour": 8, "running": false,
                     "last": ["at": day + 8 * 3600, "ok": false, "message": "预热没发出去（Claude CLI 需要重新登录），已跳过本窗口"]],
            "c-lab": ["enabled": false, "auto": true, "hour": 6, "running": false],
        ]
        data["accounts"] = (data["accounts"] as! [[String: Any]]).map { account in
            guard let id = account["id"] as? String, let plan = plans[id] else { return account }
            var account = account
            account["warmup"] = plan
            return account
        }
    }

    // Claude's queue as the service ranks it in auto order (12-01, Gemini 稿 PendingGemOrderQueue). "order": ranked by the
    // weeks, a*** first with its five hours used up, beta-2 moved up and next, beta-3 (in use) moved down; "orderback":
    // a*** refilled, the queue waiting out the shortest stay to switch back to it ("orderbackother": across Teams); "orderhold": the person's order held;
    // "orderurgent": held, with little slack left for a*** ("orderurgentcard": for its card's lapse); "ordernotice": the one-time notice; "orderrulesoff":
    // Claude's relay off (its confirmation adds auto order).
    static func order(_ data: inout [String: Any], _ scenario: String, now: Double) {
        let format = ISO8601DateFormatter()
        func at(_ seconds: Double) -> String { format.string(from: Date(timeIntervalSince1970: now + seconds)) }
        let urgent = scenario.hasPrefix("orderurgent")
        let held = scenario == "orderhold" || urgent
        let back = scenario.hasPrefix("orderback")
        let cooling = !held && !back
        // Five hours left and back in, week left and reset in, slack in hours.
        let reads: [String: (five: Double, fiveIn: Double, week: Double, weekIn: Double, slack: Double)] = [
            "c-a": (cooling ? 0 : 100, 1.5 * 3600, 48, (held ? 18 : 21) * 3600, held ? 0 : 2),
            "c-b3": (95, 3 * 3600, 83, 72 * 3600, 32),
            "c-b2": (100, 5 * 3600, 78, 48 * 3600, 11),
            "c-b1": (100, 5 * 3600, 74, 120 * 3600, 85),
        ]
        data["accounts"] = (data["accounts"] as! [[String: Any]]).map { account in
            guard let id = account["id"] as? String, let read = reads[id] else { return account }
            var account = account
            var usage = account["usage"] as! [String: Any]
            var windows = usage["windows"] as! [[String: Any]]
            for index in windows.indices where windows[index]["scope"] == nil {
                let five = windows[index]["label"] as? String == "5 小时窗口"
                windows[index]["used_percent"] = 100 - (five ? read.five : read.week)
                windows[index]["resets_at_iso"] = at(five ? read.fiveIn : read.weekIn)
            }
            usage["windows"] = windows
            account["usage"] = usage
            return account
        }
        let week = held ? "周额度还剩 48%，明天 11:00 重置，按历史消耗速度预计 19 小时后到见底线，没有富余时间"
            : "周额度还剩 48%，明天 14:00 重置，按历史消耗速度预计 19 小时后到见底线，富余约 2 小时"
        let reasons = [
            "c-a": cooling ? "5 小时额度见底，等待回满。" + week : week,
            "c-b2": "周额度还剩 78%，周四 09:00 重置，按历史消耗速度预计 37 小时后到见底线，富余约 11 小时",
            "c-b3": "周额度还剩 83%，周五 16:00 重置，按历史消耗速度预计 40 小时后到见底线，富余约 32 小时",
            "c-b1": "周额度还剩 74%，下周一 10:00 重置，按历史消耗速度预计 35 小时后到见底线，富余约 4 天",
            "c-b4": "周额度见底，周四 09:00 重置",
        ]
        // Held, the relay goes by the person's order and nothing moved.
        let ranked = held ? ["c-a", "c-b3", "c-b2", "c-b1", "c-b4"] : ["c-a", "c-b2", "c-b3", "c-b1", "c-b4"]
        let moves = cooling ? ["c-b2": "up", "c-b3": "down"] : [:]
        let places: [[String: Any]] = ranked.enumerated().map { index, id in
            var place: [String: Any] = ["id": id, "position": index + 1, "tier": id == "c-b4" ? 3 : 0, "reason": reasons[id]!,
                                        "cooling": cooling && id == "c-a"]
            if let move = moves[id] { place["move"] = move }
            if let read = reads[id] {
                place["week_resets_at"] = now + read.weekIn
                place["slack_hours"] = read.slack
                place["refill_at"] = now + read.fiveIn
                if scenario == "orderurgentcard", id == "c-a" { place["card_lapses_at"] = now + 3 * 3600 }
            }
            return place
        }
        var queue: [String: Any] = ["on": true, "notice": scenario == "ordernotice", "accounts": places, "moved_at": now - 120,
                                    "urgent": urgent ? ["c-a"] : [String]()]
        if held { queue["hold_until"] = now + (urgent ? 6.25 : 9.7) * 3600 }
        let why = "a***@team.dev 的周额度明天 14:00 重置，还剩 48%，富余约 2 小时"
        if back {
            // orderbackother: a*** in another organisation than beta-3.
            queue["switch_back"] = ["target": "c-a", "waiting": "stay", "at": now + 18 * 60, "reason": why, "same_org": scenario == "orderback"]
        } else if cooling {
            // Waiting for its five hours: the preview stays on the account that takes over at the line.
            queue["switch_back"] = ["target": "c-a", "waiting": "refill", "at": now + 1.5 * 3600, "reason": why]
        }
        var strategy = data["strategy"] as! [String: Any]
        strategy["queue"] = ["claude": queue]
        strategy["next_claude"] = scenario == "orderrulesoff" ? NSNull() : cooling ? "c-b2" : "c-a"
        data["strategy"] = strategy
    }

    // Codex's queue in auto order: nova's week resets first and leads, so the queue waits for Codex's tasks to end
    // to switch back to it; the two unopened weeks stay last. Off, the queue is the person's order and says nothing more.
    static func codexOrder(_ data: inout [String: Any], on: Bool, now: Double) {
        data["accounts"] = (data["accounts"] as! [[String: Any]]).map { account in
            guard account["id"] as? String == "synthetic-nova" else { return account }
            var account = account
            var usage = account["usage"] as! [String: Any]
            usage["windows"] = [["label": "7 天窗口", "used_percent": 55, "resets_at": now + 29 * 3600, "expires": false]]
            account["usage"] = usage
            return account
        }
        let unopened = "周额度还没开始计时，留到最后用，免得提前开始算 7 天"
        let places: [[String: Any]] = [
            ["id": "synthetic-nova", "position": 1, "tier": 0, "slack_hours": 9, "week_resets_at": now + 29 * 3600, "move": "up", "cooling": false,
             "reason": "周额度还剩 45%，明天 22:00 重置，按历史消耗速度预计 20 小时后到见底线，富余约 9 小时"],
            ["id": "synthetic-orbit", "position": 2, "tier": 0, "slack_hours": 50, "week_resets_at": now + 4.6 * 86400, "cooling": false,
             "reason": "周额度还剩 99%，下周一 10:00 重置，按历史消耗速度预计 60 小时后到见底线，富余约 2 天"],
            ["id": "synthetic-team", "position": 3, "tier": 2, "cooling": false, "reason": unopened],
            ["id": "synthetic-p", "position": 4, "tier": 2, "move": "down", "cooling": false, "reason": unopened],
        ]
        var strategy = data["strategy"] as! [String: Any]
        if on {
            strategy["queue"] = ["codex": ["on": true, "notice": false, "accounts": places, "moved_at": now - 120, "urgent": [String](),
                                           "switch_back": ["target": "synthetic-nova", "waiting": "codex_tasks",
                                                           "reason": "Codex · nova 的周额度明天 22:00 重置，还剩 45%，富余约 9 小时"]]]
        } else {
            let manual = ["synthetic-orbit", "synthetic-p", "synthetic-team", "synthetic-nova"]
            strategy["queue"] = ["codex": ["on": false, "notice": false, "urgent": [String](),
                                           "accounts": manual.map { id in places.first { $0["id"] as? String == id }!.filter { $0.key != "move" } }]]
        }
        strategy["next_codex"] = "synthetic-nova"
        data["strategy"] = strategy
    }

    // An external source (contract 2.7) next to the Claude page of the 11-22 redesign: lab-center lends four Claude and two
    // Codex accounts in every mode. "external": none of them in the relay; "externalqueue": run-c and run-e joined it
    // (12-05: in the relay they are warmed and opened as this Mac's own accounts are);
    // "externalinuse": Code uses run-c; "externalerror": the pairing lapsed, the rows keep their last numbers.
    static func external(_ data: inout [String: Any], _ variant: String, now: Double) {
        let format = ISO8601DateFormatter()
        func at(_ seconds: Double) -> String { format.string(from: Date(timeIntervalSince1970: now + seconds)) }
        let trouble = variant == "externalerror"
        let manage = "https://lab-center.example.invalid/accounts"
        let queued = !["external", "externalexpiring"].contains(variant)
        func info(_ ref: String, mode: String, readable: Bool = true) -> [String: Any] {
            ["source": "src-lab", "source_label": "lab-center", "account_ref": ref, "mode": mode, "quota_readable": readable,
             "joined": queued && ["ref-x-c", "ref-x-e"].contains(ref),
             "status": "ready", "source_state": trouble ? "error" : "connected", "manage_url": manage,
             "reason": readable ? NSNull() : "只有 setup-token，读不了额度和重置卡"]
        }
        func claude(_ id: String, _ email: String, plan: String, mode: String, five: Double, week: Double, fable: Double? = nil,
                    fiveIn: Double = 3 * 3600, weekIn: Double = 3 * 86400, cards: [(String, Double)] = [], readable: Bool = true,
                    native: Bool = false) -> [String: Any] {
            var windows: [[String: Any]] = [["label": "5 小时窗口", "used_percent": 100 - five, "resets_at_iso": at(fiveIn)],
                                            ["label": "7 天窗口", "used_percent": 100 - week, "resets_at_iso": at(weekIn)]]
            if let fable { windows.append(["label": "7 天窗口", "used_percent": 100 - fable, "scope": "Fable", "kind": "model", "resets_at_iso": at(weekIn)]) }
            let limits: [String: [String]] = ["session": ["5 小时额度"], "weekly": ["每周额度"], "full": ["5 小时额度", "每周额度"]]
            let offers: [[String: Any]] = cards.map { ["kind": $0.0, "limits": limits[$0.0] ?? [], "remaining": 1, "ends_at": at($0.1 * 86400)] }
            let items: [[String: Any]] = cards.map { ["label": "合成赠送", "kind": $0.0, "remaining": 1, "total": 1, "starts_at": at(-86400),
                                                     "ends_at": at($0.1 * 86400), "limits": limits[$0.0] ?? [], "paused": false, "usable_now": true,
                                                     "requires_limit": false] }
            var resets: [String: Any] = ["offers": offers, "grants": ["eligible": true, "message": "官方提供的重置卡", "remaining": cards.count,
                                                                       "weekly_resets_at": at(weekIn), "items": items]]
            if let first = offers.first { resets["next"] = first }
            var row: [String: Any] = ["id": id, "provider": "claude", "label": email, "identity": email, "plan": plan, "native": native,
                                      "automatic": false, "state": "external", "message": "由外部来源续期；这台 Mac 只用领来的 Access",
                                      "next_check": now + 300, "quota": [], "external": info("ref-" + id, mode: mode, readable: readable)]
            if readable {
                row["usage"] = ["state": "ready", "message": "额度已检查", "checked_at": now - 60, "attempted_at": now - 60, "next_update": now + 240,
                                "refreshing": false, "windows": windows, "claude_resets": resets]
            }
            // In the relay it has the plan a new account starts with.
            if queued, ["x-c", "x-e"].contains(id) {
                row["warmup"] = ["enabled": true, "auto": true, "hour": 6, "running": false, "skipped": false,
                                 "start": Calendar.current.startOfDay(for: Date(timeIntervalSince1970: now)).timeIntervalSince1970 + (id == "x-c" ? 520 : 570) * 60,
                                 "rank": id == "x-c" ? 2 : 3, "explain": "工作日多在 10:30 开工，排接力第 \(id == "x-c" ? 3 : 4) 位，比前一位错开 50 分钟，避免同时见底。"]
            }
            return row
        }
        var rows = [
            claude("x-a", "run-a@lab.example", plan: "team", mode: "view", five: 62, week: 41, fable: 80, fiveIn: 2 * 3600, weekIn: 4 * 86400,
                   cards: [("session", 6), ("weekly", 9)]),
            claude("x-b", "run-b@lab.example", plan: "max", mode: "reset", five: 100, week: 6, weekIn: 2 * 86400, cards: [("weekly", 4)]),
            claude("x-c", "run-c@lab.example", plan: "team", mode: "switch", five: 88, week: 73, fiveIn: 2.5 * 3600, weekIn: 5 * 86400,
                   cards: queued ? [] : [("session", 7), ("weekly", 8)], native: variant == "externalinuse"),
            claude("x-d", "run-d@lab.example", plan: "team", mode: "view", five: 100, week: 100, readable: false),
        ]
        if variant == "externalexpiring" {
            // run-c's login at lab-center runs out in 2 days; lab-center asks for a new login of run-b (12-04).
            rows[2]["login_notice"] = ["state": "soon", "expires_at": now + 2 * 86400, "message": "lab-center 里的登录还剩约 2 天，到期后这里用不了这个号",
                                       "source": "lab-center 记录的登录期限"]
            var lapsed = rows[1]["external"] as! [String: Any]
            lapsed["status"] = "needs_reauthorization"
            lapsed["reason"] = "lab-center 那边需要重新登录这个号"
            rows[1]["external"] = lapsed
        }
        if queued {
            rows.append(claude("x-e", "run-e@lab.example", plan: "max", mode: "switch", five: 100, week: 2, weekIn: 2 * 86400, cards: [("weekly", 5)]))
        }
        var codexRows = [
            Fixture.codex("x-cx", "run-x@lab.example", "run-x@lab.example", plan: "team", native: false, state: "external", used: 35, resetDays: 3,
                          credits: [credit("credit-x1", 4)]),
            Fixture.codex("x-cy", "run-y@lab.example", "run-y@lab.example", plan: "team", native: false, state: "external", used: 12, resetDays: 6, credits: []),
        ]
        for index in codexRows.indices {
            codexRows[index]["automatic"] = false
            codexRows[index]["message"] = "由外部来源续期；这台 Mac 只用领来的 Access"
            codexRows[index]["external"] = info("ref-" + (codexRows[index]["id"] as! String), mode: index == 0 ? "view" : "switch")
        }
        var accounts = (data["accounts"] as! [[String: Any]]).map { row -> [String: Any] in
            var row = row
            // Code uses run-c: the local account it took over from stands aside.
            if variant == "externalinuse", row["id"] as? String == "c-b3" { row["native"] = false }
            return row
        }
        accounts += rows + codexRows
        data["accounts"] = accounts
        if queued {
            config(&data) { config in
                var rules = config["accounts"] as! [[String: Any]]
                let place = rules.firstIndex { $0["id"] as? String == "c-b2" } ?? rules.count
                rules.insert(contentsOf: [["id": "x-c", "order": "switch_only", "participate": true, "below": 5],
                                          ["id": "x-e", "order": "reset_first", "participate": true, "below": 3]], at: place)
                config["accounts"] = rules
            }
        }
        data["external"] = ["sources": [[
            "id": "src-lab", "label": "lab-center", "site_url": "https://lab-center.example.invalid", "manage_url": manage,
            "device_label": "测试 MacBook Pro", "state": trouble ? "error" : "connected",
            "error": trouble ? "lab-center 的配对已失效，暂时拉不到最新额度，也不能给外部账号用重置卡。" : NSNull(),
            "read_at": now - (trouble ? 3 * 3600 : 60), "counts": ["codex": 2, "claude": queued ? 5 : 4], "default_mode": "view",
            "merged": [["provider": "claude", "email": "g***@team.dev"]], "job": NSNull(),
        ]]]
        pairCloud(&data)
        data["desktop"] = ["enabled": true, "connected": true, "managed": true, "auto_takeover": false, "busy": false, "message": "已连接主窗口", "selected": "synthetic-orbit"]
    }

    static func claudeDesktop(_ now: Double) -> [String: Any] {
        func usage(_ remaining: Int, _ age: Double) -> [String: Any] { ["remaining": remaining, "at": now - age, "stale": false] }
        func account(_ handle: String, _ number: Int?, _ display: String, _ email: String?, alias: String?, inUse: Bool, participates: Bool = true,
                     five: [String: Any]?, weekly: [String: Any]?, linked: String? = nil, known: Bool = true, sessions: Int = 25, bypass: Bool = false) -> [String: Any] {
            var row: [String: Any] = ["handle": handle, "display": display, "in_use": inUse, "login_saved": known, "participates": participates,
                                      "sessions": sessions, "behind": 0, "known": known, "bypass": bypass]
            if let number { row["number"] = number }
            if let email { row["email"] = email }
            if let alias { row["alias"] = alias }
            if let five { row["five_hour"] = five }
            if let weekly { row["weekly"] = weekly }
            if let linked { row["linked_account"] = linked }
            return row
        }
        return [
            "installed": true, "running": true, "version": "4.4212.0", "switch_supported": true, "background": true, "syncing": false,
            "headline": "3 个账号的会话都一样 · 在用 #2 work", "sessions": 25, "pending": 0, "restart_needed": false, "code_login": "normal",
            "last_sync": ["at": now - 140, "ok": true, "message": "没有要改的"],
            "accounts": [
                account("h-nova", 1, "nova@example.invalid", "nova@example.invalid", alias: nil, inUse: false,
                        five: usage(88, 600), weekly: usage(54, 600), linked: "synthetic-claude"),
                account("h-orbit", 2, "work", "orbit@example.invalid", alias: "work", inUse: true, five: usage(38, 120), weekly: usage(71, 120), bypass: true),
                account("h-lab", 3, "lab", "lab@example.invalid", alias: "lab", inUse: false, participates: false, five: nil, weekly: usage(12, 5 * 3600), bypass: true),
                account("h-old", nil, "c***@example.invalid", "c***@example.invalid", alias: nil, inUse: false, five: nil, weekly: nil, known: false, sessions: 6),
            ],
            "picks": ["next": "h-nova", "next_available": "h-nova", "best": "h-nova"],
            "snapshots": [["id": "20261102-210000-watch", "at": now - 2400, "kind": "hourly", "folders": 3],
                          ["id": "20261101-090000-baseline", "at": now - 36 * 3600, "kind": "baseline", "folders": 2]],
            "retention": ["at_risk": false, "kept": true, "can_undo": true, "can_keep": true],
            "code_relay": ["enabled": false, "install_state": "not_installed", "state": "off", "message": "同 Team 账号不重启桌面、对话不中断", "busy": false, "relayed_count": 0],
            "symlinks": 0,
        ]
    }
    static func codex(_ id: String, _ label: String, _ email: String, plan: String, native: Bool, state: String, used: Double, resetDays: Double, credits: [[String: Any]]?, extra: Bool = false) -> [String: Any] {
        var windows: [[String: Any]] = [["label": "7 天窗口", "used_percent": used, "resets_at": now + resetDays * 86400, "expires": false]]
        if extra { windows.append(["label": "7 天窗口", "used_percent": 0, "resets_at": now + 7 * 86400, "scope": "gpt-reserve · model-x", "kind": "model"]) }
        return ["id": id, "provider": "codex", "label": label, "identity": email, "plan": plan, "native": native, "automatic": true,
                "state": state, "message": native ? "当前默认账号由官方客户端续期；额度可独立查询，无需退出客户端" : "Codex 在线检查成功",
                "last_local": now - 480, "last_online": native ? now - 6 * 86400 : now - 480, "last_refresh": native ? NSNull() : now - 3 * 86400,
                "expires_at": now + (native ? 36 : 170) * 3600, "next_check": now + 1800, "quota": [],
                "usage": ["state": "ready", "message": "额度已更新", "windows": windows, "checked_at": now - 240, "attempted_at": now - 242,
                          "next_update": now + 60, "refreshing": false,
                          "reset_credits": credits.map { ["available_count": $0.count, "details": $0] } ?? NSNull()]]
    }
    // Safe network switching: synthetic networks, an iPhone, sessions and history.
    static func network(_ now: Double, _ state: String) -> [String: Any] {
        let live: [String: Any] = ["safe": ["notes": "idle", "rho": "idle", "codex": "idle"], "busy": ["notes": "live", "rho": "idle", "codex": "live"],
                                   "waiting": ["notes": "held", "rho": "held", "codex": "live"]][state == "wrong" ? "safe" : state] as! [String: String]
        let running = state == "waiting"
        var operation: Any = NSNull()
        if running {
            operation = ["kind": "phone", "target": "我的 iPhone", "from": "Studio-5G", "step": "waiting", "running": true, "started_at": now - 48, "remaining": 252]
        } else if state == "wrong" {
            operation = ["kind": "wifi", "target": "Cafe Guest", "from": "Studio-5G", "step": "wrong_password", "running": false, "ok": false,
                         "message": "密码不对，已连回原来的网络", "started_at": now - 120, "waited": 12]
        }
        return [
            "available": true, "current": ["kind": "wifi", "name": "Studio-5G"], "safe": state == "safe" || state == "wrong", "watching": true, "monitor": "mihomo",
            "sources": [["name": "Claude Code · notes", "state": live["notes"]!, "gated": true], ["name": "Claude Code · rho", "state": live["rho"]!, "gated": true],
                        ["name": "Codex 桌面", "state": live["codex"]!, "gated": false], ["name": "Claude 桌面", "state": "idle", "gated": false]],
            "phones": [["name": "我的 iPhone", "battery": 62, "network": "5G", "signal": 3]],
            "networks": [["ssid": "Studio-5G", "remembered": true, "current": true], ["ssid": "Home-2.4G", "remembered": true, "current": false],
                         ["ssid": "Cafe Guest", "remembered": false, "current": false], ["ssid": "Office-Lab", "remembered": true, "current": false]],
            "operation": operation,
            "history": [["at": now - 3 * 3600, "from": "Home-2.4G", "to": "我的 iPhone", "result": "done", "waited": 55],
                        ["at": now - 4 * 3600, "from": "Studio-5G", "to": "Cafe Guest", "result": "wrong_password", "waited": 12, "message": "密码不对，已连回原来的网络"],
                        ["at": now - 28 * 3600, "from": "Studio-5G", "to": "我的 iPhone", "result": "timeout", "message": "5 分钟没等到空闲，网络没动"]],
        ]
    }
    // Antigravity 桌面 (v0.43): nova in use with two groups, orbit next, vega's week at its line in Gemini with the
    // five hours still counting (as 12-08's real test account) and spent in Claude/GPT (cards), sol on a weekly-only
    // Gemini plan, lab refused by Google.
    static func antigravity(_ data: inout [String: Any], _ variant: String, now: Double) {
        func at(_ seconds: Double) -> Double { (now + seconds).rounded() }
        func window(_ id: String, _ span: String, _ remaining: Double, _ resets: Double?, disabled: Bool = false) -> [String: Any] {
            ["id": id, "span": span, "remaining": remaining, "resets_at": resets.map { at($0) } as Any, "disabled": disabled]
        }
        func gemini(five: Double?, week: Double, fiveIn: Double = 3.4 * 3600, weekIn: Double = 3.6 * 86400) -> [String: Any] {
            var windows = [window("gemini-weekly", "week", week, weekIn)]
            if let five { windows.insert(window("gemini-5h", "five", five, fiveIn), at: 0) }
            return ["key": "gemini", "name": "Gemini Models", "models": ["Gemini 4 Neon", "Gemini 4 Hydrogen"], "windows": windows]
        }
        func thirdParty(five: Double, week: Double, fiveIn: Double = 2.9 * 3600, weekIn: Double = 2.3 * 86400, spent: Bool = false) -> [String: Any] {
            ["key": "3p", "name": "Claude and GPT models", "models": ["Claude Opus 5.5", "GPT-6"],
             "windows": [window("3p-5h", "five", five, spent ? nil : fiveIn, disabled: spent), window("3p-weekly", "week", week, weekIn)]]
        }
        func card(_ id: String, _ label: String, _ count: Int, _ expires: Double?, buckets: [String], ineligible: String? = nil) -> [String: Any] {
            ["id": id, "label": label, "count": count, "expires_at": expires.map { at($0) } as Any, "claimable": ineligible == nil,
             "ineligible": ineligible as Any, "buckets": buckets]
        }
        func account(_ id: String, _ email: String, current: Bool = false, groups: [[String: Any]]?, cards: [[String: Any]] = [],
                     order: String = "switch_only", participate: Bool = true, needsLogin: Bool = false,
                     warmup: [String: Any] = ["mode": "off", "hour": 9]) -> [String: Any] {
            ["id": id, "email": email, "name": NSNull(), "label": email, "added_at": at(-9 * 86400), "current": current, "needs_login": needsLogin,
             "rule": ["participate": participate, "order": order, "below": 2], "latch": NSNull(),
             "quota": groups.map { ["checked_at": at(-120), "groups": $0, "resets": cards] } as Any,
             "quota_error": NSNull(), "warmup": warmup]
        }
        var accounts: [[String: Any]] = [
            account("ag-nova", "nova@example.com", current: variant != "agunknown",
                    // agfraction: a week with a fraction of a percent left, as 12-08's real account had (0.41%).
                    groups: [gemini(five: variant == "refilllow" ? 2 : 74, week: variant == "agfraction" ? 0.4 : 62,
                                    fiveIn: variant.hasPrefix("refill") ? 52 * 60 : 3.1 * 3600), thirdParty(five: 38, week: 26)],
                    cards: [card("weekly", "Weekly reset", 1, 26 * 60, buckets: ["gemini-weekly", "3p-weekly"]),
                            card("group", "Model group reset", 2, 4.4 * 86400, buckets: ["3p-weekly"])],
                    order: "reset_first",
                    warmup: ["mode": "auto", "hour": 9, "next": at(2.6 * 3600), "explain": "按这台 Mac 的作息：一般 9:10 开工"]),
            account("ag-orbit", "orbit@example.com", groups: [gemini(five: 96, week: 92), thirdParty(five: 90, week: 81)]),
            account("ag-vega", "vega@example.com", groups: [gemini(five: 99, week: 1.5), thirdParty(five: 0, week: 0, weekIn: 1.4 * 86400, spent: true)],
                    cards: [card("weekly", "Weekly reset", 2, 26 * 60, buckets: ["gemini-weekly", "3p-weekly"]),
                            card("group", "Model group reset", 1, 4.6 * 86400, buckets: ["3p-weekly"]),
                            card("admin", "Admin weekly reset", 1, 160 * 86400, buckets: [], ineligible: "只有套餐管理员能用")],
                    order: "reset_first"),
            account("ag-sol", "sol@example.com", groups: [gemini(five: nil, week: 67, weekIn: 5.2 * 86400)]),
            account("ag-lab", "lab@example.com", groups: nil, needsLogin: true),
        ]
        if variant == "agempty" { accounts = [] }
        if variant == "agcloud" {
            // Kept in the personal cloud: orbit sent up from this Mac, vega from another, not in the relay yet.
            accounts[1]["cloud"] = ["id": "c-orbit", "origin": "this"]
            accounts[2]["cloud"] = ["id": "c-vega", "origin": "other"]
            accounts[2]["rule"] = ["participate": false, "order": "reset_first", "below": 2]
            pairCloud(&data, this: "lab Mac mini", other: "测试 MacBook Pro")
        }
        if variant == "agexternal" {
            // A source lends vega (可换上本机, in the relay) and sol (可用重置卡); rio is 只看 with the source's own reading,
            // kai's sign-in did not come, and nova is this Mac's own.
            accounts[2]["external"] = ["key": "src-lab:ref-vega", "source": "src-lab", "account_ref": "ref-vega", "mode": "switch", "source_label": "lab-center",
                                       "status": "ready", "manage_url": "https://lab-center.example.invalid/accounts", "trouble": false]
            accounts[3]["external"] = ["key": "src-lab:ref-sol", "source": "src-lab", "account_ref": "ref-sol", "mode": "reset", "source_label": "lab-center",
                                       "status": "ready", "manage_url": "https://lab-center.example.invalid/accounts", "trouble": false]
            accounts[3]["rule"] = ["participate": false, "order": "switch_only", "below": 2]
            data["external"] = ["sources": [["id": "src-lab", "label": "lab-center", "site_url": "https://lab-center.example.invalid",
                                             "manage_url": "https://lab-center.example.invalid/accounts", "device_label": "测试 MacBook Pro",
                                             "state": "connected", "error": NSNull(), "read_at": now - 60,
                                             "counts": ["codex": 0, "claude": 0, "antigravity": 5], "default_mode": "view", "merged": [Any](), "job": NSNull()]]]
        }
        func row(_ ref: String, _ email: String, _ mode: String, quota: Any = NSNull(), merged: Bool = false, error: Any = NSNull()) -> [String: Any] {
            ["key": "src-lab:" + ref, "source": "src-lab", "source_label": "lab-center", "account_ref": ref, "email": email, "label": email,
             "mode": mode, "status": "ready", "manage_url": "https://lab-center.example.invalid/accounts", "trouble": false, "quota": quota,
             "merged": merged, "error": error]
        }
        let rows: [[String: Any]] = variant != "agexternal" ? [] : [
            row("ref-rio", "rio@example.com", "view",
                quota: ["observed_at": at(-300), "windows": [["name": "gemini-5h", "remaining_percent": 64, "resets_at": at(2 * 3600), "duration_minutes": 300],
                                                             ["name": "gemini-weekly", "remaining_percent": 41, "resets_at": at(3 * 86400), "duration_minutes": 10080]]]),
            row("ref-kai", "kai@example.com", "reset", error: "来源出错（reauthorization_required）"),
            row("ref-nova", "nova@example.com", "view", merged: true),
        ]
        let current: Any = variant == "agunknown" || variant == "agempty" ? NSNull() : "ag-nova"
        var operation: Any = NSNull()
        if variant == "aglogin" {
            operation = ["kind": "login", "account": NSNull(), "running": true, "ok": NSNull(), "message": NSNull(),
                         "login_url": "https://accounts.google.com/o/oauth2/v2/auth?synthetic=1"]
        } else if variant == "agadded" {
            operation = ["kind": "login", "account": "ag-orbit", "running": false, "ok": true, "message": "已添加 orbit@example.com", "login_url": NSNull()]
        } else if variant == "agswitching" {
            operation = ["kind": "switch", "account": "ag-orbit", "running": true, "ok": NSNull(), "message": NSNull(), "login_url": NSNull()]
        } else if variant == "agswitched" {
            operation = ["kind": "switch", "account": "ag-nova", "running": false, "ok": true, "message": "已换到 nova@example.com", "login_url": NSNull()]
        } else if variant == "agrefreshing" {
            operation = ["kind": "refresh", "account": NSNull(), "running": true, "ok": NSNull(), "message": NSNull(), "login_url": NSNull()]
        } else if variant == "agfailed" {
            operation = ["kind": "switch", "account": "ag-orbit", "running": false, "ok": false,
                         "message": "agy 正在运行：它会把旧登录写回，先退出 agy 再换号", "login_url": NSNull()]
        }
        data["antigravity"] = [
            "looked": true, "installed": true, "desktop_running": variant != "agoff", "agy_running": variant == "agagy",
            "signed_out": false, "unreadable": false, "current": current, "main": "gemini",
            "unknown_login": variant == "agunknown" ? "dev@example.com" : NSNull() as Any,
            "accounts": accounts,
            "external": rows,
            "relay": ["enabled": true, "auto_order": true, "hold_until": NSNull(),
                      "queue": accounts.filter { ($0["rule"] as! [String: Any])["participate"] as! Bool }.map { $0["id"]! },
                      "next": variant == "agunknown" ? NSNull() as Any : "ag-orbit"],
            "operation": operation,
            // A switch made a minute ago by the real clock: the 10-minute hint goes by it, and a long run is past `now`.
            "records": [["at": variant == "agswitched" ? (Date().timeIntervalSince1970 - 60).rounded() : at(-40 * 60), "kind": "switch", "account": "ag-nova", "ok": true, "message": "已换上 nova@example.com"],
                        ["at": at(-3 * 3600), "kind": "relay", "account": "ag-vega", "ok": true, "message": "见底，换到 nova@example.com"],
                        ["at": at(-26 * 3600), "kind": "warmup", "account": "ag-nova", "ok": true, "message": "已预热 Gemini 模型"]],
            "busy": false, "notice": NSNull(),
        ]
    }

    static func directory(_ scenario: String) -> [String: Any] {
        var accounts: [[String: Any]] = [
            codex("synthetic-nova", "Codex · nova", "o***@example.invalid", plan: "pro", native: false, state: "healthy", used: 0, resetDays: 7,
                  credits: [credit("credit-l1", 5), credit("credit-l2", 6), credit("credit-l3", 24)]),
            codex("synthetic-p", "Codex · 12345678（个人）", "1***@example.invalid", plan: "pro", native: false, state: "healthy", used: 0, resetDays: 5, credits: [], extra: true),
            codex("synthetic-orbit", "Codex · orbit", "m***@example.invalid", plan: "pro", native: true, state: "delegated", used: 1, resetDays: 4.6,
                  credits: [credit("credit-r1", 6), credit("credit-r2", 24)]),
            codex("synthetic-team", "lab team", "a***@example.invalid", plan: "team", native: false, state: "healthy", used: 0, resetDays: 4.2, credits: [credit("credit-t1", 24)]),
            ["id": "synthetic-claude", "provider": "claude", "label": "Claude 当前账号", "identity": "a***@example.invalid", "plan": "team", "native": true,
             "automatic": true, "state": "unsaved", "message": "此 Claude CLI 版本尚未验证，请使用已核验的 2.1.278",
             "last_local": now - 6.4 * 86400, "last_online": now - 6.4 * 86400, "last_refresh": now - 6.6 * 86400,
             "expires_at": now - 6.3 * 86400, "refresh_expires_at": now + 6.7 * 86400, "next_check": now - 6.4 * 86400, "quota": [],
             "renewal_mode": "claude_coordinated",
             "warmup": ["enabled": true, "hour": 6, "running": false, "last": ["at": now - 3.2 * 3600, "ok": true, "message": "已发送，5 小时窗口开始计时"], "next": now + 1.8 * 3600],
             "login_notice": ["state": "normal", "expires_at": now + 6.7 * 86400, "message": "当前不在重新登录提醒时段内", "source": "本机登录记录"],
             "usage": ["state": "ready", "message": "额度已检查", "checked_at": now - 200, "attempted_at": now - 201, "next_update": now + 100, "refreshing": false,
                       "windows": [["label": "5 小时窗口", "used_percent": 14, "resets_at_iso": iso(3.7 * 3600)],
                                   ["label": "独立窗口", "used_percent": 0, "scope": "feature_x", "kind": "feature"],
                                   ["label": "7 天窗口", "used_percent": 70, "resets_at_iso": iso(26.4 * 3600)],
                                   ["label": "7 天窗口", "used_percent": 0, "scope": "ModelY", "kind": "model", "resets_at_iso": iso(26.4 * 3600)]],
                       "claude_resets": ["grants": ["eligible": true, "message": "官方提供的重置卡", "remaining": 2, "weekly_resets_at": iso(26.4 * 3600),
                                                    "items": [["label": "合成赠送：一次额度重置", "kind": "full", "remaining": 1, "total": 1, "starts_at": iso(-7 * 86400), "ends_at": iso(24 * 86400),
                                                               "limits": ["5 小时额度", "每周额度"], "paused": false, "usable_now": true, "requires_limit": false],
                                                              ["label": "合成赠送：一次 Fable 重置", "kind": "fable", "remaining": 1, "total": 1, "starts_at": iso(-3 * 86400), "ends_at": iso(117 * 86400),
                                                               "limits": ["本周 Fable 用量", "5 小时额度"], "paused": false, "usable_now": true, "requires_limit": false]]],
                                         "next": ["kind": "full", "limits": ["5 小时额度", "每周额度"], "remaining": 1, "ends_at": iso(24 * 86400)],
                                         "offers": [["kind": "fable", "limits": ["本周 Fable 用量", "5 小时额度"], "remaining": 1, "ends_at": iso(117 * 86400)],
                                                    ["kind": "full", "limits": ["5 小时额度", "每周额度"], "remaining": 1, "ends_at": iso(24 * 86400)]]]]],
        ]
        accounts[1]["reset"] = ["request_id": "synthetic-req", "credit_id": "synthetic-used", "expires_at": iso(20 * 86400), "outcome": "reset",
                                "message": "已用 1 张重置卡，将重新查询用量和剩余张数", "unresolved": false, "started_at": now - 5 * 86400]
        var data: [String: Any] = [
            "accounts": accounts, "busy": false, "checks_blocked": false, "recovery_needed": false, "maintenance_running": true, "notice": NSNull(),
            "desktop": ["enabled": true, "connected": false, "managed": false, "auto_takeover": false, "busy": false, "issue": "closed", "message": "Codex 桌面未打开，请从这里打开桌面"],
            "cloud": ["mode": "local", "endpoint": "", "label": "我的 Mac", "paired": false, "accounts": [], "devices": [], "selected": [:], "busy": false, "transfers": []],
            "strategy": ["config": ["enabled": ["codex": true, "claude": true], "accounts": [
                ["id": "synthetic-orbit", "order": "switch_first", "participate": true, "below": 3],
                ["id": "synthetic-p", "order": "reset_first", "participate": true, "below": 2],
                ["id": "synthetic-team", "order": "switch_only", "participate": true, "below": 3],
                ["id": "synthetic-nova", "order": "switch_only", "participate": true, "below": 3]]],
                         "busy": false, "message": "", "phase": NSNull(), "run": NSNull(), "last_at": NSNull(),
                         "account_states": [["id": "synthetic-orbit", "message": "额度充足，高于见底线 3%"],
                                            ["id": "synthetic-p", "message": "额度充足，高于见底线 2%"]]],
            "claude_desktop": claudeDesktop(now),
            "network": network(now, "busy"),
        ]
        switch scenario {
        case "refill", "refilllow":
            // Anchor these readings to the test, even at the end of a long run. Exercise a single Codex window,
            // two Claude windows and the Gemini projection, all due at the same time.
            let start = Date().timeIntervalSince1970.rounded(.down)
            inUse(&data, "inuse", now: start)
            antigravity(&data, scenario, now: start)
            for id in ["synthetic-orbit", "c-b3"] {
                change(&data, id) { account in
                    var usage = account["usage"] as! [String: Any]
                    var windows = usage["windows"] as! [[String: Any]]
                    windows[0]["used_percent"] = scenario == "refilllow" ? 98 : 32
                    windows[0]["resets_at"] = start + 52 * 60
                    windows[0]["resets_at_iso"] = nil
                    usage["windows"] = windows
                    account["usage"] = usage
                }
            }
        case "antigravity", "agagy", "agunknown", "agoff", "agempty", "aglogin", "agadded", "agfailed", "agfraction", "agcloud", "agexternal",
             "agswitching", "agswitched", "agrefreshing":
            antigravity(&data, scenario, now: now)
        case "external", "externalqueue", "externalinuse", "externalerror", "externalexpiring":
            inUse(&data, "inuse", now: now)
            external(&data, scenario, now: now)
        case "externalnone": data["external"] = ["sources": [Any]()]
        case "externalconnecting":
            data["external"] = ["sources": [["id": "src-lab", "label": "外部来源", "site_url": "https://lab-center.example.invalid",
                                             "manage_url": "https://lab-center.example.invalid", "state": "connecting", "job": "connecting",
                                             "default_mode": "view", "counts": ["codex": 0, "claude": 0]]]]
        case "netsafe": data["network"] = network(now, "safe")
        case "netwaiting": data["network"] = network(now, "waiting")
        case "netwrong": data["network"] = network(now, "wrong")
        case "desktopMismatch":
            data["desktop"] = ["enabled": true, "connected": true, "managed": false, "auto_takeover": false, "busy": false,
                               "selected": "synthetic-nova", "message": "桌面账号与默认登录不一致，已暂停自动接管。"]
        case "desktopWaiting":
            data["desktop"] = ["enabled": true, "connected": true, "managed": false, "auto_takeover": true, "busy": false,
                               "selected": "synthetic-nova", "message": "桌面任务结束后，AuthBaton 会自动接管当前账号。"]
        case "reopen":
            data["desktop"] = ["enabled": true, "connected": false, "managed": false, "auto_takeover": false, "busy": false,
                               "issue": "reopen", "message": "未连接专用桌面服务，请在任务结束后重新打开桌面"]
        case "incompatible", "rpcfailed":
            let incompatible = scenario == "incompatible"
            data["desktop"] = ["enabled": true, "connected": false, "managed": false, "auto_takeover": false, "busy": false,
                               "issue": incompatible ? "incompatible" : "service",
                               "message": incompatible ? "当前 Codex 桌面服务接口不兼容，请更新 AuthBaton"
                                   : "Codex 桌面服务返回了错误，请查看桌面登录状态"]
        case "desktopbehind":
            var desktop = claudeDesktop(now)
            var list = desktop["accounts"] as! [[String: Any]]
            list[2]["behind"] = 4
            desktop["accounts"] = list
            desktop["pending"] = 4
            desktop["restart_needed"] = true
            desktop["attention"] = "要重启一次 Claude"
            desktop["headline"] = "#3 lab 差 4 个会话；重启一次 Claude 就能看到"
            desktop["retention"] = ["at_risk": true, "days": 12, "kept": false, "can_undo": false, "can_keep": true]
            desktop["symlinks"] = 1
            data["claude_desktop"] = desktop
        case "desktopswitching":
            var desktop = claudeDesktop(now)
            desktop["operation"] = ["kind": "switch", "target": "#2 work", "step": "asking", "running": true]
            data["claude_desktop"] = desktop
        case "desktopmissing":
            data["claude_desktop"] = ["installed": false, "running": false, "switch_supported": false, "background": true, "syncing": false,
                                      "headline": "这台 Mac 上没找到 Claude 桌面", "sessions": 0, "pending": 0, "restart_needed": false, "code_login": "normal",
                                      "accounts": [], "snapshots": [], "symlinks": 0]
        case "credits", "creditsSpent", "creditsOff":
            let spent = scenario == "creditsSpent"
            let prefer = scenario != "creditsOff"
            for index in [1, 2] {
                var usage = accounts[index]["usage"] as! [String: Any]
                usage["codex_credits"] = ["state": "available", "unlimited": false, "balance": index == 2 ? "12345.00" : "87.25",
                                          "subscription_exhausted": index == 2 && spent]
                if index == 2 {
                    usage["windows"] = [["label": "7 天窗口", "used_percent": spent ? 100 : 72, "resets_at": now + 86400]]
                    usage["reset_credits"] = ["available_count": 1, "details": [credit("credit-synthetic", 20)]]
                }
                accounts[index]["usage"] = usage
            }
            data["accounts"] = accounts
            var strategy = data["strategy"] as! [String: Any]
            var config = strategy["config"] as! [String: Any]
            var rules = config["accounts"] as! [[String: Any]]
            rules[0]["below"] = 4
            if prefer {
                rules[0]["prefer_credits"] = true
                strategy["next_codex"] = NSNull()
            }
            config["accounts"] = rules
            strategy["config"] = config
            data["strategy"] = strategy
            fallthrough
        case "connected":
            data["desktop"] = ["enabled": true, "connected": true, "managed": true, "auto_takeover": false, "busy": false, "message": "已连接主窗口", "selected": "synthetic-orbit"]
        case "connectedbusy":
            // A scheduled check is running; the service holds a desktop switch until it finishes.
            data["desktop"] = ["enabled": true, "connected": true, "managed": true, "auto_takeover": false, "busy": true, "message": "已连接主窗口", "selected": "synthetic-orbit"]
            data["busy"] = true
        case "plainbusy":
            data["desktop"] = ["enabled": false, "connected": false, "managed": false, "auto_takeover": false, "busy": false, "message": ""]
            data["strategy"] = NSNull()
            data["busy"] = true
        case "unmanaged":
            data["desktop"] = ["enabled": true, "connected": true, "managed": false, "auto_takeover": false, "busy": false, "message": "桌面账号还没添加到 AuthBaton，无法自动接管。"]
        case "plain":
            data["desktop"] = ["enabled": false, "connected": false, "managed": false, "auto_takeover": false, "busy": false, "message": ""]
            data["strategy"] = NSNull()
        case "hotoff":
            // Hot switch turned off by the user; the strategy stays on and can only reset Codex.
            data["desktop"] = ["enabled": false, "connected": false, "managed": false, "auto_takeover": false, "busy": false, "message": ""]
        case "off", "offconnected":
            // Rules saved, strategy switched off; offconnected has Codex 桌面 connected, so no band speaks first.
            if scenario == "offconnected" {
                data["desktop"] = ["enabled": true, "connected": true, "managed": true, "auto_takeover": false, "busy": false, "message": "已连接主窗口", "selected": "synthetic-orbit"]
            }
            config(&data) { $0["enabled"] = ["codex": false, "claude": false] }
        case "switchonly":
            // Strategy off, and every rule only switches: nothing here may promise a reset.
            config(&data) { config in
                config["enabled"] = ["codex": false, "claude": false]
                config["accounts"] = (config["accounts"] as! [[String: Any]]).map { rule -> [String: Any] in
                    var rule = rule
                    rule["order"] = "switch_only"
                    return rule
                }
            }
        case "staged":
            // The account in use signed in again while its client was running: the new login waits to be saved.
            change(&data, "synthetic-claude") { account in
                account["state"] = "attention"
                account["message"] = "新授权已暂存，请退出官方客户端后点「本地检查」保存"
                account["staged"] = true
            }
        case "empty":
            data["accounts"] = []
        case "fresh":
            // A first run: no AuthBaton account, and Claude 桌面 installed but not yet seen signed in.
            data["accounts"] = []
            var desktop = data["claude_desktop"] as! [String: Any]
            desktop["accounts"] = []
            desktop["snapshots"] = []
            desktop["sessions"] = 0
            data["claude_desktop"] = desktop
        case "guidedesk", "chatonly":
            // No Code account (12-01): Claude 桌面 signed in as work (guidedesk) or as work and nova (chatonly), neither
            // with a Code account; this Mac's Claude CLI signed in as dev.
            data["accounts"] = (data["accounts"] as! [[String: Any]]).filter { $0["provider"] as? String != "claude" }
            var desktop = claudeDesktop(now)
            var rows = Array((desktop["accounts"] as! [[String: Any]]).prefix(2))
            rows[0].removeValue(forKey: "linked_account")
            desktop["accounts"] = scenario == "guidedesk" ? [rows[1]] : rows
            data["claude_desktop"] = desktop
            data["clients"] = [["id": "claude", "identity": "dev@example.invalid"]]
        case "guidetwo":
            // Two Code accounts just added in the guide, both in the relay, which is still off.
            var list = data["accounts"] as! [[String: Any]]
            var second = list.first { $0["provider"] as? String == "claude" }!
            second["id"] = "synthetic-claude-b"; second["label"] = "Claude 备用"; second["identity"] = "b***@example.invalid"
            second["native"] = false; second["state"] = "healthy"; second["message"] = ""; second["expires_at"] = now + 3600
            list.append(second)
            data["accounts"] = list
            config(&data) { config in
                config["enabled"] = ["codex": true, "claude": false]
                config["accounts"] = (config["accounts"] as! [[String: Any]])
                    + [["id": "synthetic-claude", "order": "switch_first", "participate": true, "below": 3],
                       ["id": "synthetic-claude-b", "order": "switch_first", "participate": true, "below": 3]]
            }
        case "chatlinked":
            // The account Chat uses has its Code account now.
            var desktop = claudeDesktop(now)
            var rows = desktop["accounts"] as! [[String: Any]]
            rows[1]["linked_account"] = "synthetic-claude"
            desktop["accounts"] = rows
            data["claude_desktop"] = desktop
        case "codexone":
            // Just after the first Codex account, the desktop already connected (a lost one's band would take the strip's place).
            let list = data["accounts"] as! [[String: Any]]
            data["accounts"] = list.filter { $0["provider"] as? String != "codex" || $0["id"] as? String == "synthetic-orbit" }
            data["desktop"] = ["enabled": true, "connected": true, "managed": true, "auto_takeover": false, "busy": false, "message": "已连接主窗口", "selected": "synthetic-orbit"]
        case "offempty":
            // A new install: no accounts yet and the strategy never turned on.
            data["accounts"] = []
            data["strategy"] = ["config": ["enabled": ["codex": false, "claude": false], "accounts": []], "busy": false, "message": "", "phase": NSNull(), "run": NSNull(),
                                "last_at": NSNull(), "account_states": []]
        case "attention":
            var list = data["accounts"] as! [[String: Any]]
            list[0]["state"] = "reauth"; list[0]["message"] = "合成：刷新令牌已失效，需要重新登录"
            list[3]["check_status"] = "running"; list[3]["check_online"] = true
            data["accounts"] = list
            data["recovery_needed"] = true
            data["notice"] = "合成：桌面未打开；切换未开始"
        case "running":
            var strategy = data["strategy"] as! [String: Any]
            strategy["phase"] = "attention"
            strategy["message"] = "接续结果尚未确认；不会重复发送继续指令，请先核对桌面会话"
            strategy["run"] = ["id": "synthetic-batch", "source": "synthetic-orbit", "target": "synthetic-team", "created_at": now - 60,
                               "tasks": [["thread_id": "synthetic-session-1", "state": "resumed"], ["thread_id": "synthetic-session-2", "state": "resume_sent"]]]
            data["strategy"] = strategy
            data["busy"] = true
        case "uncertain":
            // A renewal whose reply was lost; the service reconciles it on its own.
            var list = data["accounts"] as! [[String: Any]]
            let index = list.firstIndex { $0["id"] as? String == "synthetic-claude" }!
            list[index]["state"] = "uncertain"
            list[index]["message"] = "续期请求没有收到回应；稍后自动用同一凭据重新确认，无需操作"
            data["accounts"] = list
        case "claude2":
            // A second, non-current Claude account to switch to in place.
            var list = data["accounts"] as! [[String: Any]]
            var second = list.first { $0["provider"] as? String == "claude" }!
            second["id"] = "synthetic-claude-b"; second["label"] = "Claude 备用"; second["identity"] = "b***@example.invalid"
            second["native"] = false; second["state"] = "healthy"; second["message"] = ""; second["expires_at"] = now + 3600
            // Switched off earlier at 9:00; switching on again keeps that hour.
            second["warmup"] = ["enabled": false, "hour": 9, "running": false]
            list.append(second)
            data["accounts"] = list
        case "deskquota":
            // Quota through Claude 桌面's own sign-in is on: work reads its quota that way, lab has no usable token.
            var desktop = claudeDesktop(now)
            desktop["token_quota"] = ["enabled": true, "state": "ready", "message": "已读到 Claude 桌面的登录"]
            var rows = desktop["accounts"] as! [[String: Any]]
            rows[1]["token_quota"] = ["state": "ready", "message": "额度已更新", "checked_at": now - 90,
                                      "windows": [["label": "5 小时窗口", "used_percent": 41, "resets_at_iso": iso(2.2 * 3600)],
                                                  ["label": "7 天窗口", "used_percent": 63, "resets_at_iso": iso(3.4 * 86400)]]]
            rows[2]["token_quota"] = ["state": "no_token", "message": "这个账号还没在 Claude 桌面用过 Code 模式", "checked_at": NSNull(), "windows": []]
            desktop["accounts"] = rows
            data["claude_desktop"] = desktop
        case "coderelayon", "coderelayupdate":
            // Code 无感换号 installed and active on a same-Team account; 2 accounts keep the footer visible.
            // coderelayupdate: AuthBaton carries a newer plugin than the one installed (12-02).
            var desktop = claudeDesktop(now)
            let rows = (desktop["accounts"] as! [[String: Any]]).prefix(2)
            desktop["accounts"] = Array(rows)
            desktop["code_relay"] = [
                "enabled": true, "install_state": scenario == "coderelayupdate" ? "needs_update" : "installed", "state": "active",
                "message": "已开启 · 当前账号 Claude 当前账号",
                "active_label": "Claude 当前账号", "same_team": true,
                "busy": false, "relayed_count": 3,
            ]
            data["claude_desktop"] = desktop
        case "coderelaydesk":
            // Pure-Desktop mode with Code 无感换号 on: 1 desktop shell login + 1 AuthBaton-only same-Team Code account.
            var list = data["accounts"] as! [[String: Any]]
            var second = list.first { $0["provider"] as? String == "claude" }!
            second["id"] = "synthetic-claude-b"; second["label"] = "Claude 备用"; second["identity"] = "b***@example.invalid"
            second["native"] = false; second["state"] = "healthy"; second["message"] = ""; second["expires_at"] = now + 3600
            second["warmup"] = ["enabled": false, "hour": 9, "running": false]
            list.append(second)
            data["accounts"] = list
            var desktop = claudeDesktop(now)
            var rows = Array((desktop["accounts"] as! [[String: Any]]).prefix(1))
            rows[0]["in_use"] = true
            desktop["accounts"] = rows
            desktop["code_relay"] = [
                "enabled": true, "install_state": "installed", "state": "active",
                "message": "已开启 · 当前账号 Claude 当前账号",
                "active_label": "Claude 当前账号", "same_team": true,
                "busy": false, "relayed_count": 1,
            ]
            data["claude_desktop"] = desktop
        case "loginsoon", "loginavailable", "loginstale", "loginblocked", "logindual", "loginbothblocked":
            inUse(&data, "inusesame", now: now)
            var desktop = data["claude_desktop"] as! [String: Any]
            let blocked = scenario == "loginblocked" || scenario == "loginbothblocked"
            desktop["code_login"] = blocked ? "blocked" : scenario == "loginstale" ? "stale" : scenario == "loginsoon" ? "normal" : "available"
            if blocked { desktop["attention"] = "Claude 桌面需重新登录" }
            data["claude_desktop"] = desktop
            if ["loginsoon", "logindual", "loginbothblocked"].contains(scenario) {
                change(&data, "c-a") { row in
                    row["refresh_expires_at"] = now + 68 * 3600
                    row["login_notice"] = ["state": "soon", "days": 3, "expires_at": now + 68 * 3600, "message": "登录期限还剩约 3 天，建议提前重新登录"]
                }
            }
        case "coderelaydeskonly", "deskrelogin", "deskreloginoff":
            // Code 无感换号 on, but every account is only signed in to Claude 桌面: no Code account in AuthBaton yet.
            data["accounts"] = (data["accounts"] as! [[String: Any]]).filter { $0["provider"] as? String != "claude" }
            var desktop = claudeDesktop(now)
            var rows = Array((desktop["accounts"] as! [[String: Any]]).prefix(2))
            rows[0].removeValue(forKey: "linked_account")
            desktop["accounts"] = rows
            desktop["code_relay"] = [
                "enabled": scenario != "deskreloginoff", "install_state": "installed", "state": "waiting_account",
                "message": "请先登录至少一个同 Team 的 Code 账号，即可无感换号",
                "busy": false, "relayed_count": 0,
            ]
            // deskrelogin: Claude 桌面's log says its Code tab wants a new sign-in (12-01); …off with 无感换号 off.
            if scenario != "coderelaydeskonly" {
                desktop["code_login"] = "blocked"
                desktop["attention"] = "Claude 桌面需重新登录"
            }
            data["claude_desktop"] = desktop
        case "warmauto":
            inUse(&data, "inuse", now: now)
            warmAuto(&data, now: now)
        case let name where name.hasPrefix("inuse"):
            inUse(&data, name, now: now)
        case let name where name.hasPrefix("order"):
            // Claude's queue in auto order (12-01, Gemini 稿): the Claude page of "inuse" with the service's ranking.
            inUse(&data, name == "orderrulesoff" ? "inuserulesoff" : "inuse", now: now)
            order(&data, name, now: now)
        case "codexorder", "codexorderoff":
            // The Codex queue in auto order, waiting for Codex's tasks to end to switch back to nova; or auto order off.
            data["desktop"] = ["enabled": true, "connected": true, "managed": true, "auto_takeover": false, "busy": false, "message": "已连接主窗口", "selected": "synthetic-orbit"]
            codexOrder(&data, on: scenario == "codexorder", now: now)
        case "claudeboth":
            // Claude 备用 also has nova's desktop login: its 换上 can move Claude Code, Claude 桌面 or both.
            var list = data["accounts"] as! [[String: Any]]
            var second = list.first { $0["provider"] as? String == "claude" }!
            second["id"] = "synthetic-claude-b"; second["label"] = "Claude 备用"; second["identity"] = "b***@example.invalid"
            second["native"] = false; second["state"] = "healthy"; second["message"] = ""; second["expires_at"] = now + 3600
            second["warmup"] = ["enabled": false, "hour": 9, "running": false]
            list.append(second)
            data["accounts"] = list
            var desktop = claudeDesktop(now)
            var rows = desktop["accounts"] as! [[String: Any]]
            rows[0]["linked_account"] = "synthetic-claude-b"
            desktop["accounts"] = rows
            data["claude_desktop"] = desktop
        case "full":
            // Every window at 100% and a second Claude account: the widest an account card gets.
            var list = data["accounts"] as! [[String: Any]]
            var second = list.first { $0["provider"] as? String == "claude" }!
            second["id"] = "synthetic-claude-b"; second["label"] = "Claude 备用"; second["identity"] = "b***@example.invalid"
            second["native"] = false; second["state"] = "healthy"; second["message"] = ""; second["expires_at"] = now + 3600
            second["warmup"] = ["enabled": false, "hour": 9, "running": false]
            list.append(second)
            data["accounts"] = list.map { account -> [String: Any] in
                var account = account
                if var usage = account["usage"] as? [String: Any], let windows = usage["windows"] as? [[String: Any]] {
                    usage["windows"] = windows.map { window -> [String: Any] in var window = window; window["used_percent"] = 0; return window }
                    account["usage"] = usage
                }
                return account
            }
        case "claudelow", "claudelow5", "claudelowboth":
            // Two Claude accounts under rules with a 4% line, each with a Fable week. Claude 备用 is at the line
            // on its 7-day window (claudelow), its 5-hour window (claudelow5) or both (claudelowboth);
            // in claudelow the current account's Fable week is at the line too.
            func windows(five: Double, fiveIn: Double, week: Double, weekIn: Double, fable: Double) -> [[String: Any]] {
                [["label": "5 小时窗口", "used_percent": five, "resets_at_iso": iso(fiveIn)],
                 ["label": "7 天窗口", "used_percent": week, "resets_at_iso": iso(weekIn)],
                 ["label": "7 天窗口", "used_percent": fable, "scope": "Fable", "kind": "model", "resets_at_iso": iso(weekIn)]]
            }
            var list = data["accounts"] as! [[String: Any]]
            let index = list.firstIndex { $0["id"] as? String == "synthetic-claude" }!
            var first = list[index]
            var usage = first["usage"] as! [String: Any]
            usage["windows"] = windows(five: 38, fiveIn: 2.1 * 3600, week: 60, weekIn: 3.2 * 86400, fable: scenario == "claudelow" ? 97 : 41)
            first["usage"] = usage
            list[index] = first
            var second = first
            second["id"] = "synthetic-claude-b"; second["label"] = "Claude 备用"; second["identity"] = "b***@example.invalid"
            second["native"] = false; second["state"] = "healthy"; second["message"] = ""; second["expires_at"] = now + 3600
            second["warmup"] = ["enabled": false, "hour": 9, "running": false]
            usage["windows"] = scenario == "claudelow" ? windows(five: 10, fiveIn: 4.4 * 3600, week: 98, weekIn: 2.2 * 86400, fable: 12)
                : scenario == "claudelow5" ? windows(five: 100, fiveIn: 2.3 * 3600, week: 39, weekIn: 4.1 * 86400, fable: 12)
                : windows(five: 100, fiveIn: 2.3 * 3600, week: 99, weekIn: 2.2 * 86400, fable: 12)
            second["usage"] = usage
            list.append(second)
            data["accounts"] = list
            var strategy = data["strategy"] as! [String: Any]
            var config = strategy["config"] as! [String: Any]
            config["accounts"] = (config["accounts"] as! [[String: Any]])
                + [["id": "synthetic-claude", "order": "switch_first", "participate": true, "below": 4],
                   ["id": "synthetic-claude-b", "order": "switch_first", "participate": true, "below": 4]]
            strategy["config"] = config
            // The only other account in the queue is at its line.
            strategy["depleted_claude"] = true
            data["strategy"] = strategy
        case "switchblock":
            // Saved logins a switch must not use yet: one needs a new login, one an unsaved renewal,
            // one a renewal whose reply was lost.
            var list = data["accounts"] as! [[String: Any]]
            list[0]["state"] = "reauth"; list[0]["message"] = "合成：刷新令牌已失效，需要重新登录"
            list[3]["state"] = "unsaved"; list[3]["message"] = "合成：续期结果尚未写入"
            var second = list.first { $0["provider"] as? String == "claude" }!
            second["id"] = "synthetic-claude-b"; second["label"] = "Claude 备用"; second["identity"] = "b***@example.invalid"
            second["native"] = false; second["state"] = "uncertain"; second["message"] = "续期请求没有收到回应；稍后自动用同一凭据重新确认，无需操作"
            list.append(second)
            data["accounts"] = list
        case let name where name.hasPrefix("cloud"):
            cloudScenario(&data, name)
        case "many":
            // More accounts than the strategy takes rules for (32).
            var list = data["accounts"] as! [[String: Any]]
            for n in 1...31 {
                list.append(codex(String(format: "synthetic-extra-%02d", n), String(format: "Codex · extra %02d", n), "x\(n)***@example.invalid",
                                  plan: "plus", native: false, state: "healthy", used: 10, resetDays: 3, credits: []))
            }
            data["accounts"] = list
            // Rules for 01–28, left out of the relay: with the 4 above that is the 32 the service takes.
            config(&data) { config in
                config["accounts"] = (config["accounts"] as! [[String: Any]])
                    + (1...28).map { ["id": String(format: "synthetic-extra-%02d", $0), "order": "switch_only", "participate": false, "below": 3] }
            }
        default: break
        }
        // What the service's relay_target gives Codex: an account only while Codex 桌面 is connected (11-25).
        if var strategy = data["strategy"] as? [String: Any], let config = strategy["config"] as? [String: Any],
           (config["enabled"] as? [String: Bool])?["codex"] == true,
           let desktop = data["desktop"] as? [String: Any], desktop["connected"] as? Bool == true, strategy["next_codex"] == nil {
            strategy["next_codex"] = "synthetic-p"
            data["strategy"] = strategy
        }
        return data
    }
    // The user's own authentication centre, paired: this Mac and one more (both names synthetic).
    static func pairCloud(_ data: inout [String: Any], this: String = "测试 MacBook Pro", other: String = "lab Mac mini") {
        data["cloud"] = ["endpoint": "https://auth.example.invalid", "label": this, "paired": true, "busy": false, "checked_at": now - 20,
                         "admin_url": "https://auth.example.invalid/admin",
                         "devices": [["id": "device-this", "label": this, "last_seen": now - 20, "this": true],
                                     ["id": "device-other", "label": other, "last_seen": now - 180, "this": false]]]
    }

    // Who renews an account, as the service publishes it next to the account.
    static func renewal(_ id: String?, maintainer: String = "cloud", origin: String = "this", fresh: Bool = false, transfer: [String: Any]? = nil,
                        error: String? = nil, usedBy: [[String: Any]] = []) -> [String: Any] {
        let cloud = maintainer == "cloud"
        return ["id": id ?? NSNull(), "maintainer": maintainer, "origin": origin, "fresh": fresh, "transfer": transfer ?? NSNull(),
                "state": cloud ? (error == nil ? "ready" : "reauthorization_required") : NSNull(), "error": error ?? NSNull(), "used_by": usedBy,
                "last_refresh": cloud ? now - 14 * 60 : NSNull(), "next_refresh": cloud ? now + 6 * 3600 : NSNull(),
                "access_expires_at": cloud ? now + 6.25 * 3600 : NSNull()]
    }

    // Accounts renewed by the user's authentication centre next to this Mac's own (the 11-25 Neon drafts).
    static func cloudScenario(_ data: inout [String: Any], _ name: String) {
        pairCloud(&data)
        // Codex 桌面 connected, so no connection band stands between the header and the cards.
        data["desktop"] = ["enabled": true, "connected": true, "managed": true, "auto_takeover": false, "busy": false, "message": "已连接主窗口", "selected": "synthetic-orbit"]
        let here: [String: Any] = ["label": "测试 MacBook Pro", "at": now - 30, "this": true]
        let lab: [String: Any] = ["label": "lab Mac mini", "at": now - 180, "this": false]
        // The service still marks a row the centre keeps with the old mode's state; the UI goes by its cloud.
        func renewed(_ account: inout [String: Any], _ cloud: [String: Any]) {
            account["cloud"] = cloud
            if cloud["maintainer"] as? String == "cloud" {
                account["state"] = "cloud_managed"; account["automatic"] = false; account["message"] = "凭据由个人云端维护"
            } else {
                account["state"] = "cloud_transfer"; account["automatic"] = false; account["message"] = "云端交接中"
            }
        }
        switch name {
        case "cloudmix":
            // Codex: nova renewed by the centre, last used on lab Mac mini too. Claude (the in-use page): Code's beta-3 came
            // from another Mac, beta-2 went up from this one; desk-only can never go up.
            change(&data, "synthetic-nova") { renewed(&$0, renewal("cloud-nova", usedBy: [lab, here])) }
            inUse(&data, "inuse", now: now)
            change(&data, "c-b3") { renewed(&$0, renewal("cloud-b3", origin: "other", usedBy: [here, lab])) }
            change(&data, "c-b2") { renewed(&$0, renewal("cloud-b2", usedBy: [here])) }
            // Claude 桌面 in use on the account only it has signed in: its card's 转到云端续期… says why it cannot go up.
            var desktop = data["claude_desktop"] as! [String: Any]
            desktop["accounts"] = (desktop["accounts"] as! [[String: Any]]).map { row -> [String: Any] in
                var row = row
                row["in_use"] = row["handle"] as? String == "h-desk"
                return row
            }
            data["claude_desktop"] = desktop
        case "cloudtransfer":
            // The four states of a move: to the centre under way (个人) and failed (lab team), back to this Mac under
            // way (nova) and failed (orbit, in use).
            change(&data, "synthetic-p") { renewed(&$0, renewal(nil, maintainer: "local", transfer: ["direction": "to_cloud", "running": true])) }
            change(&data, "synthetic-team") {
                renewed(&$0, renewal(nil, maintainer: "local", transfer: ["direction": "to_cloud", "running": false, "error": "认证中心连接超时"]))
            }
            change(&data, "synthetic-nova") { renewed(&$0, renewal("cloud-nova", transfer: ["direction": "to_local", "running": true], usedBy: [here])) }
            change(&data, "synthetic-orbit") {
                renewed(&$0, renewal("cloud-orbit", transfer: ["direction": "to_local", "running": false, "error": "认证中心返回 503，未能迁回凭据。"],
                                     usedBy: [here]))
            }
        case "cloudtrouble":
            // The centre could not renew the Claude account in use; nova is fine. One state is newer than this build.
            change(&data, "synthetic-nova") { renewed(&$0, renewal("cloud-nova", usedBy: [here])) }
            change(&data, "synthetic-claude") { renewed(&$0, renewal("cloud-claude", error: "续期被拒（刷新凭据已失效），需重新登录以恢复云端续期。", usedBy: [here])) }
            change(&data, "synthetic-p") { $0["state"] = "synthetic_future"; $0["message"] = "合成：这个版本不认识的状态" }
        case "cloudexpiring":
            // The centre renews both, but their sign-ins run out in 3 days: one in use, one waiting.
            inUse(&data, "inusesame", now: now)
            for id in ["c-a", "c-b2"] {
                change(&data, id) {
                    renewed(&$0, renewal("cloud-\(id)", usedBy: [here]))
                    $0["refresh_expires_at"] = now + 68 * 3600
                    $0["login_notice"] = ["state": "soon", "days": 3, "expires_at": now + 68 * 3600, "message": "登录期限还剩约 3 天，建议提前重新登录"]
                }
            }
        case "cloudother":
            // Another Mac: nova just came from 测试 MacBook Pro through the centre, with no relay rule yet.
            pairCloud(&data, this: "lab Mac mini", other: "测试 MacBook Pro")
            data["accounts"] = (data["accounts"] as! [[String: Any]]).filter { ["synthetic-orbit", "synthetic-nova", "synthetic-claude"].contains($0["id"] as? String ?? "") }
            change(&data, "synthetic-nova") {
                renewed(&$0, renewal("cloud-nova", origin: "other", fresh: true, usedBy: [["label": "测试 MacBook Pro", "at": now - 120, "this": false]]))
            }
            config(&data) { $0["accounts"] = ($0["accounts"] as! [[String: Any]]).filter { $0["id"] as? String == "synthetic-orbit" } }
        default: break
        }
    }

    static let snapshot = #"{"checked_at":1790649075,"service_version":"0.15.0","verification":"仅检查本地凭据和 Claude CLI 登录状态，未请求模型，也未验证刷新能力。","providers":[{"id":"codex","name":"Codex","state":"configured","auth_kind":"ChatGPT OAuth","summary":"本地 access token 尚未到期","source":"~/.codex/auth.json","expires_at":1790778068,"details":[]},{"id":"claude","name":"Claude Code","state":"configured","auth_kind":"Claude 订阅","summary":"Claude CLI 显示已登录","source":"/opt/homebrew/bin/claude","expires_at":null,"details":[]},{"id":"pi","name":"pi · OpenAI Codex","state":"configured","auth_kind":"AuthBaton 本机服务","summary":"已安装统一账号插件","source":"~/.pi/agent/auth.json","expires_at":null,"details":[]}]}"#

    // `action` is the desktop's report on the latest switch attempt, as the service publishes it.
    @MainActor static func load(_ scenario: String, into state: ServiceController, action: [String: Any]? = nil) {
        var data = directory(scenario.hasPrefix("grok") ? "antigravity" : scenario)
        if scenario.hasPrefix("grok") {
            let time = Int(Date().timeIntervalSince1970)
            func row(_ id: String, _ percent: Int, _ hours: Int) -> [String: Any] {
                ["id": id, "label": id, "team": "Studio", "eligible": true, "participate": true,
                 "quota": ["remaining": percent, "checked": time - 120, "period": "周", "end": time + hours * 3600,
                           "prepaid": 1250, "used": 800, "cap": 3000] as [String: Any]]
            }
            let remote: [String: Any] = ["paired": true, "enabled": true, "custody": false, "transfer": false, "rows": [],
                                        "sources": 1, "external": [["id": "sample", "source_id": "sample-source", "label": "Rowan", "source": "benchmark-harness",
                                        "allowed": false, "granted": false, "joined": false, "remaining": 76, "checked": time - 150]]]
            var status: [String: Any] = [
                "installed": true, "busy": false, "managed": false, "automatic": false, "smart": false, "edited": false,
                "cli": "/usr/local/bin/grok", "dir": "~/.grok", "group": 0, "limit": 3, "leader": true, "windows": 2,
                "checked": time - 120, "hold": 0, "version": "1.0.106", "active": "Atlas", "login": "atlas@example.com",
                "team": "Studio", "records": [], "remote": remote, "accounts": [row("Atlas", 68, 80), row("Birch", 82, 104), row("Ceres", 37, 26)]
            ]
            if scenario == "groksolo" {
                var local = remote
                local["external"] = []
                status["remote"] = local
                status["smart"] = true
                var solo = row("atlas@example.com", 99, 88)
                solo["quota"] = ["remaining": 99, "checked": time - 120, "period": "周", "end": time + 88 * 3600, "prepaid": 0] as [String: Any]
                status["accounts"] = [solo]
                status["active"] = "atlas@example.com"
                status.removeValue(forKey: "windows")
            }
            if ["grokon", "grokopen", "grokheld", "grokwide"].contains(scenario) {
                status["automatic"] = true
                status["smart"] = true
                status["next"] = "Ceres"
                if scenario == "grokheld" { status["hold"] = time + 3600 }
            }
            if scenario.hasPrefix("grokcloud") {
                pairCloud(&data)
                let single = scenario != "grokcloudqueue"
                let denied = scenario == "grokcloudrevoked"
                var cloud = remote
                cloud["binding"] = "Atlas"
                cloud["custody"] = true
                cloud["external"] = []
                status["group"] = 1
                status["managed"] = true
                status["smart"] = true
                status["automatic"] = !single
                status.removeValue(forKey: "login")
                status.removeValue(forKey: "windows")
                status.removeValue(forKey: "leader")
                var atlas = row("Atlas", 87, 84)
                atlas["label"] = "atlas@example.com"
                let amounts = ["grokcloudamount", "grokcloudcredit", "grokcloudpage"].contains(scenario)
                atlas["dashboard"] = ["subject": GrokWeek.digest("atlas"), "owner": amounts ? "sample-week" : "sample-percent"]
                atlas["quota"] = ["remaining": amounts ? 72 : 87, "checked": time - 120, "period": "周",
                                  "end": time + 84 * 3600, "prepaid": scenario == "grokcloudcredit" ? 1250 : 0,
                                  "used": scenario == "grokcloudover" ? 800 : 0] as [String: Any]
                var rows = single ? [atlas] : [atlas,row("Birch", 75, 67),row("Ceres", 44, 26)]
                for i in rows.indices { rows[i]["cloud_renewal"] = i != 2 }
                if !single { status["next"] = "Birch" }
                cloud["rows"] = rows.map { item -> [String: Any] in
                    var data: [String: Any] = ["id": item["id"]!, "label": "a*** · Studio", "creator": true,
                                              "granted": !denied, "requested": false, "state": "ready", "automatic": item["cloud_renewal"]!]
                    if !denied { data["quota"] = item["quota"] }
                    if single { data["devices"] = [["id": "mac", "label": "MacBook Pro", "pending": false, "permitted": true]] }
                    return data
                }
                if denied {
                    cloud["lease_status"] = "来源未授权或已断开，不能再领取登录。"
                    status.removeValue(forKey: "active")
                }
                status["accounts"] = denied ? [] : rows
                status["remote"] = cloud
            }
            if scenario == "grokfirst" { status.removeValue(forKey: "active"); status["accounts"] = [] }
            if scenario == "grokwait" { status["pending"] = ["target": "Birch", "at": time, "auto": false] as [String: Any] }
            data["grok"] = status
        }
        if let action, var desktop = data["desktop"] as? [String: Any] {
            desktop["action"] = action
            data["desktop"] = desktop
        }
        state.directory = try! decoder.decode(AccountDirectory.self, from: JSONSerialization.data(withJSONObject: data))
        state.snapshot = try! decoder.decode(Snapshot.self, from: Data(snapshot.utf8))
    }
}

// MARK: Rendering

@MainActor func makeWindow<V: View>(_ view: V, size: NSSize, appearance: String = "light", chrome: Bool = true) -> (NSWindow, NSView) {
    let root = view.environmentObject(ServiceController.shared).tint(Palette.solid)
        .environment(\.grokWeeklyRead, { request in
            guard request.identity.owner == "sample-week" else { return nil }
            return GrokWeek(used: 1292, budget: 4615)
        })
        .preferredColorScheme(appearance == "dark" ? .dark : .light)
    let host = NSHostingView(rootView: root)
    // Bridge .toolbar/.navigationTitle into the window like the real Window scene does.
    host.sceneBridgingOptions = .all
    host.appearance = NSAppearance(named: appearance == "dark" ? .darkAqua : .aqua)
    let window = KeyWindow(contentRect: NSRect(origin: NSPoint(x: 40, y: 40), size: size),
                          styleMask: chrome ? [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView] : [.borderless],
                          backing: .buffered, defer: false)
    window.appearance = host.appearance
    // The app's window hides its title bar and lets the sidebar run up under the traffic lights.
    if chrome {
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
    }
    window.isReleasedWhenClosed = false
    window.contentView = host
    window.setContentSize(size)
    return (window, host)
}

extension NSView {
    var subviewsDeep: [NSView] { subviews + subviews.flatMap(\.subviewsDeep) }
}

@MainActor func capture(_ window: NSWindow) -> NSBitmapImageRep {
    // The frame view includes the toolbar and title; the hosting view alone misses them.
    let frame = window.contentView!.superview ?? window.contentView!
    // macOS 26 glass (the sidebar) caches as solid black: capture the page without it,
    // then paint each glass view's content back on top over the window colour.
    func glass(_ view: NSView) -> [NSGlassEffectView] {
        ((view as? NSGlassEffectView).map { [$0] } ?? []) + view.subviews.flatMap(glass)
    }
    let panes = glass(frame).filter { !$0.isHidden }
    panes.forEach { $0.isHidden = true }
    let base = frame.bitmapImageRepForCachingDisplay(in: frame.bounds)!
    frame.cacheDisplay(in: frame.bounds, to: base)
    panes.forEach { $0.isHidden = false }
    guard !panes.isEmpty else { return base }
    let image = NSImage(size: frame.bounds.size)
    image.addRepresentation(base)
    let output = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: base.pixelsWide, pixelsHigh: base.pixelsHigh, bitsPerSample: 8,
                                  samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    output.size = frame.bounds.size
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: output)
    window.effectiveAppearance.performAsCurrentDrawingAppearance {
        NSColor.windowBackgroundColor.setFill()
        for pane in panes { pane.convert(pane.bounds, to: frame).fill() }
    }
    base.draw(in: frame.bounds, from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
    // Table rows inside the glass do not cache through their scroll view; draw each row cell directly.
    func rows(_ view: NSView) -> [NSView] {
        let name = String(describing: Swift.type(of: view))
        if name.hasPrefix("CellHostingView") || view is NSHostingView<AnyView> || view.superview.map({ String(describing: Swift.type(of: $0)).hasPrefix("ListTableHeaderView") }) == true {
            return [view]
        }
        return view.subviews.flatMap(rows)
    }
    for pane in panes {
        for case let row as NSTableRowView in pane.subviewsDeep where row.isSelected {
            NSColor(Palette.solid).withAlphaComponent(0.14).setFill()
            NSBezierPath(roundedRect: row.convert(row.bounds, to: frame).insetBy(dx: 10, dy: 0), xRadius: 8, yRadius: 8).fill()
        }
        for cell in rows(pane) where !cell.isHidden && cell.bounds.height > 0 {
            let bitmap = cell.bitmapImageRepForCachingDisplay(in: cell.bounds)!
            cell.cacheDisplay(in: cell.bounds, to: bitmap)
            bitmap.draw(in: cell.convert(cell.bounds, to: frame), from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
        }
    }
    NSGraphicsContext.restoreGraphicsState()
    return output
}

// A background process cannot become frontmost, so emulate it: inactive windows draw grey accents,
// and destructive buttons ignore clicks in them. Our own windows need the subclass to draw as key;
// the swizzle covers the sheets SwiftUI creates.
final class ActiveApp: NSApplication {
    override var isActive: Bool { true }
}

final class KeyWindow: NSWindow {
    override var isKeyWindow: Bool { true }
    override var canBecomeKey: Bool { true }
    // A window behind the editor can still be the subject of a synthetic activity preview.
    var simulatedVisibility: Bool? = ProcessInfo.processInfo.environment["RELAY_TOKENS"] == nil ? nil : true {
        didSet { NotificationCenter.default.post(name: NSWindow.didChangeOcclusionStateNotification, object: self) }
    }
    override var occlusionState: NSWindow.OcclusionState {
        guard let visible = simulatedVisibility else { return super.occlusionState }
        return visible ? .visible : []
    }
    // Wide renders (1600) are larger than a laptop screen; keep the size asked for.
    override func constrainFrameRect(_ frameRect: NSRect, to screen: NSScreen?) -> NSRect { frameRect }
}

extension NSWindow {
    @objc var previewIsKeyWindow: Bool { true }
    static func pretendKey() {
        method_exchangeImplementations(class_getInstanceMethod(NSWindow.self, #selector(getter: NSWindow.isKeyWindow))!,
                                       class_getInstanceMethod(NSWindow.self, #selector(getter: NSWindow.previewIsKeyWindow))!)
    }
}

@MainActor func render<V: View>(_ view: V, size: NSSize?, appearance: String, to url: URL) -> NSSize {
    let fitting = size ?? NSHostingView(rootView: view.environmentObject(ServiceController.shared)).fittingSize
    let (window, host) = makeWindow(view, size: fitting, appearance: appearance, chrome: size != nil)
    host.layoutSubtreeIfNeeded()
    // Off-screen windows skip list rows and keep the inactive look; show it briefly instead.
    window.makeKeyAndOrderFront(nil)
    RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.8))
    try! capture(window).representation(using: .png, properties: [:])!.write(to: url)
    window.orderOut(nil)
    return fitting
}

// MARK: In-process interaction
// SwiftUI elements are not in the accessibility tree without TCC trust, so the driver reads the
// rendered windows with Vision OCR and clicks with synthetic mouse events sent to our own windows.

@MainActor enum Driver {
    struct Hit {
        let window: NSWindow
        let text: String
        let rect: CGRect   // window coordinates
        var center: NSPoint { NSPoint(x: rect.midX, y: rect.midY) }
    }

    static var menuChoice: String?
    static var lastMenu: [(title: String, enabled: Bool)] = []
    // The second line under an item's title, where the menu has one.
    static var lastSubtitles: [String: String] = [:]

    static func settle(_ seconds: Double = 0.5) { RunLoop.current.run(until: Date(timeIntervalSinceNow: seconds)) }

    // Front-most first: sheets and popovers before the window they belong to.
    static func windows() -> [NSWindow] {
        func rank(_ window: NSWindow) -> Int {
            if window.sheetParent != nil { return 2 }
            return String(describing: Swift.type(of: window)).contains("Popover") ? 1 : 0
        }
        return NSApp.windows.filter { $0.isVisible && $0.frame.width > 40 && $0.contentView != nil }.sorted { rank($0) > rank($1) }
    }

    static func normalize(_ text: String) -> String {
        // SF draws a capital I and a small l alike, and OCR mixes them up ("Iab team"); fold both sides.
        var result = text.replacingOccurrences(of: "I", with: "l").lowercased().replacingOccurrences(of: " ", with: "")
        for (from, to) in [("～", "~"), ("：", ":"), ("，", ","), ("（", "("), ("）", ")"), ("…", "..."), ("⋯", "..."), ("「", ""), ("」", ""),
                           ("·", "."), ("・", "."), ("•", "."), ("；", ";"), ("？", "?"), ("！", "!"),
                           // OCR sometimes reads 换 and 满 as their traditional forms, and in small text 底 as 厎, 未 as 末, 撤 as 撒,
                           // … as ⋯ (the app never writes 厎, 末, 撒 or ⋯).
                           ("換", "换"), ("滿", "满"), ("厎", "底"), ("末", "未"), ("撒", "撤"),
                           // 桌 in a tinted button reads as 泉 (11-26); the app never writes 泉.
                           ("泉", "桌"),
                           // Vision reads 自动 as 目动 in the relay heading and compact warm-up times.
                           ("目动", "自动")] {
            result = result.replacingOccurrences(of: from, with: to)
        }
        return result
    }

    static func read(_ window: NSWindow) -> [Hit] {
        guard let image = capture(window).cgImage else { return [] }
        let bounds = CGRect(x: 0, y: 0, width: image.width, height: image.height)
        // Vision finds nothing on transparent pixels; flatten onto an opaque page first.
        let context = CGContext(data: nil, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: 0,
                                space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
        context.setFillColor(CGColor(gray: 1, alpha: 1))
        context.fill(bounds)
        context.draw(image, in: bounds)
        let request = VNRecognizeTextRequest()
        request.recognitionLanguages = ["zh-Hans", "en-US"]
        request.recognitionLevel = .accurate
        request.usesLanguageCorrection = false
        try? VNImageRequestHandler(cgImage: context.makeImage()!).perform([request])
        let size = (window.contentView!.superview ?? window.contentView!).bounds.size
        func place(_ box: CGRect) -> CGRect {
            CGRect(x: box.minX * size.width, y: box.minY * size.height, width: box.width * size.width, height: box.height * size.height)
        }
        return (request.results ?? []).flatMap { observation -> [Hit] in
            guard let candidate = observation.topCandidates(1).first else { return [] }
            return [Hit(window: window, text: candidate.string, rect: place(observation.boundingBox))]
        }
    }

    // `suffix` picks a button whose OCR line carries a leading glyph over prose that quotes its label.
    enum Match { case exact, prefix, suffix, contains, within(String) }

    // Exact lines first, then lines containing the text; top-to-bottom, left-to-right.
    static func hits(_ wanted: String, _ match: Match = .contains) -> [Hit] {
        let key = normalize(wanted)
        for window in windows() {
            let lines = read(window)
            var found: [Hit]
            switch match {
            case .exact: found = lines.filter { normalize($0.text) == key }
            case .prefix: found = lines.filter { normalize($0.text).hasPrefix(key) }.compactMap { narrow($0, to: key) }
            case .suffix: found = lines.filter { normalize($0.text).hasSuffix(key) }.compactMap { narrow($0, to: key) }
            case .contains:
                found = lines.filter { normalize($0.text) == key }
                if found.isEmpty { found = lines.compactMap { narrow($0, to: key) } }
            case .within(let line): found = lines.filter { normalize($0.text).contains(normalize(line)) }.compactMap { narrow($0, to: key) }
            }
            if !found.isEmpty { return found.sorted { ($0.rect.maxY, -$0.rect.minX) > ($1.rect.maxY, -$1.rect.minX) } }
        }
        return []
    }

    // OCR often merges neighbouring labels into one line; aim at the wanted part by character position.
    static func narrow(_ hit: Hit, to key: String) -> Hit? {
        let line = normalize(hit.text)
        guard let range = line.range(of: key), !line.isEmpty else { return nil }
        let count = CGFloat(line.count)
        let start = CGFloat(line.distance(from: line.startIndex, to: range.lowerBound)) / count
        let width = CGFloat(key.count) / count
        return Hit(window: hit.window, text: hit.text,
                   rect: CGRect(x: hit.rect.minX + hit.rect.width * start, y: hit.rect.minY, width: hit.rect.width * width, height: hit.rect.height))
    }

    // Polls briefly so transitions can finish; a negative check simply waits the full second.
    static func visible(_ wanted: String, wait: Double = 1) -> Bool {
        let key = normalize(wanted)
        let deadline = Date(timeIntervalSinceNow: wait)
        repeat {
            if windows().contains(where: { window in read(window).contains { normalize($0.text).contains(key) } }) { return true }
            settle(0.25)
        } while Date() < deadline
        return false
    }

    static func text() -> [String] { windows().flatMap { read($0).map(\.text) } }

    // Lines that contain the text, exact or not: hits() keeps only exact ones when there are any.
    static func count(_ wanted: String) -> Int {
        let key = normalize(wanted)
        return text().filter { normalize($0).contains(key) }.count
    }

    static func click(_ window: NSWindow, _ point: NSPoint, settle wait: Double = 0.5, throughApp: Bool = false) {
        drag(window, from: point, to: point, settle: wait, throughApp: throughApp)
    }

    static func drag(_ window: NSWindow, from start: NSPoint, to end: NSPoint, settle wait: Double = 0.25, throughApp: Bool = false) {
        func event(_ type: NSEvent.EventType, _ point: NSPoint) -> NSEvent {
            NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                               windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)!
        }
        if ProcessInfo.processInfo.environment["DRIVER_DEBUG"] != nil, let frame = window.contentView?.superview {
            print("    mouse \(Int(start.x)),\(Int(start.y)) → \(Int(end.x)),\(Int(end.y)) in \(Swift.type(of: window)) key=\(window.isKeyWindow) → \(frame.hitTest(start).map { String(describing: Swift.type(of: $0)).prefix(60) } ?? "nil")")
        }
        // AppKit controls track the mouse with nextEvent, so the drag and release must already be queued.
        if start != end {
            let mid = NSPoint(x: (start.x + end.x) / 2, y: (start.y + end.y) / 2)
            NSApp.postEvent(event(.leftMouseDragged, mid), atStart: false)
            NSApp.postEvent(event(.leftMouseDragged, end), atStart: false)
        }
        NSApp.postEvent(event(.leftMouseUp, end), atStart: false)
        // Window dispatch skips application-local event monitors.
        let down = event(.leftMouseDown, start)
        if throughApp { NSApp.sendEvent(down) } else { window.sendEvent(down) }
        while let next = NSApp.nextEvent(matching: [.leftMouseDragged, .leftMouseUp], until: Date(), inMode: .default, dequeue: true) {
            window.sendEvent(next)
            if next.type == .leftMouseUp { break }
        }
        settle(wait)
    }

    // Exercise real mouse selection and its copy responder without changing the user's clipboard.
    static func selectText(_ hit: Hit, endY: CGFloat? = nil) -> String? {
        let window = hit.window
        guard let view = window.contentView?.superview?.hitTest(hit.center), view.responds(to: #selector(NSText.copy(_:))) else { return nil }
        let rect = view.convert(view.bounds, to: nil)
        drag(window, from: NSPoint(x: rect.minX + 0.5, y: rect.midY), to: NSPoint(x: rect.maxX + 2, y: endY ?? rect.midY))
        if ProcessInfo.processInfo.environment["DRIVER_DEBUG"] != nil {
            print("    first responder \(String(describing: window.firstResponder)), selected view \(view)")
        }
        guard window.firstResponder === view,
              let requestor = view.validRequestor(forSendType: .string, returnType: nil) as? NSServicesMenuRequestor else { return nil }
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        guard requestor.writeSelection?(to: board, types: [.string]) == true else { return nil }
        return board.string(forType: .string)
    }

    // A right-click: a view's context menu opens from the right mouse-down, and runs the same tracking loop a "…" menu does.
    static func rightClick(_ window: NSWindow, _ point: NSPoint) {
        func event(_ type: NSEvent.EventType) -> NSEvent {
            NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                               windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)!
        }
        NSApp.postEvent(event(.rightMouseUp), atStart: false)
        // Dequeue the press too, so AppKit hit testing sees the right button in currentEvent.
        NSApp.postEvent(event(.rightMouseDown), atStart: true)
        if let down = NSApp.nextEvent(matching: .rightMouseDown, until: Date(), inMode: .default, dequeue: true) { window.sendEvent(down) }
        if let up = NSApp.nextEvent(matching: .rightMouseUp, until: Date(), inMode: .default, dequeue: true) { window.sendEvent(up) }
        settle()
    }

    @discardableResult static func press(_ wanted: String, _ match: Match = .contains, nth: Int = 0) -> Bool {
        // Wait until the target exists and has stopped moving: sheets, alerts and save bars animate in.
        var found = hits(wanted, match)
        let deadline = Date(timeIntervalSinceNow: 2)
        while Date() < deadline {
            settle(0.2)
            let again = hits(wanted, match)
            if found.count > nth, again.count > nth, found[nth].window == again[nth].window,
               abs(found[nth].rect.midX - again[nth].rect.midX) < 2, abs(found[nth].rect.midY - again[nth].rect.midY) < 2 { break }
            found = again
        }
        guard found.count > nth else {
            print("  ✗ 找不到「\(wanted)」；最前窗口可见：\(windows().first.map { read($0).map(\.text).joined(separator: " | ") } ?? "")")
            return false
        }
        click(found[nth].window, found[nth].center)
        return true
    }

    // SwiftUI menus run AppKit's modal tracking loop; pick the item from inside that loop.
    static func installMenuHook() {
        NotificationCenter.default.addObserver(forName: NSMenu.didBeginTrackingNotification, object: nil, queue: nil) { note in
            guard let menu = note.object as? NSMenu else { return }
            RunLoop.main.perform(inModes: [.eventTracking, .default, .modalPanel]) {
                MainActor.assumeIsolated {
                    lastMenu = menu.items.filter { !$0.isSeparatorItem }.map { ($0.title, $0.isEnabled) }
                    lastSubtitles = Dictionary(menu.items.compactMap { item in item.subtitle.map { (item.title, $0) } }, uniquingKeysWith: { first, _ in first })
                    let index = menuChoice.flatMap { choice in menu.items.firstIndex { $0.title == choice && $0.isEnabled } }
                    menuChoice = nil
                    menu.cancelTracking()
                    if let index { menu.performActionForItem(at: index) }
                }
            }
        }
    }

    // Focusable SwiftUI controls get an invisible AppKit stand-in with the control's frame. Icon-only
    // controls (the "…" menu, the move arrows) have no text for OCR, so they are found by size, right of a
    // label on its line; the nearest comes first.
    // square: false matches a pill of that height that is wider than it (▶| with a seal in the menu bar).
    static func controls(beside anchor: String, size: CGFloat, square: Bool = true) -> [(window: NSWindow, point: NSPoint)] {
        // The stand-ins are made when AppKit builds the key view loop, which a page switch does not redo.
        windows().forEach { $0.recalculateKeyViewLoop() }
        settle(0.2)
        let anchors = hits(anchor)
        var found: [(window: NSWindow, point: NSPoint, distance: CGFloat)] = []
        for window in windows() {
            for view in (window.contentView!.superview ?? window.contentView!).subviewsDeep
            where String(describing: Swift.type(of: view)) == "KeyViewProxy" && abs(view.bounds.height - size) < 1.5 && (square ? abs(view.bounds.width - size) < 1.5 : view.bounds.width > size + 4) {
                let rect = view.convert(view.bounds, to: nil)
                for hit in anchors where hit.window == window && rect.midX > hit.rect.maxX && abs(rect.midY - hit.rect.midY) < 34 {
                    found.append((window, NSPoint(x: rect.midX, y: rect.midY), rect.midX - hit.rect.maxX))
                }
            }
        }
        if found.isEmpty, ProcessInfo.processInfo.environment["DRIVER_DEBUG"] != nil {
            for window in windows() {
                let views = (window.contentView!.superview ?? window.contentView!).subviewsDeep
                let names = Dictionary(grouping: views, by: { String(describing: Swift.type(of: $0)).prefix(40) }).mapValues(\.count)
                print("    \(Swift.type(of: window)) anchors=\(anchors.filter { $0.window == window }.map { "\($0.text)@\(Int($0.rect.midX)),\(Int($0.rect.midY))" })")
                print("    views: \(names.sorted { $0.value > $1.value }.prefix(12).map { "\($0.key)×\($0.value)" })")
                for view in views where String(describing: Swift.type(of: view)).contains("Proxy") {
                    print("      \(Swift.type(of: view)) \(view.convert(view.bounds, to: nil).integral)")
                }
            }
        }
        return found.sorted { $0.distance < $1.distance }.map { ($0.window, $0.point) }
    }

    // The "…" menu next to an account's name.
    static func moreMenu(near name: String) -> (NSWindow, NSPoint)? { controls(beside: name, size: 26).first.map { ($0.window, $0.point) } }

    // A button on the same card as a label: below it, in its column, above the next card.
    static func near(_ anchor: String, _ wanted: String) -> Hit? {
        let targets = hits(wanted)
        for hit in hits(anchor) {
            let below = targets.filter { target in
                let drop = hit.rect.midY - target.rect.midY
                return target.window == hit.window && target.rect.midX > hit.rect.minX - 68 && target.rect.midX < hit.rect.minX + 340 && drop > 0 && drop < 187
            }
            if let nearest = below.max(by: { $0.rect.midY < $1.rect.midY }) { return nearest }
        }
        return nil
    }

    @discardableResult static func pressNear(_ anchor: String, _ wanted: String) -> Bool {
        guard let hit = near(anchor, wanted) else { return false }
        click(hit.window, hit.center)
        return true
    }

    // A label's control on its line, right of it: the 见底时 menu reads as its current choice.
    @discardableResult static func pressBeside(_ anchor: String, _ wanted: String) -> Bool {
        let targets = hits(wanted)
        for hit in hits(anchor) {
            let line = targets.filter { $0.window == hit.window && abs($0.rect.midY - hit.rect.midY) < 12 && $0.rect.minX >= hit.rect.maxX - 2 }
            if let target = line.min(by: { $0.rect.minX < $1.rect.minX }) {
                click(target.window, target.center)
                return true
            }
        }
        return false
    }

    static func views<T: NSView>(_ type: T.Type) -> [T] {
        func walk(_ view: NSView) -> [T] { ((view as? T).map { [$0] } ?? []) + view.subviews.flatMap(walk) }
        return windows().flatMap { window in walk(window.contentView!.superview ?? window.contentView!) }
    }

    static func click(_ view: NSView) {
        click(view.window!, view.convert(NSPoint(x: view.bounds.midX, y: view.bounds.midY), to: nil))
    }

    static func escape(_ window: NSWindow) {
        let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                     windowNumber: window.windowNumber, context: nil, characters: "\u{1b}", charactersIgnoringModifiers: "\u{1b}",
                                     isARepeat: false, keyCode: 53)!
        window.sendEvent(event)
        settle(0.6)
    }

    static func enter(_ text: String) {
        guard let window = windows().first, let field = views(NSTextField.self).first(where: { $0.isEditable && $0.window == window }) else {
            print("  ✗ 找不到输入框")
            return
        }
        window.makeFirstResponder(field)
        guard let editor = field.currentEditor() as? NSTextView else { return }
        editor.selectAll(nil)
        editor.insertText(text, replacementRange: editor.selectedRange())
        settle()
    }
}

@MainActor final class Checks {
    var failures: [String] = []
    // Polls briefly: service calls run in a Task and SwiftUI updates land a frame later.
    func expect(_ condition: @autoclosure () -> Bool, _ what: String) {
        var ok = condition()
        let deadline = Date(timeIntervalSinceNow: 1.5)
        while !ok && Date() < deadline {
            Driver.settle(0.2)
            ok = condition()
        }
        print(ok ? "  ✓ \(what)" : "  ✗ \(what)")
        if !ok { failures.append(what) }
    }
    func visible(_ text: String, _ what: String) {
        let ok = Driver.visible(text)
        expect(ok, what)
        if !ok { print("    可见：\(Driver.text().joined(separator: " | ").suffix(900))") }
    }
    func lastCall(_ method: String) -> String? { ServiceController.shared.calls.last { $0.hasPrefix(method + " ") } }
}

@MainActor func interact() -> Int {
    let state = ServiceController.shared
    let check = Checks()
    NSApp.setActivationPolicy(.accessory)
    Driver.installMenuHook()
    // A source's web page is recorded, never opened.
    ExternalLink.opener = { url in ServiceController.shared.calls.append("open \(url.absoluteString)") }
    UserDefaults.standard.removeObject(forKey: "dismissedExpiryReminders")
    func open<V: View>(_ view: V, size: NSSize) -> NSWindow {
        let (window, _) = makeWindow(view, size: size)
        window.makeKeyAndOrderFront(nil)
        Driver.settle(1)
        return window
    }
    func select(_ page: Page, _ id: String? = nil) {
        AppNavigation.shared.show(page, select: id)
        if id == nil { AppNavigation.shared.selection = nil }
        Driver.settle(0.8)
    }
    // A switch starts from the in-use account's menu on the accounts page: "换上 nova · 剩余 100%".
    func openSwitch(_ id: String) {
        let account = state.directory!.accounts.first { $0.id == id }!
        let current = state.directory!.current(account.provider)!
        select(.accounts)
        Driver.menuChoice = "换上 \(account.displayName)" + (account.lowestPrimary.map { " · 剩余 \($0)%" } ?? "")
        Driver.press(current.displayName)
        Driver.settle()
    }
    // The "…" menu next to an account's name, with `choice` picked from it (nil only reads the menu).
    func more(_ name: String, choose choice: String?) {
        Driver.menuChoice = choice
        Driver.lastMenu = []
        if let (window, point) = Driver.moreMenu(near: name) {
            Driver.click(window, point)
            Driver.settle()
        } else {
            check.expect(false, "找到「\(name)」的更多操作菜单")
        }
    }
    // A right-click on an account's name (the leftmost of its names: its row), with `choice` picked from the menu.
    func context(_ name: String, choose choice: String?) {
        Driver.menuChoice = choice
        Driver.lastMenu = []
        if let hit = Driver.hits(name).min(by: { $0.rect.minX < $1.rect.minX }) {
            Driver.rightClick(hit.window, hit.center)
            Driver.settle()
        } else {
            check.expect(false, "找到「\(name)」")
        }
        Driver.menuChoice = nil
    }
    // The switch level with a label, right of it.
    func toggle(beside anchors: [Driver.Hit]) -> NSSwitch? {
        Driver.views(NSSwitch.self).first { view in
            let rect = view.convert(view.bounds, to: nil)
            return anchors.contains { $0.window == view.window && abs(rect.midY - $0.rect.midY) < 14 && rect.minX > $0.rect.maxX }
        }
    }
    // SNAP=1 keeps a picture of every window at this point, for reading what OCR could not.
    func snap(_ name: String) {
        guard ProcessInfo.processInfo.environment["SNAP"] != nil else { return }
        for (index, window) in Driver.windows().enumerated() {
            try? capture(window).representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: NSTemporaryDirectory() + "snap-\(name)-\(index).png"))
        }
    }
    // The bar's 换号与设置 opens a popover; Escape closes it, as a click outside would.
    func closePopovers() {
        for window in NSApp.windows where window.isVisible && String(describing: type(of: window)).contains("Popover") { Driver.escape(window) }
    }
    // The rules a change sent, read back from the recorded call; key order in the JSON varies from run to run.
    func sentRules(_ call: String?) -> [[String: Any]] {
        guard let call, let brace = call.firstIndex(of: "{"),
              let json = try? JSONSerialization.jsonObject(with: Data(call[brace...].utf8)) as? [String: Any],
              let strategy = json["strategy"] as? [String: Any] else { return [] }
        return strategy["accounts"] as? [[String: Any]] ?? []
    }
    // A scenario with one part of its directory edited: what the service would publish next. The stub keeps its own.
    func publish(_ scenario: String, _ part: String = "strategy", edit: (inout [String: Any]) -> Void) {
        var data = Fixture.directory(scenario)
        var edited = data[part] as! [String: Any]
        edit(&edited)
        data[part] = edited
        state.directory = try! Fixture.decoder.decode(AccountDirectory.self, from: JSONSerialization.data(withJSONObject: data))
    }

    let only = Set((ProcessInfo.processInfo.environment["PREVIEW_ONLY"] ?? "").split(separator: ",").compactMap { Int($0) })
    func section(_ number: Int, _ title: String, _ run: () -> Void) {
        guard only.isEmpty || only.contains(number) else { return }
        print("\(number) \(title)")
        // Every section starts from the default synthetic state so any subset can run alone.
        // Unmount the previous page before the default accounts can mark its onboarding done.
        main.makeKey()
        if AppNavigation.shared.page != .accounts { select(.accounts) }
        Fixture.load("default", into: state)
        state.calls.removeAll()
        state.failNext = nil
        state.loginError = nil
        state.clearAccountError()
        state.isConnected = true
        state.errorText = nil
        state.login = nil
        state.loginTarget = nil
        UserDefaults.standard.removeObject(forKey: "dismissedExpiryReminders")
        for key in [ClaudeUse.key, ClaudeUse.scopeKey, ClaudeUse.driftKey, CodexUse.key, CodexUse.hotKey, Onboarding.codexKey, Onboarding.claudeKey,
                    ClaudeRelayDeck.expandedKey, ClaudeDrawer.openKey, CodexRelayDeck.expandedKey, CodexDrawer.openKey, ExternalGroup.openKey,
                    ChatOnlyPill.quietKey, "antigravity.deckExpanded", "antigravity.drawerOpen", "grokbuild.deckExpanded", AgOtherGroups.openKey,
                    MenuBarShows.key, MenuBarShows.pickedKey, MenuBarShows.percentKey, MenuBarShows.hoverKey, ExpiryReminder.daysKey] {
            UserDefaults.standard.removeObject(forKey: key)
        }
        // 无感换号's one-time sheet would open over any Claude page with two accounts; sections that test it clear this.
        UserDefaults.standard.set(Onboarding.asked, forKey: Onboarding.relayOfferKey)
        ReminderModel.shared.reload()
        // No update to show unless a section sets one up (12-01).
        UserDefaults.standard.removeObject(forKey: ChangelogModel.seenKey)
        UserDefaults.standard.removeObject(forKey: ChangelogModel.quietKey)
        ChangelogModel.shared.shown = nil
        ChangelogModel.shared.pending = nil
        ChangelogModel.shared.quiet = false
        AppNavigation.shared.selection = nil
        AppNavigation.shared.desktopSheet = false
        AppNavigation.shared.claudeDetail = nil
        Driver.settle(0.5)
        run()
        // Let a closing sheet finish; one still open is closed with Escape so SwiftUI clears its state.
        // Ending it from AppKit instead leaves SwiftUI thinking it is up, and the page opens no more sheets.
        Driver.settle(0.6)
        for _ in 0..<3 where main.attachedSheet != nil { Driver.escape(main.attachedSheet!) }
        main.attachedSheet.map { main.endSheet($0) }
        Driver.settle(0.3)
    }
    let main = open(DashboardView(), size: NSSize(width: 1020, height: 765))

    section(1, "Claude 续期备份没同步 → 恢复同步（确认后才调用 retry_save）") {
        select(.accounts)
        // OCR reads this line as noise now and then, depending on the clock times elsewhere on the page (11-26);
        // the 恢复同步 button is in this strip only.
        check.expect(Driver.visible("续期备份没同步") || !Driver.hits("恢复同步", .exact).isEmpty, "Claude 卡片底部写明「续期备份没同步」")
        check.expect(!Driver.visible("2.1.278"), "过时的版本文案不再作为主要说明出现")
        let count = state.directory!.issues(dismissed: []).count
        check.expect(Driver.visible("\(count)件事要处理"), "页头写明 \(count) 件事要处理")
        state.calls.removeAll()
        Driver.press("恢复同步")
        check.expect(state.calls.isEmpty, "点按钮只打开确认，不直接发请求")
        check.expect(Driver.visible("这一步不联网"), "确认框说明这一步不联网")
        check.expect(Driver.visible("1 分钟"), "确认框说明约 1 分钟后恢复协调续期")
        Driver.press("恢复同步", .exact)
        check.expect(check.lastCall("accounts.retry_save")?.contains("synthetic-claude") == true, "确认后调用 accounts.retry_save(id)")
        check.expect(main.attachedSheet == nil, "成功后确认框关闭")
    }
    section(2, "热切换开着但没连上 → 重新打开并换上；连上后同一个框接着换上") {
        // The Codex queue drawn as cards: this section is about what a card shows. They sit below 在用 and the queue's header.
        UserDefaults.standard.set(true, forKey: CodexRelayDeck.expandedKey)
        main.setContentSize(NSSize(width: 1020, height: 1500))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        openSwitch("synthetic-nova")
        state.calls.removeAll()
        check.expect(Driver.visible("现在还换不到"), "出现「现在还换不到」说明")
        check.expect(Driver.visible("关闭热切换"), "给出第二条出路：关闭热切换")
        Driver.press("重启桌面并换上", .exact)
        check.expect(check.lastCall("accounts.desktop_relaunch_switch")?.contains("synthetic-nova") == true, "按钮调用 accounts.desktop_relaunch_switch(id)")
        check.expect(check.lastCall("accounts.activate") == nil, "没连上时不直接调用 accounts.activate")
        let restart = Date().timeIntervalSince1970
        Fixture.load("default", into: state, action: ["id": "synthetic-nova", "state": "relaunching", "message": "正在重新打开 Codex 桌面；没有任务在运行", "at": restart])
        check.visible("正在重新打开", "重启中在框内显示进度")
        check.expect(main.attachedSheet != nil, "重启期间框不关")
        print("  → 模拟桌面连上、服务接着换号，同一个框显示进度并在完成后关闭")
        Fixture.load("connected", into: state, action: ["id": "synthetic-nova", "state": "checking", "message": "正在检查桌面连接与任务状态", "at": restart])
        Driver.settle(0.8)
        check.expect(Driver.visible("同时更新 Codex 桌面"), "连上后自动改为桌面热切换确认")
        check.visible("正在检查桌面连接", "服务接着换号时框内显示进度")
        Fixture.load("connected", into: state, action: ["id": "synthetic-nova", "state": "complete", "message": "已切换到 nova", "at": restart + 1])
        Driver.settle(0.8)
        check.expect(main.attachedSheet == nil, "重启并换上完成后框自动关闭")
        print("  → 已连接时手动确认：检查中 → 被拒 → 重试 → 完成")
        Fixture.load("connected", into: state)
        openSwitch("synthetic-nova")
        Driver.press("已结束任务，换上")
        let activate = check.lastCall("accounts.activate") ?? ""
        check.expect(activate.contains("synthetic-nova") && activate.contains("\"confirm\":true"), "确认后调用 accounts.activate(id, confirm:true)")
        check.expect(main.attachedSheet != nil, "发出换号后框不关，等桌面回报")
        let now = Date().timeIntervalSince1970
        Fixture.load("connected", into: state, action: ["id": "synthetic-nova", "state": "checking", "message": "正在检查桌面任务", "at": now])
        check.visible("正在检查桌面任务", "检查中在框内显示进度")
        check.expect(Driver.visible("正在换"), "检查中按钮变为「正在换…」")
        let refusal = "Codex 桌面仍有运行或等待中的任务，请结束后切换：「合成任务」等待审批；切换未开始"
        Fixture.load("connected", into: state, action: ["id": "synthetic-nova", "state": "failed", "message": refusal, "at": now])
        check.visible("切换未开始", "被拒时框内显示原因")
        // The full refusal wraps, so the thread's name may be split across two lines.
        let refused = main.attachedSheet.map { Driver.read($0).map(\.text).joined() } ?? ""
        check.expect(refused.contains("合成任务"), "被拒时框内点名是哪个任务")
        state.calls.removeAll()
        Driver.press("重试", .exact)
        check.expect(check.lastCall("accounts.activate")?.contains("synthetic-nova") == true, "「重试」再次调用 accounts.activate")
        Fixture.load("connected", into: state, action: ["id": "synthetic-nova", "state": "complete", "message": "已切换到 nova", "at": Date().timeIntervalSince1970 + 1])
        Driver.settle(0.8)
        check.expect(main.attachedSheet == nil, "桌面回报完成后框自动关闭")
        print("  → 之前的失败记录不应出现在新打开的框里")
        Fixture.load("connected", into: state, action: ["id": "synthetic-nova", "state": "failed", "message": refusal, "at": now - 600])
        select(.codex)
        check.visible("10分钟前", "Codex 卡片把旧的失败记为历史，带时间")
        openSwitch("synthetic-nova")
        let fresh = main.attachedSheet.map { Driver.read($0).map(\.text).joined(separator: " ") } ?? ""
        check.expect(!fresh.contains("合成任务") && fresh.contains("已结束任务"), "新框不显示旧的失败记录")
        Driver.press("取消", .exact)
    }
    section(3, "用重置卡：额度还多时额外提醒，确认后才用最早到期的一张") {
        // The Codex queue drawn as cards: this section is about what a card shows. They sit below 在用 and the queue's header.
        UserDefaults.standard.set(true, forKey: CodexRelayDeck.expandedKey)
        main.setContentSize(NSSize(width: 1020, height: 1500))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        select(.codex)
        state.calls.removeAll()
        if !Driver.pressNear("nova", "用 1 张重置卡") { check.expect(false, "找到 nova 卡片上的「用 1 张重置卡」") }
        check.expect(Driver.visible("现在用会浪费"), "剩余 100% 时出现浪费提醒")
        check.expect(Driver.visible("用后还剩"), "确认框写明用后还剩几张")
        check.expect(state.calls.isEmpty, "打开确认不发请求")
        Driver.press("用 1 张", .exact)
        let reset = check.lastCall("accounts.reset_quota") ?? ""
        check.expect(reset.contains("credit-l1") && reset.contains("\"confirm\":true"), "确认后用最早到期的卡调用 reset_quota")
    }
    section(4, "更多菜单：重命名失败时错误留在框内，再开别的框不串错；续期待保存时不能认证检查") {
        // The Codex queue drawn as cards: this section is about what a card shows. They sit below 在用 and the queue's header.
        UserDefaults.standard.set(true, forKey: CodexRelayDeck.expandedKey)
        main.setContentSize(NSSize(width: 1020, height: 1500))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        select(.codex)
        more("lab team", choose: "重命名…")
        check.expect(Driver.lastMenu.contains { $0.title.contains("移除") } && Driver.lastMenu.contains { $0.title.contains("本地检查") }
                     && Driver.lastMenu.contains { $0.title == "查询额度" } && Driver.lastMenu.contains { $0.title == "执行记录" },
                     "更多菜单列出查询额度、检查、重命名、执行记录、移除")
        check.expect(Driver.visible("当名称"), "重命名框提供「用登录邮箱当名称」")
        Driver.press("当名称")
        state.failNext = "合成失败：名称被拒绝"
        Driver.press("保存", .exact)
        check.expect(check.lastCall("accounts.update")?.contains("example.invalid") == true, "保存发送邮箱作为名称")
        check.expect(Driver.visible("合成失败"), "失败错误显示在重命名框内，框不关闭")
        Driver.press("取消", .exact)
        if !Driver.pressNear("lab team", "换上") { check.expect(false, "找到 lab team 卡片上的「换上」") }
        check.expect(Driver.visible("现在还换不到"), "打开了换号框")
        check.expect(!Driver.visible("合成失败"), "新打开的换号框不带上一个错误")
        Driver.press("取消", .exact)
        select(.claude, "synthetic-claude")
        more("Claude 当前账号", choose: nil)
        check.expect(Driver.lastMenu.contains { $0.title.contains("认证检查") && !$0.enabled }, "续期未保存时「认证检查」不可用")
        if Driver.lastMenu.isEmpty || Driver.lastMenu.contains(where: { $0.title.contains("认证检查") && $0.enabled }) { print("    菜单：\(Driver.lastMenu)") }
    }
    section(5, "重置卡到期提醒：同一账号的多张合在一张票上，知道了之后不再标橙") {
        // The Codex queue drawn as cards: this section is about what a card shows. They sit below 在用 and the queue's header.
        UserDefaults.standard.set(true, forKey: CodexRelayDeck.expandedKey)
        main.setContentSize(NSSize(width: 1020, height: 1500))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        select(.codex)
        check.visible("3张重置卡.2张", "nova 的票写明 3 张重置卡、其中 2 张快到期")
        Driver.press("3张重置卡.2张")
        check.visible("nova 有 3 张重置卡", "点票列出 nova 每张卡的到期时间")
        Driver.press("知道了", .exact)
        Driver.settle(0.5)
        check.expect(!Driver.visible("3张重置卡.2张") && Driver.visible("3张重置卡"), "知道了之后 nova 的票只写张数")
        check.expect(Driver.visible("2张重置卡.1张"), "orbit 的提醒还在")
        check.expect(ReminderModel.shared.dismissed.isSuperset(of: ["credit-l1", "credit-l2"]), "按卡记下已知道，新卡会再提醒")
    }
    section(6, "Codex 自动接力队列：提示条是服务给的下一个号，指位标在「第 N 位」上；规则在行内打开，改「见底时」点了就发完整规则") {
        Fixture.load("connected", into: state)
        select(.codex)
        check.expect(Driver.visible("自动接力队列") && Driver.visible("4个参与"), "Codex 页有自动接力队列，写参与个数")
        check.expect(!Driver.visible("下一棒", wait: 0.3) && !Driver.visible("拖动", wait: 0.3), "不写「下一棒」，也不写拖动说明")
        check.expect(Driver.count("第2位") >= 2, "在用下的接力提示条和队列都写第 2 位（服务给的 12345678）")
        check.expect(!Driver.visible("提前换", wait: 0.3), "提示条默认收起详情，不露「提前换」")
        RelayHighlight.shared.previewOpen = true
        check.expect(RelayHighlight.shared.open != nil && RelayHighlight.shared.open == state.directory?.relayNext("codex"), "停留后显示接力详情，队列里对应行跟着描边")
        state.calls.removeAll()
        if !Driver.press("提前换", .suffix) { check.expect(false, "找到「提前换」") }
        check.expect(main.attachedSheet != nil && check.lastCall("accounts.activate") == nil, "「提前换」打开换号确认，确认前不发请求")
        if let sheet = main.attachedSheet { Driver.escape(sheet) }
        RelayHighlight.shared.previewOpen = false
        if !Driver.press("先重置") { check.expect(false, "找到 12345678 的规则「≤2% · 先重置」") }
        // OCR reads the small grey 见底线 as other glyphs and merges the last two segments into one line.
        check.expect(Driver.visible("剩余2%") && Driver.visible("只重置") && Driver.visible("参与"), "规则在行内打开：见底线、见底时四段、参与")
        state.calls.removeAll()
        Driver.press("只重置", .suffix)
        for _ in 0..<10 where check.lastCall("accounts.strategy") == nil { Driver.settle(0.2) }
        let rules = sentRules(check.lastCall("accounts.strategy"))
        check.expect(rules.count == 4 && rules.first { $0["id"] as? String == "synthetic-p" }?["order"] as? String == "reset_only"
                     && (check.lastCall("accounts.strategy") ?? "").contains("\"confirm\":true"), "点了就发：完整的 4 条规则、confirm:true，12345678 改成只重置")
        check.expect(main.attachedSheet == nil, "改规则不弹确认框")
        print("  → 见底线等 0.6 秒才发")
        state.calls.removeAll()
        // The step is 26 by 24 and has no text OCR reads.
        if let plus = Driver.controls(beside: "剩余2%", size: 25).first {
            Driver.click(plus.window, plus.point, settle: 0.2)
            // Inside the wait the service saves 只重置 for 12345678.
            publish("connected") { strategy in
                var config = strategy["config"] as! [String: Any]
                config["accounts"] = (config["accounts"] as! [[String: Any]]).map { $0["id"] as? String == "synthetic-p" ? $0.merging(["order": "reset_only"]) { $1 } : $0 }
                strategy["config"] = config
            }
            Driver.settle(1)
            let rule = sentRules(check.lastCall("accounts.strategy")).first { $0["id"] as? String == "synthetic-p" }
            check.expect(rule?["below"] as? Int == 3 && rule?["order"] as? String == "reset_only",
                         "到点发的是服务那时的规则加新见底线 3%，不把这 0.6 秒里存下的「只重置」改回")
            state.failNext = "合成失败：规则没有保存"
            Driver.click(plus.window, plus.point)
            Driver.settle(1)
            check.expect(Driver.visible("剩余2%") && !Driver.visible("剩余4%", wait: 0.3), "没存上的见底线不留在行里，回到服务存的 2%")
        } else {
            check.expect(false, "找到见底线的「+」")
        }
        print("  → 没有下一个号")
        // No next account alone does not say the queue is used up: other clients may block the switch, or a reading be stale.
        publish("connected") { $0["next_codex"] = NSNull() }
        check.expect(!Driver.visible("暂无账号可接力", wait: 0.6), "桌面连着、没有下一个号、服务没说队列见底：不写「暂无账号可接力」")
        publish("connected") { $0["next_codex"] = NSNull(); $0["depleted_codex"] = true }
        check.visible("暂无账号可接力", "服务说队列见底才写")
    }
    section(74, "Codex 积分与重置卡分开显示，规则按账号保存") {
        Fixture.load("creditsOff", into: state)
        select(.codex)
        let original = state.directory!
        let id = "synthetic-orbit"
        check.expect(original.rule(for: id)?.prioritizesCredits == false, "旧规则不默认启用积分")
        let current = original.current("codex")!
        check.expect(current.creditCount == 1 && current.usageCredits?.amount == "12,345" && current.prominentCredits == nil,
                     "套餐还有余量，积分和重置卡分别计数")
        check.expect(Driver.visible("可用积分") && Driver.visible("12,345"), "账号卡片显示可用积分")
        // The footer and the relay strip also describe the order. Only the editable chip has ≤.
        check.expect(Driver.press("先换号", .within("≤4%")), "点开在用账号的见底规则")
        Driver.settle(0.5)
        snap("credits-off")
        state.calls.removeAll()
        if let creditSwitch = toggle(beside: Driver.hits("优先使用积分")) {
            check.expect(creditSwitch.state == .off, "只有主动打开才会在见底后保持当前账号")
            Driver.click(creditSwitch)
            for _ in 0..<10 where check.lastCall("accounts.strategy") == nil { Driver.settle(0.2) }
            let sent = sentRules(check.lastCall("accounts.strategy"))
            check.expect(sent.count == 4 && sent.filter { $0["prefer_credits"] as? Bool == true }.map { $0["id"] as! String } == [id],
                         "提交的四条规则中只有当前账号开启积分优先")
            check.expect(sent.first?["below"] as? Int == 4 && sent.first?["order"] as? String == "switch_first",
                         "见底线和原来的先换号规则都保留")
        } else {
            check.expect(false, "找到积分优先开关")
        }
        Fixture.load("creditsSpent", into: state)
        Driver.settle(0.5)
        let d = state.directory!
        let account = d.current("codex")!
        check.expect(account.prominentCredits?.amount == "12,345" && account.lowestPrimary == 0, "套餐用完突出积分，原读数保持为零")
        check.expect(d.relayPreview(for: account) == nil && Driver.visible("额度已用完"), "有积分时不显示下一账号或队列见底")
        check.expect(RelayRules.confirmation(d.relayRules("codex")) { _ in "codex" }.joined().contains("扣积分"), "确认开启自动接力时说明积分消耗")
        let order = d.relayRules("codex").map(\.id).reversed()
        let reordered = d.relayConfig("codex", order: Array(order))
        check.expect(reordered?.input.accounts.first { $0.id == id }?.prefer_credits == true, "拖动排序保留积分开关")
        check.expect(d.relayConfig(id) { $0.preferCredits = false }?.input.accounts.first?.prefer_credits == nil, "关闭后还原普通规则")
        check.expect(d.relayConfig(id) { $0.order = .resetOnly }?.accounts.first?.prioritizesCredits == false, "只重置不受开关影响")
        snap("credits-spent")
    }
    section(7, "Codex 桌面并进 Codex 页：页头胶囊写连接状态，连接详情里重开和热切换；没接管时页面上方写明并给出接管") {
        Fixture.load("unmanaged", into: state)
        select(.codex)
        check.visible("无法自动接管", "首次连接也显示服务返回的未接管理由")
        check.expect(Driver.visible("未接管") && Driver.visible("接管桌面"), "页头胶囊写「未接管」，横幅给「接管桌面」")
        check.expect(Driver.near("orbit", "接管") == nil, "在用的卡片不再重复「接管」")
        Driver.press("连接详情")
        check.visible("已连接 · 未接管", "连接详情写明「已连接 · 未接管」")
        if let sheet = main.attachedSheet { Driver.escape(sheet) }
        Driver.settle(0.5)
        select(.accounts)
        check.expect(Driver.visible("无法自动接管") && !Driver.hits("接管", .exact).isEmpty, "账号页在用的卡片说明并给出「接管」")
        Fixture.load("desktopWaiting", into: state)
        check.expect(Driver.hits("接管", .exact).isEmpty, "等任务结束时，账号页不催促接管")
        select(.codex)
        check.visible("等待自动接管", "桌面有任务时页头说明正在等待")
        check.expect(!Driver.visible("接管桌面", wait: 0.3), "自动接管不再要求手动确认")
        Driver.press("等待自动接管", .suffix)
        check.visible("已连接 · 等待自动接管", "详情显示自动接管状态")
        check.expect(!Driver.visible("接管桌面", wait: 0.3), "等待期间连接详情也不提示接管")
        if let sheet = main.attachedSheet { Driver.escape(sheet) }
        Driver.settle(0.5)
        Fixture.load("connected", into: state)
        select(.codex)
        check.expect(!Driver.visible("接管桌面", wait: 0.3) && !Driver.visible("Codex 桌面没连上", wait: 0.3), "连上并接管后页面上没有横幅")
        // The capsule's monitor glyph reads as a character in front of its label.
        Driver.press("热切换", .suffix)
        check.visible("已连接 · 已接管", "连接详情写明「已连接 · 已接管」")
        check.expect(state.directory?.desktop?.managedAccountID == "synthetic-orbit", "确认接管后才显示桌面在用标记")
        if let sheet = main.attachedSheet { Driver.escape(sheet) }
        Driver.settle(0.5)
        Fixture.load("default", into: state)
        select(.codex)
        check.visible("Codex 桌面没连上", "没连上时页面上方写明")
        state.calls.removeAll()
        Driver.press("重新打开桌面")
        check.expect(check.lastCall("accounts.desktop_launch") != nil, "横幅「重新打开桌面」调用 accounts.desktop_launch")
        Driver.press("桌面未打开", .suffix)
        check.visible("点「重新打开桌面」后会这样做", "没连上时连接详情列出三步")
        check.expect(!Driver.visible("调试端口", wait: 0.3), "连接详情不再设置调试端口")
        if let toggle = Driver.views(NSSwitch.self).first(where: { $0.window?.sheetParent != nil }) {
            Driver.click(toggle)
            check.expect(check.lastCall("accounts.desktop")?.contains("\"enabled\":false") == true, "关闭热切换开关发送 enabled:false")
        } else {
            check.expect(false, "找到连接详情里的热切换开关")
        }
    }
    section(73, "缺少专用服务时允许重开，接口或请求失败时显示原因") {
        Fixture.load("desktopMismatch", into: state)
        select(.codex)
        check.visible("已暂停自动接管", "已连接但身份不符时写明原因")
        check.expect(state.directory?.desktop?.selected == "synthetic-nova" && state.directory?.desktop?.managedAccountID == nil,
                     "上次选择的账号不能冒充桌面当前账号")
        check.expect(!Driver.visible("重新打开桌面", wait: 0.3), "身份不符时不建议重开")
        Fixture.load("reopen", into: state)
        select(.codex)
        check.visible("需重新打开", "缺少专用服务时说明需要重开")
        state.calls.removeAll()
        Driver.press("重新打开桌面")
        check.expect(check.lastCall("accounts.desktop_launch") != nil, "缺少专用服务时可重新打开")
        openSwitch("synthetic-nova")
        check.visible("重启桌面并换上", "换号框允许接入专用服务")
        if let sheet = main.attachedSheet { Driver.escape(sheet) }
        Driver.settle(0.5)
        for (scenario, label) in [("incompatible", "接口不兼容"), ("rpcfailed", "服务异常")] {
            Fixture.load(scenario, into: state)
            select(.codex)
            check.visible(label, "页头区分连接问题")
            check.expect(!Driver.visible("重新打开桌面", wait: 0.3), "不显示重开按钮")
            Driver.press("连接详情")
            check.visible("Codex 桌面服务", "详情显示服务异常原因")
            check.expect(!Driver.visible("重新打开桌面", wait: 0.3), "详情不建议重开")
            if let sheet = main.attachedSheet { Driver.escape(sheet) }
            Driver.settle(0.5)
            openSwitch("synthetic-nova")
            check.visible("关闭热切换", "仍可选择普通切换")
            check.expect(!Driver.visible("重启桌面并换上", wait: 0.3), "换号框不建议重启")
            if let sheet = main.attachedSheet { Driver.escape(sheet) }
            Driver.settle(0.5)
        }
    }
    section(8, "个人云端：没有运行模式；续期出错的号在小结里给重新登录；断开配对先确认，在用云端续期的号时不能断开") {
        Fixture.load("cloudtrouble", into: state)
        select(.cloud)
        check.expect(!Driver.visible("运行模式") && !Driver.visible("两种模式"), "页面不再有运行模式")
        check.visible("1个异常", "续期出错时小结写「1 个异常」")
        check.visible("续期被拒", "出错的账号写明原因")
        Driver.press("重新登录", .prefix)
        check.visible("的云端登录", "「重新登录…」打开更新云端登录")
        Driver.press("取消", .exact)
        state.calls.removeAll()
        // With 外部账号来源 under it, OCR reads this button's … as a full stop.
        Driver.press("断开配对", .prefix)
        // OCR drops a small 的 now and then.
        check.visible("断开与认证中心", "断开配对先确认")
        check.visible("先换上本机续期", "在用云端续期的号时写明不能断开")
        check.expect(check.lastCall("accounts.cloud") == nil, "没确认不发送")
        Driver.press("取消", .exact)
        print("  → 没有在用的云端号")
        Fixture.load("cloudpaired", into: state)
        Driver.settle(0.5)
        Driver.press("断开配对…")
        Driver.press("断开配对", .exact)
        let call = check.lastCall("accounts.cloud") ?? ""
        check.expect(call.contains("\"cloud_action\":\"leave\"") && call.contains("\"confirm\":true"), "确认后才发送 leave")
    }
    section(9, "添加账号：名称默认用登录邮箱，登录新账号前不填名称，导入没改名时不带名称") {
        select(.accounts)
        state.calls.removeAll()
        Driver.press("添加账号", .suffix)
        check.expect(Driver.visible("登录新账号") && Driver.visible("导入这台 Mac"), "添加账号框给出登录新账号和导入两种方式")
        // OCR drops the 箱 of 邮箱 now and then.
        check.visible("完成后可以改", "登录新账号：说明名称默认用登录邮箱，完成后可以改")
        check.expect(!Driver.visible("账号名称", wait: 0.3), "登录新账号：登录前不要名称")
        Driver.press("导入这台 Mac")
        check.visible("账号名称", "选导入后给名称框，留空就用登录邮箱")
        Driver.press("导入", .exact)
        let imported = check.lastCall("accounts.import") ?? ""
        check.expect(imported.contains("codex") && !imported.contains("label"), "导入请求不带名称")
        check.expect(main.attachedSheet == nil, "导入成功后框关闭")
        print("  → Claude Code：导入只认 CLI 的登录，说明 Claude 桌面的登录导不进来")
        state.calls.removeAll()
        Driver.press("添加账号", .suffix)
        // OCR reads the segment's glyph as 米 (「米 Claude Code」).
        Driver.press("Claude Code", .suffix)
        // OCR drops the 的 in the title and wraps the line under it after 「Claude 桌」.
        check.visible("导入ClaudeCodeCLI", "Claude Code 的导入选项写明导入的是 CLI 的登录")
        check.expect(!Driver.visible("导入这台Mac", wait: 0.3), "Claude Code 侧不再写「导入这台 Mac 上已有的登录」")
        Driver.press("导入ClaudeCodeCLI")
        check.visible("登录不能导入", "导入说明写明 Claude 桌面的登录不能导入")
        state.failNext = "本机 Claude Code CLI 还没有登录。Claude 桌面的登录不能导入，请改选「登录新账号」。"
        Driver.press("导入", .exact)
        check.expect(check.lastCall("accounts.import")?.contains("claude") == true, "导入请求发给 Claude")
        check.visible("CLI还没有登录", "本机 CLI 没登录时框里说清楚，并指向「登录新账号」")
        check.expect(main.attachedSheet != nil, "导入失败时框不关")
        Driver.press("取消", .exact)
        print("  → 登录完成：名称已填好，没改就不发改名")
        state.login = LoginAttempt(attemptId: "synthetic-new", provider: "codex", phase: "succeeded",
                                   message: "合成：账号已独立保存", verificationUrl: nil, userCode: nil, accountId: "synthetic-team")
        state.loginTarget = LoginTarget(accountID: nil)
        state.calls.removeAll()
        Driver.press("添加账号", .suffix)
        check.expect(Driver.visible("账号名称") && Driver.visible("lab team"), "登录完成后名称框里是服务起的名字")
        Driver.press("完成", .exact)
        check.expect(check.lastCall("accounts.update") == nil, "名称没改：「完成」不发改名")
        state.login = nil
        state.loginTarget = nil
        if main.attachedSheet != nil { Driver.press("取消", .exact) }
    }
    section(10, "菜单栏面板：点账号先展开说明，没连上时给重启并换上") {
        main.orderOut(nil)
        let panel = open(MenuBarPanel(openWindow: {}), size: NSSize(width: 306, height: 527))
        check.expect(Driver.visible("件事要处理") && Driver.visible("续期备份没同步"), "面板顶部汇总要处理的事")
        check.expect(Driver.visible("3张重置卡快") && Driver.visible("桌面没连上"), "汇总合计快到期的重置卡和桌面状态")
        Driver.press("nova")
        check.expect(Driver.visible("现在换不了号"), "展开后说明没连上换不了号")
        check.expect(Driver.hits("换上 nova", .exact).isEmpty, "没连上时不提供直接换上")
        Driver.press("重启并换上")
        check.expect(check.lastCall("accounts.desktop_relaunch_switch")?.contains("synthetic-nova") == true, "面板里点「重启并换上」调用 accounts.desktop_relaunch_switch")
        Fixture.load("connected", into: state)
        Driver.settle(0.8)
        Driver.press("换上 nova")
        check.expect(check.lastCall("accounts.activate")?.contains("synthetic-nova") == true, "连上后点「换上 nova」调用 accounts.activate")
        Fixture.load("connected", into: state, action: ["id": "synthetic-nova", "state": "failed", "at": Date().timeIntervalSince1970,
                                                        "message": "Codex 桌面仍有运行或等待中的任务，请结束后切换：「合成任务」运行中；切换未开始"])
        check.visible("合成任务", "面板展开行内显示被拒原因")
        check.expect(Driver.visible("重试"), "被拒后按钮变为「重试」")
        Fixture.load("connected", into: state, action: ["id": "synthetic-nova", "state": "complete", "message": "已切换到 nova", "at": Date().timeIntervalSince1970 + 1])
        Driver.settle(0.8)
        check.expect(!Driver.visible("重试") && !Driver.visible("合成任务"), "完成后展开行收起")
        panel.orderOut(nil)
        main.orderFrontRegardless()
    }
    section(11, "Claude 换号：只换 Claude Code 时点了就换，不弹框，调用 accounts.activate") {
        Fixture.load("claude2", into: state)
        select(.claude, "synthetic-claude-b")
        state.calls.removeAll()
        // Both clients on this Mac and no desktop login for this account: the button says where it goes.
        Driver.press("换到CLI", .exact)
        let activate = check.lastCall("accounts.activate") ?? ""
        check.expect(activate.contains("synthetic-claude-b") && activate.contains("\"confirm\":true"), "点「换到 CLI」直接调用 accounts.activate(id, confirm:true)")
        check.expect(main.attachedSheet == nil, "只换 Claude Code 不弹确认框")
        check.expect(!state.calls.contains { $0.contains("claude_desktop") }, "没有桌面登录的账号不碰 Claude 桌面")
    }
    section(12, "Claude 续期没收到回应：自动重新确认，不要求人处理") {
        Fixture.load("uncertain", into: state)
        select(.claude, "synthetic-claude")
        // The strip's ⓘ merges into the first characters and its small text is often misread: match the steadier parts.
        check.visible("没有收到回应", "Claude 页写明续期没收到回应、在等重新确认")
        check.visible("稍后自动用", "说明会自动重新确认")
        check.expect(!state.directory!.issues(dismissed: []).contains { $0.account == "synthetic-claude" }, "不计入要处理的事")
        check.expect(Driver.hits("恢复同步").isEmpty, "不给恢复同步按钮")
        check.expect(Driver.hits("用 1 张重置卡").isEmpty, "续期没确认时不给用重置卡（服务会拒绝）")
        more("Claude 当前账号", choose: nil)
        check.expect(Driver.lastMenu.contains { $0.title.contains("认证检查") && $0.enabled }, "可手动「认证检查」立即重新确认")
        if Driver.lastMenu.isEmpty { print("    菜单：\(Driver.lastMenu)") }
    }
    section(13, "Claude 5 小时窗口预热：开关沿用关闭前的时间，已开的显示起点、上次结果和下次时间；立即预热点一次发一条") {
        select(.claude, "synthetic-claude")
        check.visible("06:00", "已开启的账号显示每天的起点")
        // OCR reads 窗口 as 圈口 at some widths of the time in front of it.
        check.visible("开始计时", "显示上次预热结果")
        check.visible("下次约", "显示下次预热时间")
        state.calls.removeAll()
        Driver.press("立即预热")
        let now = check.lastCall("accounts.warmup_now") ?? ""
        check.expect(now.contains("\"synthetic-claude\""), "「立即预热」调用 accounts.warmup_now(id)")
        if now.isEmpty { print("    调用：\(state.calls)") }
        Fixture.load("claude2", into: state)
        select(.claude, "synthetic-claude-b")
        check.expect(!Driver.visible("09:00", wait: 0.3), "关闭时不显示预热时间")
        check.expect(!Driver.hits("立即预热").isEmpty, "关闭自动预热时仍可立即预热")
        state.calls.removeAll()
        if let label = Driver.hits("开工前发一条短消息").first,
           let toggle = Driver.views(NSSwitch.self).min(by: {
               abs($0.convert($0.bounds, to: nil).midY - label.rect.midY) < abs($1.convert($1.bounds, to: nil).midY - label.rect.midY)
           }) {
            Driver.click(toggle)
            let call = check.lastCall("accounts.warmup") ?? ""
            check.expect(call.contains("synthetic-claude-b") && call.contains("\"enabled\":true") && call.contains("\"hour\":9"),
                         "重新打开开关调用 accounts.warmup(id, enabled:true, hour:9)，沿用关闭前的时间")
            if call.isEmpty { print("    调用：\(state.calls)") }
        } else {
            check.expect(false, "找到预热开关")
        }
    }
    section(14, "菜单栏换号：登录失效、续期待保存、续期待确认的账号不提供换上，给出窗口里同样的出路") {
        Fixture.load("switchblock", into: state)
        main.orderOut(nil)
        let panel = open(MenuBarPanel(openWindow: {}), size: NSSize(width: 306, height: 765))
        Driver.press("nova")
        check.expect(Driver.visible("先在窗口里重新登录"), "需重新登录的账号说明先重新登录")
        check.expect(Driver.hits("换上 nova").isEmpty, "需重新登录的账号不提供「换上」或「重启并换上」")
        AppNavigation.shared.selection = nil
        // OCR reads the trailing ellipsis inconsistently; only the button line starts with the action.
        Driver.press("重新登录", .prefix)
        check.expect(AppNavigation.shared.page == .codex && AppNavigation.shared.selection == "synthetic-nova", "「重新登录…」打开 Codex 页并指向这个账号")
        check.expect(state.calls.isEmpty, "菜单栏不直接发请求")
        Driver.press("lab team")
        // OCR drops the 的 at this size.
        check.expect(Driver.visible("写入旧"), "续期待保存的账号说明现在换过去会写入旧的登录")
        check.expect(Driver.hits("换上 lab team").isEmpty && !Driver.hits("重试保存", .prefix).isEmpty, "续期待保存的账号只给「重试保存…」")
        Driver.press("Claude 备用")
        check.expect(Driver.visible("现在不能换上"), "续期待确认的账号说明现在不能换上")
        check.expect(Driver.hits("换上 Claude 备用").isEmpty, "续期待确认的账号不提供换上")
        panel.orderOut(nil)
        main.orderFrontRegardless()
        print("  → 窗口里同样不给换上")
        select(.claude, "synthetic-claude-b")
        check.expect(Driver.hits("换上", .exact).isEmpty, "Claude 页对续期待确认的账号不给「换上」")
        // OCR can merge the ⓘ before it into the first character (read as 「①警待」).
        check.expect(Driver.visible("待重新确认"), "写明在等什么")
    }
    section(15, "按账号选续期方：转换中锁住、失败算要处理且「换上」照常可用；云端续期的号能换上、不算要处理；不认识的状态不算正常") {
        // The Codex queue drawn as cards: this section is about what a card shows. They sit below 在用 and the queue's header.
        UserDefaults.standard.set(true, forKey: CodexRelayDeck.expandedKey)
        main.setContentSize(NSSize(width: 1020, height: 1500))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("cloudtransfer", into: state)
        select(.codex)
        check.visible("正在转到云端", "转到云端进行中：底栏写「正在转到云端…」")
        check.visible("正在转回本机", "转回本机进行中：底栏写「正在转回本机…」")
        check.visible("转到云端失败", "转到云端失败写在卡上")
        check.visible("仍由云端续期", "转回本机失败写明仍由云端续期")
        let failed = state.directory!.accounts.first { $0.id == "synthetic-team" }!
        check.expect(state.directory!.primaryAction(for: failed) == .switchTo && !Driver.hits("换上", .exact).isEmpty, "转到云端失败的号照常给「换上」")
        // The reminders issue points at an account too; only the accounts' own issues count here.
        let issues = state.directory!.issues(dismissed: []).filter { $0.id.hasPrefix("account-") }
        check.expect(issues.contains { $0.account == "synthetic-team" } && issues.contains { $0.account == "synthetic-orbit" }
                     && !issues.contains { $0.account == "synthetic-p" } && !issues.contains { $0.account == "synthetic-nova" }, "转换失败算要处理，进行中不算")
        let running = state.directory!.accounts.first { $0.id == "synthetic-p" }!
        check.expect(state.directory!.primaryAction(for: running) == .wait && state.directory!.resetBlocked(running, busy: false),
                     "转换中的号不能换上、不能用重置卡")
        print("  → 云端续期的号")
        Fixture.load("cloudmix", into: state)
        Driver.settle(0.5)
        check.expect(Driver.near("nova", "换上") != nil, "云端续期的号能换上")
        check.expect(!state.directory!.issues(dismissed: []).contains { $0.id == "account-synthetic-nova" }, "云端续期正常的号不算要处理")
        print("  → 续期出错与不认识的状态")
        Fixture.load("cloudtrouble", into: state)
        Driver.settle(0.5)
        check.visible("状态未识别", "不认识的状态显示「状态未识别」")
        let trouble = state.directory!.accounts.first { $0.id == "synthetic-claude" }!
        check.expect(state.directory!.primaryAction(for: trouble) == .relogin && state.directory!.issues(dismissed: []).contains { $0.account == "synthetic-claude" },
                     "云端续期出错算要处理，出路是重新登录")
    }
    section(16, "自动接力与云端：队列列出云端续期的号；别的 Mac 新来的号在不参与抽屉，「加入接力」点了就发；规则满 32 个时写明、不能再加") {
        Fixture.load("cloudmix", into: state)
        select(.codex)
        check.expect(Driver.visible("自动接力队列") && Driver.visible("nova"), "队列列出云端续期的号")
        print("  → 别的 Mac 新来的号")
        Fixture.load("cloudother", into: state)
        select(.accounts)
        select(.codex)
        check.expect(Driver.visible("不参与自动接力") && Driver.visible("未加入接力"), "别的 Mac 新来的号放在不参与抽屉，写「未加入接力」")
        state.calls.removeAll()
        // The button reads as one line with the 「N 张」 beside it (11-26), and 「未加入接力」 contains it too: take the
        // line that starts with it and aim at the button's part.
        if let line = Driver.hits("加入接力", .prefix).first, let button = Driver.narrow(line, to: Driver.normalize("加入接力")) {
            Driver.click(button.window, button.center)
        } else {
            check.expect(false, "找到「加入接力」")
        }
        for _ in 0..<10 where check.lastCall("accounts.strategy") == nil { Driver.settle(0.2) }
        let rules = sentRules(check.lastCall("accounts.strategy"))
        check.expect(rules.contains { $0["id"] as? String == "synthetic-nova" && $0["participate"] as? Bool == true } && main.attachedSheet == nil,
                     "「加入接力」不弹框，发送 nova 参与的完整规则")
        print("  → 规则满 32 个")
        main.setContentSize(NSSize(width: 1020, height: 2300))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("many", into: state)
        select(.accounts)
        select(.codex)
        check.visible("32/32个账号", "规则满了时抽屉写 32 / 32 个账号")
        state.calls.removeAll()
        // OCR does not read a disabled button's pale text. The rows line their buttons up in one column: click that
        // column level with extra 29 (the first account without a rule), between its name and its address. Drawer rows
        // grew a line under the bar on 11-26, so extra 29 is below the window now: scroll to the end first (a taller
        // window reads worse).
        for scroll in Driver.views(NSScrollView.self) {
            guard let document = scroll.documentView, document.frame.height > scroll.contentView.bounds.height + 1 else { continue }
            let end = document.isFlipped ? document.frame.height - scroll.contentView.bounds.height : 0
            scroll.contentView.scroll(to: NSPoint(x: 0, y: end))
            scroll.reflectScrolledClipView(scroll.contentView)
        }
        Driver.settle(0.4)
        if let name = Driver.hits("extra 29").first, let address = Driver.hits("x29***@example").first, let column = Driver.hits("加入接力").first {
            Driver.click(name.window, NSPoint(x: column.rect.midX, y: (name.rect.midY + address.rect.midY) / 2))
        } else {
            check.expect(false, "找到 extra 29 那行")
        }
        Driver.settle(0.5)
        check.expect(check.lastCall("accounts.strategy") == nil, "满了以后没有规则的号不能加入")
    }
    section(17, "后台服务断开：窗口和菜单栏都写明没连上，不再显示旧账号，可直接重新连接") {
        state.isConnected = false
        state.directory = nil
        state.errorText = "合成：后台服务已退出，账号和额度不再更新。"
        select(.accounts)
        check.visible("合成：后台服务已退出", "窗口顶部写明服务已退出")
        check.expect(!Driver.visible("正在载入账号列表"), "不显示正在载入")
        Driver.press("重新连接后台服务")
        check.expect(state.calls.contains("restart {}"), "窗口顶部的「重新连接后台服务」重新连接")
        main.orderOut(nil)
        state.calls.removeAll()
        let panel = open(MenuBarPanel(openWindow: {}), size: NSSize(width: 306, height: 340))
        check.expect(Driver.visible("后台服务没连上") && Driver.visible("合成：后台服务已退出"), "菜单栏写明没连上和原因")
        check.expect(!Driver.visible("换 Codex 账号"), "菜单栏不显示旧账号")
        Driver.press("重新连接后台服务")
        check.expect(state.calls.contains("restart {}"), "菜单栏的「重新连接后台服务」重新连接")
        panel.orderOut(nil)
        main.orderFrontRegardless()
    }
    section(18, "重新登录：只显示为这个账号发起的登录结果") {
        state.login = LoginAttempt(attemptId: "synthetic-attempt", provider: "codex", phase: "succeeded",
                                   message: "合成：nova 的官方登录已完成", verificationUrl: nil, userCode: nil)
        state.loginTarget = LoginTarget(accountID: "synthetic-nova")
        select(.codex)
        more("lab team", choose: "重新登录…")
        check.expect(Driver.visible("开始官方登录") && !Driver.visible("nova 的官方登录已完成"), "给 lab team 重新登录时不显示 nova 的结果")
        Driver.press("取消", .exact)
        more("nova", choose: "重新登录…")
        check.visible("nova 的官方登录已完成", "给 nova 重新登录时显示它自己的结果")
    }
    section(19, "后台检查进行中：桌面热切换照样能点（服务等检查结束再换），普通切换仍要等") {
        Fixture.load("connectedbusy", into: state)
        state.calls.removeAll()
        openSwitch("synthetic-nova")
        check.expect(Driver.visible("同时更新 Codex 桌面"), "检查进行中仍能打开桌面换号确认")
        Driver.press("已结束任务，换上")
        check.expect(check.lastCall("accounts.activate")?.contains("synthetic-nova") == true, "检查进行中也发出换号，由服务排队")
        Driver.press("取消", .exact)
        Driver.settle(0.3)
        Fixture.load("plainbusy", into: state)
        state.calls.removeAll()
        openSwitch("synthetic-nova")
        check.expect(Driver.lastMenu.contains { $0.title.hasPrefix("换上 nova") && !$0.enabled }, "普通切换在检查进行中不可点")
        check.expect(main.attachedSheet == nil && check.lastCall("accounts.activate") == nil, "没有打开换号框，也没发请求")
    }
    section(20, "自动接力开关（Codex 和 Claude 各一个）：关闭和打开都先确认，只动这一边") {
        select(.codex)
        check.expect(Driver.visible("共用", wait: 0.3) == false, "开关旁不再写「共用」")
        state.calls.removeAll()
        if let master = Driver.views(NSSwitch.self).max(by: { $0.convert($0.bounds, to: nil).midY < $1.convert($1.bounds, to: nil).midY }) {
            Driver.click(master)
            check.expect(Driver.visible("关闭Codex自动接力"), "关闭前先弹确认，写明只关 Codex")
            check.expect(state.calls.isEmpty, "确认前不发请求")
            Driver.press("关闭", .exact)
            let stop = check.lastCall("accounts.strategy_stop") ?? ""
            check.expect(stop.contains("\"confirm\":true") && stop.contains("\"provider\":\"codex\""), "确认后调用 accounts.strategy_stop(provider:codex, confirm:true)")
        } else {
            check.expect(false, "找到自动接力开关")
        }
        Fixture.load("off", into: state)
        select(.codex)
        check.visible("自动接力关着", "关着时队列标题写「自动接力关着」")
        state.calls.removeAll()
        if let master = Driver.views(NSSwitch.self).max(by: { $0.convert($0.bounds, to: nil).midY < $1.convert($1.bounds, to: nil).midY }) {
            Driver.click(master)
            check.expect(Driver.visible("开启Codex自动接力？") && Driver.visible("只对Codex账号生效"), "打开前先弹确认，写明只对 Codex 生效")
            check.expect(state.calls.isEmpty, "确认前不发请求")
            Driver.press("确认并开启", .exact)
            for _ in 0..<10 where check.lastCall("accounts.strategy") == nil { Driver.settle(0.2) }
            let strategy = check.lastCall("accounts.strategy") ?? ""
            check.expect(strategy.contains("\"codex\":true") && strategy.contains("\"claude\":false") && strategy.contains("\"confirm\":true"),
                         "确认后只打开 Codex 的开关，发送完整规则")
        } else {
            check.expect(false, "找到自动接力开关")
        }
        // Claude 关着、Codex 开着：两页各写各的。
        Fixture.load("inuserulesoff", into: state)
        select(.codex)
        check.expect(Driver.visible("自动接力关着", wait: 0.5) == false, "Claude 关着不影响 Codex 页")
        select(.claude)
        check.visible("自动接力关着", "Claude 页写自己的「自动接力关着」")
    }
    section(21, "松手即生效：新顺序只换这一种工具的规则；页脚写移到第几位，撤销发回原顺序，别的页不显示") {
        Fixture.load("inuse", into: state)
        let directory = state.directory!
        let codex = directory.relayRules("codex").map(\.id), claude = directory.relayRules("claude").map(\.id)
        let ids = directory.relayConfig("codex", order: Array(codex.reversed()))?.accounts.map(\.id) ?? []
        check.expect(ids.filter { !$0.hasPrefix("c-") } == codex.reversed() && ids.filter { $0.hasPrefix("c-") } == claude,
                     "拖动后的顺序：Codex 规则换成新顺序，Claude 规则原样")
        check.expect(directory.relayConfig("codex", order: Array(codex.dropLast())) == nil, "少了一个号的顺序不发")
        check.expect(moved("c", to: "a", in: ["a", "b", "c"]) == ["c", "a", "b"] && moved("a", to: "c", in: ["a", "b", "c"]) == ["b", "c", "a"]
                     && moved("a", to: "a", in: ["a", "b"]) == nil && moved("x", to: "a", in: ["a", "b"]) == nil,
                     "拖到哪一行就占哪一行的位置，其余顺移；拖回原位或不在列表里的不动")
        Fixture.load("connected", into: state)
        select(.claude)
        RelayUndo.shared.offer("nova 已移到第 1 位", provider: "codex", order: codex)
        check.expect(!Driver.visible("已移到", wait: 0.5), "Claude 页不显示 Codex 的撤销")
        select(.codex)
        RelayUndo.shared.offer("nova 已移到第 1 位", provider: "codex", order: codex)
        check.visible("nova已移到第1位", "松手后页脚写移到第几位")
        state.calls.removeAll()
        if !Driver.press("撤销", .prefix) { check.expect(false, "找到「撤销」") }
        for _ in 0..<10 where check.lastCall("accounts.strategy") == nil { Driver.settle(0.2) }
        check.expect(sentRules(check.lastCall("accounts.strategy")).map { $0["id"] as? String ?? "" } == codex, "撤销发回原顺序")
        check.expect(!Driver.visible("已移到", wait: 0.5), "撤销后页脚收起")
    }
    section(22, "执行记录：按账号筛选，名字用账号现在的名称") {
        select(.codex)
        more("12345678（个人）", choose: "执行记录")
        check.expect(Driver.visible("执行记录") && Driver.visible("12345678"), "从账号打开的执行记录筛选到这个账号")
        check.expect(Driver.visible("已用 1 张重置卡"), "记录里写结果")
        check.expect(Driver.visible("旧记录"), "旧记录标明来源未知")
        // A Mac set to the 12-hour clock would write 03:05:09 with no 下午 if the system formatted these.
        let afternoon = Calendar.current.date(from: DateComponents(year: 2026, month: 12, day: 9, hour: 15, minute: 5, second: 9))!.timeIntervalSince1970
        check.expect(ResetHistoryEntry.time(afternoon) == "2026/12/09 15:05:09" && ResetHistoryEntry.time(afternoon + 2, day: false) == "15:05:11",
                     "记录的时间固定写 24 小时制：\(ResetHistoryEntry.time(afternoon))")
        Driver.press("完成", .exact)
    }
    section(23, "Claude 用重置卡：确认后才用；有多类卡时可以选，默认官方下一张那一类，请求只带类别不带卡号") {
        Fixture.load("claude2", into: state)
        select(.claude, "synthetic-claude-b")
        check.visible("1张完整重置卡", "Claude 页按类别列出完整重置卡")
        check.visible("1张Fable重置卡", "Claude 页按类别列出 Fable 重置卡")
        state.calls.removeAll()
        if !Driver.press("用 1 张重置卡", .exact) { check.expect(false, "找到 Claude 备用卡片上的「用 1 张重置卡」") }
        check.expect(Driver.visible("用后还剩"), "确认框写明用后还剩几张")
        check.expect(Driver.visible("用这张完整重置卡"), "默认选官方下一张那一类")
        check.expect(state.calls.isEmpty, "打开确认不发请求")
        Driver.press("用 1 张", .exact)
        let reset = check.lastCall("accounts.reset_quota") ?? ""
        check.expect(reset.contains("synthetic-claude-b") && reset.contains("\"next_grant\":true") && reset.contains("\"confirm\":true")
                     && reset.contains("\"reset_kind\":\"full\"") && !reset.contains("credit_id"), "确认后请服务用完整重置卡这一类，请求里没有卡号")
        state.calls.removeAll()
        if !Driver.press("用 1 张重置卡", .exact) { check.expect(false, "再次找到「用 1 张重置卡」") }
        Driver.press("Fable 重置卡", .exact)
        check.expect(Driver.visible("用这张Fable重置卡") && Driver.visible("本周Fable用量"), "选了 Fable 重置卡后票上换成它和它适用的额度")
        Driver.press("用 1 张", .exact)
        let fable = check.lastCall("accounts.reset_quota") ?? ""
        check.expect(fable.contains("\"reset_kind\":\"fable\"") && !fable.contains("credit_id"), "确认后请服务用 Fable 重置卡这一类")
    }
    section(24, "Claude 登录：不自动开浏览器，链接可以打开或复制，手动授权收在后备里") {
        Fixture.load("default", into: state)
        ClaudeLogin.waiting(state)
        UserDefaults.standard.set(ClaudeUse.code.rawValue, forKey: ClaudeUse.key)
        select(.claude)
        Driver.press("添加账号", .suffix)
        check.expect(Driver.visible("打开浏览器") && Driver.visible("复制链接"), "授权中给出「打开浏览器」和「复制链接」")
        check.expect(!Driver.visible("提交", wait: 0.3), "手动授权默认收起")
        // The real pasteboard: keep whatever the person had on it and put it back afterwards.
        let board = NSPasteboard.general
        let saved = (board.pasteboardItems ?? []).map { item in
            let copy = NSPasteboardItem()
            for type in item.types { if let data = item.data(forType: type) { copy.setData(data, forType: type) } }
            return copy
        }
        Driver.press("复制链接")
        check.expect(board.string(forType: .string) == ClaudeLogin.link, "「复制链接」复制的是回到本机的登录链接")
        check.visible("已复制", "复制后按钮变成「已复制」")
        board.clearContents()
        if !saved.isEmpty { board.writeObjects(saved) }
        Driver.press("用手动授权")
        check.expect(Driver.visible("打开手动授权页面") && Driver.visible("提交"), "展开后有手动授权页面和代码输入")
        Driver.press("在后台等待", .exact)
        state.login = nil
        state.loginTarget = nil
    }
    section(75, "Claude Code 重新登录时一直显示目标账号，授权组织不同时可重试") {
        let target = state.directory!.accounts.first { $0.id == "synthetic-claude" }!
        ClaudeLogin.waiting(state)
        state.loginTarget = LoginTarget(accountID: target.id)
        let view = LoginView(provider: "claude", account: target).environmentObject(state)
        let (window, host) = makeWindow(view, size: NSHostingView(rootView: view).fittingSize, chrome: false)
        window.makeKeyAndOrderFront(nil)
        defer { window.orderOut(nil) }
        // The dashboard behind the sheet also shows the same email and plan.
        @MainActor func sheetText() -> String { Driver.normalize(Driver.read(window).map(\.text).joined()) }
        Driver.settle()
        check.visible("重新登录 Claude Code", "标题区分重新登录和添加账号")
        check.visible("团队或个人空间", "授权前提醒核对组织")
        check.visible("无痕窗口", "浏览器登录了别的账号时提示复制链接")
        let waiting = sheetText()
        check.expect(waiting.contains("example.invalid") && waiting.contains("team"), "等待时显示目标邮箱和套餐")
        let email = Driver.read(window).first { $0.text.contains("example.invalid") }.flatMap { Driver.selectText($0) }
        check.expect(email != nil && email == target.identity, "拖选重新登录的邮箱可复制完整地址，不带套餐")
        snap("claude-relogin-waiting")
        state.login = LoginAttempt(attemptId: "synthetic-claude-login", provider: "claude", phase: "failed",
                                   message: "Claude 账号相同，但授权的组织不同。原登录未更改。请重试并选回原来的团队或个人空间。",
                                   verificationUrl: nil, userCode: nil)
        Driver.settle()
        window.setContentSize(host.fittingSize)
        Driver.settle()
        check.visible("未完成重新登录", "失败后仍在重新登录流程")
        check.visible("授权的组织不同", "显示服务给出的原因")
        let failed = sheetText()
        check.expect(failed.contains("example.invalid") && failed.contains("team"), "失败后保留目标邮箱和套餐")
        check.expect(!failed.contains("复制链接") && !failed.contains("打开浏览器"), "失败后不再展示旧授权链接")
        snap("claude-relogin-organization")
        Driver.press("重试", .exact)
        check.visible("开始官方登录", "重试回到原账号的授权入口")
        check.expect(state.calls.isEmpty, "重试前不自动发起授权")
    }
    section(76, "邮箱作为账号名称：拖选能复制，单击仍然打开详情，队列排序不抢拖选") {
        main.setContentSize(NSSize(width: 1240, height: 1100))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        var data = Fixture.directory("inuse")
        let email = "Alex+work@example.dev"
        Fixture.change(&data, "c-b2") { $0["label"] = email; $0["identity"] = email }
        let codexEmail = "orbit@example.dev"
        Fixture.change(&data, "synthetic-orbit") { $0["label"] = codexEmail; $0["identity"] = codexEmail }
        state.directory = try! Fixture.decoder.decode(AccountDirectory.self, from: JSONSerialization.data(withJSONObject: data))
        select(.codex)
        let codex = Driver.hits(codexEmail).first.flatMap { Driver.selectText($0) }
        check.expect(codex == codexEmail, "Codex 在用卡可拖选邮箱")
        snap("codex-email-selection")
        if codex != codexEmail { print("    \(Driver.read(main).prefix(28).map(\.text)) → \(codex ?? "无选区")") }
        // Leave the selection through the sidebar, as a user would, so AppKit transfers focus.
        Driver.press("Claude", .exact)
        guard let row = Driver.hits(email).last else { check.expect(false, "在队列里找到邮箱"); return }
        Driver.click(main, row.center)
        check.expect(AppNavigation.shared.claudeDetail == "c-b2", "单击账号名称仍然打开详情")
        // OCR can read the lighter domain separately. The picker is above the card.
        let lines = Driver.read(main)
        let names = lines.compactMap { Driver.narrow($0, to: "alex") }.sorted { $0.rect.midY > $1.rect.midY }
        let detail = names.last.flatMap { Driver.selectText($0) }
        check.expect(names.count == 2 && detail == email, "详情主标题跨过 @ 的两种字重，选中完整邮箱")
        if names.count != 2 || detail != email { print("    \(lines.prefix(24).map(\.text)) → \(detail ?? "无选区")") }
        snap("claude-email-selection")
        let tab = names.first.flatMap { Driver.selectText($0) }
        check.expect(tab == email, "详情页顶部的同名标签也能选中")
        select(.claude)
        guard let next = Driver.hits("beta-1").last else { check.expect(false, "找到拖动的目标行"); return }
        let selected = Driver.selectText(row, endY: next.center.y)
        check.expect(selected == email && AppNavigation.shared.claudeDetail == nil && check.lastCall("accounts.strategy") == nil,
                     "从邮箱拖到下一行只选文字，不打开详情或重排账号")
        // The seal to the left of the text is still a drag target for the row.
        let start = NSPoint(x: row.rect.minX - 20, y: row.center.y)
        Driver.drag(main, from: start, to: NSPoint(x: start.x, y: next.center.y))
        check.expect(check.lastCall("accounts.strategy") != nil, "从头像起拖仍能调整队列顺序")
        Fixture.load("antigravity", into: state)
        select(.antigravity)
        let current = Driver.hits("nova@example.com", .exact).first.flatMap { Driver.selectText($0) }
        check.expect(current == "nova@example.com", "Antigravity 在用卡可拖选邮箱")
        if current != "nova@example.com" { print("    \(Driver.read(main).prefix(22).map(\.text)) → \(current ?? "无选区")") }
        snap("antigravity-email-selection")
        state.directory = try! Fixture.decoder.decode(AccountDirectory.self, from: JSONSerialization.data(withJSONObject: data))
        select(.accounts)
        Driver.lastMenu = []
        guard let label = Driver.hits(codexEmail).first else { check.expect(false, "找到总览的账号选择器"); return }
        let switcher = Driver.selectText(label)
        check.expect(switcher == codexEmail && Driver.lastMenu.isEmpty, "总览在用账号可拖选邮箱，不打开换号菜单")
        Driver.click(main, NSPoint(x: label.rect.maxX + 12, y: label.center.y))
        check.expect(Driver.lastMenu.contains { $0.title.contains("添加 Codex") }, "点下拉箭头仍能打开换号菜单")
    }
    section(25, "Claude 页（两边都用）：桌面对话一条写会话同步；换号与设置里有同步开关和三种挑法，换桌面号都要确认并按 handle 发送，Code 在用的账号只把桌面换过来") {
        main.setContentSize(NSSize(width: 1020, height: 900))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("default", into: state)
        select(.claude)
        check.expect(Driver.visible("Code与桌面") && Driver.visible("桌面对话") && Driver.visible("个会话已同步"), "两边都用：页头写使用方式，桌面对话一条写会话已同步")
        check.expect(Driver.visible("补登Code") && Driver.visible("用桌面登录查"), "只在桌面登录过的账号给出「用桌面登录查」和「补登 Code」")
        check.expect(Driver.visible("Claude桌面还在用work"), "Code 和桌面不在同一个账号时提示，可以把桌面也换上")
        Driver.press("换号与设置", .prefix)
        check.expect(Driver.visible("个桌面会话") && Driver.visible("各账号一样"), "换号与设置里的同步条写会话数和各账号一样")
        check.expect(Driver.visible("仅手动切换") && Driver.visible("或补登"), "写明桌面只手动切换；work 只在桌面登录过，给出用桌面登录查或补登")
        state.calls.removeAll()
        if let toggle = Driver.views(NSSwitch.self).first(where: { $0.window !== main }) {
            Driver.click(toggle)
            let call = check.lastCall("accounts.claude_desktop") ?? ""
            check.expect(call.contains("\"desktop_action\":\"background\"") && call.contains("\"enabled\":false"), "关掉后台同步发送 background enabled:false")
        } else {
            check.expect(false, "同步条有后台同步开关")
        }
        Driver.press("下一个", .exact)
        check.visible("换上 Claude 当前账号", "「下一个」按编号挑到 #1，先确认")
        Driver.press("取消", .exact)
        closePopovers()
        Driver.press("也换上")
        check.visible("换上 Claude 当前账号", "「桌面也换上」先弹确认")
        check.visible("这次把桌面也换过来", "Code 已在用这个账号：确认里只说把桌面换过来")
        check.visible("打开Bypass权限模式", "在用的账号开着 Bypass、要换上的没开：确认里写明会替它打开")
        check.expect(Driver.visible("退出登录", wait: 0.3) == false, "换号确认不混入添加账号的提醒")
        Driver.press("换上", .exact)
        let call = check.lastCall("accounts.claude_desktop") ?? ""
        check.expect(call.contains("\"desktop_action\":\"switch\"") && call.contains("\"account\":\"h-nova\"") && call.contains("\"confirm\":true"),
                     "确认后发送 switch，账号用 handle、带 confirm")
        check.expect(check.lastCall("accounts.activate") == nil, "Code 已在用，不再换 Claude Code")
        check.visible("让 Claude 退出", "确认后同一个框接着显示步骤")
        Driver.press("好", .exact)
        check.expect(check.lastCall("accounts.claude_desktop")?.contains("\"desktop_action\":\"dismiss\"") == true, "结束后点「好」清掉这次操作")
        // OCR reads the short name lab as Iab; its address is steadier. A row's button sits on its line, to the right.
        if !Driver.pressBeside("lab@example", "换到桌面") { check.expect(false, "找到 lab 那行的「换到桌面…」") }
        check.visible("换上 lab", "只有桌面登录的账号也能换上桌面")
        check.expect(Driver.visible("打开Bypass权限模式", wait: 0.3) == false, "要换上的账号已经开了 Bypass，确认里不提")
        Driver.press("取消", .exact)
        Driver.press("不用", .exact)
        check.expect(Driver.visible("Claude桌面还在用work", wait: 0.3) == false, "点「不用」后不再提示这一对")
        Driver.menuChoice = "在 Claude 桌面登录新账号…"
        Driver.press("添加账号", .suffix)
        check.visible("退出登录", "两边都用时添加账号可以选在 Claude 桌面登录，提醒不要退出登录")
        Driver.press("取消", .exact)
    }
    section(26, "Claude 页的桌面部分：换号进行中可以不等，落后、要重启、保留期和软链都写明并给出处理") {
        Fixture.load("desktopswitching", into: state)
        select(.claude)
        check.visible("Claude桌面正在换上#2work", "换号进行中页面顶部写明")
        Driver.press("查看", .exact)
        check.expect(Driver.visible("Claude 在问要不要退出") && Driver.visible("不等了"), "Claude 在问时说明去 Claude 里回答，可以不等")
        state.calls.removeAll()
        Driver.press("不等了", .exact)
        check.expect(check.lastCall("accounts.claude_desktop")?.contains("\"desktop_action\":\"stop\"") == true, "「不等了」发送 stop")
        Driver.press("在后台继续", .exact)
        Fixture.load("desktopbehind", into: state)
        select(.claude)
        check.expect(Driver.visible("要重启一次Claude"), "桌面对话一条写明要重启一次 Claude")
        check.expect(Driver.visible("12 天后") && Driver.visible("改回真文件夹"), "保留期和软链提醒都在")
        state.calls.removeAll()
        Driver.press("一直保留", .exact)
        check.expect(check.lastCall("accounts.claude_desktop")?.contains("\"desktop_action\":\"retention_keep\"") == true, "「一直保留」发送 retention_keep")
        Driver.press("改回真文件夹", .exact)
        let fix = check.lastCall("accounts.claude_desktop") ?? ""
        check.expect(fix.contains("\"desktop_action\":\"fix_symlinks\"") && fix.contains("\"confirm\":true"), "「改回真文件夹」发送 fix_symlinks")
        // Chrome 登录同步 waiting for its extension can last for days: the wait is polled closely only while its sheet is open.
        @MainActor func chromeSync(connected: Bool) {
            var data = Fixture.directory("default")
            var desktop = data["claude_desktop"] as! [String: Any]
            desktop["chrome_sync"] = ["enabled": true, "install_state": "installed", "extension_id": "synthetic", "connected": connected,
                                      "claude_ext_installed": true, "claude_ext_enabled": true, "claude_ext_may_disable": false,
                                      "state": connected ? "synced" : "waiting_extension", "message": "", "busy": false,
                                      "desktop_matches": true, "desktop_saved": true, "saved_accounts": [Any]()]
            data["claude_desktop"] = desktop
            state.directory = try! Fixture.decoder.decode(AccountDirectory.self, from: JSONSerialization.data(withJSONObject: data))
        }
        chromeSync(connected: false)
        check.expect(!state.watchingChromeSync, "Chrome 登录同步在等扩展连上、框没开：不加快轮询")
        let chromeSheet = open(ChromeSyncSheet(close: {}, openUninstall: {}), size: NSSize(width: 520, height: 420))
        check.expect(Driver.visible("把扩展拖进Chrome") && state.watchingChromeSync, "打开 Chrome 登录同步的框：等扩展连上这段时间加快轮询")
        chromeSync(connected: true)
        check.expect(Driver.visible("已连上Chrome扩展") && state.watchingChromeSync, "连上后框换成管理页，仍算开着")
        chromeSheet.contentView = nil
        check.expect(!state.watchingChromeSync, "框关掉后不再加快")
        chromeSheet.orderOut(nil)
        // Left to itself the page would drop Claude 桌面 once it is gone; someone who said they use both still sees why.
        UserDefaults.standard.set(ClaudeUse.both.rawValue, forKey: ClaudeUse.key)
        Fixture.load("desktopmissing", into: state)
        select(.claude)
        check.visible("这台Mac上没找到Claude桌面", "没装 Claude 桌面时写明")
        main.orderOut(nil)
        Fixture.load("default", into: state)
        let panel = open(MenuBarPanel(openWindow: {}), size: NSSize(width: 306, height: 720))
        check.expect(Driver.visible("在用 #2 work") && Driver.visible("会话一致"), "菜单栏写桌面在用的账号和同步状态")
        check.expect(Driver.visible("Claude桌面") && !Driver.visible("ClaudeChat", wait: 0.3), "无感换号关着：菜单栏照旧写 Claude 桌面")
        check.expect(!Driver.visible("下一个", wait: 0.3), "菜单栏不再有「下一个」文字按钮")
        if let skip = Driver.controls(beside: "会话一致", size: 22, square: false).first { Driver.click(skip.window, skip.point) } else { check.expect(false, "找到菜单栏的 ▶| 按钮") }
        check.visible("换上 #1 nova@example", "菜单栏 ▶| 先在行内确认")
        check.visible("换上时会顺带打开", "菜单栏的确认同样写明会顺带打开 Bypass")
        state.calls.removeAll()
        Driver.press("换上", .exact)
        check.expect(check.lastCall("accounts.claude_desktop")?.contains("\"account\":\"h-nova\"") == true, "菜单栏确认后按 handle 换上")
        panel.orderOut(nil)
        main.orderFrontRegardless()
    }
    section(27, "Claude 页：两边都能换时「换上」分两半，▾ 选只换一边并记住；只用 Code / 只用桌面时页面只放那一边") {
        // With the Code relay strip on the page, the third card's buttons sit below a 765-high window.
        main.setContentSize(NSSize(width: 1020, height: 900))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("claudeboth", into: state)
        select(.claude)
        check.expect(Driver.visible("只有会话、没保存登录") && Driver.visible("c***@example.invalid"), "只有会话目录的旧账号单独写一句")
        state.calls.removeAll()
        // Only Claude 备用 can move both sides; without 无感换号 its split button starts as 一起换….
        if !Driver.press("一起换", .prefix) { check.expect(false, "找到 Claude 备用那行的「一起换…」") }
        check.expect(Driver.visible("一起换") && Driver.visible("只换Code") && Driver.visible("只换桌面"), "两边都能换：确认框给一起换 / 只换 Code / 只换桌面")
        check.visible("下次点「换上」默认按这次的选择来", "写明会记住这次的选择")
        check.expect(Driver.visible("不用退出CLI") && Driver.visible("会退出再打开Claude桌面"), "默认一起换：两边各写一句会怎样")
        Driver.press("只换Code", .exact)
        check.expect(Driver.visible("会退出再打开Claude桌面", wait: 0.3) == false, "选只换 Code 后不再提 Claude 桌面")
        Driver.press("立即换上", .exact)
        let activate = check.lastCall("accounts.activate") ?? ""
        check.expect(activate.contains("synthetic-claude-b") && activate.contains("\"confirm\":true"), "只换 Code：调用 accounts.activate")
        check.expect(!state.calls.contains { $0.contains("\"desktop_action\":\"switch\"") }, "只换 Code 不碰 Claude 桌面")
        check.expect(UserDefaults.standard.string(forKey: ClaudeUse.scopeKey) == SwitchScope.code.rawValue, "记住了「只换 Code」")
        Driver.settle(0.5)
        state.calls.removeAll()
        if !Driver.press("换到CLI", .exact) { check.expect(false, "按钮改写成记住的「换到 CLI」") }
        check.expect(main.attachedSheet == nil && check.lastCall("accounts.activate") != nil, "下次按记住的「只换 Code」直接换，不弹框")
        print("  → 只用 Code")
        UserDefaults.standard.set(ClaudeUse.code.rawValue, forKey: ClaudeUse.key)
        Fixture.load("default", into: state)
        select(.claude)
        check.expect(Driver.visible("只用Code") && !Driver.visible("个桌面会话", wait: 0.3), "只用 Code：没有桌面会话同步条")
        check.expect(Driver.hits("下一个账号", .exact).isEmpty, "只用 Code：没有「下一个账号」")
        check.visible("只存了桌面登录", "只在桌面登录过的账号收成一行提示")
        print("  → 只用桌面")
        UserDefaults.standard.set(ClaudeUse.desktop.rawValue, forKey: ClaudeUse.key)
        Fixture.load("claude2", into: state)
        select(.claude)
        check.expect(Driver.visible("只用桌面") && Driver.visible("个桌面账号") && Driver.visible("个桌面会话"), "只用桌面：页头写桌面账号数，同步条在")
        check.expect(Driver.visible("去桌面登录"), "没在桌面登录过的账号给「去桌面登录」")
        check.expect(Driver.visible("第1位", wait: 0.3) == false, "只用桌面：卡片不写 Claude Code 的顺位")
    }
    section(28, "只在桌面登录过的账号：打开「用桌面的登录查额度」要先说明并确认，打开后卡片显示额度和来源") {
        Fixture.load("default", into: state)
        select(.claude)
        state.calls.removeAll()
        // OCR reads the row's 「读不到额度 用桌面登录查」 as one line.
        if !Driver.press("用桌面登录查", .suffix) { check.expect(false, "找到「用桌面登录查」") }
        check.visible("Claude Safe Storage", "确认框写明系统会问 Claude Safe Storage")
        check.expect(Driver.visible("不续期") && Driver.visible("不用重置卡"), "确认框写明只查额度、不续期、不用重置卡")
        check.expect(check.lastCall("accounts.claude_desktop") == nil, "打开确认框不发请求")
        Driver.press("打开", .exact)
        let call = check.lastCall("accounts.claude_desktop") ?? ""
        check.expect(call.contains("\"desktop_action\":\"token_quota\"") && call.contains("\"enabled\":true") && call.contains("\"confirm\":true"),
                     "确认后发送 token_quota enabled:true confirm:true")
        // The third account in the drawer falls below the fold at the default height.
        main.setContentSize(NSSize(width: 1020, height: 1000))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("deskquota", into: state)
        select(.claude)
        check.visible("还没在Claude桌面用过Code模式", "lab 没有 Claude Code 登录时写明原因")
        check.visible("用Code模式聊一次", "并提示去 Code 模式聊一次，之后自动刷新")
        check.expect(Driver.hits("用桌面登录查").isEmpty, "打开以后不再给「用桌面登录查」")
        // work is the desktop's own account: its figures sit in 换号与设置.
        Driver.press("换号与设置", .prefix)
        // OCR drops 的 now and then in this small grey line.
        check.expect(Driver.visible("用Claude桌面的登录查") || Driver.visible("用Claude桌面登录查"), "work 的额度和来源写在换号与设置里")
        closePopovers()
    }
    section(32, "Codex 使用方式：只用 CLI 关掉热切换、页面不再出现桌面；换回用桌面恢复热切换；没连上的换号框选「关闭热切换」后变成普通切换") {
        select(.codex)
        check.expect(Driver.visible("CLI 与桌面"), "开着热切换时默认按「CLI 与桌面」")
        state.calls.removeAll()
        Driver.menuChoice = "只用 Codex CLI"
        // The menu's chevron reads as a character after its label.
        Driver.press("CLI 与桌面", .prefix)
        Driver.settle()
        check.expect(check.lastCall("accounts.desktop")?.contains("\"enabled\":false") == true, "选「只用 CLI」发送热切换 enabled:false")
        check.expect(UserDefaults.standard.string(forKey: CodexUse.key) == CodexUse.cli.rawValue, "记住了「只用 CLI」")
        Fixture.load("hotoff", into: state)
        Driver.settle()
        check.expect(Driver.visible("只用 CLI") && !Driver.visible("普通切换", wait: 0.3) && !Driver.visible("Codex 桌面没连上", wait: 0.3),
                     "只用 CLI：页头没有桌面胶囊，也没有桌面横幅")
        check.visible("只用 CLI 时见底只会重置", "页脚写明只用 CLI 时见底只会重置")
        openSwitch("synthetic-nova")
        check.expect(Driver.visible("仅改写") && Driver.visible("请先退出正在运行的 Codex CLI"), "只用 CLI 的换号框：普通切换，提醒先退出 CLI")
        Driver.press("取消", .exact)
        Driver.settle()
        select(.codex)
        state.calls.removeAll()
        Driver.menuChoice = "CLI 与桌面都用"
        Driver.press("只用 CLI", .prefix)
        Driver.settle()
        check.expect(check.lastCall("accounts.desktop")?.contains("\"enabled\":true") == true, "换回用桌面时恢复热切换 enabled:true")
        print("  → 没连上的换号框：选「关闭热切换」，主按钮跟着变")
        UserDefaults.standard.removeObject(forKey: CodexUse.key)
        Fixture.load("default", into: state)
        openSwitch("synthetic-nova")
        check.expect(Driver.visible("重启桌面并换上"), "默认选「重启桌面并换上」")
        Driver.press("关闭热切换，改用普通切换")
        check.visible("关闭热切换并继续", "选第二种后主按钮变「关闭热切换并继续」")
        state.calls.removeAll()
        Driver.press("关闭热切换并继续", .exact)
        check.expect(check.lastCall("accounts.desktop")?.contains("\"enabled\":false") == true, "确认后发送热切换 enabled:false")
        UserDefaults.standard.set(CodexUse.both.rawValue, forKey: CodexUse.key)
        Fixture.load("hotoff", into: state)
        Driver.settle(0.8)
        check.visible("已退出，换上", "关掉热切换后同一个框变成普通切换确认")
        check.visible("退出 Codex 桌面和 CLI", "用桌面时普通切换提醒先退出桌面")
        Driver.press("取消", .exact)
    }
    section(33, "首次使用引导：没有账号时 Codex / Claude 页换成起手卡，能导入本机登录；先不用后不再出现；有了第一个账号后只剩一行提示；老用户看不到") {
        select(.codex)
        check.expect(!Driver.visible("开始管理 Codex 账号", wait: 0.3) && !Driver.visible("再加一个备用号", wait: 0.3), "已有账号时不出现引导")
        check.expect(UserDefaults.standard.string(forKey: Onboarding.codexKey) == Onboarding.done, "已有账号的第一次打开直接记为结束")
        UserDefaults.standard.removeObject(forKey: Onboarding.codexKey)
        UserDefaults.standard.removeObject(forKey: Onboarding.claudeKey)
        Fixture.load("fresh", into: state)
        select(.codex)
        check.visible("开始管理 Codex 账号", "Codex 没有账号：起手卡")
        check.expect(Driver.visible("平时怎么用 Codex") && Driver.visible("本机已有 Codex 登录"), "第一步选使用方式，第二步给出本机登录")
        // One 「CLI 与桌面」 (the card's segment); the header menu would be a second. OCR sometimes misreads 桌.
        check.expect(Driver.hits("CLI 与", .prefix).count == 1, "起手卡时页头没有使用方式菜单，只在卡里选")
        state.calls.removeAll()
        Driver.press("导入本机登录", .exact)
        check.expect(check.lastCall("accounts.import")?.contains("codex") == true, "「导入本机登录」调用 accounts.import(codex)")
        Driver.press("先不用", .exact)
        Driver.settle()
        check.expect(UserDefaults.standard.string(forKey: Onboarding.codexKey) == Onboarding.done, "先不用后记下引导已结束")
        check.expect(!Driver.visible("开始管理 Codex 账号", wait: 0.3) && Driver.visible("还没有 Codex 账号"), "先不用后回到普通空页面")
        select(.claude)
        check.visible("开始管理Claude", "Claude 没有账号：引导卡")
        check.expect(Driver.visible("本机 Claude Code 登录") && Driver.visible("登录其他Code账号"), "列出本机 Claude Code 登录和登录其他 Code 账号")
        print("  → 有了第一个账号：一行提示")
        UserDefaults.standard.set(Onboarding.started, forKey: Onboarding.codexKey)
        Fixture.load("codexone", into: state)
        select(.codex)
        check.visible("再加一个备用号", "第一个账号后提示加备用号")
        Driver.press("添加备用号", .exact)
        check.expect(main.attachedSheet != nil, "「添加备用号」打开添加账号")
        Driver.press("取消", .exact)
        Driver.settle()
    }
    section(29, "Claude 卡见底：见底那栏的大数字换成多久后回满，条下写剩余和见底线，名字旁「已见底」；两个都见底只放大最晚回满的；独立额度是小进度条") {
        // These are the whole cards: the queue shows them in place of its rows when switched to 展开, below the slots.
        UserDefaults.standard.set(true, forKey: ClaudeRelayDeck.expandedKey)
        main.setContentSize(NSSize(width: 1020, height: 1300))
        defer {
            UserDefaults.standard.removeObject(forKey: ClaudeRelayDeck.expandedKey)
            main.setContentSize(NSSize(width: 1020, height: 765))
        }
        Fixture.load("claudelow", into: state)
        select(.claude)
        check.visible("已见底", "7 天见底的账号名字旁写「已见底」")
        // The big figure is when the week is back (11-26): the clock time the account's own window gives.
        let lowWeek = state.directory?.accounts.lazy.compactMap { account in
            account.primaryWindows.indexRefillingLast(below: 4).flatMap { RefillDue(account.primaryWindows[$0]) }
        }.first
        check.expect(lowWeek.map { Driver.visible($0.time) } == true, "见底那栏的大数字换成回满的钟点（\(lowWeek?.text ?? "没有")）")
        check.visible("剩2%·见底线4%", "条下面写剩余和见底线")
        // The tick at the start of a low Fable bar sometimes reads as a letter after the label.
        check.expect(Driver.hits("Fable", .prefix).count == 2 && Driver.visible("88%"), "两张卡的 Fable 都是一行小进度条，带百分比")
        check.expect(!Driver.visible("独立额度"), "卡片上不再写「独立额度：…」")
        Fixture.load("claudelow5", into: state)
        select(.claude)
        check.visible("剩0%·见底线4%", "只有 5 小时见底时换的是 5 小时那栏")
        let weekText = state.directory?.accounts.first { $0.primaryWindows.first?.remaining == 0 }?.primaryWindows.first(where: \.isWeek)?.refill()
        check.expect(weekText.map { Driver.visible($0) } == true, "7 天那栏照常写回满时间（\(weekText ?? "没有")）")
        Fixture.load("claudelowboth", into: state)
        select(.claude)
        // OCR reads this grey 1 as 7 now and then; the 5-hour column would say 剩0%.
        check.expect(Driver.visible("剩1%·见底线4%") || Driver.visible("剩7%·见底线4%"), "两个都见底：放大的是回满最晚的 7 天")
        let fiveText = state.directory?.accounts.first { $0.primaryWindows.count >= 2 && $0.primaryWindows.allSatisfy { $0.remaining <= 4 } }?
            .primaryWindows.first { !$0.isWeek }?.refill()
        check.expect(fiveText.map { Driver.visible($0) } == true, "两个都见底：5 小时那栏照常小字写回满时间（\(fiveText ?? "没有")）")
        Fixture.load("default", into: state)
        select(.claude)
        check.expect(Driver.hits("已见底").isEmpty, "没有规则盯着的账号不写「已见底」")
    }
    section(30, "页上提示条「开启自动接力」：先确认，确认框逐条写这些规则会做的事；确认后打开 Codex 的开关") {
        UserDefaults.standard.set(Onboarding.started, forKey: Onboarding.codexKey)
        Fixture.load("offconnected", into: state)
        select(.accounts)
        select(.codex)
        check.visible("可以开启自动接力", "规则关着时提示条说可以开启自动接力")
        state.calls.removeAll()
        // OCR reads 自 as 目 in this button now and then.
        if !Driver.press("开启", .prefix) { check.expect(false, "找到提示条的「开启自动接力」") }
        check.expect(Driver.visible("开启Codex自动接力？") && Driver.visible("会自动用掉重置卡"), "先弹确认，逐条写这些规则会做的事")
        check.expect(state.calls.isEmpty, "确认前不发请求")
        Driver.press("确认并开启", .exact)
        for _ in 0..<10 where check.lastCall("accounts.strategy") == nil { Driver.settle(0.2) }
        let strategy = check.lastCall("accounts.strategy") ?? ""
        check.expect(strategy.contains("\"codex\":true") && strategy.contains("\"confirm\":true"), "确认后打开 Codex 的开关，发送完整规则")
    }
    section(31, "行内规则：关掉「参与」请求移出；在用的号在队列里只留一行锚点") {
        Fixture.load("connected", into: state)
        select(.codex)
        check.visible("在上方", "在用的 orbit 在队列里留一行锚点")
        // A row's card count spends one, through the same confirmation (11-29).
        state.calls.removeAll()
        if let chip = ["1张", "2张", "3张"].first(where: { !Driver.hits($0, .exact).isEmpty }), Driver.press(chip, .exact) {
            check.expect(main.attachedSheet != nil && Driver.visible("成功后额度回满") && check.lastCall("accounts.reset_quota") == nil,
                         "点 Codex 队列行的重置卡张数弹出用卡确认框，确认前不发请求")
            if let sheet = main.attachedSheet { Driver.escape(sheet) }
        } else {
            check.expect(false, "找到 Codex 队列行的重置卡张数")
        }
        if !Driver.press("先重置") { check.expect(false, "找到 12345678 的规则「≤2% · 先重置」") }
        state.calls.removeAll()
        // The credit preference switch is below the participation switch.
        if let toggle = toggle(beside: Driver.hits("参与", .exact)) {
            Driver.click(toggle)
            for _ in 0..<10 where check.lastCall("accounts.relay_leave") == nil { Driver.settle(0.2) }
            check.expect(check.lastCall("accounts.relay_leave")?.contains("\"id\":\"synthetic-p\"") == true && check.lastCall("accounts.strategy") == nil, "关掉「参与」请求移出，等待服务核对")
        } else {
            check.expect(false, "找到规则行的「参与」开关")
        }
    }
    section(34, "Claude 桌面 Code 无感换号：开启安装确认与托管提示说明、开启态展示、底部卸载插件闭环") {
        // The strip is the bottom line of the Code slot now, below a 765-high window.
        main.setContentSize(NSSize(width: 1020, height: 1100))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("default", into: state)
        select(.claude)
        state.calls.removeAll()
        Driver.press("换号与设置", .prefix)
        check.visible("Code无感换号", "换号与设置里有 Code 无感换号条")
        // OCR reads the ellipsis as a dot.
        if !Driver.press("开启", .prefix) { check.expect(false, "找到「开启…」按钮") }
        check.visible("为什么要输管理员密码", "安装确认框说明为什么要输管理员密码")
        check.expect(Driver.visible("托管策略") || Driver.visible("托管配置"), "安装确认框主动解释 Claude 桌面的托管配置提示属正常现象")
        check.expect(Driver.visible("安装了什么") && Driver.visible("能不能撤") && !Driver.visible("短期访问令牌", wait: 0.3),
                     "安装确认框只讲三点（12-01）：为什么要输密码、安装了什么、能不能撤")
        check.expect(check.lastCall("accounts.claude_desktop") == nil, "仅打开安装确认框不发请求")
        Driver.press("授权并开启", .exact)
        let enableCall = check.lastCall("accounts.claude_desktop") ?? ""
        check.expect(enableCall.contains("\"desktop_action\":\"code_relay\"")
                     && enableCall.contains("\"enabled\":true")
                     && enableCall.contains("\"confirm\":true"),
                     "确认后发送 code_relay enabled:true confirm:true")
        Fixture.load("coderelayon", into: state)
        select(.claude)
        state.calls.removeAll()
        check.visible("无感换号开", "开启后桌面对话一条写「无感换号 开」")
        Driver.press("换号与设置", .prefix)
        // The strip's small grey line reads unevenly (当前 as 当刖, 接力 as 接刀); match the parts OCR keeps.
        check.visible("账号Claude", "开启后状态条展示当前接力账号")
        check.visible("3次", "开启后展示已接力次数")
        closePopovers()
        check.expect(!Driver.visible("桌面也换上", wait: 0.3), "开启无感换号时不弹账号不一致横幅")
        if let hit = Driver.hits("卸载插件").first {
            // Vision OCR merges the footer text and trailing link into one line; click the trailing link.
            Driver.click(hit.window, NSPoint(x: hit.rect.maxX - 18, y: hit.rect.midY))
            check.expect(true, "底部找到「卸载插件…」入口")
        } else {
            check.expect(false, "底部找到「卸载插件…」入口")
        }
        check.visible("托管配置提示也会消失", "卸载确认框写明卸载后托管配置提示消失")
        check.expect(check.lastCall("accounts.claude_desktop") == nil, "仅打开卸载确认框不发请求")
        Driver.press("授权并卸载", .exact)
        let uninstallCall = check.lastCall("accounts.claude_desktop") ?? ""
        check.expect(uninstallCall.contains("\"desktop_action\":\"code_relay_uninstall\"")
                     && uninstallCall.contains("\"confirm\":true"),
                     "确认后发送 code_relay_uninstall confirm:true")
        print("  → 纯桌面模式开启 Code 无感换号：Code 账号免桌面登录直接无感换上")
        UserDefaults.standard.set(ClaudeUse.desktop.rawValue, forKey: ClaudeUse.key)
        defer { UserDefaults.standard.removeObject(forKey: ClaudeUse.key) }
        Fixture.load("coderelaydesk", into: state)
        select(.claude)
        state.calls.removeAll()
        check.visible("Code无感可用", "只用桌面且开启无感换号时，仅登在 AuthBaton 的账号标注「Code 无感可用」")
        check.expect(!Driver.visible("去桌面登录", wait: 0.3), "不再要求去桌面重复登录")
        if !Driver.press("换到Code", .exact) { check.expect(false, "找到 Claude 备用那行的「换到 Code」") }
        let directActivate = check.lastCall("accounts.activate") ?? ""
        check.expect(main.attachedSheet == nil && directActivate.contains("synthetic-claude-b"),
                     "只用桌面开启无感换号时，点「换上」直接无感切 Code，不弹桌面重启框")
        Driver.menuChoice = "添加 Code 模式账号（无感换号 / CLI 共用）…"
        Driver.press("添加账号", .suffix)
        check.expect(main.attachedSheet != nil, "只用桌面开启无感换号时，页头「添加账号」可直接添加 Code 模式账号")
        Driver.press("取消", .exact)
        print("  → 开着无感换号但只在桌面登录过：确认框说明这次要重启桌面，并给「登录 Code 账号」")
        Fixture.load("coderelaydeskonly", into: state)
        select(.claude)
        state.calls.removeAll()
        if !Driver.press("换到Chat", .prefix) { check.expect(false, "找到只在桌面登录过的账号的「换到 Chat…」") }
        // The long synthetic email wraps the banner after 「Code 账」; match the line OCR keeps whole.
        check.visible("这次只能重启Claude桌面", "确认框写明这个账号还没登录 Code 账号、这次只能重启 Claude 桌面")
        check.expect(!Driver.visible("只换ClaudeCode即可", wait: 0.3), "不再提示这个账号做不到的「只换 Claude Code」")
        Driver.press("登录 Code 账号", .exact)
        check.visible("官方ClaudeCLI登录", "点「登录 Code 账号」打开 Claude 登录框")
        check.expect(check.lastCall("accounts.claude_desktop") == nil, "没有发出桌面换号")
        Driver.press("取消", .exact)
    }
    section(35, "文案跟着规则走：没有规则会重置时哪里都不说会重置；确认框只写这些规则会做的事") {
        Fixture.load("switchonly", into: state)
        select(.accounts)
        select(.codex)
        check.visible("现在换不了号", "都只换号、桌面没连上：只写换不了号")
        check.expect(!Driver.visible("只会重置", wait: 0.3), "都只换号时页面上不出现「只会重置」")
        func rule(_ id: String, _ order: CodexStrategyOrder, on: Bool = true) -> CodexStrategyConfig.Rule {
            CodexStrategyConfig.Rule(id: id, order: order, participate: on)
        }
        let tool: (String) -> String? = { $0.hasPrefix("claude") ? "claude" : "codex" }
        // The report this fix came from: one Claude account, 只换号.
        var text = RelayRules.confirmation([rule("claude-a", .switchOnly)], tool: tool).joined()
        check.expect(text.contains("「只换号」的账号也会用") && text.contains("官方排的下一张") && !text.contains("会自动用掉重置卡"),
                     "Claude 账号只换号：确认框写明只在重置卡快到期时用、用的是官方排的下一张")
        check.expect(text.contains("Claude 直接换默认登录") && !text.contains("Codex"), "只有 Claude 换号时不提 Codex")
        text = RelayRules.confirmation([rule("claude-a", .resetFirst), rule("codex-a", .switchOnly)], tool: tool).joined()
        check.expect(text.contains("会自动用掉重置卡") && text.contains("官方排的下一张"),
                     "有 Claude 账号会重置：写明会用卡、用的是官方排的下一张")
        check.expect(text.contains("见底先用卡、不换号") && text.contains("快到期的 Codex 卡如果用了反而少额度"), "写明快到期的卡见底先用；Codex 只换号也写明亏本时不用")
        text = RelayRules.confirmation([rule("codex-a", .resetOnly), rule("claude-a", .switchOnly, on: false)], tool: tool).joined()
        check.expect(text.contains("会自动用掉重置卡") && !text.contains("官方") && !text.contains("换号按接力顺序") && !text.contains("Fable"),
                     "只有 Codex 只重置：不提换号、Claude 的卡和 Fable")
        check.expect(text.contains("快到期的 Codex 卡如果用了反而少额度，就让它过期"), "Codex 会用卡：写明亏本时不用")
        text = RelayRules.confirmation([rule("claude-a", .resetOnly, on: false)], tool: tool).joined()
        check.expect(text.contains("现在没有账号参与") && !text.contains("见底线"), "没有账号参与：只说现在什么都不会自动做")
        // The same answer from the service is not news: the directory is published only when it changes.
        let json = try! JSONSerialization.data(withJSONObject: Fixture.directory("default"))
        var other = Fixture.directory("default")
        other["busy"] = true
        let first = try! Fixture.decoder.decode(AccountDirectory.self, from: json)
        check.expect(first == (try! Fixture.decoder.decode(AccountDirectory.self, from: json)), "同一份目录解出来相等，轮询不会重复刷新界面")
        check.expect(first != (try! Fixture.decoder.decode(AccountDirectory.self, from: JSONSerialization.data(withJSONObject: other))),
                     "目录里有一处变了就不相等")

        let ownLogin = Fixture.snapshot.replacingOccurrences(of: "AuthBaton 本机服务", with: "ChatGPT OAuth")
        check.expect(state.snapshot?.piFollows == true && !(try! Fixture.decoder.decode(Snapshot.self, from: Data(ownLogin.utf8))).piFollows,
                     "pi 没装 AuthBaton 插件时，不写它跟着 Codex 换号")
    }
    section(36, "登录完成但还没保存：主按钮是说明里让点的「本地检查」，不是「恢复同步」") {
        Fixture.load("staged", into: state)
        select(.accounts)
        check.visible("新授权已暂存", "卡片写明新授权已暂存")
        check.expect(Driver.hits("恢复同步").isEmpty, "不给「恢复同步」按钮")
        state.calls.removeAll()
        Driver.press("本地检查", .exact)
        check.expect(check.lastCall("accounts.check").map { $0.contains("synthetic-claude") && $0.contains("\"online\":false") } == true,
                     "点「本地检查」发的是这个账号的本地检查")
        Fixture.load("default", into: state)
    }

    section(37, "Claude 页（11-25 Gemini 稿）：桌面对话收成页头下一条，提示条放服务给的下一个号；指位标在「第 N 位」上；接力队列和不参与抽屉，加入接力点了就发；周额度用完只写回满") {
        // Give Vision enough separation between the rule and the small ↑ 在上方 label.
        main.setContentSize(NSSize(width: 1090, height: 1270))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("inuse", into: state)
        select(.claude)
        // OCR turns the middle dot and slash into other glyphs; match the words.
        check.expect(Driver.visible("ClaudeChat") && Driver.visible("换号与设置") && Driver.visible("桌面与CLI"), "Claude Chat 是页头下一条，在用只放 Code · 桌面与 CLI")
        check.expect(Driver.visible("Chat在用") && !Driver.visible("桌面在用", wait: 0.3), "无感换号开着：页头和队列写「Chat 在用」，不再写「桌面在用」")
        check.expect(!Driver.visible("Code见底后接", wait: 0.3) && !Driver.visible("下一棒", wait: 0.3), "不写「Code 见底后接…」和「下一棒」")
        check.expect(Driver.count("第1位") >= 2, "在用下的接力提示条和队列都写第 1 位（桌面在用的那个号）")
        // 方 reads as 万 now and then.
        // Only Code's account is shown with its quota above; Chat's is a line under the header, so its row shows it (11-28).
        check.expect(Driver.hits("在上").count == 1, "只有 Code 在用的号在队列里留锚点，Chat 在用的号整行写额度")
        check.expect(Driver.visible("周额度") && !Driver.visible("7天剩0%", wait: 0.3), "周额度用完的 beta-4 只写周额度回满时间")
        check.expect(Driver.visible("不参与自动接力") && Driver.visible("desk-only") && Driver.visible("补登Code"), "只在桌面登录过的号放进不参与抽屉，给「补登 Code」")
        check.expect(!Driver.visible("提前换", wait: 0.3), "提示条默认收起详情，不露「提前换」")
        RelayHighlight.shared.previewOpen = true
        check.expect(RelayHighlight.shared.open == "c-a", "停留后显示下一个接力账号")
        state.calls.removeAll()
        Driver.press("提前换", .suffix)
        check.expect((check.lastCall("accounts.activate") ?? "").contains("\"c-a\""), "「提前换」把 Code 换到第 1 位 a***")
        RelayHighlight.shared.previewOpen = false
        check.expect(main.attachedSheet == nil, "换 Code 不弹框")
        state.calls.removeAll()
        if !Driver.press("加入接力") { check.expect(false, "找到 lab 那行的「加入接力」") }
        for _ in 0..<10 where check.lastCall("accounts.strategy") == nil { Driver.settle(0.2) }
        let lab = sentRules(check.lastCall("accounts.strategy")).first { $0["id"] as? String == "c-lab" }
        check.expect(lab?["participate"] as? Bool == true && main.attachedSheet == nil, "「加入接力」不弹框，发送 lab 参与的完整规则")
        // A row's card count spends one, through the same confirmation (11-29).
        state.calls.removeAll()
        if !Driver.press("2张", .exact) { check.expect(false, "找到 beta-2 那行的「2 张」") }
        // The lead wraps; match its start.
        check.expect(main.attachedSheet != nil && Driver.visible("成功后这张卡") && check.lastCall("accounts.reset_quota") == nil,
                     "点队列行的重置卡张数弹出用卡确认框，确认前不发请求")
        if let sheet = main.attachedSheet { Driver.escape(sheet) }
        // Vision may join the leading edge of the segment to its caption.
        Driver.press("展开", .suffix)
        // The Code card and the three queue cards each offer one.
        check.expect(UserDefaults.standard.bool(forKey: ClaudeRelayDeck.expandedKey) && Driver.hits("用1张重置卡").count >= 4, "「展开」换成整卡并记住")
        Driver.press("紧凑", .exact)
        check.expect(!UserDefaults.standard.bool(forKey: ClaudeRelayDeck.expandedKey), "「紧凑」换回一行一个")
        print("  → 周额度用完")
        Fixture.load("inuselow", into: state)
        select(.claude)
        let hiddenFive = state.directory!.accounts.first { $0.id == "c-a" }!.primaryWindows.first { !$0.isWeek }!
        check.expect(!Driver.visible(hiddenFive.refill(), wait: 0.3), "桌面在用号周额度用完：不再写 5 小时额度")
        check.expect(Driver.count("第3位") >= 2 && Driver.visible("beta-2"), "Code 到了见底线：提示条换成第 3 位 beta-2（第 1 位周额度用完，被跳过）")
        print("  → 队列里没有能接力的号")
        Fixture.load("inusenone", into: state)
        select(.claude)
        check.visible("暂无账号可接力", "队列里没有能接的号时写明")
        let estimate = Driver.hits("最早回满").first.map { label in
            Driver.read(main).filter { abs($0.rect.midY - label.rect.midY) < 10 }.map { Driver.normalize($0.text) }.joined()
        }
        check.expect(estimate?.contains("beta-1") == true && estimate?.contains("7天额度") == true, "最早回满写是哪个号的哪个额度（beta-1 的 7 天）")
        state.calls.removeAll()
        if !Driver.press("手动换上", .exact) { check.expect(false, "找到推荐账号的「手动换上」") }
        check.expect((check.lastCall("accounts.activate") ?? "").contains("\"c-lab\""), "推荐不参与但有余量的 lab，一键换上")
        // An older service, or one whose other accounts have no fresh reading, gives no next account and does not say this.
        publish("inusenone") { $0["depleted_claude"] = nil }
        check.expect(!Driver.visible("暂无账号可接力", wait: 0.6), "服务没说队列见底时，没有下一个号也不写「暂无账号可接力」")
        print("  → 同号")
        Fixture.load("inusesame", into: state)
        select(.claude)
        check.expect(Driver.visible("Code在用") && Driver.count("第3位") >= 2, "桌面和 Code 同号时锚点写「Chat + Code 在用」，提示条和队列都是第 3 位")
        print("  → 只用桌面")
        Fixture.load("inusedesk", into: state)
        select(.claude)
        check.expect(Driver.visible("轮换") && Driver.visible("不参与「下一个」"), "只用桌面：队列换成按 #N 的轮换")
        check.expect(!Driver.visible("提前换", wait: 0.3), "只用桌面：没有 Code 的「提前换」")
        state.calls.removeAll()
        if !Driver.press("+参与", .prefix) { check.expect(false, "找到 lab 那行的「+ 参与「下一个」」") }
        let enable = check.lastCall("accounts.claude_desktop") ?? ""
        check.expect(enable.contains("\"desktop_action\":\"enable\"") && enable.contains("\"account\":\"h-lab\""), "「+ 参与「下一个」」发送 enable")
        print("  → 只用 Code")
        Fixture.load("inusecode", into: state)
        select(.claude)
        check.expect(Driver.visible("Code无感换号") && !Driver.visible("ClaudeChat", wait: 0.3) && !Driver.visible("桌面对话", wait: 0.3), "只用 Code：Code 卡底下留着无感换号开关，没有 Claude Chat 那一条")
        // A drag's new order: Claude's rules take it, every other rule keeps its place.
        if let directory = state.directory, let config = directory.relayConfig("claude", order: ["c-b2", "c-a", "c-b3", "c-b1", "c-b4", "c-lab"]) {
            let ids = config.accounts.map(\.id)
            check.expect(ids.filter { $0.hasPrefix("c-") } == ["c-b2", "c-a", "c-b3", "c-b1", "c-b4", "c-lab"]
                         && ids.prefix(ids.count - 6).allSatisfy { !$0.hasPrefix("c-") }, "拖动后的顺位：Claude 规则换成新顺序，其余规则原地不动")
        } else {
            check.expect(false, "拖动后的顺位能生成规则")
        }
        print("  → 桌面换号与设置")
        Fixture.load("inuse", into: state)
        select(.claude)
        if !Driver.press("换号与设置", .prefix) { check.expect(false, "找到「换号与设置」") }
        check.expect(Driver.visible("仅手动切换") && Driver.visible("下一个有额度") && Driver.visible("和Code共用这个号", wait: 0.3) == false,
                     "浮层写仅手动切换和三种挑法")
        state.calls.removeAll()
        check.visible("ClaudeChat", "浮层标题写 Claude Chat")
        if !Driver.press("换到Chat", .prefix) { check.expect(false, "找到浮层里的「换到 Chat…」") }
        check.expect(main.attachedSheet != nil && check.lastCall("accounts.claude_desktop") == nil, "换桌面号先弹确认，不直接发")
        if let sheet = main.attachedSheet { Driver.escape(sheet) }
        print("  → 菜单栏 Claude Chat")
        main.orderOut(nil)
        let panel = open(MenuBarPanel(openWindow: {}), size: NSSize(width: 306, height: 720))
        check.expect(Driver.visible("ClaudeChat") && !Driver.visible("下一个", wait: 0.3), "无感换号开着：菜单栏标题写 Claude Chat，没有「下一个」文字按钮")
        if let skip = Driver.controls(beside: "会话一致", size: 22, square: false).first { Driver.click(skip.window, skip.point) } else { check.expect(false, "找到菜单栏的 ▶| 按钮") }
        check.visible("Claude桌面会退出再打开", "点 ▶| 先在行内确认，写明会重开 Claude 桌面")
        Driver.press("取消", .exact)
        panel.orderOut(nil)
        main.orderFrontRegardless()
    }
    section(38, "按账号选续期方：卡片「…」两套菜单；没配对先引导；转到云端 / 转回本机两个确认框写明在用和别的 Mac；仅桌面登录的号不能上云；转换失败给放弃 / 重试") {
        // The Codex queue drawn as cards: this section is about what a card shows. OCR misses the white 重试 on amber
        // in a taller window, so this one keeps the usual height; what it presses is on the first screen.
        UserDefaults.standard.set(true, forKey: CodexRelayDeck.expandedKey)
        select(.codex)
        more("lab team", choose: "转到云端续期…")
        let local = Driver.lastMenu.map(\.title)
        check.expect(local.contains("转到云端续期…") && local.contains("本地检查") && local.contains("从 AuthBaton 移除…") && !local.contains("转回本机续期…"),
                     "本机号的菜单含「转到云端续期…」")
        check.visible("先配对个人云端", "没配对时先引导去配对")
        Driver.press("前往个人云端")
        check.expect(AppNavigation.shared.page == .cloud, "「前往个人云端」打开个人云端页")
        print("  → 已配对")
        Fixture.load("cloudmix", into: state)
        select(.codex)
        more("nova", choose: nil)
        let cloudMenu = ["查询额度", "云端状态检查", "认证检查", "更新云端登录…", "转回本机续期…", "重命名…", "执行记录", "从认证中心移除…"]
        check.expect(Driver.lastMenu.map(\.title) == cloudMenu, "云端号的菜单换成云端那一套")
        if Driver.lastMenu.map(\.title) != cloudMenu { print("    菜单：\(Driver.lastMenu.map(\.title))") }
        more("nova", choose: "转回本机续期…")
        check.visible("转回本机续期?", "打开转回本机的确认框")
        check.visible("将失去此账号", "最近有别的 Mac 在用时琥珀提示它会失去此账号")
        state.calls.removeAll()
        Driver.press("转回本机续期", .exact)
        var call = check.lastCall("accounts.cloud") ?? ""
        check.expect(call.contains("\"cloud_action\":\"export\"") && call.contains("synthetic-nova") && call.contains("\"confirm\":true"),
                     "确认后才发送 export，带本机账号")
        more("lab team", choose: "转到云端续期…")
        check.visible("换上后客户端仅拿短期凭据", "不在用的号：写明换上后要开着 AuthBaton")
        check.visible("lab Mac mini", "列出已配对的 Mac")
        Driver.press("取消", .exact)
        more("orbit", choose: "转到云端续期…")
        check.visible("请先退出正在运行", "在用的号：琥珀提示先退出 CLI")
        state.calls.removeAll()
        Driver.press("已退出 CLI，转到云端")
        call = check.lastCall("accounts.cloud") ?? ""
        check.expect(call.contains("\"cloud_action\":\"import\"") && call.contains("synthetic-orbit"), "确认后才发送 import")
        print("  → Claude 页：只在桌面登录过的号")
        select(.claude)
        more("desk-only", choose: nil)
        check.expect(Driver.lastMenu.contains { $0.title == "转到云端续期…" && !$0.enabled }, "只在桌面登录过的号「转到云端续期…」不可用")
        check.expect(Driver.lastSubtitles["转到云端续期…"]?.contains("仅在 Claude 桌面登录") == true, "菜单项下写明原因")
        if Driver.lastSubtitles["转到云端续期…"] == nil { print("    菜单：\(Driver.lastMenu) \(Driver.lastSubtitles)") }
        print("  → 转换没成")
        Fixture.load("cloudtransfer", into: state)
        select(.codex)
        state.calls.removeAll()
        // Each failed move's buttons sit at the end of its own line, so find them by that line: the in-use card is
        // wide now and its buttons are far from its name. Wait for the page first; these presses do not.
        check.expect(Driver.visible("转回本机失败") && Driver.visible("转到云端失败"), "两种转换失败都写在卡上")
        for (name, id, action) in [("lab team", "synthetic-team", "resume_import"), ("orbit", "synthetic-orbit", "export")] {
            if !Driver.pressBeside(name == "orbit" ? "转回本机失败" : "转到云端失败", "重试") { check.expect(false, "找到 \(name) 卡上的「重试」") }
            check.expect(check.lastCall("accounts.cloud").map { $0.contains("\"cloud_action\":\"\(action)\"") && $0.contains(id) } == true,
                         "\(name)：「重试」发送 \(action)")
        }
        for (name, id, action) in [("lab team", "synthetic-team", "cancel_import"), ("orbit", "synthetic-orbit", "cancel_export")] {
            if !Driver.pressBeside(name == "orbit" ? "转回本机失败" : "转到云端失败", "放弃") { check.expect(false, "找到 \(name) 卡上的「放弃」") }
            check.expect(check.lastCall("accounts.cloud").map { $0.contains("\"cloud_action\":\"\(action)\"") && $0.contains(id) } == true,
                         "\(name)：「放弃」发送 \(action)")
        }
    }
    section(40, "回满时间始终写钟点，在用卡最后一小时补分钟，队列和见底大字只写钟点") {
        let now = Calendar.current.date(from: DateComponents(year: 2026, month: 11, day: 25, hour: 10, minute: 20))!  // a Wednesday
        func window(_ seconds: Double, label: String = "7 天窗口", expires: Bool = false, from: Date) -> AccountQuota {
            AccountQuota(label: label, usedPercent: 20, resetsAt: from.timeIntervalSince1970 + seconds, resetsAtIso: nil, scope: nil, kind: nil, expires: expires)
        }
        func text(_ seconds: Double, expires: Bool = false, from: Date? = nil) -> String {
            window(seconds, expires: expires, from: from ?? now).refill(now: from ?? now)
        }
        let cases: [(Double, String, String)] = [
            (52 * 60, "11:12 回满", "不到 1 小时保留钟点"),
            (30, "10:21 回满", "不足 1 分钟向上进位"),
            (59 * 60 + 30, "11:20 回满", "差 59 分 30 秒：进位到 60 分钟就写钟点"),
            (4 * 3600 + 26 * 60 + 10, "14:47 回满", "今天的只写钟点，秒向上进到分"),
            (23 * 3600 + 30 * 60, "明天 09:50 回满", "跨午夜写明天"),
            (86400 + 5 * 3600 + 40 * 60, "明天 16:00 回满", "整点保留 :00"),
            (2 * 86400 + 23 * 3600 + 10 * 60, "周六 09:30 回满", "本周写周X"),
            (4 * 86400 + 13 * 3600 + 39 * 60, "周日 23:59 回满", "周一算一周开始：周日还在本周"),
            (4 * 86400 + 21 * 3600 + 40 * 60, "下周一 08:00 回满", "跨周写下周X"),
            (4 * 86400 + 13 * 3600 + 40 * 60, "下周一 00:00 回满", "周一 00:00 整已经是下周"),
            (13 * 86400, "12月8日 10:20 回满", "下周以后写日期"),
            (11 * 86400 + 13 * 3600 + 40 * 60, "12月7日 00:00 回满", "再下一个周一 00:00 整不算下周"),
            (-60, "回满时间已过，等下次查询", "过了的时间照旧"),
        ]
        for (seconds, expected, what) in cases {
            let got = text(seconds)
            check.expect(got == expected, "\(what)：\(got)")
        }
        check.expect(text(4 * 86400 + 21 * 3600 + 40 * 60, expires: true) == "下周一 08:00 到期", "到期类窗口只换动词")
        // Sunday 22:00: Monday 01:00 is 明天, not 下周一.
        let sunday = now.addingTimeInterval(4 * 86400 + 11 * 3600 + 40 * 60)
        check.expect(text(3 * 3600, from: sunday) == "明天 01:00 回满", "周日晚上回满在周一：写明天（\(text(3 * 3600, from: sunday))）")
        let week = window(86400 + 5 * 3600 + 40 * 60, from: now)
        check.expect(week.refillParts(.detail, now: now) == ("明天 16:00 回满", "还剩 1 天 5 小时 40 分"), "详情页补上还剩多久")
        check.expect(week.refillParts(.current, now: now) == ("明天 16:00 回满", nil), "在用卡一小时以上只写钟点")
        check.expect(week.refillHelp(now: now) == "7 天额度 · 1 天 5 小时 40 分后回满 · 11月26日 周四 16:00", "悬停补上还剩多久和完整日期（\(week.refillHelp(now: now))）")
        let soon = window(52 * 60, label: "5 小时窗口", from: now)
        check.expect(soon.refillParts(.current, now: now) == ("11:12 回满", "52 分钟后")
                     && soon.refillParts(.detail, now: now) == ("11:12 回满", "52 分钟后"), "在用卡和详情页钟点在前，分钟在后")
        check.expect(soon.refillParts(.compact, now: now) == ("11:12 回满", nil), "队列不加倒计时")
        check.expect(window(30, from: now).refillParts(.current, now: now) == ("10:21 回满", "1 分钟后"), "倒计时至少 1 分钟")
        let boundary = window(3600, from: now)
        check.expect(boundary.refillParts(.current, now: now) == ("11:20 回满", nil)
                     && boundary.refillParts(.current, now: now.addingTimeInterval(59)) == ("11:20 回满", nil)
                     && boundary.refillParts(.current, now: now.addingTimeInterval(60)) == ("11:20 回满", "59 分钟后"),
                     "倒计时向上取整到 60 分钟时还不写，跨过边界钟点不变")
        let late = sunday.addingTimeInterval(108 * 60)
        let midnight = window(24 * 60, from: late)
        check.expect(midnight.refillParts(.current, now: late) == ("明天 00:12 回满", "24 分钟后")
                     && midnight.refillBrief(now: late) == "明天 00:12"
                     && midnight.refillParts(.current, now: late.addingTimeInterval(12 * 60)) == ("00:12 回满", "12 分钟后"),
                     "周日跨午夜写明天，过午夜自动去掉日期")
        check.expect(window(12 * 60 - 1, from: late).refillParts(.current, now: late) == ("明天 00:00 回满", "12 分钟后"),
                     "23:59:59 进位到明天")
        check.expect(window(180, expires: true, from: now).refillParts(.current, now: now) == ("10:23 到期", "3 分钟后"),
                     "到期类窗口也保留钟点")
        let card = When.due(now.addingTimeInterval(180), now: now)
        check.expect(card?.text("到期") == "3 分钟后到期" && card?.text("预热") == "3 分钟后预热", "重置卡到期与预热保留倒计时")
        let unknown = AccountQuota(label: "7 天窗口", usedPercent: 0, resetsAt: nil, resetsAtIso: nil, scope: nil, kind: nil, expires: nil)
        check.expect(unknown.refillParts(.current, now: now) == ("官方没给回满时间", nil)
                     && boundary.refillParts(.current, now: now.addingTimeInterval(3600)) == ("回满时间已过，等下次查询", nil),
                     "没有时间或时间已过时不推算倒计时")
        check.expect(soon.refillHelp(now: now) == "5 小时额度 · 今天 11:12 回满 · 还剩 52 分钟", "分钟倒计时的悬停补上钟点（\(soon.refillHelp(now: now))）")
        check.expect(week.refillBrief(now: now) == "明天 16:00" && soon.refillBrief(now: now) == "11:12"
                     && window(4 * 86400 + 21 * 3600 + 40 * 60, expires: true, from: now).refillBrief(now: now) == "下周一 08:00 到期", "窄处省掉「回满」，「到期」不省")
        let due = RefillDue(week, now: now), dueSoon = RefillDue(soon, now: now)
        check.expect(due?.label == "明天 16:00" && due?.caption == "回满" && due?.text == "明天 16:00 回满", "见底大字：明天 16:00 + 回满")
        check.expect(dueSoon?.label == "11:12" && dueSoon?.caption == "回满" && dueSoon?.text == "11:12 回满"
                     && RefillDue(midnight, now: late)?.text == "明天 00:12 回满", "见底大字不到 1 小时也只写钟点")
    }
    section(87, "三家在用卡的回满钟点和分钟提示") {
        for scenario in ["refill", "refilllow"] {
            Fixture.load(scenario, into: state)
            let directory = state.directory!
            let current = directory.current("codex")!.primaryWindows[0]
            let clock = RefillDue(current)!.time
            for page in [Page.codex, .claude, .antigravity] {
                select(page)
                snap("\(scenario)-\(page)")
                let text = Driver.normalize(Driver.text().joined())
                let hasMinutes = text.contains("52分钟后")
                check.expect(text.contains(clock) && hasMinutes == (scenario == "refill"),
                             "\(page) \(scenario) 保留 \(clock)，仅普通在用卡补 52 分钟后")
                if page == .codex, scenario == "refilllow" {
                    check.expect(text.contains("7天剩2%"), "单窗口见底仍写明额度周期")
                }
            }
            if scenario == "refill" {
                // A 354 pt card leaves 157 pt per column after padding and the inter-column gap.
                let label = RefillText(window: current, style: .current).frame(width: 157, alignment: .leading)
                let narrow = open(label, size: NSSize(width: 180, height: 92))
                let text = Driver.normalize(Driver.read(narrow).map(\.text).joined())
                check.expect(text.contains(clock) && !text.contains("分钟"), "窄栏先收起分钟，钟点显示完整")
                narrow.orderOut(nil)
            }
        }
    }
    // External sources (11-27, Gemini 稿). A row's button sits level with its name, to its right; the nearest such hit is it.
    func pressRow(_ name: String, _ wanted: String, _ match: Driver.Match = .contains) -> Bool {
        guard let anchor = Driver.hits(name).first else { return false }
        let targets = Driver.hits(wanted, match).filter { $0.window == anchor.window && $0.rect.minX > anchor.rect.minX }
        guard let target = targets.min(by: { abs($0.rect.midY - anchor.rect.midY) < abs($1.rect.midY - anchor.rect.midY) }) else { return false }
        Driver.click(target.window, target.center)
        return true
    }
    // The pairing string goes into its own field (个人云端 has others above it).
    func paste(_ text: String) {
        guard let field = Driver.views(NSTextField.self).first(where: { $0.isEditable && $0.placeholderString?.hasPrefix("粘贴") == true }),
              let window = field.window else {
            check.expect(false, "找到配对串输入框")
            return
        }
        window.makeFirstResponder(field)
        guard let editor = field.currentEditor() as? NSTextView else { return }
        editor.selectAll(nil)
        editor.insertText(text, replacementRange: editor.selectedRange())
        Driver.settle()
    }
    section(41, "外部账号组：在不参与抽屉下面，组头写来源和余几个；三档各给对应操作；读不了额度的写原因并给去网页登录；底栏写已合并；页头账号数不数外部号") {
        main.setContentSize(NSSize(width: 1020, height: 1600))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("external", into: state)
        select(.claude)
        check.expect(Driver.visible("外部账号") && Driver.visible("lab-center") && Driver.visible("余4个"), "组头写外部账号、来源名和余 4 个")
        check.expect(Driver.visible("7个账号") && !Driver.visible("11个账号", wait: 0.3), "页头账号数不数外部账号")
        if let drawer = Driver.hits("不参与自动接力").first, let group = Driver.hits("外部账号").first {
            check.expect(group.rect.midY < drawer.rect.midY, "外部账号组在不参与抽屉下面")
        } else {
            check.expect(false, "找到不参与抽屉和外部账号组")
        }
        check.expect(Driver.visible("只看") && Driver.visible("可用重置卡") && Driver.visible("可换上本机"), "名字下面是三档胶囊")
        check.expect(Driver.visible("最早") && Driver.visible("日到期"), "只看：写重置卡张数和最早到期")
        check.expect(Driver.visible("只有setup-token") && Driver.visible("仅setup-token") && Driver.visible("去网页登录"), "只有 setup-token 的号写原因、给去网页登录")
        check.expect(Driver.visible("已合并1个本机已有账号") && Driver.visible("只显示本机这份"), "底栏写合并了的本机账号")
        state.calls.removeAll()
        // Vision can read the final d in run-d as a. This status is unique to that row.
        check.expect(pressRow("仅setup-token", "去网页登录"), "找到 run-d 的「去网页登录」")
        check.expect(state.calls.contains { $0.hasPrefix("open https://lab-center.example.invalid/accounts") }, "「去网页登录」打开来源的账号页")
        state.calls.removeAll()
        check.expect(pressRow("run-c@lab.example", "加入接力"), "找到 run-c 的「加入接力」")
        for _ in 0..<10 where check.lastCall("accounts.strategy") == nil { Driver.settle(0.2) }
        let joined = sentRules(check.lastCall("accounts.strategy")).first { $0["id"] as? String == "x-c" }
        check.expect(joined?["participate"] as? Bool == true && main.attachedSheet == nil, "可换上本机的号「加入接力」点了就发规则")
        state.calls.removeAll()
        check.expect(pressRow("run-c@lab.example", "换到Code"), "找到 run-c 的「换到 Code」")
        check.expect((check.lastCall("accounts.activate") ?? "").contains("\"x-c\"") && main.attachedSheet == nil, "「换到 Code」直接换 Code，不弹框")
        state.calls.removeAll()
        check.expect(pressRow("run-b@lab.example", "用1张重置卡"), "找到 run-b 的「用 1 张重置卡」")
        check.expect(main.attachedSheet != nil && Driver.visible("这是lab-center的外部账号") && Driver.visible("外部账号"), "用卡框标题上方写来源，正文换成外部版")
        check.expect(check.lastCall("accounts.reset_quota") == nil, "打开确认框不用卡")
        Driver.press("用1张", .exact)
        let reset = check.lastCall("accounts.reset_quota") ?? ""
        check.expect(reset.contains("\"x-b\"") && reset.contains("\"next_grant\":true"), "确认后才用卡，按 Claude 的方式只带类别")
        // OCR may read it together with the sync time beside it; aim at the words inside that line.
        Driver.press("管理来源")
        check.expect(AppNavigation.shared.page == .cloud, "「管理来源」去个人云端")
    }
    section(42, "档位浮层：胶囊点开写三档和底注，选了就发 set_mode；队列里的号降档先在浮层里确认，确认后带 confirm；Code 在用的号低两档不可选") {
        main.setContentSize(NSSize(width: 1400, height: 1600))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("external", into: state)
        select(.claude)
        state.calls.removeAll()
        // OCR misreads the small grey chip now and then (六有♥); it sits right under the name.
        if let name = Driver.hits("run-a@lab.example").first {
            Driver.click(name.window, NSPoint(x: name.rect.minX + 16, y: name.rect.midY - 20))
        } else {
            check.expect(false, "找到 run-a 的「只看」胶囊")
        }
        check.expect(Driver.visible("本机可用操作") && Driver.visible("只看额度和重置卡") && Driver.visible("外部账号不计入上方账号数"), "浮层写三档说明和底注")
        Driver.press("可用重置卡", .exact)
        let mode = check.lastCall("accounts.external") ?? ""
        check.expect(mode.contains("\"external_action\":\"set_mode\"") && mode.contains("\"id\":\"x-a\"") && mode.contains("\"mode\":\"reset\"")
                     && mode.contains("\"confirm\":false"), "选「可用重置卡」发送 set_mode，不带确认")
        closePopovers()
        print("  → 队列里的号降档")
        Fixture.load("externalqueue", into: state)
        select(.claude)
        state.calls.removeAll()
        // The group's header names the source too; the tag under run-c is the one level with it.
        check.expect(pressRow("run-c@lab.example", "lab-center", .within("lab-center")), "队列行规则旁有来源签")
        check.visible("本机可用操作", "点来源签打开同一个浮层")
        Driver.press("可用重置卡", .exact)
        check.expect(Driver.visible("会将此号移出自动接力队列") && check.lastCall("accounts.external") == nil, "降档先在浮层里说明会移出队列，不直接发")
        Driver.press("移出并降档", .exact)
        let down = check.lastCall("accounts.external") ?? ""
        check.expect(down.contains("\"mode\":\"reset\"") && down.contains("\"id\":\"x-c\"") && down.contains("\"confirm\":true"), "「移出并降档」带 confirm 发送")
        closePopovers()
        print("  → Code 在用的外部号")
        Fixture.load("externalinuse", into: state)
        select(.claude)
        check.expect(Driver.visible("run-c@lab.example(外部)") && Driver.visible("去来源网页"), "页头写 Code 在用 run-c（外部），在用卡底栏有「去来源网页」")
        state.calls.removeAll()
        check.expect(pressRow("run-c@lab.example", "lab-center", .within("lab-center")), "在用卡名字旁有「外部 · lab-center」")
        check.expect(Driver.visible("正在使用run-c@lab.example") && Driver.visible("请先换到其他账号"), "在用的号低两档不可选，写明先换走")
        Driver.press("只看", .prefix)
        check.expect(check.lastCall("accounts.external") == nil, "点不可选的档位不发送")
        closePopovers()
    }
    section(43, "来源连不上：组头写琥珀「配对已失效」；队列里的外部号「换到 Code」不能点，下面写自动接力会跳过、原规则保留，「去处理」去个人云端") {
        main.setContentSize(NSSize(width: 1020, height: 1700))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("externalerror", into: state)
        select(.claude)
        check.expect(Driver.count("自动接力会跳过") == 2, "两个外部号各写一条「自动接力会跳过」")
        check.expect(Driver.visible("配对已失效") && Driver.visible("原规则已保留"), "写明配对已失效、原规则已保留")
        state.calls.removeAll()
        _ = pressRow("run-c@lab.example", "换到Code")
        check.expect(check.lastCall("accounts.activate") == nil, "来源连不上时「换到 Code」不能点")
        Driver.press("去处理", .prefix)
        check.expect(AppNavigation.shared.page == .cloud, "「去处理」去个人云端")
    }
    section(44, "个人云端 · 外部账号来源：没连时粘贴配对串才能连接；连接中只写正在连接；连上后写同步账号、新账号默认权限和立即同步；配对失效时写原因，可重新连接、重试；页头写外部来源数") {
        main.setContentSize(NSSize(width: 1020, height: 1100))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("externalnone", into: state)
        select(.cloud)
        check.expect(Driver.visible("外部账号来源") && Driver.visible("未连接") && Driver.visible("连接AuthBaton"), "没连时写说明和去哪复制配对串")
        state.calls.removeAll()
        Driver.press("连接", .exact)
        check.expect(check.lastCall("accounts.external") == nil, "没粘贴配对串时「连接」不能点")
        paste("eyJzaXRlX3VybCI6Imh0dHBzOi8vbGFiLmV4YW1wbGUuaW52YWxpZCJ9")
        Driver.press("连接", .exact)
        let connect = check.lastCall("accounts.external") ?? ""
        check.expect(connect.contains("\"external_action\":\"connect\"") && connect.contains("\"enrollment\":\"eyJzaXRlX3VybCI6"), "粘贴后「连接」发送 connect 和配对串")
        print("  → 正在连接")
        Fixture.load("externalconnecting", into: state)
        select(.cloud)
        check.expect(Driver.visible("正在连接") && !Driver.visible("连不上"), "连接中只写正在连接，不报连不上")
        print("  → 已连接")
        Fixture.load("external", into: state)
        select(.cloud)
        check.expect(Driver.visible("已连接") && Driver.visible("共6个账号") && Driver.visible("新账号默认权限") && Driver.visible("两边读数一致"), "已连接：来源、同步账号、默认权限和回报说明")
        check.expect(Driver.visible("1个外部来源"), "页头副标题写 1 个外部来源")
        state.calls.removeAll()
        Driver.press("可换上本机", .exact)
        let fallback = check.lastCall("accounts.external") ?? ""
        check.expect(fallback.contains("\"external_action\":\"set_default\"") && fallback.contains("\"mode\":\"switch\""), "默认权限点了就发 set_default")
        state.calls.removeAll()
        Driver.press("立即同步", .suffix)
        check.expect((check.lastCall("accounts.external") ?? "").contains("\"external_action\":\"sync\""), "「立即同步」发送 sync")
        state.calls.removeAll()
        Driver.press("打开网页", .prefix)
        check.expect(state.calls.contains { $0.hasPrefix("open https://lab-center.example.invalid") }, "「打开网页」打开来源网页")
        print("  → 配对失效")
        Fixture.load("externalerror", into: state)
        select(.cloud)
        check.expect(Driver.visible("配对已失效") && Driver.visible("暂时拉不到最新额度") && Driver.visible("重新配对"), "配对失效：写原因，给重新配对")
        state.calls.removeAll()
        Driver.press("重试", .exact)
        check.expect((check.lastCall("accounts.external") ?? "").contains("\"external_action\":\"sync\""), "「重试」发送 sync")
    }
    section(45, "断开来源：先确认，写明外部账号会消失、本机设置留 30 天、来源那边不受影响；有外部号在用时先提示换走，按钮改成换回本机账号并断开") {
        main.setContentSize(NSSize(width: 1020, height: 1100))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("external", into: state)
        select(.cloud)
        state.calls.removeAll()
        Driver.press("断开来源", .prefix)
        check.expect(main.attachedSheet != nil && Driver.visible("断开lab-center?"), "「断开来源…」先弹确认框")
        check.expect(Driver.visible("会从AuthBaton消失") && Driver.visible("留30天") && Driver.visible("不受影响"), "写明外部账号会消失、设置留 30 天、来源不受影响")
        check.expect(check.lastCall("accounts.external") == nil, "打开确认框不发送")
        Driver.press("断开来源", .exact)
        let leave = check.lastCall("accounts.external") ?? ""
        check.expect(leave.contains("\"external_action\":\"disconnect\"") && leave.contains("\"confirm\":true") && !leave.contains("switch_back"), "确认后发送 disconnect")
        print("  → 有外部号在用")
        Fixture.load("externalinuse", into: state)
        select(.cloud)
        state.calls.removeAll()
        Driver.press("断开来源", .prefix)
        check.expect(Driver.visible("是lab-center的外部账号") && Driver.visible("先换回上一个本机账号"), "有外部号在用时先提示换走")
        Driver.press("换回本机账号并断开", .exact)
        check.expect((check.lastCall("accounts.external") ?? "").contains("\"switch_back\":true"), "「换回本机账号并断开」带 switch_back")
    }
    section(46, "Codex 页也有外部账号组，页头账号数不数外部号；可换上本机的号「换上」走换号框；菜单栏只列能换上的外部号，名字下面带来源签") {
        main.setContentSize(NSSize(width: 1020, height: 1100))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("external", into: state)
        select(.codex)
        check.expect(Driver.visible("外部账号") && Driver.visible("余2个") && Driver.visible("4个账号"), "Codex 页有外部账号组，页头 4 个账号")
        state.calls.removeAll()
        check.expect(pressRow("run-y@lab.example", "换上", .exact), "找到 run-y 的「换上」")
        check.expect(main.attachedSheet != nil && check.lastCall("accounts.activate") == nil, "外部号「换上」先走换号确认框")
        if let sheet = main.attachedSheet { Driver.escape(sheet) }
        print("  → 菜单栏")
        main.orderOut(nil)
        Fixture.load("externalinuse", into: state)
        let panel = open(MenuBarPanel(openWindow: {}), size: NSSize(width: 306, height: 900))
        // The ring card cuts the name short.
        check.expect(Driver.visible("run-c@lab") && Driver.count("lab-center") >= 3, "在用和可换上的外部号名字下面带来源签")
        check.expect(Driver.visible("run-e@lab.example") && Driver.visible("run-y@lab.example"), "可换上本机的外部号列进换号")
        check.expect(!Driver.visible("run-a@lab.example", wait: 0.3) && !Driver.visible("run-b@lab.example", wait: 0.3) && !Driver.visible("run-x@lab.example", wait: 0.3),
                     "只看和可用重置卡的外部号不列进换号")
        panel.orderOut(nil)
        main.orderFrontRegardless()
    }

    section(85, "菜单栏三张卡片并排时，外部来源长名称不能把面板撑出边界") {
        main.orderOut(nil)
        defer { main.orderFrontRegardless() }
        var data = Fixture.directory("antigravity")
        // Two current accounts with long source names, and a still longer one in the switch list.
        for id in ["synthetic-orbit", "synthetic-claude", "synthetic-nova"] {
            Fixture.change(&data, id) { account in
                let source = id == "synthetic-nova" ? String(repeating: "团队", count: 30) : "research-platform"
                account["state"] = "external"
                account["external"] = ["mode": "switch", "joined": true, "source_label": source]
            }
        }
        state.directory = try! Fixture.decoder.decode(AccountDirectory.self, from: JSONSerialization.data(withJSONObject: data))
        let panel = open(MenuBarPanel(openWindow: {}), size: NSSize(width: 306, height: 1000))
        defer { panel.orderOut(nil) }
        snap("menubar-long-source")
        let lines = Driver.read(panel)
        check.expect(lines.contains { $0.text == "AuthBaton" && $0.rect.minX >= 10 }, "左边的标题完整显示")
        let text = lines.map { Driver.normalize($0.text) }.joined(separator: " ")
        check.expect(text.contains("5小时86%") && text.contains("7天30%"), "Claude 的两个额度窗口都可见")
        check.expect(text.contains("gemini"), "右边的卡片显示 Gemini")
    }

    section(47, "桌面登录时效与 Code 临期分别显示，登录后各自恢复") {
        UserDefaults.standard.set(Onboarding.done, forKey: Onboarding.claudeKey)
        Fixture.load("logindual", into: state)
        select(.claude)
        check.visible("桌面登录需要更新", "桌面仅提示更新")
        check.visible("当前Code仍可使用", "已有可用授权")
        check.visible("ClaudeCode登录即将到期", "Code 临期独立提醒")
        check.visible("还剩约3天", "服务返回向上取整的天数")
        check.expect(!Driver.visible("Code账号正常", wait: 0.2), "不会断言 Code 账号正常")
        let dual = state.directory!.issues(dismissed: []).map(\.id)
        snap("claude-login-dual")
        // The text and the trailing ⓘ may be recognised as one line.
        for (end, question) in [("当前Code仍可使用", "为什么还能使用Code"), ("请尽快重新登录", "为什么显示约3天")] {
            guard let hit = Driver.read(main).first(where: { Driver.normalize($0.text).contains(Driver.normalize(end)) }) else {
                check.expect(false, "找到说明入口 \(end)")
                continue
            }
            let includesIcon = !Driver.normalize(hit.text).hasSuffix(Driver.normalize(end))
            Driver.click(main, NSPoint(x: hit.rect.maxX + (includesIcon ? -6 : 14), y: hit.rect.midY))
            check.visible(question, "点开说明 \(question)")
            check.visible("登录分别维护", "说明两份登录独立")
            closePopovers()
            Driver.settle()
        }
        Driver.press("重新登录", .exact)
        check.visible("重新登录ClaudeCode", "在用账号卡打开 Code 登录")
        check.visible("登录期限还剩约3天", "登录前展示同一期限")
        Driver.press("取消", .exact)
        Driver.settle()
        Driver.press("如何更新", .exact)
        check.visible("如何更新桌面登录", "打开桌面更新说明")
        check.visible("没有提示", "没有横幅时说明如何主动更新")
        // Vision returns one hit per line. The instruction wraps inside the sheet.
        let guide = Driver.windows().filter { $0.sheetParent != nil }.flatMap(Driver.read).map(\.text).joined()
        check.expect(Driver.normalize(guide).contains("原来的账号和团队"), "核对原登录")
        snap("claude-login-guide")
        Driver.press("稍后处理")
        Driver.settle()
        check.expect(state.calls.isEmpty, "查看说明未启动登录")
        Fixture.load("loginavailable", into: state)
        Driver.settle()
        check.visible("当前Code仍可使用", "Code 续登不清除桌面提示")
        check.expect(!Driver.visible("登录即将到期", wait: 0.3), "Code 自己的提示已清除")
        let advisory = state.directory!.issues(dismissed: []).map(\.id)
        check.expect(dual.count == advisory.count + 1 && dual.contains("account-c-a"), "双提醒只增加一项 Code 待办")
        Fixture.load("loginstale", into: state)
        Driver.settle()
        check.visible("尚未确认", "仅有旧登录记录不推断成功或失败")
        Fixture.load("loginbothblocked", into: state)
        Driver.settle()
        check.visible("Claude桌面需重新登录", "启动失败才提示桌面重登")
        check.visible("打开Claude", "提供打开 Claude 按钮")
        check.visible("还剩约3天", "Code 临期仍显示")
        snap("claude-login-blocked")
        Fixture.load("loginsoon", into: state)
        Driver.settle()
        check.expect(!Driver.visible("桌面需重新登录", wait: 0.3) && Driver.visible("还剩约3天"), "恢复桌面不清掉 Code 临期")
        Fixture.load("inusesame", into: state)
        Driver.settle()
        check.expect(!Driver.visible("登录即将到期", wait: 0.3), "两份都恢复后不再提醒")
        check.expect(state.directory!.issues(dismissed: []).map(\.id) == advisory, "桌面信息提示不增加待办")
        UserDefaults.standard.set(ClaudeUse.desktop.rawValue, forKey: ClaudeUse.key)
        Fixture.load("deskreloginoff", into: state)
        Driver.settle()
        check.visible("Code暂时无法启动新会话", "关闭无感换号同样能看到桌面阻断")
        check.expect(!Driver.visible("Code账号正常", wait: 0.2), "不碰其他账号")
    }

    section(86, "菜单栏两份登录各有入口，CLI 忙时保留原登录并可重试") {
        UserDefaults.standard.set(Onboarding.done, forKey: Onboarding.claudeKey)
        Fixture.load("logindual", into: state)
        select(.claude)
        main.orderOut(nil)
        var opened = false
        let panel = open(MenuBarPanel(openWindow: { opened = true }), size: NSSize(width: 306, height: 1050))
        check.visible("桌面登录需要更新", "Chat 行提示时效")
        check.visible("ClaudeCode登录即将到期", "单独的 Code 入口")
        snap("claude-login-menu")
        Driver.press("桌面登录需要更新")
        panel.orderOut(nil)
        main.makeKeyAndOrderFront(nil)
        Driver.settle()
        check.expect(opened && AppNavigation.shared.page == .claude, "菜单栏打开 Claude 页")
        check.visible("如何更新桌面登录", "Chat 入口打开更新说明")
        Driver.press("稍后处理")
        Driver.settle()
        main.orderOut(nil)
        panel.makeKeyAndOrderFront(nil)
        Driver.settle()
        Driver.press("ClaudeCode登录即将到期")
        panel.orderOut(nil)
        main.makeKeyAndOrderFront(nil)
        Driver.settle()
        check.visible("重新登录ClaudeCode", "Code 入口打开对应的重新登录框")
        check.visible("这里只更新", "说明更新范围")
        check.visible("原来的账号和团队", "提示核对组织")
        state.failNext = "Claude Code CLI 仍在运行。请保存工作，等任务结束并退出相关终端会话后重试。无需退出 Claude 桌面。"
        Driver.press("开始官方登录")
        check.visible("无需退出Claude桌面", "无需退出桌面")
        check.visible("重试", "CLI 仍在运行时可重试")
        snap("claude-login-busy")
        Driver.press("重试", .exact)
        check.expect(state.calls.filter { $0 == "accounts.login claude" }.count == 2, "模拟服务收到两次登录请求")
        Driver.press("取消", .exact)
        Driver.settle()
        Fixture.load("loginblocked", into: state)
        Driver.settle()
        panel.makeKeyAndOrderFront(nil)
        check.visible("Claude桌面需重新登录", "菜单栏显示桌面受阻")
        Fixture.load("inusesame", into: state)
        Driver.settle()
        check.expect(!Driver.visible("桌面需重新登录", wait: 0.3) && Driver.visible("会话一致"), "恢复后同步状态重新出现")
        panel.orderOut(nil)
        main.makeKeyAndOrderFront(nil)
    }

    section(39, "菜单栏：在用云端续期的号时「退出」下一行写后果，点退出先确认，默认保持运行；没有时直接退出") {
        Fixture.load("cloudmix", into: state)
        main.orderOut(nil)
        let panel = open(MenuBarPanel(openWindow: {}), size: NSSize(width: 306, height: 900))
        check.visible("在用云端号", "「退出」下一行写在用云端号的后果")
        Driver.press("退出", .prefix)
        check.visible("现在退出AuthBaton", "点「退出」先确认，不直接退出")
        check.visible("保持运行", "确认框给「保持运行」")
        Driver.press("保持运行")
        check.expect(!Driver.visible("现在退出AuthBaton", wait: 0.4) && Driver.visible("在用云端号"), "「保持运行」收起确认")
        Fixture.load("default", into: state)
        Driver.settle(0.5)
        check.expect(!Driver.visible("在用云端号", wait: 0.4), "没有在用的云端号时「退出」下面不多一行")
        panel.orderOut(nil)
        main.orderFrontRegardless()
    }
    section(48, "Claude 首次使用引导（12-01 Gemini 稿 A1 / A2）：两步卡；认出的桌面号直接给「用此号登录 Code」并带出邮箱；导入本机登录；我只用桌面 Chat；加了号留在第 1 步，下一步是默认勾上的无感换号，取消勾选变「完成」") {
        Fixture.load("guidedesk", into: state)
        select(.claude)
        check.visible("开始管理Claude", "没有 Code 账号：Claude 页换成引导卡")
        check.expect(Driver.visible("已认出1个桌面账号"), "页头写已认出 1 个桌面账号、尚无 Code 账号")
        check.expect(!Driver.visible("平时怎么用", wait: 0.3), "不再先问使用方式")
        check.expect(Driver.visible("桌面已登录") && Driver.visible("用此号登录Code"), "认出的桌面号给「用此号登录 Code」")
        check.expect(Driver.visible("导入本机登录") && Driver.visible("我只用桌面Chat"), "第 1 步有导入本机登录和「我只用桌面 Chat」")
        snap("guide-1")
        state.calls.removeAll()
        Driver.press("用此号登录Code", .exact)
        check.visible("用orbit@example.invalid登Code", "登录框带出这个邮箱")
        check.expect(check.lastCall("accounts.login")?.contains("claude") == true, "点了就开始 Claude Code 登录")
        snap("guide-login")
        Driver.press("取消", .exact)
        Driver.settle()
        state.calls.removeAll()
        Driver.press("导入本机登录", .exact)
        check.expect(check.lastCall("accounts.import")?.contains("claude") == true, "「导入本机登录」调用 accounts.import(claude)")
        Driver.press("我只用桌面Chat", .exact)
        check.expect(UserDefaults.standard.string(forKey: ClaudeUse.key) == ClaudeUse.desktop.rawValue
                     && UserDefaults.standard.string(forKey: Onboarding.claudeKey) == Onboarding.done, "「我只用桌面 Chat」设成只用桌面并结束引导")
        check.expect(!Driver.visible("开始管理Claude", wait: 0.3), "引导收起")
        print("  → 先不用：记成 Code 与桌面，在用 Code 卡接着提醒")
        UserDefaults.standard.removeObject(forKey: ClaudeUse.key)
        UserDefaults.standard.set(Onboarding.guide, forKey: Onboarding.claudeKey)
        Driver.settle()
        Driver.press("先不用", .exact)
        check.expect(UserDefaults.standard.string(forKey: ClaudeUse.key) == ClaudeUse.both.rawValue
                     && UserDefaults.standard.string(forKey: Onboarding.claudeKey) == Onboarding.done, "先不用：有桌面号、没有 Code 号时记成 Code 与桌面")
        check.visible("桌面账号只用于Chat", "先不用后由在用 Code 卡接着说明")
        print("  → 加了两个号")
        UserDefaults.standard.removeObject(forKey: ClaudeUse.key)
        UserDefaults.standard.set(Onboarding.guide, forKey: Onboarding.claudeKey)
        UserDefaults.standard.removeObject(forKey: Onboarding.relayOfferKey)
        Fixture.load("guidetwo", into: state)
        Driver.settle()
        check.expect(Driver.visible("已有2个Code账号") && Driver.count("已加入Code") == 2, "加了号留在第 1 步，列出已加入 Code 的号")
        check.visible("再添加一个Code账号", "可以顺手再加一个")
        check.expect(main.attachedSheet == nil, "引导进行中不弹补充确认框")
        snap("guide-added")
        Driver.press("下一步", .exact)
        check.visible("在桌面无感换号", "下一步是无感换号")
        check.expect(!Driver.visible("默认开启", wait: 0.3), "标题后没有「默认开启」标签")
        check.expect(Driver.visible("为何输密码") && Driver.visible("装了什么") && Driver.visible("随时可撤"), "三点：为何输密码、装了什么、随时可撤")
        check.visible("2个账号已入队", "自动接力已就绪，写入队的号数")
        check.visible("同时开启自动接力和自动排序", "新手引导区分自动接力和自动排序")
        snap("guide-relay")
        Driver.press("开启Claude桌面Code无感换号", .exact)
        check.expect(!Driver.hits("完成", .exact).isEmpty && !Driver.visible("授权并完成", wait: 0.3), "取消勾选后按钮变「完成」")
        snap("guide-relay-off")
        Driver.press("开启Claude桌面Code无感换号", .exact)
        state.calls.removeAll()
        Driver.press("授权并完成", .suffix)
        let call = check.lastCall("accounts.claude_desktop") ?? ""
        check.expect(call.contains("\"desktop_action\":\"code_relay\"") && call.contains("\"enabled\":true") && call.contains("\"confirm\":true"),
                     "「授权并完成」发 code_relay enabled:true confirm:true")
        check.expect(UserDefaults.standard.string(forKey: Onboarding.claudeKey) == Onboarding.done
                     && UserDefaults.standard.string(forKey: Onboarding.relayOfferKey) == Onboarding.asked, "引导结束，补充确认框不会再弹")
        print("  → 取消勾选再点完成：不装")
        UserDefaults.standard.set(Onboarding.relayStep, forKey: Onboarding.claudeKey)
        UserDefaults.standard.removeObject(forKey: Onboarding.relayOfferKey)
        Driver.settle()
        Driver.press("开启Claude桌面Code无感换号", .exact)
        state.calls.removeAll()
        Driver.press("完成", .exact)
        check.expect(state.calls.isEmpty && UserDefaults.standard.string(forKey: Onboarding.claudeKey) == Onboarding.done
                     && UserDefaults.standard.string(forKey: Onboarding.relayOfferKey) == Onboarding.asked, "不勾选点「完成」：不发请求，也不再弹补充确认框")
    }
    section(49, "无感换号补充确认框（12-01 Gemini 稿 B）：跳过引导或老用户第一次有 2 个 Code 账号、本机有 Claude 桌面、无感换号没开时弹一次；三点说明；暂不开启不发请求、之后不再弹；1 个 Code 账号不弹") {
        UserDefaults.standard.set(Onboarding.done, forKey: Onboarding.claudeKey)
        UserDefaults.standard.removeObject(forKey: Onboarding.relayOfferKey)
        Fixture.load("claude2", into: state)
        select(.claude)
        check.expect(main.attachedSheet != nil && Driver.visible("开启Claude桌面Code无感换号"), "两个 Code 账号、无感换号没开：弹补充确认框")
        check.expect(Driver.visible("已有2个Code账号") && Driver.visible("为什么要输管理员密码") && Driver.visible("安装了什么") && Driver.visible("能不能撤"),
                     "框里写号数和三点")
        snap("relay-offer")
        state.calls.removeAll()
        Driver.press("暂不开启", .exact)
        check.expect(main.attachedSheet == nil && check.lastCall("accounts.claude_desktop") == nil, "暂不开启：关框、不发请求")
        check.expect(UserDefaults.standard.string(forKey: Onboarding.relayOfferKey) == Onboarding.asked, "记下已经问过")
        select(.accounts)
        select(.claude)
        check.expect(main.attachedSheet == nil, "再回 Claude 页不再弹")
        print("  → 只有 1 个 Code 账号")
        UserDefaults.standard.removeObject(forKey: Onboarding.relayOfferKey)
        Fixture.load("default", into: state)
        select(.accounts)
        select(.claude)
        check.expect(main.attachedSheet == nil, "1 个 Code 账号不弹")
    }
    section(50, "只有桌面账号（12-01 Gemini 稿 C1）：Code 与桌面、0 个 Code 账号时在用 Code 卡写明并给每个桌面号「用 … 登 Code」；侧栏「仅 Chat」；菜单栏 Chat 行下一条提醒加按钮；改成只用桌面后都消失") {
        UserDefaults.standard.set(ClaudeUse.both.rawValue, forKey: ClaudeUse.key)
        defer { UserDefaults.standard.removeObject(forKey: ClaudeUse.key) }
        UserDefaults.standard.set(Onboarding.done, forKey: Onboarding.claudeKey)
        Fixture.load("chatonly", into: state)
        select(.claude)
        check.visible("桌面账号只用于Chat", "在用 Code 卡写桌面账号只用于 Chat")
        check.expect(Driver.visible("尚无Code账号") && Driver.visible("仅Chat"), "Code 卡头写尚无 Code 账号，侧栏 Claude 写仅 Chat")
        check.expect(Driver.visible("用orbit@example.invalid登Code") && Driver.visible("用nova@example.invalid登Code"), "每个桌面号一行「用 … 登 Code」")
        snap("chatonly")
        state.calls.removeAll()
        Driver.press("用orbit@example.invalid登Code", .exact)
        check.visible("用orbit@example.invalid登Code", "点了打开带这个邮箱的 Claude Code 登录")
        check.expect(check.lastCall("accounts.login")?.contains("claude") == true, "登录已开始")
        Driver.press("取消", .exact)
        Driver.settle()
        print("  → 菜单栏")
        main.orderOut(nil)
        var opened = false
        // As the app's openWindow does: the window comes to the front, on the page the panel picked.
        let panel = open(MenuBarPanel(openWindow: { opened = true; main.orderFrontRegardless() }), size: NSSize(width: 306, height: 900))
        check.visible("尚无Code账号", "菜单栏 Chat 行下面写尚无 Code 账号")
        snap("menubar-chatonly")
        AppNavigation.shared.show(.accounts)
        Driver.press("用orbit@example.invalid登Code", .exact)
        check.expect(opened && AppNavigation.shared.page == .claude, "点按钮打开主窗口的 Claude 页")
        panel.orderOut(nil)
        main.orderFrontRegardless()
        Driver.settle()
        check.visible("用orbit@example.invalid登Code", "主窗口 Claude 页打开带这个邮箱的登录")
        Driver.press("取消", .exact)
        Driver.settle()
        print("  → 我只用桌面 Chat")
        Driver.press("我只用桌面Chat", .prefix)
        check.expect(UserDefaults.standard.string(forKey: ClaudeUse.key) == ClaudeUse.desktop.rawValue, "设成只用桌面")
        check.expect(!Driver.visible("桌面账号只用于Chat", wait: 0.3) && !Driver.visible("仅Chat", wait: 0.3), "提醒和侧栏「仅 Chat」都消失")
    }
    section(51, "在用桌面号没补 Code（12-01 Gemini 稿 C2）：已有 Code 账号、Chat 在用的号没有对应 Code 账号时 Claude Chat 条上「未登 Code」，点开说明、「用 … 登 Code」和「不再提醒」；不再提醒（按账号记住）或补登后消失") {
        select(.claude)
        check.visible("未登Code", "Chat 条上有「未登 Code」")
        Driver.press("未登Code", .suffix)
        check.visible("仅用于桌面Chat", "点开浮层说明只用于桌面 Chat")
        check.expect(Driver.visible("用orbit@example.invalid登Code") && Driver.visible("不再提醒"), "浮层给「用 … 登 Code」和「不再提醒」")
        snap("chat-unlinked")
        state.calls.removeAll()
        Driver.press("用orbit@example.invalid登Code", .exact)
        check.visible("用orbit@example.invalid登Code", "点了打开带这个邮箱的 Claude Code 登录")
        Driver.press("取消", .exact)
        Driver.settle()
        Driver.press("未登Code", .suffix)
        Driver.press("不再提醒", .exact)
        check.expect(!Driver.visible("未登Code", wait: 0.4), "不再提醒后胶囊消失")
        check.expect(UserDefaults.standard.string(forKey: ChatOnlyPill.quietKey)?.contains("h-orbit") == true, "按账号记住")
        UserDefaults.standard.removeObject(forKey: ChatOnlyPill.quietKey)
        Driver.settle()
        check.visible("未登Code", "清掉记住后胶囊回来")
        Fixture.load("chatlinked", into: state)
        check.expect(!Driver.visible("未登Code", wait: 0.4), "补登后（桌面号有了对应 Code 账号）胶囊消失")
    }
    // Auto order (12-01, Gemini 稿 PendingGemOrderQueue / Settings / Notes): the queue shows the service's order and why.
    // Two labels on one queue row: the name sits a line above the place, so a little apart.
    func sameRow(_ a: String, _ b: String) -> Bool {
        let (first, second) = (Driver.normalize(a), Driver.normalize(b))
        return Driver.windows().contains { window in
            let lines = Driver.read(window)
            return lines.contains { x in
                Driver.normalize(x.text).contains(first) && lines.contains { y in
                    Driver.normalize(y.text).contains(second) && abs(y.rect.midY - x.rect.midY) < 18 && abs(y.rect.midX - x.rect.midX) < 260
                }
            }
        }
    }
    // The switch in a popover, or the one beside a label in the page.
    func popoverSwitch() -> NSSwitch? {
        Driver.views(NSSwitch.self).first { $0.window.map { String(describing: type(of: $0)).contains("Popover") } == true }
    }
    // The order chip in the page, not the popover's title: a click opens its menu, another closes it.
    func pressOrderChip(_ key: String) -> Bool {
        guard let hit = Driver.read(main).compactMap({ Driver.narrow($0, to: key) }).first else {
            print("  ✗ 页面上找不到「\(key)」")
            return false
        }
        Driver.click(main, hit.center)
        Driver.settle()
        return true
    }
    func switchBeside(_ label: String) -> NSSwitch? {
        let anchors = Driver.hits(label, .exact)
        return Driver.views(NSSwitch.self).first { view in
            let rect = view.convert(view.bounds, to: nil)
            return anchors.contains { $0.window == view.window && abs(rect.midY - $0.rect.midY) < 14 && rect.minX > $0.rect.maxX - 2 && rect.minX - $0.rect.maxX < 40 }
        }
    }
    section(89, "云端 Grok 未启动 CLI 时也能查额度、看余额并使用接力队列") {
        Fixture.load("grokcloud", into: state)
        select(.grok)
        let status = state.directory!.grok!
        check.expect(status.remote.renewingCount == 1, "个人云端统计已托管的 Grok 账号")
        check.expect(status.bound && status.current?.usable?.percent == 87 && status.current?.cloud == true,
                     "账号与侧栏可直接读取绑定账号的额度")
        check.expect(!Driver.visible("预付余额", wait: 0.3) && !Driver.visible("同步目录", wait: 0.3)
                     && Driver.visible("启动命令") && Driver.visible("自动接力队列"),
                     "零余额隐藏附加栏，额度页不重复显示个人云端")
        check.expect(!Driver.visible("官方CLI续期", wait: 0.3) && !Driver.visible("等待独立组领取", wait: 0.3),
                     "云端账号不会标成本机续期，不被等待提示覆盖")
        state.calls.removeAll()
        Driver.press("查询额度")
        let call = check.lastCall("accounts.grok") ?? ""
        check.expect(call.contains("\"action\":\"check\"") && call.contains("\"account\":\"Atlas\"")
                     && state.calls.count == 1, "主卡查询只发送当前账号，不切换或重新绑定")
        Fixture.load("grokcloudamount", into: state)
        Driver.settle()
        check.expect(Driver.visible("$33.23") && Driver.visible("$12.92") && Driver.visible("$46.15"),
                     "主卡一起显示本周剩余、已用和预算")
        Fixture.load("grokcloudcredit", into: state)
        Driver.settle()
        check.expect(Driver.visible("预付余额") && Driver.visible("$12.50"), "非零预付余额与每周包含额度分开")
        Fixture.load("grokcloudover", into: state)
        Driver.settle()
        check.expect(Driver.visible("按量消费") && !Driver.visible("预付余额", wait: 0.3)
                     && !Driver.visible("$33.23", wait: 0.3), "无周金额时不复用旧金额，按量消费仍可查看")
        Fixture.load("grokcloudqueue", into: state)
        Driver.settle()
        check.expect(Driver.visible("下一个接力账号") && state.directory?.grok?.target?.id == "Birch",
                     "多账号时显示服务端指定的云端接力目标")
        state.calls.removeAll()
        check.expect(pressOrderChip("按富余"), "云端队列使用原排序控件")
        if let toggle = popoverSwitch() { Driver.click(toggle) }
        check.expect((check.lastCall("accounts.grok") ?? "").contains("\"action\":\"smart\""), "云端队列沿用 Grok 排序操作")
        _ = pressOrderChip("按富余")
        Fixture.load("grokcloudrevoked", into: state)
        Driver.settle()
        check.expect(Driver.visible("来源未授权") && !Driver.visible("预付余额", wait: 0.2)
                     && !Driver.visible("下一个接力账号", wait: 0.2), "撤权后移除读数和接力提示")
    }
    section(88, "Grok 与其他工具共用接力控件，排队、排序和确认只发给 Grok") {
        Fixture.load("groksolo", into: state)
        select(.grok)
        check.expect(Driver.visible("1个参与") && Driver.views(NSSwitch.self).first?.state == .off,
                     "关闭时与其他工具一样显示参与数量和关闭状态")
        check.expect(!Driver.visible("样本不足", wait: 0.2) && !Driver.visible("按富余", wait: 0.2), "关闭时不重复显示排序和样本说明")
        state.calls.removeAll()
        Driver.press("排队")
        check.visible("共用见底线", "规则胶囊说明所有 Grok 账号共用见底线")
        Driver.press("5%")
        let limit = check.lastCall("accounts.grok") ?? ""
        check.expect(limit.contains("\"action\":\"limit\"") && limit.contains("\"number\":5") && state.calls.count == 1,
                     "修改见底线只发送 Grok 设置")
        state.calls.removeAll()
        if let master = Driver.views(NSSwitch.self).first {
            Driver.click(master)
            check.expect(Driver.visible("开启自动接力") && state.calls.isEmpty, "确认排队前不发请求")
            Driver.press("开启", .exact)
            let call = check.lastCall("accounts.grok") ?? ""
            check.expect(call.contains("\"action\":\"automatic\"") && call.contains("\"enabled\":true") && call.contains("\"confirm\":true"), "只启用 Grok 的到线排队")
        } else { check.expect(false, "找到 Grok 接力开关") }
        Fixture.load("grokon", into: state)
        Driver.settle(0.6)
        check.expect(Driver.visible("下一个接力账号") && state.directory?.grok?.target?.id == "Ceres", "下一个账号使用服务提供的候选")
        state.calls.removeAll()
        check.expect(pressOrderChip("按富余"), "点开共用排序按钮")
        check.expect(Driver.normalize(Driver.text().joined()).contains("样本不足"), "排序说明在弹层中")
        if let toggle = popoverSwitch() { Driver.click(toggle) } else { check.expect(false, "找到排序开关") }
        let call = check.lastCall("accounts.grok") ?? ""
        check.expect(call.contains("\"action\":\"smart\"") && call.contains("\"enabled\":false") &&
                     check.lastCall("accounts.auto_order") == nil, "排序仅调用 Grok")
        _ = pressOrderChip("按富余")
        check.expect(popoverSwitch() == nil, "再点收起 Grok 排序菜单")
        Fixture.load("grokheld", into: state)
        Driver.settle()
        check.visible("已暂停", "拖动后保留排序暂停标记")
        state.calls.removeAll()
        Driver.press("现在恢复")
        let resume = check.lastCall("accounts.grok") ?? ""
        check.expect(resume.contains("\"action\":\"smart\"") && resume.contains("\"enabled\":true"), "恢复只清除 Grok 排序暂停")
        Driver.settle()
        state.calls.removeAll()
        if let master = Driver.views(NSSwitch.self).first {
            Driver.click(master)
            check.expect(Driver.visible("关闭自动接力") && state.calls.isEmpty, "停止排队前先确认")
            Driver.press("关闭", .exact)
            let stop = check.lastCall("accounts.grok") ?? ""
            check.expect(stop.contains("\"action\":\"automatic\"") && stop.contains("\"enabled\":false") && stop.contains("\"confirm\":true"), "确认后只关闭 Grok")
        } else { check.expect(false, "找到开启状态的接力开关") }
        Fixture.load("grokwait", into: state)
        Driver.settle()
        check.expect(Driver.visible("取消换号") && Driver.visible("核对并换号"), "关闭自动接力也能处理手动换号")
        state.calls.removeAll()
        Driver.press("核对并换号")
        check.expect(Driver.visible("整组已空闲") && state.calls.isEmpty, "用户核对空闲前不提交换号")
    }
    section(52, "自动排序队列（12-01 Gemini 稿）：队列按服务给的顺序排，变位的号带 ↑ / ↓，冷却中的第 1 位带 ↺；悬停气泡写服务给的原因，只在自动排序开着时有；队列标题「按富余时间」菜单里有开关和 Claude 的说明") {
        main.setContentSize(NSSize(width: 1020, height: 1300))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)); RelayHint.shared.id = nil }
        Fixture.load("order", into: state)
        select(.claude)
        check.expect(state.directory!.relayOrder("claude") == ["c-a", "c-b2", "c-b3", "c-b1", "c-b4", "c-lab"]
                     && state.directory!.relayRules("claude").map(\.id) == ["c-a", "c-b3", "c-b2", "c-b1", "c-b4", "c-lab"], "顺序用服务给的，不用保存的手动顺序")
        check.expect(sameRow("第2位", "beta-2") && sameRow("第3位", "beta-3") && sameRow("第4位", "beta-1"), "队列行按服务顺序：beta-2 第 2 位，beta-3 第 3 位，beta-1 第 4 位")
        check.expect(Driver.count("第3位") >= 2, "在用卡底下也写第 3 位（和队列一致）")
        check.expect(RelayOrderCopy.title == "按周额度富余时间自动排序"
                     && RelayOrderCopy.explanation("claude") == "当前账号未见底也可能提前切换。通常优先用富余时间少的账号，重置卡快到期也算。备用容量不足且周额度来得及用完时，优先用周余量多的账号。手动调整后保持 10 小时。",
                     "Claude 排序标题和完整说明")
        check.expect(RelayOrderCopy.explanation("antigravity").contains("见底时才按队列换号")
                     && !RelayOrderCopy.explanation("antigravity").contains("提前"), "Gemini 仅在见底时接力")
        check.visible("按富余", "队列标题写「按富余时间」")
        check.expect(Driver.count("已见底") == 1, "冷却中的第 1 位不再另挂「已见底」，只有周额度用完的 beta-4 有")
        check.expect(!Driver.visible("按历史消耗速度", wait: 0.3), "平时不显示原因")
        RelayHint.shared.id = "c-a"
        check.expect(Driver.visible("见底，等待回满") && Driver.visible("5小时额度"), "悬停第 1 位：气泡写服务给的原因，另起一行写 5 小时额度几点回满")
        RelayHint.shared.id = "c-b1"
        check.visible("富余约4天", "紧凑队列里下一行的已见底账号不会挡住排序说明")
        RelayHint.shared.id = "c-b4"
        check.visible("周额度见底", "悬停 beta-4：写周额度见底")
        RelayHint.shared.id = nil
        check.expect(!Driver.visible("见底，等待回满", wait: 0.3), "移开后气泡收起")
        state.calls.removeAll()
        if !pressOrderChip("按富余") { check.expect(false, "找到「按富余时间」") }
        check.visible("富余时间自动排序", "点开菜单：标题是按周额度富余时间自动排序")
        check.visible("未见底也可能提前切换", "菜单里写 Claude 的说明")
        snap("order-popover")
        if let toggle = popoverSwitch() { Driver.click(toggle) } else { check.expect(false, "找到菜单里的开关") }
        for _ in 0..<10 where check.lastCall("accounts.auto_order") == nil { Driver.settle(0.2) }
        let off = check.lastCall("accounts.auto_order") ?? ""
        check.expect(off.contains("\"order_action\":\"off\"") && off.contains("\"provider\":\"claude\"") && main.attachedSheet == nil,
                     "关掉自动排序直接发 accounts.auto_order(claude, off)，不弹确认")
        _ = pressOrderChip("按富余")
        check.expect(popoverSwitch() == nil, "再点一下收起菜单")
        print("  → 保持中不排、不给原因")
        Fixture.load("orderhold", into: state)
        RelayHint.shared.id = "c-a"
        check.expect(!Driver.visible("按历史消耗速度", wait: 0.4), "保持中（排序暂停）悬停不出原因")
        RelayHint.shared.id = nil
        print("  → 自动接力关着：没有排序菜单")
        Fixture.load("orderrulesoff", into: state)
        check.expect(!Driver.visible("按富余", wait: 0.4) && Driver.visible("自动接力关着"), "自动接力关着时队列标题没有排序菜单")
        print("  → Codex")
        Fixture.load("codexorder", into: state)
        select(.codex)
        check.expect(sameRow("第1位", "nova") && sameRow("第4位", "12345678"), "Codex 队列也按服务顺序：nova 第 1 位，12345678 第 4 位")
        RelayHint.shared.id = "synthetic-team"
        check.visible("周额度还没开始计时", "悬停 Codex 的号同样写原因")
        RelayHint.shared.id = nil
        if !pressOrderChip("按富余") { check.expect(false, "找到 Codex 的「按富余时间」") }
        check.visible("没有任务运行", "Codex 的说明写只在没有任务时换回")
        _ = pressOrderChip("按富余")
        Fixture.load("codexorderoff", into: state)
        check.expect(Driver.visible("固定顺序") && !Driver.visible("按富余", wait: 0.3), "Codex 关着自动排序：标题写「固定顺序」")
        state.calls.removeAll()
        if !pressOrderChip("固定顺序") { check.expect(false, "找到「固定顺序」") }
        if let toggle = popoverSwitch() { Driver.click(toggle) } else { check.expect(false, "找到 Codex 菜单里的开关") }
        for _ in 0..<10 where check.lastCall("accounts.auto_order") == nil { Driver.settle(0.2) }
        let on = check.lastCall("accounts.auto_order") ?? ""
        check.expect(on.contains("\"order_action\":\"on\"") && on.contains("\"provider\":\"codex\""), "打开 Codex 的自动排序发 accounts.auto_order(codex, on)")
        _ = pressOrderChip("固定顺序")
    }
    section(77, "悬停提示在列表和卡片上方，靠近窗口边缘时仍能看全") {
        defer {
            RelayHint.shared.id = nil
            UsageChart.previewHover = nil
            main.setContentSize(NSSize(width: 1020, height: 765))
        }
        main.setContentSize(NSSize(width: 833, height: 916))
        Fixture.load("order", into: state)
        select(.claude)
        let initial = Driver.read(main)
        check.expect(initial.contains { $0.text.contains("添加账号") } && initial.contains { $0.text.contains("执行记录") },
                     "最窄窗口仍能看到页头和队列右侧操作")
        // beta-1 is just above the bottom of the viewport. Its reason must flip above it.
        RelayHint.shared.id = "c-b1"
        Driver.settle()
        let lines = Driver.read(main)
        if let reason = lines.first(where: { Driver.normalize($0.text).contains("富余约4天") }),
           let row = lines.first(where: { $0.text.contains("beta-1") }) {
            check.expect(reason.rect.minY > row.rect.maxY && reason.rect.maxX < main.frame.width,
                         "窗口底部的说明在当前行上方，末尾的时间单位完整")
        } else { check.expect(false, "最窄窗口能读到第 4 位账号及其完整排序说明") }
        snap("order-hint-bottom")
        RelayHint.shared.id = nil
        select(.claude, "c-b4")
        check.expect(Driver.count("beta-4") == 2 && Driver.visible("换到Code"),
                     "最窄窗口能看到当前账号的完整标签、详情标题和右侧换号操作")
        snap("claude-narrow-detail")

        Fixture.load("orderhold", into: state)
        select(.claude)
        check.expect(Driver.visible("自动接力队列") && Driver.visible("执行记录") && Driver.visible("现在恢复"),
                     "最窄窗口显示暂停状态时，队列标题和操作名称都能读全")

        main.setContentSize(NSSize(width: 1020, height: 975))
        Fixture.load("codexorder", into: state)
        UserDefaults.standard.set(true, forKey: CodexRelayDeck.expandedKey)
        select(.codex)
        RelayHint.shared.id = "synthetic-orbit"
        check.visible("富余约2天", "展开卡片不会遮住上方在用账号的排序说明")
        snap("order-hint-cards")
        RelayHint.shared.id = nil

        // Only the foot of the chart is still on screen. The last column's tip must keep
        // the first tool and the total visible together above the account table.
        main.setContentSize(NSSize(width: 833, height: 527))
        UsageChart.previewHover = 6
        let store = UsageStore.shared
        store.range = .week
        store.tab = .accounts
        store.tool = nil
        store.account = nil
        select(.usage)
        guard let scroll = Driver.views(NSScrollView.self).first(where: {
            $0.window == main && ($0.documentView?.frame.height ?? 0) > $0.contentView.bounds.height + 480
        }), let document = scroll.documentView else { check.expect(false, "找到用量页滚动区域"); return }
        let y = document.isFlipped ? 480 : document.frame.height - scroll.contentView.bounds.height - 480
        scroll.contentView.scroll(to: NSPoint(x: 0, y: y))
        scroll.reflectScrolledClipView(scroll.contentView)
        Driver.settle()
        let chart = Driver.read(main)
        check.expect(chart.contains { $0.text.contains("Codex") && $0.rect.minX > 420 }
                     && chart.contains { $0.text.contains("合计") && $0.rect.minX > 420 },
                     "滚动后用量图提示的首项和合计都在可见区域")
        snap("usage-hint-scrolled")
    }
    section(53, "换回在等（12-01 Gemini 稿）：提示条显示换回倒计时，展开后写多久后换回、原因和「提前换」；第 1 位还在等 5 小时回满时提示条仍是见底接手的 ▶ 第 N 位；Codex 等任务结束") {
        main.setContentSize(NSSize(width: 1020, height: 1300))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)); RelayHighlight.shared.previewOpen = false }
        Fixture.load("orderback", into: state)
        select(.claude)
        // c-a has a running five-hour window with 0% reported usage after warm-up.
        let five = state.directory?.accounts.first { $0.id == "c-a" }?.primaryWindows.first { !$0.isWeek }
        guard let five, five.remaining == 100, five.resetDate != nil else {
            check.expect(false, "合成账号的 5 小时额度满额且已开始计时"); return
        }
        let refill = five.refill()
        check.visible(refill, "紧凑队列的 5 小时额度剩 100% 也显示回满时间")
        check.expect(Driver.text().contains { Driver.normalize($0).range(of: #"\d+分钟$"#, options: .regularExpression) != nil } && !Driver.visible("提前换", wait: 0.3),
                     "静止的提示条只写倒计时（N 分钟）和第 1 位，不露「提前换」")
        RelayHighlight.shared.previewOpen = true
        Driver.settle(0.2)
        let stillWaiting = RelayHighlight.shared.open == nil
        check.expect(stillWaiting, "短暂经过「等待换回」不展开原因")
        check.expect(RelayHighlight.shared.open == "c-a", "停留后高亮等待换回的 Claude 账号")
        Driver.settle(0.3) // Let the incoming face finish fading in before scanning its small labels.
        check.expect(Driver.visible("分钟后再判断是否换回") && Driver.visible("富余约2小时"), "展开后写「N 分钟后再判断是否换回」，下面是服务给的原因")
        check.expect(Driver.count(refill) >= 2 && !Driver.visible("未使用", wait: 0.3),
                     "接力提示条和队列行都写满额窗口的回满时间")
        snap("warmup-full-window")
        state.calls.removeAll()
        Driver.press("提前换", .suffix)
        check.expect((check.lastCall("accounts.activate") ?? "").contains("\"c-a\""), "「提前换」现在就换回 a***")
        check.expect(!Driver.visible("重建缓存", wait: 0.3), "同组织：身份行照旧，不写重建缓存")
        Fixture.load("orderbackother", into: state)
        check.visible("换过去要重建缓存", "跨组织：提示条展开后写「不同 Team · 换过去要重建缓存」")
        RelayHighlight.shared.previewOpen = false
        print("  → 第 1 位还在等 5 小时回满")
        Fixture.load("order", into: state)
        RelayHighlight.shared.previewOpen = true
        check.expect(!Driver.visible("再判断是否换回", wait: 0.4) && Driver.visible("beta-2"), "等回满时提示条仍是见底接手的 beta-2")
        RelayHighlight.shared.previewOpen = false
        print("  → Codex")
        Fixture.load("codexorder", into: state)
        select(.codex)
        check.visible("等任务", "Codex 的提示条写「等任务」")
        RelayHighlight.shared.previewOpen = true
        check.expect(RelayHighlight.shared.open == "synthetic-nova", "停留后高亮等待换回的 Codex 账号")
        Driver.settle(0.3)
        check.visible("任务结束后再判断是否换回", "展开后写 Codex 任务结束后再判断是否换回")
        check.visible("明天22:00重置", "展开后写服务给的原因")
        Driver.press("提前换", .suffix)
        check.expect(main.attachedSheet != nil, "Codex 的「提前换」走换号确认框")
        if let sheet = main.attachedSheet { Driver.escape(sheet) }
    }
    section(54, "保持提示与老用户提示（12-01 Gemini 稿）：拖动或手动换号后保持 10 小时，标题写「已暂停」，白底条写多久后恢复和「现在恢复」；有号富余时间紧张时同一条变琥珀点名；老用户一次性提示「知道了」「关掉自动排序」各发一次") {
        // Vision can omit the whole left half of the queue heading on a 1300 pt capture.
        main.setContentSize(NSSize(width: 1020, height: 1040))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("order", into: state)
        select(.claude)
        check.expect(!Driver.visible("已保留你的顺序", wait: 0.3) && !Driver.visible("队列现在默认", wait: 0.3), "正常自动排序时没有提示条")
        Fixture.load("orderhold", into: state)
        check.visible("后恢复自动排序", "保持中：白底条写多久后恢复")
        snap("order-held")
        check.visible("按富余时间（已暂停）", "保持中：标题写已暂停")
        check.expect(!Driver.visible("富余时间紧张", wait: 0.3), "没有号富余时间紧张时不点名")
        state.calls.removeAll()
        if !Driver.press("现在恢复", .exact) { check.expect(false, "找到「现在恢复」") }
        let resume = check.lastCall("accounts.auto_order") ?? ""
        check.expect(resume.contains("\"order_action\":\"resume\"") && resume.contains("\"provider\":\"claude\""), "「现在恢复」发 accounts.auto_order(claude, resume)")
        Fixture.load("orderurgent", into: state)
        check.visible("富余时间紧张", "有号富余时间紧张：同一条变琥珀点名")
        check.visible("还剩48%", "点名的号写周额度还剩多少")
        Fixture.load("orderurgentcard", into: state)
        check.expect(Driver.visible("到期，富余时间紧张") && !Driver.visible("重置，富余时间紧张", wait: 0.3), "按重置卡排的号写卡几点到期，不写周重置")
        Fixture.load("orderurgent", into: state)
        print("  → 撤销拖动连保持一起撤回")
        let directory = state.directory!
        let before = directory.relayRules("claude").map(\.id)
        RelayUndo.shared.offer("beta-2 已移到第 1 位", provider: "claude", order: before, holdUntil: directory.queue("claude")?.holdUntil)
        state.calls.removeAll()
        if !Driver.press("撤销", .prefix) { check.expect(false, "找到「撤销」") }
        for _ in 0..<10 where check.lastCall("accounts.strategy") == nil { Driver.settle(0.2) }
        let undone = check.lastCall("accounts.strategy") ?? ""
        let hold = Int(directory.queue("claude")?.holdUntil ?? 0)
        check.expect(undone.contains("\"hold_until\":\(hold)") && undone.contains("\"provider\":\"claude\"")
                     && sentRules(undone).map { $0["id"] as? String ?? "" }.filter { $0.hasPrefix("c-") } == before, "撤销发回原顺序和拖动前的保持时刻")
        Fixture.load("order", into: state)
        RelayUndo.shared.offer("beta-2 已移到第 1 位", provider: "claude", order: before, holdUntil: state.directory!.queue("claude")?.holdUntil)
        state.calls.removeAll()
        if !Driver.press("撤销", .prefix) { check.expect(false, "找到「撤销」") }
        for _ in 0..<10 where check.lastCall("accounts.strategy") == nil { Driver.settle(0.2) }
        check.expect((check.lastCall("accounts.strategy") ?? "").contains("\"hold_until\":0"), "拖动前没有保持：撤销发 hold_until 0，清掉拖动带来的保持")
        print("  → 老用户一次性提示")
        Fixture.load("ordernotice", into: state)
        check.visible("队列现在默认按周额度富余时间自动排序", "老用户升级后队列标题下一条提示")
        state.calls.removeAll()
        if !Driver.press("知道了") { check.expect(false, "找到「知道了」") }
        check.expect((check.lastCall("accounts.auto_order") ?? "").contains("\"order_action\":\"dismiss\""), "「知道了」发 dismiss")
        state.calls.removeAll()
        // Vision sometimes reads the last glyph 序 as 厚. The action is asserted below.
        if !Driver.press("关掉自动排", .prefix) { check.expect(false, "找到「关掉自动排序」") }
        check.expect((check.lastCall("accounts.auto_order") ?? "").contains("\"order_action\":\"off\"") && main.attachedSheet == nil, "「关掉自动排序」发 off，不弹框")
    }
    section(55, "开启自动接力确认框（12-01 Gemini 稿）：自动排序开着时多一段「没见底也可能换回」和保持 10 小时；自动排序关着的一边不写") {
        Fixture.load("orderrulesoff", into: state)
        select(.claude)
        if let toggle = switchBeside("自动接力") { Driver.click(toggle) } else { check.expect(false, "找到 Claude 的自动接力开关") }
        check.visible("开启Claude自动接力", "打开 Claude 的自动接力先弹确认框")
        check.visible("未见底也可能提前切换", "确认框写没见底也可能换回")
        check.visible("暂停10小时", "确认框写拖动或手动换号后暂停自动排序 10 小时")
        if let sheet = main.attachedSheet { Driver.escape(sheet) }
        Fixture.load("off", into: state)
        select(.codex)
        if let toggle = switchBeside("自动接力") { Driver.click(toggle) } else { check.expect(false, "找到 Codex 的自动接力开关") }
        check.expect(Driver.visible("开启Codex自动接力") && !Driver.visible("按周额度富余时间自动排序", wait: 0.3), "自动排序没开的 Codex 确认框不写这一段")
        if let sheet = main.attachedSheet { Driver.escape(sheet) }
    }
    section(56, "执行记录的两种新结果（12-01）：换回写「已换回」，省下重置卡改换号写「已换号」，消息行叫「原因」；不再显示成「未提交」") {
        state.historyOrder = true
        defer { state.historyOrder = false }
        Fixture.load("order", into: state)
        select(.claude)
        if !Driver.press("执行记录", .suffix) { check.expect(false, "找到「执行记录」") }
        check.expect(Driver.visible("已换回") && Driver.visible("已换号"), "两种新结果有标签")
        check.expect(Driver.visible("原因") && Driver.visible("换回a***@team.dev") && Driver.visible("没用重置卡"), "消息行叫「原因」，写服务给的话")
        check.expect(!Driver.visible("未提交", wait: 0.3), "不再显示成「未提交」")
        check.visible("已见底，重置卡快到期", "见底时先用快到期的卡：触发原因写清楚")
        Driver.press("完成", .exact)
    }
    section(57, "菜单栏（12-01 Gemini 稿）：保持期间富余时间紧张的账号并进「N 件事要处理」；没保持时不点名；换号列表跟队列顺序") {
        main.orderOut(nil)
        defer { main.orderFrontRegardless() }
        Fixture.load("orderurgent", into: state)
        var panel = open(MenuBarPanel(openWindow: {}), size: NSSize(width: 306, height: 760))
        check.expect(Driver.visible("件事要处理") && Driver.visible("a***@team.dev周额度富余时间紧张"), "保持中富余时间紧张的号并进「N 件事要处理」")
        panel.orderOut(nil)
        Fixture.load("order", into: state)
        panel = open(MenuBarPanel(openWindow: {}), size: NSSize(width: 306, height: 760))
        check.expect(!Driver.visible("周额度富余时间紧张", wait: 0.3), "没在保持时不点名")
        panel.orderOut(nil)
        Fixture.load("codexorder", into: state)
        panel = open(MenuBarPanel(openWindow: {}), size: NSSize(width: 306, height: 760))
        let y = { (name: String) in Driver.hits(name).filter { $0.window == panel }.map(\.rect.midY).max() ?? -1 }
        check.expect(y("nova") > y("lab team") && y("lab team") > y("12345678"), "Codex 换号列表按队列顺序：nova、lab team、12345678")
        panel.orderOut(nil)
    }
    // The switch beside a label on the account page: the nearest NSSwitch on its line.
    func switchNear(_ text: String) -> NSSwitch? {
        guard let label = Driver.hits(text).first else { return nil }
        return Driver.views(NSSwitch.self).min {
            abs($0.convert($0.bounds, to: nil).midY - label.rect.midY) < abs($1.convert($1.bounds, to: nil).midY - label.rect.midY)
        }
    }
    section(58, "自动预热（12-01 Gemini 稿）：账号详情下拉第一项「自动（按使用习惯）」、下面是整点；自动写「自动 · 07:30」和服务给的一句说明，选整点发 auto:false 和 hour，选自动发 auto:true 不带 hour；有意跳过写「自动 · 暂不预热」；手动不写说明，没发出去照旧写；关着时说明讲自动，打开发 auto:true") {
        Fixture.load("warmauto", into: state)
        select(.claude, "c-a")
        check.visible("自动 · 07:30", "自动模式的按钮写今天的起点")
        // OCR reads 午休 as 年休 once the page has a scroll bar (12-08); 开工 reads the same either way.
        check.visible("10:30 开工", "下拉下面一行写服务给的说明")
        state.calls.removeAll()
        Driver.menuChoice = "08:00"
        Driver.lastMenu = []
        Driver.press("自动 · 07:30")
        Driver.settle()
        let titles = Driver.lastMenu.map(\.title)
        check.expect((titles.firstIndex(of: "自动（按使用习惯）") ?? 99) < (titles.firstIndex(of: "00:00") ?? -1) && titles.contains("23:00"),
                     "下拉第一项是「自动（按使用习惯）」，下面是 00:00–23:00")
        let fixed = check.lastCall("accounts.warmup") ?? ""
        check.expect(fixed.contains("\"c-a\"") && fixed.contains("\"auto\":false") && fixed.contains("\"hour\":8") && fixed.contains("\"enabled\":true"),
                     "选整点调用 accounts.warmup(enabled:true, auto:false, hour:8)")
        if fixed.isEmpty { print("    菜单：\(titles)  调用：\(state.calls)") }
        select(.claude, "c-b1")
        check.visible("预热没发出去", "手动的预热没发出去照旧写出来")
        check.expect(!Driver.visible("开工", wait: 0.3), "手动不写说明")
        state.calls.removeAll()
        Driver.menuChoice = "自动（按使用习惯）"
        // The button's line starts with its hour (OCR may add the chevron); the failure line has 今天 first.
        Driver.press("08:00", .prefix)
        Driver.settle()
        let auto = check.lastCall("accounts.warmup") ?? ""
        check.expect(auto.contains("\"c-b1\"") && auto.contains("\"auto\":true") && !auto.contains("hour"), "选「自动」调用 accounts.warmup(auto:true)，不带 hour")
        if auto.isEmpty { print("    菜单：\(Driver.lastMenu.map(\.title))  调用：\(state.calls)") }
        select(.claude, "c-b4")
        // OCR reads 暂 as 暫 at this size.
        check.expect(Driver.text().contains { let line = Driver.normalize($0); return line.contains("自动") && line.contains("不预热") },
                     "有意跳过写「自动 · 暂不预热」")
        check.visible("已跳过自动预热", "跳过的原因写在下面")
        check.expect(!Driver.visible("网络连不上", wait: 0.3), "跳过时不再挂着上一次没发出去的琥珀记录")
        select(.claude, "c-lab")
        check.visible("开工前发一条短消息", "关着时的说明讲自动")
        state.calls.removeAll()
        if let toggle = switchNear("开工前发一条短消息") {
            Driver.click(toggle)
            let on = check.lastCall("accounts.warmup") ?? ""
            check.expect(on.contains("\"c-lab\"") && on.contains("\"enabled\":true") && on.contains("\"auto\":true") && !on.contains("hour"),
                         "打开开关调用 accounts.warmup(enabled:true, auto:true)，以后按自动排")
            if on.isEmpty { print("    调用：\(state.calls)") }
        } else {
            check.expect(false, "找到预热开关")
        }
    }
    section(59, "自动预热在 Claude 页（12-01 Gemini 稿）：在用卡写「自动预热 · 08:20」；队列行尾自动的写「☀ 07:30 自动」、手动的写整点、有意跳过的写「暂不预热」；窗口窄放不下时这一列先省略") {
        Fixture.load("warmauto", into: state)
        select(.claude)
        check.visible("自动预热 · 08:20", "在用卡的预热标签写自动和起点")
        check.expect(!Driver.visible("07:30 自动", wait: 0.3), "默认窗口放不下时队列行不写预热")
        defer {
            main.setContentSize(NSSize(width: 1020, height: 765))
            Driver.settle(0.5)
        }
        main.setContentSize(NSSize(width: 1600, height: 1300))
        Driver.settle(1)
        check.visible("07:30 自动", "宽窗口队列行尾写自动预热的起点")
        check.visible("09:10 自动", "每个自动预热的号写自己的起点")
        check.visible("暂不预热", "有意跳过的写「暂不预热」")
        check.expect(Driver.hits("08:00").contains { $0.window == main }, "手动的写整点")
        main.setContentSize(NSSize(width: 1300, height: 1100))
        Driver.settle(1)
        check.visible("07:30 自动", "1300 宽时队列行照样写（窄排的一列）")
    }
    section(60, "更新说明（12-01 Gemini 稿）：升级后打开窗口弹一次，标题写版本、副标题写从哪版升级和日期，跳过的版本收成一行可展开；「知道了」、Esc、点外面都关，关掉才记为看过，没关就关了窗口下次再弹；同版重装、降级、新装都不弹；老用户第一次不写从哪版；更新自己重启时不弹，等人打开或回到窗口") {
        let model = ChangelogModel.shared
        // OCR loses the white 知道了 on its button at some card heights (12-08: under a one-line card, and under the
        // open list). Then it is the right end of the row that starts with 全部更新记录, 157 right of the card's middle.
        @MainActor func gotIt() {
            if let hit = Driver.hits("知道了", .exact).first {
                Driver.click(hit.window, hit.center)
            } else if let link = Driver.hits("全部更新记录", .exact).first {
                Driver.click(link.window, NSPoint(x: link.window.frame.width / 2 + 157, y: link.rect.midY))
            } else {
                check.expect(false, "找到「知道了」")
            }
            Driver.settle()
        }
        select(.accounts)
        UserDefaults.standard.set("0.37.3", forKey: ChangelogModel.seenKey)
        model.launch()
        check.visible("已更新到 0.54.1", "记的版本更旧：开着的窗口弹出更新说明")
        // OCR reads 级 as 級 now and then.
        check.visible("从 0.37.3", "副标题写从哪版升级")
        // Check the exact title in the release notes and its distinctive text on screen.
        check.expect(Changelog.notes.first?.items.first?.title == "额度用完后换个账号接着做"
                     && Driver.visible("额度用完后换个账号接着做"), "列出这一版的条目")
        // OCR drops the 的 in 跳过的 now and then.
        check.visible("46 个版本（0.54.0、0.53.5", "中间的版本收成一行")
        check.expect(!Driver.visible("0.41.4 · 12月4日", wait: 0.3), "跳过的版本默认收着")
        // The entire summary is a button. OCR can miss the small chevron label.
        Driver.press("46 个版本（0.54.0、0.53.5")
        check.visible("0.54.0 · 12月28日", "展开后列出跳过的版本")
        check.expect(UserDefaults.standard.string(forKey: ChangelogModel.seenKey) == "0.37.3" && model.pending != nil, "弹出时还不算看过")
        // The window closed with it still up: not seen, and back the next time the window is opened.
        model.windowGone()
        check.expect(model.shown == nil && model.pending != nil && UserDefaults.standard.string(forKey: ChangelogModel.seenKey) == "0.37.3",
                     "没关掉就关了窗口：不算看过")
        model.windowAppeared()
        check.visible("已更新到 0.54.1", "下次打开窗口再弹")
        gotIt()
        check.expect(!Driver.visible("已更新到", wait: 0.5) && model.shown == nil, "「知道了」关掉")
        check.expect(UserDefaults.standard.string(forKey: ChangelogModel.seenKey) == "0.54.1" && model.pending == nil, "关掉才记为看过")
        model.launch()
        check.expect(model.pending == nil && model.shown == nil, "同一版本再打开不弹")
        UserDefaults.standard.set("0.54.0", forKey: ChangelogModel.seenKey)
        model.launch()
        check.visible("从 0.54.0", "从上一版升级")
        check.expect(!Driver.visible("之前跳过", wait: 0.3), "没有跳过的版本时不写那一行")
        Driver.escape(main)
        check.expect(!Driver.visible("已更新到", wait: 0.5) && model.shown == nil && model.pending == nil
                     && UserDefaults.standard.string(forKey: ChangelogModel.seenKey) == "0.54.1", "Esc 关掉，记为看过")
        UserDefaults.standard.set("0.38.2", forKey: ChangelogModel.seenKey)
        model.launch()
        check.visible("已更新到 0.54.1", "再升一次又弹")
        Driver.settle()
        let bounds = main.contentView!.bounds
        Driver.click(main, NSPoint(x: bounds.maxX - 60, y: bounds.midY))
        check.expect(!Driver.visible("已更新到", wait: 0.5) && model.shown == nil && model.pending == nil
                     && UserDefaults.standard.string(forKey: ChangelogModel.seenKey) == "0.54.1", "点外面关掉，记为看过")
        UserDefaults.standard.set("0.99.0", forKey: ChangelogModel.seenKey)
        model.launch()
        check.expect(model.pending == nil && model.shown == nil && UserDefaults.standard.string(forKey: ChangelogModel.seenKey) == "0.99.0",
                     "降级不弹，也不改记下的版本")
        UserDefaults.standard.removeObject(forKey: ChangelogModel.seenKey)
        model.firstSight(existing: false)
        check.expect(model.pending == nil && model.shown == nil && UserDefaults.standard.string(forKey: ChangelogModel.seenKey) == "0.54.1",
                     "全新安装只记下版本、不弹")
        UserDefaults.standard.removeObject(forKey: ChangelogModel.seenKey)
        model.firstSight(existing: true)
        check.visible("已更新到 0.54.1", "老用户第一次装上带更新说明的版本：当成升级弹出")
        check.expect(!Driver.visible("从 0.", wait: 0.3), "副标题不写从哪版升级")
        gotIt()
        // An update relaunching AuthBaton on its own: the window coming up with it does not count.
        model.windowGone()
        UserDefaults.standard.set("0.37.3", forKey: ChangelogModel.seenKey)
        ChangelogModel.markQuietRelaunch(version: "0.39.0")
        model.launch()
        model.windowAppeared()
        model.activated()
        check.expect(model.quiet && model.pending != nil && model.shown == nil, "更新自己重启时窗口跟着出来也不弹")
        model.resigned()
        model.activated()
        check.expect(model.shown == .update(from: "0.37.3"), "离开再回到窗口时弹出")
        model.close()
        // launch() can run after the window has appeared: a relaunch it recognises still waits for someone.
        model.windowGone()
        model.quiet = false
        model.windowAppeared()
        UserDefaults.standard.set("0.37.3", forKey: ChangelogModel.seenKey)
        ChangelogModel.markQuietRelaunch(version: "0.39.0")
        model.launch()
        check.expect(model.quiet && model.pending != nil && model.shown == nil, "窗口先出来、启动后才认出静默重启：也不弹")
        model.record()
        model.windowGone()
        UserDefaults.standard.set("0.38.2", forKey: ChangelogModel.seenKey)
        model.launch()
        model.opened()
        check.expect(model.shown == .update(from: "0.38.2"), "从菜单栏或 Dock 打开窗口时弹出")
        model.close()
        model.quiet = false
        model.windowAppeared()
    }
    section(61, "菜单栏更新提示（12-01 Gemini 稿）：没看过的更新在面板里一行品牌青，点了打开主窗口并弹出更新说明，关掉弹框才记为看过；点 × 记为看过、不开窗口；看过后两处都不再出现") {
        let model = ChangelogModel.shared
        main.orderOut(nil)
        model.windowGone()
        defer {
            model.quiet = false
            model.windowAppeared()
            main.orderFrontRegardless()
        }
        UserDefaults.standard.set("0.37.3", forKey: ChangelogModel.seenKey)
        model.launch()
        var opened = 0
        var panel = open(MenuBarPanel(openWindow: { opened += 1 }), size: NSSize(width: 306, height: 700))
        check.visible("已更新到 0.54.1", "面板里写已更新到哪版")
        Driver.press("看看变了什么")
        check.expect(opened == 1 && model.shown == .update(from: "0.37.3"), "点了打开主窗口并弹出更新说明")
        check.expect(model.pending != nil && UserDefaults.standard.string(forKey: ChangelogModel.seenKey) == "0.37.3", "弹框还没关时不算看过")
        model.close()
        check.expect(model.pending == nil && UserDefaults.standard.string(forKey: ChangelogModel.seenKey) == "0.54.1", "关掉弹框记为看过")
        check.expect(!Driver.visible("看看变了什么", wait: 0.5), "面板里的提示消失")
        panel.orderOut(nil)
        UserDefaults.standard.set("0.38.2", forKey: ChangelogModel.seenKey)
        model.launch()
        panel = open(MenuBarPanel(openWindow: { opened += 1 }), size: NSSize(width: 306, height: 700))
        if let hit = Driver.hits("看看变了什么").first(where: { $0.window == panel }) {
            Driver.click(panel, NSPoint(x: panel.contentView!.bounds.width - 24, y: hit.rect.midY))
            check.expect(model.pending == nil && model.shown == nil && opened == 1, "点 × 记为看过，不打开窗口")
            check.expect(!Driver.visible("看看变了什么", wait: 0.5), "提示消失")
        } else {
            check.expect(false, "找到面板里的更新提示")
        }
        panel.orderOut(nil)
    }
    section(62, "侧栏左下角版本号（12-01 Gemini 稿）：淡灰写当前版本，点了打开全部更新记录，逐版写版本和日期；「关闭」关掉") {
        select(.accounts)
        // OCR reads the small v0 as VO.
        let versionSuffix = String(Changelog.notes[0].version.dropFirst())
        check.visible(versionSuffix, "侧栏左下角写当前版本")
        Driver.press(versionSuffix)
        check.visible("0.54.1 · 12月30日", "打开全部更新记录，每一版写版本和日期")
        check.visible("0.54.0 · 12月28日", "上一版也在")
        Driver.press("关闭", .exact)
        check.expect(!Driver.visible("0.54.1 · 12月30日", wait: 0.5) && ChangelogModel.shared.shown == nil, "「关闭」关掉")
    }
    section(91, "云端续期的号登录快到期（12-28）：和本机的号一样提前 3 天提醒，算进要处理的事，重新登录更新的是云端那份") {
        UserDefaults.standard.set(Onboarding.done, forKey: Onboarding.claudeKey)
        Fixture.load("cloudexpiring", into: state)
        select(.claude)
        check.visible("ClaudeCode登录即将到期", "在用卡写登录即将到期")
        check.visible("还剩约3天", "写还剩几天")
        snap("cloud-login-expiring")
        let directory = state.directory!, issues = directory.issues(dismissed: [])
        for id in ["c-a", "c-b2"] {
            let account = directory.accounts.first { $0.id == id }!
            check.expect(account.cloudRenewed && directory.primaryAction(for: account) == .relogin
                         && issues.contains { $0.account == id && $0.summary == "登录即将到期" }, "\(id) 算要处理，出路是重新登录")
        }
        check.expect(!issues.contains { $0.account == "c-b3" }, "没快到期的号不算")
        Driver.press("重新登录", .exact)
        check.visible("的云端登录", "「重新登录」打开更新云端登录")
        Driver.press("取消", .exact)
        Driver.settle()
        select(.claude, "c-a")
        check.visible("登录期限", "详情页的云端续期卡写登录期限")
        snap("cloud-login-account")
        main.orderOut(nil)
        let panel = open(MenuBarPanel(openWindow: {}), size: NSSize(width: 306, height: 1050))
        check.visible("ClaudeCode登录即将到期", "菜单栏也提醒")
        panel.orderOut(nil)
        main.orderFrontRegardless()
        Fixture.load("cloudmix", into: state)
        select(.claude)
        check.expect(!Driver.visible("登录即将到期", wait: 0.3), "云端续期、期限还远的号不提醒")
    }
    section(92, "登录失效的号（12-29）：额度那行写「登录已失效，需重新登录」；还有数字就照常显示；只是这次没查到的仍写「额度暂不可查」") {
        UserDefaults.standard.set(Onboarding.done, forKey: Onboarding.claudeKey)
        @MainActor func refused(_ fixture: String, state now: String, keeping windows: Bool) {
            var data = Fixture.directory(fixture)
            data["accounts"] = (data["accounts"] as! [[String: Any]]).map { row in
                guard row["id"] as? String == "synthetic-claude", var usage = row["usage"] as? [String: Any] else { return row }
                usage["state"] = now
                if !windows { usage["windows"] = [] as [Any] }
                var row = row
                row["usage"] = usage
                return row
            }
            state.directory = try! Fixture.decoder.decode(AccountDirectory.self, from: JSONSerialization.data(withJSONObject: data))
            Driver.settle(0.4)
        }
        @MainActor func caption() -> String? { state.directory!.accounts.first { $0.id == "synthetic-claude" }!.quotaCaption }
        Fixture.load("cloudtrouble", into: state)
        select(.claude)
        refused("cloudtrouble", state: "unauthorized", keeping: false)
        check.visible("登录已失效，需重新登录", "云端续期被拒、查不到额度：写要重新登录")
        check.expect(!Driver.visible("暂不可查", wait: 0.3), "不再写「额度暂不可查」")
        snap("login-lost-quota")
        main.orderOut(nil)
        let panel = open(MenuBarPanel(openWindow: {}), size: NSSize(width: 306, height: 777))
        check.expect(Driver.visible("登录已失效") && !Driver.hits("登录已失效").contains { $0.window == panel && $0.text.contains("需重新") },
                     "菜单栏面板只写登录已失效，不会被截断")
        panel.orderOut(nil)
        main.orderFrontRegardless()
        refused("cloudtrouble", state: "ready", keeping: true)
        check.expect(caption() == nil && !Driver.visible("登录已失效", wait: 0.3), "手里的令牌还能查到额度时照常显示数字")
        refused("default", state: "unauthorized", keeping: false)
        check.expect(caption() == "额度暂不可查", "登录没确认失效时仍写「额度暂不可查」")
    }
    section(90, "设置（12-28）：菜单栏跟随主窗口或自选一两个工具、分左右，百分号和悬停可关；登录时启动、重置卡提前几天提醒、自动检查更新") {
        let shows = { UserDefaults.standard.string(forKey: MenuBarShows.key) ?? "" }
        check.expect(MenuBarShows.shown("", last: "claude") == ["claude"] && MenuBarShows.shown("follow", last: "") == ["codex"]
                     && MenuBarShows.shown("codex", last: "claude") == ["codex"] && MenuBarShows.shown("grok", last: "claude") == ["grokbuild"],
                     "没选过就跟随主窗口，以前固定的那个工具照旧")
        check.expect(MenuBarShows.picking("claude", side: 0, in: ["codex", "claude"]) == ["claude", "codex"]
                     && MenuBarShows.picking("grokbuild", side: 0, in: ["codex", "claude"]) == ["grokbuild", "claude"]
                     && MenuBarShows.picking("codex", side: 1, in: ["codex"]) == ["codex"]
                     && MenuBarShows.picking("claude", side: 1, in: ["codex"]) == ["codex", "claude"], "选到另一侧已有的工具时两侧互换")
        check.expect(MenuBarShows.toggling("claude", in: []) == ["claude"] && MenuBarShows.toggling("codex", in: ["claude"]) == ["claude", "codex"]
                     && MenuBarShows.toggling("claude", in: ["claude"]).isEmpty, "右键菜单：点一个加在右边，再点去掉，去完回到跟随")
        // The menu bar controller, not started here, notes the page last opened.
        UserDefaults.standard.set("claude", forKey: MenuBarShows.lastKey)
        // A side's menu, by the tool it shows; the sidebar's rows are left of both.
        @MainActor func pick(_ tool: String, side: Int, choose choice: String) {
            let shown = Driver.hits(tool).filter { $0.rect.minX > 400 }.sorted { $0.rect.minX < $1.rect.minX }
            guard let hit = side == 0 ? shown.first : shown.last else { return check.expect(false, "找到\(MenuBarShows.sides[side])边的 \(tool)") }
            Driver.menuChoice = choice
            Driver.click(hit.window, hit.center)
            // The menu's loop can take the click's release with it; the next click then only ends the press. Spend it on empty space.
            Driver.click(hit.window, NSPoint(x: 980, y: 60))
        }
        // OCR reads the sliders into the row's text; the page's own 换号与设置 is further right.
        if let row = Driver.hits("设置").min(by: { $0.rect.minX < $1.rect.minX }) { Driver.click(row.window, row.center) }
        check.expect(AppNavigation.shared.page == .settings, "侧栏最下面的「设置」打开设置页")
        check.visible("现在是Claude", "跟随时写最后打开的工具页")
        snap("settings-follow")
        Driver.press("自选", .exact)
        check.expect(shows() == "codex,claude", "自选从 Codex 在左、Claude 在右开始")
        snap("settings-picked")
        if let swap = Driver.controls(beside: "Codex", size: 26).first { Driver.click(swap.window, swap.point) }
        check.expect(shows() == "claude,codex", "点 ⇄ 左右互换")
        pick("Claude", side: 0, choose: "Codex")
        check.expect(shows() == "codex,claude", "左边选 Codex，两侧互换")
        pick("Claude", side: 1, choose: "不显示")
        check.expect(shows() == "codex", "右边选「不显示」后只剩左边")
        Driver.press("跟随主窗口", .exact)
        check.expect(shows() == "follow", "回到跟随主窗口")
        Driver.press("自选", .exact)
        check.expect(shows() == "codex", "再点自选，还是上次选的")
        toggle(beside: Driver.hits("显示百分号")).map(Driver.click)
        check.expect(!MenuBarShows.percent, "关掉百分号")
        toggle(beside: Driver.hits("悬停时展开面板")).map(Driver.click)
        check.expect(!MenuBarShows.hover, "关掉悬停展开")
        check.visible("点图标展开", "关掉后写点图标展开")
        check.visible("自动续期和自动接力都会停", "没开登录时启动，写没在运行的后果")
        toggle(beside: Driver.hits("登录Mac时启动")).map(Driver.click)
        check.expect(LoginItem.shared.state == .on && !Driver.visible("自动续期和自动接力都会停", wait: 0.3), "打开后这句消失")
        LoginItem.shared.state = .waiting
        Driver.settle(0.5)
        Driver.press("打开系统设置")
        check.expect(state.calls.contains("login settings"), "系统还没允许时，给「打开系统设置」")
        LoginItem.shared.state = .off
        // The lowest switch on the page; OCR often misreads this row.
        Driver.views(NSSwitch.self).min { $0.convert($0.bounds, to: nil).midY < $1.convert($1.bounds, to: nil).midY }.map(Driver.click)
        check.expect(!AppUpdater.shared.automatic, "关掉自动检查更新")
        AppUpdater.shared.automatic = true
        let soon = { state.directory!.issues(dismissed: []).contains { $0.id == "reminders" } }
        check.expect(soon(), "默认提前 7 天提醒")
        Driver.menuChoice = "不提醒"
        Driver.press("提前7天")
        check.expect(ReminderModel.shared.days == 0 && !soon(), "选「不提醒」后，快到期的卡不再算要处理的事")
        snap("settings-off")
        Driver.menuChoice = nil
        // Both tools shown: the panel tags both cards.
        MenuBarShows.save(["codex", "claude"])
        main.orderOut(nil)
        let panel = open(MenuBarPanel(openWindow: {}), size: NSSize(width: 306, height: 760))
        check.expect(Driver.count("菜单栏") == 2, "面板里两张卡都标「菜单栏」")
        snap("settings-panel")
        panel.orderOut(nil)
        main.orderFrontRegardless()
    }
    section(63, "无感换号插件要更新（12-02）：开着无感换号、装的插件比 App 带的旧时，Claude 页顶上一条醒目提示带「更新插件」，点了发 code_relay_install confirm:true；算一件要处理的事，菜单栏点名、指向 Claude 页；插件是新的就不提") {
        Fixture.load("coderelayupdate", into: state)
        select(.claude)
        check.visible("无感换号插件要更新", "Claude 页顶上写插件要更新")
        check.expect(state.directory!.issues(dismissed: []).contains { $0.id == "code-relay-update" && $0.page == .claude }, "算一件要处理的事，指向 Claude 页")
        state.calls.removeAll()
        Driver.press("更新插件", .exact)
        let call = check.lastCall("accounts.claude_desktop") ?? ""
        check.expect(call.contains("\"desktop_action\":\"code_relay_install\"") && call.contains("\"confirm\":true"), "点「更新插件」发 code_relay_install confirm:true")
        main.orderOut(nil)
        let panel = open(MenuBarPanel(openWindow: {}), size: NSSize(width: 306, height: 760))
        // The summary line wraps after 要 at the panel's width.
        check.visible("无感换号插件要", "菜单栏「N 件事要处理」点名插件要更新")
        panel.orderOut(nil)
        main.orderFrontRegardless()
        Fixture.load("coderelayon", into: state)
        check.expect(!state.directory!.issues(dismissed: []).contains { $0.id == "code-relay-update" }, "插件是新的就不提")
        check.expect(!Driver.visible("无感换号插件要更新", wait: 0.5), "页面上的提示也消失")
    }
    section(64, "外部账号登录快到期（12-04）：档位旁琥珀「登录即将到期 ↗」，点了去来源网页，额度和原来的按钮照常；来源要重新登录的写「需重新登录」；两个都算进「N 件事要处理」，菜单栏点名") {
        main.setContentSize(NSSize(width: 1020, height: 1600))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("externalexpiring", into: state)
        select(.claude)
        check.visible("登录即将到期", "快到期的外部号写登录即将到期")
        check.visible("需重新登录", "来源要重新登录的外部号写需重新登录")
        check.visible("run-c@lab.example", "1020 宽时名字不被挤成省略号")
        let issues = state.directory!.issues(dismissed: [])
        check.expect(issues.contains { $0.account == "x-c" && $0.summary == "登录即将到期" } && issues.contains { $0.account == "x-b" && $0.summary == "需重新登录" },
                     "两个都算进要处理的事")
        check.expect(!issues.contains { ["x-a", "x-d"].contains($0.account ?? "") }, "没到期的外部号不算")
        state.calls.removeAll()
        check.expect(pressRow("run-c@lab.example", "登录即将到期"), "找到 run-c 的「登录即将到期」")
        check.expect(state.calls.contains { $0.hasPrefix("open https://lab-center.example.invalid/accounts") }, "点「登录即将到期」打开来源的账号页")
        state.calls.removeAll()
        check.expect(pressRow("run-c@lab.example", "换到Code"), "快到期的 run-c 照常有「换到 Code」")
        check.expect((check.lastCall("accounts.activate") ?? "").contains("\"x-c\""), "「换到 Code」照常发出")
        main.orderOut(nil)
        let panel = open(MenuBarPanel(openWindow: {}), size: NSSize(width: 306, height: 760))
        check.visible("件事要处理", "菜单栏写 N 件事要处理")
        check.visible("登录即将到期", "菜单栏点名登录即将到期")
        panel.orderOut(nil)
        main.orderFrontRegardless()
    }
    section(65, "外部账号进接力后当本机账号用（12-05）：队列里的外部号点名字打开账号详情，有 5 小时窗口预热和「立即预热」，续期一栏写由来源续期和「去来源网页」，没有移除；「…」里有账号详情；没进接力的外部号点名字不开详情") {
        main.setContentSize(NSSize(width: 1020, height: 1600))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("externalqueue", into: state)
        select(.claude)
        check.expect(state.directory!.accounts.first { $0.id == "x-c" }?.hasPage == true, "进了接力的外部号有自己的详情页")
        Driver.press("run-c@lab.example", .exact)
        Driver.settle()
        check.expect(AppNavigation.shared.claudeDetail == "x-c", "点队列行的名字打开账号详情")
        // OCR reads the card's title as 圈口 now and then; the line under it is steady.
        check.expect(Driver.visible("每天从几点开始") && Driver.visible("立即预热"), "详情页有 5 小时窗口预热和「立即预热」")
        check.expect(Driver.visible("来源续期") && Driver.visible("由lab-center登录和续期") && Driver.visible("去来源网页"), "续期一栏写由来源登录和续期，给「去来源网页」")
        check.expect(!Driver.visible("从AuthBaton移除", wait: 0.3) && !Driver.visible("认证检查", wait: 0.3), "没有移除和认证检查")
        state.calls.removeAll()
        Driver.press("立即预热", .exact)
        check.expect((check.lastCall("accounts.warmup_now") ?? "").contains("\"x-c\""), "「立即预热」照常发出")
        state.calls.removeAll()
        Driver.press("去来源网页", .prefix)
        check.expect(state.calls.contains { $0.hasPrefix("open https://lab-center.example.invalid/accounts") }, "「去来源网页」打开来源的账号页")
        AppNavigation.shared.claudeDetail = nil
        print("  → 没进接力的外部号")
        Fixture.load("external", into: state)
        select(.claude)
        check.expect(state.directory!.accounts.first { $0.id == "x-c" }?.hasPage == false, "可换上本机但没进接力的外部号没有详情页")
        Driver.press("run-c@lab.example", .prefix)
        Driver.settle()
        check.expect(AppNavigation.shared.claudeDetail == nil, "点它的名字不开详情")
    }
    section(66, "Antigravity 桌面（12-08 改用 Codex / Claude 那套卡片和队列）：在用卡的大数字是 Gemini 的 5 小时和 7 天，Claude 与 GPT 默认折叠成一行，点开才有数；登录失效的号留在队列里；队列行「换上」先确认再发带 confirm 的 switch，agy 在跑时点不了；Gemini 见底的号「用 1 张重置卡」选卡后发 claim；自动接力开关先确认") {
        main.setContentSize(NSSize(width: 1020, height: 1500))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        // A row's button: level with the account's name in the queue (the leftmost of its names), right of it.
        @MainActor func pressQueue(_ name: String, _ wanted: String) -> Bool {
            guard let anchor = Driver.hits(name).min(by: { $0.rect.minX < $1.rect.minX }) else { return false }
            let targets = Driver.hits(wanted, .exact).filter { $0.window == anchor.window && $0.rect.minX > anchor.rect.maxX && abs($0.rect.midY - anchor.rect.midY) < 30 }
            guard let target = targets.min(by: { abs($0.rect.midY - anchor.rect.midY) < abs($1.rect.midY - anchor.rect.midY) }) else { return false }
            Driver.click(target.window, target.center)
            return true
        }
        Fixture.load("antigravity", into: state)
        select(.antigravity)
        // OCR misreads the small caption beside the figure; the figure and the window's name are enough.
        check.expect(Driver.visible("74") && Driver.visible("5小时"), "在用卡的大数字是 Gemini 的 5 小时（74%）和 7 天")
        check.visible("Claude 与 GPT 模型", "Claude 与 GPT 在卡片里只留一行")
        check.expect(!Driver.visible("38%", wait: 0.3) && !Driver.visible("26%", wait: 0.3), "默认折叠：不显示 Claude 与 GPT 的额度")
        check.expect(Driver.visible("自动接力队列") && Driver.visible("5个参与"), "队列是 Codex / Claude 那一套：标题、参与数")
        check.expect(Driver.visible("需重新登录") && !Driver.visible("不参与自动接力", wait: 0.3), "登录失效的号留在队列里写「需重新登录」，没有不参与的号就没有抽屉")
        Driver.press("Claude 与 GPT 模型")
        check.expect(Driver.visible("38%") && Driver.visible("26%") && UserDefaults.standard.bool(forKey: AgOtherGroups.openKey), "点开后显示它的 5 小时和 7 天，并记住")
        Driver.press("Claude 与 GPT 模型")
        check.expect(!Driver.visible("38%", wait: 0.3), "再点收起")
        state.calls.removeAll()
        check.expect(pressQueue("orbit@example.com", "换上"), "orbit 那一行有「换上」")
        check.visible("确认换上", "换号先确认")
        check.expect(check.lastCall("accounts.antigravity") == nil, "确认前什么都不发")
        Driver.press("确认换上", .exact)
        let switched = check.lastCall("accounts.antigravity") ?? ""
        check.expect(switched.contains("\"antigravity_action\":\"switch\"") && switched.contains("\"ag-orbit\"") && switched.contains("\"confirm\":true"),
                     "确认后发 switch，带账号和 confirm")
        state.calls.removeAll()
        check.expect(pressQueue("vega@example.com", "用 1 张重置卡"), "Gemini 见底的 vega 给「用 1 张重置卡」")
        check.visible("选一张重置卡", "用卡先选卡")
        check.visible("暂不可用：只有套餐管理员能用", "不能用的卡写原因")
        check.expect(check.lastCall("accounts.antigravity") == nil, "选卡前什么都不发")
        if let sheet = main.attachedSheet, let button = Driver.hits("用 1 张重置卡", .exact).first(where: { $0.window == sheet }) {
            Driver.click(button.window, button.center)
        } else {
            check.expect(false, "选卡框里有「用 1 张重置卡」")
        }
        let claimed = check.lastCall("accounts.antigravity") ?? ""
        check.expect(claimed.contains("\"claim\"") && claimed.contains("\"ag-vega\"") && claimed.contains("\"reset_id\":\"weekly\"") && claimed.contains("\"confirm\":true"),
                     "默认选最早到期的那种卡，发 claim")
        state.calls.removeAll()
        // OCR reads this small 自 as 目 now and then; the label is the line with 动接力 that is neither the title nor a count.
        if let relay = toggle(beside: Driver.hits("动接力").filter { !$0.text.contains("队列") && !$0.text.contains("参与") }) {
            Driver.click(relay)
            check.visible("关闭 Antigravity 自动接力？", "关自动接力先确认")
            Driver.press("关闭", .exact)
            let relay = check.lastCall("accounts.antigravity") ?? ""
            check.expect(relay.contains("\"relay\"") && relay.contains("\"enabled\":false"), "确认后发 relay 关")
        } else {
            check.expect(false, "队列标题有自动接力开关")
        }
        print("  → agy 在跑")
        Fixture.load("agagy", into: state)
        select(.antigravity)
        check.visible("agy 正在运行", "页头琥珀条说 agy 在跑")
        state.calls.removeAll()
        _ = pressQueue("orbit@example.com", "换上")
        check.expect(!Driver.visible("确认换上", wait: 0.5), "agy 在跑时「换上」点不了")
        // A week with a fraction of a percent left is not used up: Google still serves it, and the 5 小时 window with it.
        // Read as 0 it took the card for a week used up, which leaves the 5 小时 figure out (12-08, the real account at 0.41%).
        Fixture.load("agfraction", into: state)
        Driver.settle()
        check.expect(Driver.visible("74") && Driver.visible("5小时") && !Driver.visible("7 天剩 0%", wait: 0.3),
                     "周额度剩不到 1% 不算用完：在用卡照样显示 5 小时")
        print("  → 没有下一个号")
        @MainActor func publishRelay(_ edit: (inout [String: Any]) -> Void) {
            publish("antigravity", "antigravity") { status in
                var relay = status["relay"] as! [String: Any]
                edit(&relay)
                status["relay"] = relay
            }
        }
        publishRelay { $0["next"] = NSNull() }
        check.expect(!Driver.visible("暂无账号可接力", wait: 0.6), "没有下一个号、服务没说队列见底：不写「暂无账号可接力」")
        publishRelay { $0["next"] = NSNull(); $0["depleted"] = true }
        check.visible("暂无账号可接力", "服务说队列见底才写")
        print("  → 自动排序时拖动后撤销")
        // `accounts` keeps the person's order; `queue` is the relay's, which follows the week resets until a drag holds it.
        @MainActor func publishOrder(_ ids: [String], queue: [String], hold: Any) {
            publish("antigravity", "antigravity") { status in
                let accounts = status["accounts"] as! [[String: Any]]
                status["accounts"] = ids.map { id in accounts.first { $0["id"] as? String == id }! }
                var relay = status["relay"] as! [String: Any]
                relay["queue"] = queue
                relay["hold_until"] = hold
                status["relay"] = relay
            }
        }
        let kept = ["ag-nova", "ag-orbit", "ag-vega", "ag-sol", "ag-lab"], ranked = ["ag-lab", "ag-sol", "ag-vega", "ag-orbit", "ag-nova"]
        publishOrder(kept, queue: ranked, hold: NSNull())
        let before = state.directory!.antigravity!.directory
        check.expect(before.relayOrder("antigravity") == ranked, "队列按服务排的顺序显示")
        // A drop offers the saved order and the hold from before it, as the queue does.
        RelayUndo.shared.offer("orbit 已移到第 1 位", provider: "antigravity", order: before.relayRules("antigravity").map(\.id),
                               holdUntil: before.queue("antigravity")?.holdUntil)
        // The service took the drag: the order on screen is the person's now, held for 10 hours.
        let dragged = ["ag-orbit", "ag-lab", "ag-sol", "ag-vega", "ag-nova"]
        publishOrder(dragged, queue: dragged, hold: Fixture.now + 36000)
        state.calls.removeAll()
        // OCR reads this page's 撤销 as 撒销; this is what the button does.
        RelayUndo.shared.undo(state)
        for _ in 0..<10 where state.calls.count < 2 { Driver.settle(0.2) }
        let undone = state.calls.first { $0.contains("\"antigravity_action\":\"order\"") } ?? ""
        check.expect(undone.contains("\"ids\":[\"ag-nova\",\"ag-orbit\",\"ag-vega\",\"ag-sol\",\"ag-lab\"]") && !undone.contains("\"drag\":true"),
                     "撤销发回拖动前存的手动顺序，不是那时的自动顺序")
        check.expect(state.calls.last?.contains("\"antigravity_action\":\"resume\"") == true, "拖动前没有保持：撤销后结束保持")
        // The queue as the relay ranks it, dragged into the order saved before: still a drag, which the service holds.
        publishOrder(kept, queue: ranked, hold: NSNull())
        state.calls.removeAll()
        let config = state.directory!.antigravity!.directory.relayConfig("antigravity", order: kept)
        Task { await RelayRules.save(config, state, provider: "antigravity", drag: true) }
        for _ in 0..<10 where state.calls.isEmpty { Driver.settle(0.2) }
        check.expect(state.calls.contains { $0.contains("\"antigravity_action\":\"order\"") && $0.contains("\"drag\":true") },
                     "把自动排的队列拖成原来存的顺序也照发，由服务保持")
    }
    section(67, "右键菜单（12-08）：在账号的行或卡片上右击，弹出它「…」里的那几项；Codex、Claude、Antigravity 都一样，选了就照做") {
        main.setContentSize(NSSize(width: 1020, height: 1300))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        select(.codex)
        more("lab team", choose: nil)
        let dots = Driver.lastMenu.map(\.title)
        context("lab team", choose: nil)
        check.expect(!dots.isEmpty && Driver.lastMenu.map(\.title) == dots, "Codex 队列行：右键菜单和「…」是同样几项")
        if dots.isEmpty || Driver.lastMenu.map(\.title) != dots { print("    「…」：\(dots)\n    右键：\(Driver.lastMenu.map(\.title))") }
        context("lab team", choose: "重命名…")
        check.expect(Driver.visible("当名称"), "右键选「重命名…」打开重命名框")
        Driver.press("取消", .exact)
        print("  → Claude")
        Fixture.load("inuse", into: state)
        select(.claude)
        context("beta-2", choose: nil)
        let claude = Driver.lastMenu.map(\.title)
        check.expect(["账号详情", "查询额度", "移出自动接力", "重新登录…", "重命名…", "执行记录"].allSatisfy(claude.contains) && claude.contains { $0.contains("移除") },
                     "Claude 队列行：右键列出账号详情、查询额度、移出自动接力、重新登录、重命名、执行记录、移除")
        state.calls.removeAll()
        context("beta-2", choose: "移出自动接力")
        for _ in 0..<10 where check.lastCall("accounts.relay_leave") == nil { Driver.settle(0.2) }
        check.expect(check.lastCall("accounts.relay_leave")?.contains("\"id\":\"c-b2\"") == true && check.lastCall("accounts.strategy") == nil, "右键单独请求移出 beta-2")
        print("  → Antigravity")
        Fixture.load("antigravity", into: state)
        select(.antigravity)
        context("orbit@example.com", choose: nil)
        let antigravity = Driver.lastMenu.map(\.title)
        check.expect(["查询额度", "移出自动接力", "重新登录…", "重命名…", "执行记录"].allSatisfy(antigravity.contains) && antigravity.contains { $0.contains("移除") },
                     "Antigravity 队列行：右键列出查询额度、移出自动接力、重新登录、重命名、执行记录、移除")
        state.calls.removeAll()
        context("orbit@example.com", choose: "移出自动接力")
        for _ in 0..<10 where check.lastCall("accounts.antigravity") == nil { Driver.settle(0.2) }
        let rule = check.lastCall("accounts.antigravity") ?? ""
        check.expect(rule.contains("\"antigravity_action\":\"rule\"") && rule.contains("\"ag-orbit\"") && rule.contains("\"participate\":false"),
                     "右键选「移出自动接力」发 rule，orbit 不参与")
    }
    section(68, "Claude 账号详情（12-08）：自动接力卡里是「参与自动接力」开关，关掉就发不参与的规则；Claude Chat 的「下一个」在另一张卡里，只动桌面的轮换") {
        main.setContentSize(NSSize(width: 1020, height: 1300))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("inuse", into: state)
        select(.claude)
        AppNavigation.shared.claudeDetail = "c-b4"
        Driver.settle(0.6)
        check.expect(Driver.visible("ClaudeChat") && !Driver.hits("动接力").filter({ $0.text.contains("参与") }).isEmpty,
                     "详情页：自动接力卡有「参与自动接力」，「下一个」在 Claude Chat 卡里")
        state.calls.removeAll()
        if let relay = toggle(beside: Driver.hits("动接力").filter { $0.text.contains("参与") }) {
            check.expect(relay.state == .on, "参与接力的号，开关是开的")
            Driver.click(relay)
            for _ in 0..<10 where check.lastCall("accounts.relay_leave") == nil { Driver.settle(0.2) }
            check.expect(check.lastCall("accounts.relay_leave")?.contains("\"id\":\"c-b4\"") == true && check.lastCall("accounts.strategy") == nil, "从详情页单独请求移出 beta-4")
            check.expect(check.lastCall("accounts.claude_desktop") == nil, "不动桌面的「下一个」")
        } else {
            check.expect(false, "找到「参与自动接力」开关")
        }
        state.calls.removeAll()
        if let next = toggle(beside: Driver.hits("下一个")) {
            Driver.click(next)
            for _ in 0..<10 where check.lastCall("accounts.claude_desktop") == nil { Driver.settle(0.2) }
            let call = check.lastCall("accounts.claude_desktop") ?? ""
            check.expect(call.contains("\"desktop_action\":\"disable\"") && call.contains("\"h-b4\""), "关掉「下一个」只发桌面的 disable")
            check.expect(check.lastCall("accounts.strategy") == nil, "不改自动接力的规则")
        } else {
            check.expect(false, "找到「下一个」开关")
        }
    }
    section(78, "Claude 移出自动接力后，在用的账号仍能从不参与列表加入接力") {
        main.setContentSize(NSSize(width: 1136, height: 1010))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        let chat = "chat@example.dev"
        // Five accounts. Chat uses #2 and Code uses #3. Only #2, #3 and #5 participate.
        var data = Fixture.directory("inuse")
        data["accounts"] = (data["accounts"] as! [[String: Any]]).filter { $0["id"] as? String != "c-lab" }
        Fixture.change(&data, "c-a") { $0["label"] = chat; $0["identity"] = chat }
        var desktop = data["claude_desktop"] as! [String: Any]
        desktop["accounts"] = (desktop["accounts"] as! [[String: Any]]).filter { $0["handle"] as? String == "h-a" }
        data["claude_desktop"] = desktop
        Fixture.config(&data) { config in
            let others = (config["accounts"] as! [[String: Any]]).filter { !($0["id"] as! String).hasPrefix("c-") }
            config["accounts"] = others + ["c-b2", "c-a", "c-b3", "c-b1", "c-b4"].map { id -> [String: Any] in
                ["id": id, "order": "switch_only", "participate": id != "c-b2" && id != "c-b1", "below": 2]
            }
        }
        state.directory = try! Fixture.decoder.decode(AccountDirectory.self, from: JSONSerialization.data(withJSONObject: data))
        select(.claude)
        let original = state.directory!.strategy!.config.accounts
        let chatIndex = original.firstIndex { $0.id == "c-a" }!
        // Replay the rules actually sent, as the next service snapshot. The preview service only records calls.
        @MainActor func applyMembership(_ joined: Bool) -> Bool {
            var rules = sentRules(check.lastCall("accounts.strategy"))
            if !joined, check.lastCall("accounts.relay_leave")?.contains("\"id\":\"c-a\"") == true {
                rules = (data["strategy"] as! [String: Any])["config"].flatMap { ($0 as? [String: Any])?["accounts"] as? [[String: Any]] } ?? []
                rules[chatIndex]["participate"] = false
            }
            var expected = original
            expected[chatIndex].participate = joined
            let sent = try! Fixture.decoder.decode([CodexStrategyConfig.Rule].self, from: JSONSerialization.data(withJSONObject: rules))
            let valid = sent == expected && state.calls.count == 1
            check.expect(valid, "只改 Chat 账号的参与状态为 \(joined)，保留顺序和其他规则")
            guard valid else { return false }
            var strategy = data["strategy"] as! [String: Any]
            strategy["next_claude"] = joined ? "c-a" : NSNull()
            strategy["depleted_claude"] = !joined
            data["strategy"] = strategy
            Fixture.config(&data) { $0["accounts"] = rules }
            state.directory = try! Fixture.decoder.decode(AccountDirectory.self, from: JSONSerialization.data(withJSONObject: data))
            state.calls.removeAll()
            Driver.settle()
            return true
        }
        check.expect(sameRow("第2位", chat) && Driver.visible("3个参与"), "移出前，Chat 账号在第 2 位")
        more("Claude Chat", choose: "移出自动接力")
        guard applyMembership(false) else { return }
        check.expect(Driver.visible("5个账号") && Driver.visible("2个参与") && Driver.visible("3个账号"),
                     "移出后共 5 个账号，2 个参与、3 个不参与")
        check.expect(sameRow(chat, "Chat在用") && Driver.count("加入接力") == 3, "Chat 账号有在用标记和加入接力入口")
        snap("claude-left-relay")
        guard Driver.pressBeside(chat, "加入接力") else { check.expect(false, "在不参与列表找到 Chat 账号的加入接力按钮"); return }
        guard applyMembership(true) else { return }
        check.expect(sameRow("第2位", chat) && Driver.visible("3个参与") && Driver.count("加入接力") == 2,
                     "重新加入回到原位，不参与列表不残留该行")
        snap("claude-rejoined-relay")

        select(.claude, "c-a")
        check.visible("编辑规则", "重新加入后可以从详情页编辑队列规则")
        guard let relay = toggle(beside: Driver.hits("动接力").filter { $0.text.contains("参与") }) else {
            check.expect(false, "在用账号的详情页能切换参与状态"); return
        }
        Driver.click(relay)
        guard applyMembership(false) else { return }
        check.expect(!Driver.visible("编辑规则", wait: 0.3) && Driver.visible("参与自动接力"),
                     "移出后保留参与开关，不再跳转到不存在的队列行")
        // Even when Chat and Code are using the same account it has exactly one way back in.
        Fixture.change(&data, "c-b3") { $0["native"] = false }
        Fixture.change(&data, "c-a") { $0["native"] = true }
        state.directory = try! Fixture.decoder.decode(AccountDirectory.self, from: JSONSerialization.data(withJSONObject: data))
        select(.claude)
        check.expect(sameRow(chat, "Chat + Code 在用") && Driver.count("加入接力") == 3,
                     "两端同号时，不参与列表只留一行并标出两端都在用")
    }
    section(82, "自动接力开关：按每个工具的近期用量变速，空闲停转，关掉或遮住窗口后不采样") {
        let bands = RelayPace.Bands(low: 100, high: 500)
        func rate(_ tokens: Int, _ limits: RelayPace.Bands?) -> Double {
            RelayPace(tokens: tokens, activeUntil: 60, bands: limits).rate(at: 59)
        }
        check.expect(rate(0, bands) == 0 && rate(5, nil) == 0.25, "空闲静止，刚开始使用时按常用速度转")
        check.expect(rate(90, bands) == 0.125 && rate(100, bands) == 0.25 && rate(500, bands) == 0.25 && rate(550, bands) == 0.5,
                     "低速、常用、高速分别为 8 秒、4 秒和 2 秒一圈，临界值保持常用")
        check.expect(rate(550, .init(low: 1000, high: 5000)) == 0.125, "同一用量换一份 24 小时历史后进入不同档位")
        check.expect(RelayPace(tokens: 900, activeUntil: 60, bands: bands).rate(at: 60) == 0, "上一笔用量满 60 秒即停转")
        var sweep = RelaySweep()
        sweep.change(to: 0.125, at: 10)
        let start = sweep.position(at: 11)
        let end = sweep.position(at: 12)
        check.expect(abs(end - start - 0.125) < 0.0001, "低速稳定后每秒走八分之一圈")
        sweep.change(to: 0.5, at: 12)
        let changing = sweep.position(at: 12.1)
        check.expect(sweep.position(at: 12) == end && changing > end && changing < end + 0.05, "增速时沿当前位置平滑加速")
        sweep.change(to: 0.25, at: 12.1)
        check.expect(sweep.position(at: 12.1) == changing, "变速过程中再次调整，位置也不跳变")
        sweep.change(to: 0, at: 12.2)
        check.expect(sweep.position(at: 12.2) == sweep.position(at: 80), "空闲时保留位置，恢复后从原处继续")

        let window = main as! KeyWindow
        func activeLaps() -> [Double] {
            window.contentView!.subviewsDeep.flatMap { view in
                (view.layer?.sublayers ?? []).compactMap { layer in
                    (layer.animation(forKey: "lap") as? CAKeyframeAnimation)?.duration
                }
            }
        }
        defer { window.simulatedVisibility = nil; PreviewUsageBackend.observePace(false) }
        window.simulatedVisibility = true
        PreviewUsageBackend.observePace(true)
        Fixture.load("off", into: state)
        select(.codex)
        check.expect(PreviewUsageBackend.paceRequests.isEmpty, "关闭接力时不读取最近用量")
        window.simulatedVisibility = false
        Fixture.load("inuse", into: state)
        select(.claude)
        check.expect(PreviewUsageBackend.paceRequests.isEmpty, "窗口完全被遮住时不读取最近用量")
        window.simulatedVisibility = true
        check.expect(PreviewUsageBackend.paceRequests.last == "claude", "窗口重新可见后读取 Claude 自己的用量")
        let tokens = Int(ProcessInfo.processInfo.environment["RELAY_TOKENS"] ?? "12000") ?? 0
        let expected: Double = tokens < 5000 ? 8 : (tokens > 24000 ? 2 : 4)
        check.expect(activeLaps() == (tokens > 0 ? [expected] : []), "光头按对应周期交给系统播放，空闲时没有动画")
        window.simulatedVisibility = false
        Driver.settle(0.25)
        check.expect(activeLaps().isEmpty, "窗口被遮住后移除动画")
        window.simulatedVisibility = true
        select(.codex)
        check.expect(PreviewUsageBackend.paceRequests.last == "codex", "切到 Codex 后读取 Codex 自己的用量")
        Fixture.load("antigravity", into: state)
        select(.antigravity)
        check.expect(PreviewUsageBackend.paceRequests.last == "antigravity", "Antigravity 使用独立的采样范围")
        check.expect(state.calls.isEmpty, "读取用量不会触发换号或改动接力规则")
    }
    section(83, "手动换到 Code 的队外账号用完后回队，仍不参与接力") {
        main.setContentSize(NSSize(width: 1020, height: 916))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        var data = Fixture.directory("inuse")
        Fixture.config(&data) { config in
            var rules = config["accounts"] as! [[String: Any]]
            let index = rules.firstIndex { $0["id"] as? String == "c-b3" }!
            rules[index]["participate"] = false
            rules[index]["order"] = "reset_only"
            config["accounts"] = rules
        }
        var strategy = data["strategy"] as! [String: Any]
        strategy["manual_code"] = "c-b3"
        data["strategy"] = strategy
        state.directory = try! Fixture.decoder.decode(AccountDirectory.self, from: JSONSerialization.data(withJSONObject: data))
        select(.claude)
        check.expect(Driver.visible("额度用完后换回队列") && Driver.visible("下一个接力账号"), "手动使用队外账号时提示用完后回队")
        // The saved order deliberately retains out-of-queue slots for later rejoining.
        check.expect(state.directory?.rule(for: "c-b3")?.participate == false && state.directory?.relayNext("claude") == "c-a"
                     && state.directory?.rule(for: "c-a")?.participate == true,
                     "仍在队外，下一位来自服务给出的队内账号")
        strategy.removeValue(forKey: "manual_code")
        data["strategy"] = strategy
        state.directory = try! Fixture.decoder.decode(AccountDirectory.self, from: JSONSerialization.data(withJSONObject: data))
        Driver.settle()
        check.expect(!Driver.visible("额度用完后换回队列", wait: 0.25), "仅移出后保留登录的账号不承诺回队")
    }
    section(81, "接力提示条：展开不推挤队列，键盘可查看、退出和提前换，整队见底后清除高亮") {
        main.setContentSize(NSSize(width: 1020, height: 916))
        defer {
            RelayHighlight.shared.previewOpen = false
            main.makeFirstResponder(nil)
            main.setContentSize(NSSize(width: 1020, height: 765))
        }
        Fixture.load("inuse", into: state)
        select(.claude)
        let highlight = RelayHighlight.shared
        guard let title = Driver.hits("下一个接力账号").first,
              let queueY = Driver.hits("动接力队列").first?.rect.midY else {
            check.expect(false, "找到接力提示条与下方的队列标题"); return
        }
        check.expect(Driver.visible("额度降至3%时只换号"), "默认提示使用当前账号的真实见底规则")
        main.recalculateKeyViewLoop()
        Driver.settle(0.25)
        guard let strip = main.contentView?.superview?.subviewsDeep.first(where: { view in
            view.canBecomeKeyView && view.convert(view.bounds, to: nil).contains(title.center) && abs(view.bounds.height - 62) < 1
        }) else { check.expect(false, "接力提示条在 Tab 顺序中"); return }
        // Use AppKit's key loop. Other buttons can be skipped when Keyboard Navigation is off.
        main.makeFirstResponder(strip.previousValidKeyView)
        main.selectNextKeyView(nil)
        Driver.settle(0.15)
        let focused = highlight.open == "c-a"
        check.expect(focused && Driver.visible("提前换"), "Tab 聚焦跳过悬停等待，高亮服务指定的接力账号")
        check.expect(Driver.hits("动接力队列").first.map { abs($0.rect.midY - queueY) < 2 } == true, "展开前后队列标题位置不变")
        main.recalculateKeyViewLoop()
        main.selectNextKeyView(nil)
        Driver.settle(0.3)
        let advanceButton = main.firstResponder
        state.calls.removeAll()
        let space = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                     windowNumber: main.windowNumber, context: nil, characters: " ", charactersIgnoringModifiers: " ",
                                     isARepeat: false, keyCode: 49)!
        main.sendEvent(space)
        Driver.settle(0.4)
        let calls = state.calls.filter { $0.hasPrefix("accounts.activate ") }
        check.expect(calls.count == 1 && calls[0].contains("\"c-a\""), "再按 Tab 后空格只触发一次「提前换」")
        Driver.escape(main)
        check.expect(highlight.open == nil && !Driver.visible("提前换", wait: 0.25), "Esc 关闭接力详情并清除高亮")
        check.expect(main.firstResponder !== strip && main.firstResponder !== advanceButton, "Esc 释放提示条和提前换按钮的键盘焦点")
        main.makeFirstResponder(strip)
        Driver.settle(0.3)
        check.expect(highlight.open == "c-a", "退出后可再次聚焦接力提示条")
        let blank = NSPoint(x: strip.convert(strip.bounds, to: nil).midX, y: queueY - 2)
        Driver.click(main, blank, throughApp: true)
        check.expect(highlight.open == nil && main.firstResponder !== strip, "点击队列标题旁的空白处收起键盘打开的详情")
        state.calls.removeAll()
        highlight.previewOpen = true
        Driver.settle(0.2)
        let passed = highlight.open == nil
        highlight.previewOpen = false
        Driver.settle(0.4)
        let cancelled = highlight.open == nil
        check.expect(passed && cancelled, "鼠标划过不会展开，移开后也不会补弹详情")
        highlight.previewOpen = true
        Driver.click(main, title.center, settle: 0.15)
        let clicked = highlight.open == "c-a"
        check.expect(clicked && check.lastCall("accounts.activate") == nil, "点击摘要立即查看详情，不换号")
        highlight.previewOpen = false
        Driver.settle(0.4)
        check.expect(highlight.open == nil && main.firstResponder !== strip, "点击摘要后移开自动收起，不留焦点框")
        highlight.previewOpen = true
        Driver.settle(0.15)
        let waiting = highlight.open == nil
        check.expect(waiting, "鼠标刚进入时保留摘要，不提前高亮队列")
        Driver.settle(0.27)
        let revealed = highlight.open == "c-a"
        check.expect(revealed, "持续悬停 300 毫秒后展示详情")
        check.expect(highlight.open == "c-a", "重新悬停能展开详情")
        highlight.previewOpen = false
        Driver.settle(0.1)
        highlight.previewOpen = true
        Driver.settle(0.15)
        check.expect(highlight.open == "c-a" && Driver.visible("提前换"), "快速移出再移入不会误收起")
        Driver.click(main, title.center, settle: 0.1)
        highlight.previewOpen = false
        Driver.settle(0.4)
        check.expect(highlight.open == nil && main.firstResponder !== strip && !Driver.visible("提前换", wait: 0.25),
                     "点击详情背景后移开也能收起，不留焦点框")
        highlight.previewOpen = true
        check.expect(highlight.open == "c-a", "停留后才高亮原目标")
        publish("inuse") { $0["next_claude"] = "c-b2" }
        check.expect(highlight.open == "c-b2", "悬停中服务改变目标，高亮同步移动")
        Fixture.load("inusenone", into: state)
        check.expect(highlight.open == nil && Driver.visible("暂无账号可接力"), "整队见底替换提示条，旧账号不再高亮")
        check.expect(Driver.hits("动接力队列").first.map { abs($0.rect.midY - queueY) < 2 } == true, "见底提示和正常提示等高")
        var noSpare = Fixture.directory("inusenone")
        Fixture.change(&noSpare, "c-lab") { $0["state"] = "reauth" }
        state.directory = try! Fixture.decoder.decode(AccountDirectory.self, from: JSONSerialization.data(withJSONObject: noSpare))
        Driver.settle()
        check.expect(Driver.visible("最早回满") && Driver.hits("手动换上", .exact).isEmpty, "没有可用的队列外账号时只显示回满提示")

        // A hidden detail face must not widen the entire page when either email is long.
        main.setContentSize(NSSize(width: 833, height: 916))
        var longNames = Fixture.directory("inuse")
        for id in ["c-a", "c-b3"] {
            let email = "long-account-name-for-\(id)@example.invalid"
            Fixture.change(&longNames, id) { $0["label"] = email; $0["identity"] = email }
        }
        highlight.previewOpen = false
        state.directory = try! Fixture.decoder.decode(AccountDirectory.self, from: JSONSerialization.data(withJSONObject: longNames))
        Driver.settle()
        check.expect(Driver.visible("添加账号") && Driver.visible("下一个接力账号"), "最窄窗口的长邮箱不会把右侧操作推出屏幕")
        highlight.previewOpen = true
        check.expect(highlight.open != nil, "窄窗口也能悬停展开")
        check.expect(Driver.visible("添加账号") && Driver.visible("提前换"), "窄窗口展开详情后，页头和提前换仍完整可见")
    }

    section(80, "额度配色：只弱化见底窗口，周额度用完才弱化整行，整队状态以服务为准") {
        check.expect(QuotaTint(0).low && !QuotaTint(1).low, "没有启用见底线时，只有用完的额度显示灰色")
        check.expect(QuotaTint(3, below: 3).low && !QuotaTint(4, below: 3).low, "见底线包含临界值，另一栏不受影响")
        Fixture.load("inuse", into: state)
        let available = state.directory!
        check.expect(available.accounts.first { $0.id == "c-b4" }?.mutedWeek == true && !available.relayDepleted("claude"),
                     "单个账号周额度用完，仍有其他账号能接力")
        Fixture.load("inusenone", into: state)
        let allLow = state.directory!
        check.expect(allLow.current("claude")?.mutedWeek == false && allLow.relayDepleted("claude"),
                     "整队见底时，5 小时见底的账号仍有正常的 7 天额度")
        Fixture.load("creditsSpent", into: state)
        let account = state.directory!.current("codex")!
        check.expect(account.weekSpent != nil && account.prominentCredits != nil && !account.mutedWeek,
                     "Codex 套餐已用完、仍有可用积分时保留账号强调色")
    }
    section(84, "Claude 紧凑队列：周额度达到账号的见底线就只显示回满时间") {
        func week(_ remaining: Int) -> AccountQuota {
            AccountQuota(label: "7 天窗口", usedPercent: Double(100 - remaining), resetsAt: nil, resetsAtIso: nil,
                         scope: nil, kind: nil, expires: nil)
        }
        let five = AccountQuota(label: "5 小时窗口", usedPercent: 100, resetsAt: nil, resetsAtIso: nil, scope: nil, kind: nil, expires: nil)
        let fable = AccountQuota(label: "7 天窗口", usedPercent: 100, resetsAt: nil, resetsAtIso: nil, scope: "Fable", kind: "model", expires: nil)
        check.expect([five, week(6), fable].weekAtFloor(5) == nil, "只有 5 小时和 Fable 见底时仍显示各栏")
        check.expect([week(5), five].weekAtFloor(5) == week(5) && [five, week(4)].weekAtFloor(5) == week(4),
                     "周额度剩余等于或低于 5% 时取周窗口，不依赖窗口顺序")
        check.expect([week(1)].weekAtFloor(0) == nil && [week(0)].weekAtFloor(0) == week(0)
                     && [week(1)].weekAtFloor(nil) == nil, "见底线为 0% 或未启用时不提前收起")

        Fixture.load("inusenone", into: state)
        let directory = state.directory!
        let entry = ClaudeEntry.all(directory, use: .both).first { $0.id == "c-b1" }!
        let rule = directory.rule(for: entry.id)!
        let row = ClaudeRelayRow(entry: entry, kind: .queue(rank: 4, movable: true), use: .both, directory: directory,
                                 present: { _ in }, switchTo: { _ in }, rule: rule, editing: .constant(false))
        let window = open(row.padding(8), size: NSSize(width: 880, height: 106))
        defer { window.orderOut(nil) }
        let text = Driver.normalize(Driver.read(window).map(\.text).joined())
        check.expect(text.contains("周额度") && text.contains("回满") && !text.contains("5小时") && !text.contains("fable")
                     && !text.contains("自动跳过"), "周额度剩 1%、见底线 3% 时，额度栏只显示周额度回满时间")
        check.expect(entry.cli?.weekSpent == nil && entry.cli?.mutedWeek == false, "周额度还有余额，保留账号原有配色")
    }
    section(88, "刷新按钮和额度限流（12-24）：右上角刷新按工具去查每个号；被限流的号在卡片、菜单里写多久后重试，不能再点；详情页的刷新只查这一个号") {
        // Growing keeps the top edge: put the lower left corner back, or it runs off a small display.
        let corner = main.frame.origin
        main.setContentSize(NSSize(width: 1020, height: 980))
        main.setFrameOrigin(corner)
        defer {
            main.setContentSize(NSSize(width: 1020, height: 765))
            main.setFrameOrigin(corner)
        }
        Fixture.load("inuse", into: state)
        select(.claude)
        state.calls.removeAll()
        // The pill reads how old the numbers are.
        if let pill = Driver.hits("分钟前").first ?? Driver.hits("刚刚").first { Driver.click(pill.window, pill.center) }
        for _ in 0..<10 where state.calls.isEmpty { Driver.settle(0.2) }
        check.expect(state.calls.contains("accounts.quota claude"), "Claude 页右上角刷新查 Claude 的号")
        if !state.calls.contains("accounts.quota claude") { print("    发出：\(state.calls)；可见：\(Driver.text().joined(separator: " | ").prefix(500))") }

        var data = Fixture.directory("inuse")
        let until = Date.now.timeIntervalSince1970 + 9 * 60 + 40
        data["accounts"] = (data["accounts"] as! [[String: Any]]).map { row in
            guard row["id"] as? String == "c-b2", var usage = row["usage"] as? [String: Any] else { return row }
            usage["state"] = "rate_limited"
            usage["limited_until"] = until
            var row = row
            row["usage"] = usage
            return row
        }
        state.directory = try! Fixture.decoder.decode(AccountDirectory.self, from: JSONSerialization.data(withJSONObject: data))
        Driver.settle(0.4)
        context("beta-2", choose: nil)
        let items = Driver.lastMenu
        check.expect(items.contains { $0.title == "查询被限流，9 分钟后重试" && !$0.enabled } && !items.contains { $0.title == "查询额度" },
                     "菜单里「查询额度」换成多久后重试，点不了")
        if !items.contains(where: { $0.title.contains("限流") }) { print("    菜单：\(items.map(\.title))") }
        AppNavigation.shared.claudeDetail = "c-b2"
        Driver.settle(0.6)
        check.visible("9分钟后重试", "详情页卡片写查询被限流、多久后重试")
        // Model responses keep the numbers going meanwhile: the reason stays, and a card has to wait.
        data["accounts"] = (data["accounts"] as! [[String: Any]]).map { row in
            guard row["id"] as? String == "c-b2", var usage = row["usage"] as? [String: Any] else { return row }
            usage["state"] = "ready"
            var row = row
            row["usage"] = usage
            return row
        }
        state.directory = try! Fixture.decoder.decode(AccountDirectory.self, from: JSONSerialization.data(withJSONObject: data))
        Driver.settle(0.4)
        check.visible("9分钟后重试", "额度靠模型回复更新时，仍写查询被限流")
        let limited = state.directory!.accounts.first { $0.id == "c-b2" }!
        check.expect(limited.nextReset != nil && state.directory!.resetBlocked(limited, busy: false), "查询被限流时不能用重置卡")
        AppNavigation.shared.claudeDetail = "c-b1"
        Driver.settle(0.6)
        state.calls.removeAll()
        if let pill = Driver.hits("分钟前").first ?? Driver.hits("刚刚").first { Driver.click(pill.window, pill.center) }
        for _ in 0..<10 where state.calls.isEmpty { Driver.settle(0.2) }
        check.expect(state.calls == ["accounts.quota c-b1"], "详情页的刷新只查这一个号")
        if state.calls != ["accounts.quota c-b1"] { print("    发出：\(state.calls)") }
        AppNavigation.shared.claudeDetail = nil
    }
    section(89, "额度查询连不上（12-24）：接口回 403 时写「网络连接失败」和多久后重试；刚重启没有旧数字也一样，有旧数字就留着；仍可点「查询额度」") {
        @MainActor func refused(keeping windows: Bool, again: Double) {
            var data = Fixture.directory("inuse")
            data["accounts"] = (data["accounts"] as! [[String: Any]]).map { row in
                guard row["provider"] as? String == "claude", var usage = row["usage"] as? [String: Any] else { return row }
                usage["state"] = "forbidden"
                usage["retry_at"] = Date.now.timeIntervalSince1970 + again
                if !windows { usage["windows"] = [] as [Any] }
                var row = row
                row["usage"] = usage
                return row
            }
            state.directory = try! Fixture.decoder.decode(AccountDirectory.self, from: JSONSerialization.data(withJSONObject: data))
            Driver.settle(0.4)
        }
        Fixture.load("inuse", into: state)
        select(.claude)
        refused(keeping: false, again: 28)
        let panel = open(MenuBarPanel(openWindow: {}), size: NSSize(width: 306, height: 777))
        check.expect(Driver.visible("网络连接失败") && !Driver.hits("网络连接失败").contains { $0.window == panel && $0.text.contains("后") },
                     "菜单栏面板只写网络连接失败，不会被截断")
        panel.orderOut(nil)
        let corner = main.frame.origin
        main.setContentSize(NSSize(width: 1020, height: 980))
        main.setFrameOrigin(corner)
        defer {
            main.setContentSize(NSSize(width: 1020, height: 765))
            main.setFrameOrigin(corner)
        }
        refused(keeping: false, again: 28)
        check.visible("网络连接失败，30秒后重试", "刚重启、没有旧数字：写网络连接失败、多久后重试")
        check.expect(!Driver.visible("暂不可查", wait: 0.3), "不再写「额度暂不可查」")
        context("beta-4", choose: nil)
        check.expect(Driver.lastMenu.contains { $0.title == "查询额度" && $0.enabled }, "菜单里「查询额度」仍可点")
        AppNavigation.shared.claudeDetail = "c-b1"
        Driver.settle(0.6)
        refused(keeping: true, again: 130)
        check.visible("网络连接失败，2分钟后重试", "超过一分钟写分钟")
        check.visible("74%", "有旧数字就留着")
        AppNavigation.shared.claudeDetail = nil
    }
    section(79, "接力队列动效：原地展开、中途收起、切换排列和缩放窗口都不改变接力规则") {
        main.setContentSize(NSSize(width: 1020, height: 1300))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("inuse", into: state)
        select(.claude)
        // The disclosure is the rightmost compact control, just beyond the switch menu.
        // On the open card it sits immediately to the left of the account menu.
        guard let fold = Driver.controls(beside: "beta-2", size: 23).last,
              let original = Driver.hits("beta-1").last?.rect.midY else {
            check.expect(false, "找到队列的展开按钮和下一行"); return
        }
        Driver.click(main, fold.point)
        guard let close = Driver.controls(beside: "beta-2", size: 26).first else {
            check.expect(false, "找到卡片的收起按钮"); return
        }
        check.expect(Driver.hits("beta-1").last.map { $0.rect.midY < original - 60 } == true,
                     "单行展开为卡片，下一行向下让位")
        Driver.click(main, close.point)
        Driver.click(main, fold.point, settle: 0.15)
        Driver.click(main, close.point)
        check.expect(Driver.hits("beta-1").last.map { abs($0.rect.midY - original) < 3 } == true,
                     "展开中可以直接收起，下一行回到原位")
        Driver.press("展开", .exact)
        check.expect(Driver.hits("beta-2").last.map { $0.rect.minX > main.frame.width / 2 } == true,
                     "展开后备用账号分两列排列")
        main.setContentSize(NSSize(width: 833, height: 1450))
        Driver.settle()
        check.expect(Driver.hits("beta-2").last.map { $0.rect.minX < main.frame.width / 2 } == true,
                     "窗口变窄时卡片直接排回一列")
        Driver.press("紧凑", .exact)
        // Narrow rows stack their name above the quota. Compare the original layout at its original size.
        main.setContentSize(NSSize(width: 1020, height: 1300))
        Driver.settle()
        check.expect(sameRow("第3位", "beta-2") && Driver.count("beta-2") == 1,
                     "回到紧凑队列，账号不重复，顺序不变")
        check.expect(state.calls.isEmpty && AppNavigation.shared.claudeDetail == nil,
                     "切换显示方式不换号、不改规则、不打开详情")
    }
    section(70, "Antigravity 个人云端（12-09）：没同步的号右键有「同步到云端…」，确认框写明云端只保存、收不回，确认后发带 confirm 的 cloud_put；同步过的号「移除」换成「从认证中心移除…」，确认框写明别的 Mac 也会删掉自己的这份，确认后发 cloud_remove") {
        main.setContentSize(NSSize(width: 1020, height: 1500))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        @MainActor func pressInSheet(_ title: String) {
            if let sheet = main.attachedSheet, let button = Driver.hits(title, .exact).first(where: { $0.window == sheet }) {
                Driver.click(button.window, button.center)
            } else {
                check.expect(false, "确认框里有「\(title)」")
            }
        }
        Fixture.load("agcloud", into: state)
        select(.antigravity)
        context("sol@example.com", choose: nil)
        let plain = Driver.lastMenu.map(\.title)
        check.expect(plain.contains("同步到云端…") && plain.contains("从 AuthBaton 移除…") && !plain.contains("从认证中心移除…"),
                     "没同步的号：右键有「同步到云端…」和「从 AuthBaton 移除…」")
        context("orbit@example.com", choose: nil)
        let synced = Driver.lastMenu.map(\.title)
        check.expect(!synced.contains("同步到云端…") && synced.contains("从认证中心移除…") && !synced.contains("从 AuthBaton 移除…"),
                     "同步过的号：没有「同步到云端…」，移除只有「从认证中心移除…」")
        state.calls.removeAll()
        context("sol@example.com", choose: "同步到云端…")
        check.visible("云端只保存", "同步前写明云端只保存、不续期")
        check.visible("收不回", "同步前写明加上它的 Mac 收不回")
        check.expect(check.lastCall("accounts.antigravity") == nil, "确认前什么都不发")
        pressInSheet("同步到云端")
        for _ in 0..<10 where check.lastCall("accounts.antigravity") == nil { Driver.settle(0.2) }
        let put = check.lastCall("accounts.antigravity") ?? ""
        if put.isEmpty { print("    calls:", state.calls.suffix(5), "sheet:", main.attachedSheet != nil) }
        check.expect(put.contains("\"antigravity_action\":\"cloud_put\"") && put.contains("\"ag-sol\"") && put.contains("\"confirm\":true"),
                     "确认后发 cloud_put，带账号和 confirm")
        for _ in 0..<3 where main.attachedSheet != nil { Driver.escape(main.attachedSheet!) }
        state.calls.removeAll()
        context("orbit@example.com", choose: "从认证中心移除…")
        check.visible("也会删掉自己的这份", "移除前写明别的 Mac 也会删掉自己的这份")
        check.expect(check.lastCall("accounts.antigravity") == nil, "确认前什么都不发")
        pressInSheet("从认证中心移除")
        for _ in 0..<10 where check.lastCall("accounts.antigravity") == nil { Driver.settle(0.2) }
        let removed = check.lastCall("accounts.antigravity") ?? ""
        check.expect(removed.contains("\"antigravity_action\":\"cloud_remove\"") && removed.contains("\"ag-orbit\"") && removed.contains("\"confirm\":true"),
                     "确认后发 cloud_remove，带账号和 confirm")
        for _ in 0..<3 where main.attachedSheet != nil { Driver.escape(main.attachedSheet!) }
    }
    section(72, "Antigravity 查额度、换号要等几秒（12-09）：刷新时右上角按钮转圈写「刷新中」，在用卡片写「正在查询…」；换号时页头一条写正在换到哪个号，目标行的「换上」换成「正在换…」；换好后 10 分钟内提示窗口里的账号最多 10 分钟后更新、按 ⌘R 立即刷新") {
        main.setContentSize(NSSize(width: 1400, height: 1700))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("agrefreshing", into: state)
        select(.antigravity)
        check.visible("刷新中", "刷新时右上角写「刷新中」")
        check.visible("正在查询", "在用卡片写「正在查询…」")
        Fixture.load("agswitching", into: state)
        select(.antigravity)
        check.visible("正在把桌面换到", "页头写正在换到哪个号")
        check.visible("正在换", "目标行的「换上」换成「正在换…」")
        Fixture.load("agswitched", into: state)
        select(.antigravity)
        // OCR drops characters of 窗口里显示的账号 now and then.
        check.visible("分钟后更新", "换好后提示窗口里的账号最多 10 分钟后更新")
        state.calls.removeAll()
        Driver.press("知道了", .exact)
        check.expect(check.lastCall("accounts.antigravity")?.contains("\"antigravity_action\":\"dismiss\"") == true, "「知道了」发 dismiss")
        Fixture.load("antigravity", into: state)
        select(.antigravity)
        check.expect(!Driver.visible("分钟后更新", wait: 0.5), "换号超过 10 分钟就不再提示")
    }
    section(71, "外部来源的 Antigravity 号（12-09）：Antigravity 页有「外部账号」组，只看的号显示来源读的额度、领不到登录的写原因、本机已有的合并；选「可用重置卡」发带账号键的 set_mode；队列里的外部号降到只看先写明移出队列、删掉本机这份；移除桌面在用的号写明会退出登录") {
        main.setContentSize(NSSize(width: 1400, height: 1700))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("agexternal", into: state)
        select(.antigravity)
        check.visible("外部账号", "Antigravity 页有外部账号组")
        check.visible("rio@example.com", "只看的号列在组里")
        check.visible("没能领到登录", "领不到登录的号写明原因")
        check.visible("已合并1个本机已有账号", "本机已有的号合并到组底")
        check.expect(pressRow("vega@example.com", "换上", .exact), "可换上本机的外部号在队列里有「换上」")
        for _ in 0..<10 where main.attachedSheet == nil { Driver.settle(0.2) }
        check.expect(main.attachedSheet != nil, "点「换上」打开换号确认")
        for _ in 0..<3 where main.attachedSheet != nil { Driver.escape(main.attachedSheet!) }
        state.calls.removeAll()
        if let name = Driver.hits("rio@example.com").first {
            Driver.click(name.window, NSPoint(x: name.rect.minX + 16, y: name.rect.midY - 20))
        } else {
            check.expect(false, "找到 rio 的「只看」胶囊")
        }
        check.visible("整份登录存到这台", "浮层写明「可用重置卡」起会把整份登录存到本机")
        Driver.press("可用重置卡", .exact)
        let mode = check.lastCall("accounts.external") ?? ""
        check.expect(mode.contains("\"external_action\":\"set_mode\"") && mode.contains("\"id\":\"src-lab:ref-rio\"") && mode.contains("\"mode\":\"reset\""),
                     "选「可用重置卡」发 set_mode，带账号键")
        closePopovers()
        state.calls.removeAll()
        // OCR misreads the small tag beside vega's rule; it sits under the name, right of the rule.
        if let anchor = Driver.hits("vega@example.com").first {
            Driver.click(anchor.window, NSPoint(x: anchor.rect.minX + 113, y: anchor.rect.midY - 22))
        }
        check.visible("本机可用操作", "队列里的外部号规则旁有来源签，点开是档位浮层")
        Driver.press("只看", .prefix)
        check.visible("移出自动接力", "降到只看先在浮层写明会移出队列")
        check.visible("存的这份登录", "降到只看先在浮层写明删掉本机这份")
        check.expect(check.lastCall("accounts.external") == nil, "确认前不发")
        Driver.press("移出并降档", .exact)
        let down = check.lastCall("accounts.external") ?? ""
        check.expect(down.contains("\"id\":\"ag-vega\"") && down.contains("\"mode\":\"view\"") && down.contains("\"confirm\":true"), "确认后带 confirm 发送")
        closePopovers()
        Driver.settle(0.3)
        context("nova@example.com", choose: nil)
        let menu = Driver.lastMenu.map(\.title)
        check.expect(menu.contains("从 AuthBaton 移除…"), "桌面在用的号右键也能移除（\(menu)）")
        context("nova@example.com", choose: "从 AuthBaton 移除…")
        for _ in 0..<10 where main.attachedSheet == nil { Driver.settle(0.2) }
        check.visible("退出登录", "移除桌面在用的号写明桌面会退出登录")
        for _ in 0..<3 where main.attachedSheet != nil { Driver.escape(main.attachedSheet!) }
        print("  → 菜单栏")
        main.orderOut(nil)
        let panel = open(MenuBarPanel(openWindow: {}), size: NSSize(width: 306, height: 1000))
        check.expect(Driver.visible("换Antigravity账号") && Driver.visible("vega@example.com"), "菜单栏列出可换上本机的外部号 vega")
        check.expect(Driver.visible("lab-center"), "和 Codex / Claude 的一样，外部号名字下面带来源签")
        check.expect(!Driver.visible("sol@example.com", wait: 0.4), "「可用重置卡」的 sol 换不上，菜单栏不列")
        panel.orderOut(nil)
        main.orderFrontRegardless()
    }
    section(69, "用量页（12-09）：范围「全部」不带起点、按月画；点账号行只看这个账号；按模型里没价格的「补价格」打开价格表，填了点完成才发 pricing_update") {
        main.setContentSize(NSSize(width: 1020, height: 1300))
        defer { main.setContentSize(NSSize(width: 1020, height: 765)) }
        Fixture.load("antigravity", into: state)
        let usage = UsageStore.shared
        usage.tab = .accounts
        usage.range = .week
        usage.account = nil
        PreviewUsageBackend.reset()
        select(.usage)
        Driver.settle(0.6)
        check.visible("每天花费", "用量页有每天花费的柱状图")
        check.expect(PreviewUsageBackend.last("dashboard")?.start != nil && PreviewUsageBackend.last("dashboard")?.previousStart != nil,
                     "默认 7 天：带起点，也比上 7 天")
        let alls = Driver.hits("全部", .exact).sorted { $0.rect.midX < $1.rect.midX }
        if alls.count >= 2, let range = alls.last { Driver.click(range.window, range.center) } else { check.expect(false, "找到范围里的「全部」") }
        Driver.settle(0.6)
        check.expect(PreviewUsageBackend.last("dashboard").map { $0.start == nil && $0.previousStart == nil } == true, "「全部」不带起点、不比上一段")
        check.visible("每月", "全部跨过两个月时按月画")
        PreviewUsageBackend.reset()
        Driver.press("lab team")
        Driver.settle(0.6)
        check.expect(PreviewUsageBackend.last("dashboard")?.account == "synthetic-team", "点账号行只看这个账号")
        check.expect(Driver.count("lab team") >= 2, "筛选条和大数字上写着这个账号")
        usage.account = nil
        usage.range = .week
        Driver.settle(0.6)
        Driver.press("按模型", .exact)
        PreviewUsageBackend.reset()
        // OCR reads the right end of this table upside down now and then; 补价格 sits at the start of its last column.
        if Driver.visible("补价格", wait: 0.5) {
            Driver.press("补价格")
        } else if let row = Driver.hits("codex-auto-review").first {
            Driver.click(row.window, NSPoint(x: row.window.frame.width - 16 - 18 - 92 + 18, y: row.center.y))
        } else {
            check.expect(false, "找到 codex-auto-review 这一行")
        }
        check.visible("每百万", "补价格打开价格表")
        check.expect(PreviewUsageBackend.last("pricing_update") == nil, "打开价格表不发改价")
        Driver.enter("1.5")
        Driver.press("完成", .exact)
        for _ in 0..<10 where PreviewUsageBackend.last("pricing_update") == nil { Driver.settle(0.2) }
        let entry = PreviewUsageBackend.last("pricing_update")?.entry
        check.expect(entry?.modelId == "codex-auto-review" && entry?.inputCostPerMillion == "1.5" && entry?.outputCostPerMillion == "0",
                     "完成后发 codex-auto-review 的价格，没填的写 0")
        check.expect(PreviewUsageBackend.last("dashboard") != nil, "改价后重新读用量")
        // 请求 and Tokens are counted: their gridlines are whole numbers, so no two read the same (1 or 2 at most) and none is rounded (10).
        let counted = [1.0, 2, 10].map { UsageChart.Scale(max: $0, whole: true).ticks }
        check.expect(counted == [[0, 1], [0, 1, 2], [0, 5, 10]], "请求最多 1、2、10 次时纵轴刻度都是整数、不重复（\(counted)）")
        check.expect(UsageChart.Scale(max: 1).ticks == [0, 0.25, 0.5, 0.75, 1], "花费的刻度照旧可以是小数")
        // An import that ends while someone reads a later page of 请求明细 leaves them on that page.
        usage.tab = .logs
        usage.logPage = 2
        Driver.settle(0.6)
        PreviewUsageBackend.reset()
        usage.requestSync()
        for _ in 0..<15 where PreviewUsageBackend.last("dashboard") == nil { Driver.settle(0.2) }
        Driver.settle(0.6)
        check.expect(PreviewUsageBackend.last("dashboard") != nil && usage.logPage == 2 && usage.logs?.page == 2,
                     "读进新记录后请求明细留在原来那一页（第 \(usage.logPage + 1) 页）")
        usage.logPage = 0
        usage.tab = .accounts
    }
    main.orderOut(nil)
    UserDefaults.standard.removeObject(forKey: "dismissedExpiryReminders")
    print(check.failures.isEmpty ? "全部通过" : "失败 \(check.failures.count) 项：\(check.failures)")
    return check.failures.count
}

@MainActor enum ClaudeLogin {
    static let link = "https://claude.com/cai/oauth/authorize?code=true&redirect_uri=http%3A%2F%2Flocalhost%3A54545%2Fcallback&state=synthetic"
    // Adding a Claude account, waiting for the browser.
    static func waiting(_ state: ServiceController) {
        state.login = LoginAttempt(attemptId: "synthetic-claude-login", provider: "claude", phase: "waiting",
                                   message: "在浏览器里登录这个 Claude 账号，登录完会自动回到这里。",
                                   verificationUrl: "https://claude.com/cai/oauth/authorize?code=true&state=synthetic-manual",
                                   userCode: nil, browserUrl: link)
        state.loginTarget = LoginTarget(accountID: nil, cloudAccountID: nil)
    }
}

// MARK: Main-thread cost
// perf [directory.json] [rounds]: how long the main thread stays busy after each sidebar switch and after
// each service poll, per page. Busy time is what the run loop spends between waking and sleeping again, so
// it covers body evaluation, layout, drawing and the Core Animation commit. With a directory saved from
// the running service the numbers are for that Mac's own accounts; nothing is sent back to the service.
@MainActor enum Perf {
    static var wake = 0.0
    static var busy: [Double] = []

    static func watch() {
        let start = CFRunLoopObserverCreateWithHandler(nil, CFRunLoopActivity.entry.rawValue | CFRunLoopActivity.afterWaiting.rawValue, true, -.max) { _, _ in
            MainActor.assumeIsolated { wake = CACurrentMediaTime() }
        }
        let end = CFRunLoopObserverCreateWithHandler(nil, CFRunLoopActivity.beforeWaiting.rawValue | CFRunLoopActivity.exit.rawValue, true, .max) { _, _ in
            MainActor.assumeIsolated {
                if wake > 0 { busy.append((CACurrentMediaTime() - wake) * 1000) }
                wake = 0
            }
        }
        CFRunLoopAddObserver(CFRunLoopGetMain(), start, .commonModes)
        CFRunLoopAddObserver(CFRunLoopGetMain(), end, .commonModes)
    }

    // Runs `change`, then lets the run loop work for `window` seconds: (longest single block, total), in ms.
    static func cost(_ window: Double = 0.35, _ change: () -> Void) -> (longest: Double, total: Double) {
        busy = []
        let began = CACurrentMediaTime()
        change()
        let own = (CACurrentMediaTime() - began) * 1000
        RunLoop.current.run(until: Date(timeIntervalSinceNow: window))
        // The change itself runs before the loop wakes; it belongs to the first block.
        let blocks = busy.isEmpty ? [own] : [busy[0] + own] + busy.dropFirst()
        return (blocks.max() ?? 0, blocks.reduce(0, +))
    }

    static func median(_ values: [Double]) -> Double { values.sorted()[values.count / 2] }

    static func run(_ live: String?, rounds: Int) -> Int {
        let state = ServiceController.shared
        if let live {
            state.directory = try! Fixture.decoder.decode(AccountDirectory.self, from: Data(contentsOf: URL(fileURLWithPath: live)))
            state.snapshot = try! Fixture.decoder.decode(Snapshot.self, from: Data(Fixture.snapshot.utf8))
        } else {
            Fixture.load("full", into: state)
        }
        var pages: [(String, Page)] = [("账号", .accounts), ("Codex", .codex), ("Claude", .claude),
                                      ("客户端与服务", .clients), ("个人云端", .cloud), ("网络", .network)]
        // PERF_ONLY=Claude,网络 keeps the run to those pages, for sampling one of them.
        if let only = ProcessInfo.processInfo.environment["PERF_ONLY"]?.split(separator: ",").map(String.init) {
            pages = pages.filter { only.contains($0.0) }
        }
        AppNavigation.shared.show(.clients)
        let (window, _) = makeWindow(DashboardView(), size: NSSize(width: 1020, height: 660))
        window.orderFrontRegardless()
        watch()
        Driver.settle(1)
        var first: [String: Double] = [:], again: [String: [Double]] = [:], total: [String: [Double]] = [:], poll: [String: [Double]] = [:]
        for round in 0...rounds {
            for (name, page) in pages {
                let switched = cost { AppNavigation.shared.show(page) }
                if round == 0 { first[name] = switched.longest } else { again[name, default: []].append(switched.longest); total[name, default: []].append(switched.total) }
                // What the 2-second poll does: the same directory, published again.
                let polled = cost(0.15) { state.directory = state.directory }
                if round > 0 { poll[name, default: []].append(polled.total) }
            }
        }
        let idle = (0..<5).map { _ in cost(0.15) {}.total }
        print("页面            首次切入  再次切入(中位/最大)  切入总计  一次轮询")
        for (name, _) in pages {
            let a = again[name]!, t = total[name]!, p = poll[name]!
            print(name.padding(toLength: 10, withPad: "　", startingAt: 0),
                  String(format: "%7.1f  %8.1f /%6.1f  %8.1f  %8.1f", first[name]!, median(a), a.max()!, median(t), median(p)))
        }
        print(String(format: "空转（什么都不做）%.1f ms；单位 ms，%d 轮", median(idle), rounds))
        window.orderOut(nil)
        return 0
    }
}


// MARK: 用量 (v0.45)

// Synthetic usage, shaped like usage-service's answers: three tools over the last year, a few accounts of the fixture,
// one model without a price. The tool and account filters narrow it the way the binary would.
struct PreviewUsageBackend: UsageBackend {
    static let accounts: [(id: String, app: String, share: Double)] = [
        ("synthetic-claude", "claude", 0.62), ("synthetic-team", "codex", 0.55), ("synthetic-nova", "codex", 0.3),
        ("ag-vega", "agy", 1.0), ("_session", "claude", 0.38), ("_codex_session", "codex", 0.15)]
    static let models: [(String, String, Int, Double)] = [
        ("claude-opus-5-5", "claude", 4_500, 0.46), ("gpt-6.2-sol", "codex", 1_380, 0.62), ("claude-fable-5-2", "claude", 2_040, 0.41),
        ("gemini-4-neon", "agy", 96, 1.0), ("gpt-6.1-terra", "codex", 116, 0.38), ("claude-haiku-5-5", "claude", 116, 0.13),
        ("codex-auto-review", "codex", 7, 0)]
    // The last seven days, oldest first; earlier days follow a pattern with quiet weekends and some days off.
    static let week: [String: [Double]] = ["codex": [26.1, 33.5, 30.1, 11.6, 6.4, 88.4, 95.6],
                                           "claude": [52.4, 73.6, 66.2, 18.3, 9.7, 205.3, 230.0],
                                           "agy": [0, 2.8, 3.1, 0, 0, 15.1, 6.0]]
    static var empty: Bool { ProcessInfo.processInfo.environment["USAGE"] == "empty" }
    // What the page asked, for the interaction checks.
    nonisolated(unsafe) static var requests: [UsageRequest] = []
    static let lock = NSLock()
    static func last(_ op: String) -> UsageRequest? { lock.withLock { requests.last { $0.op == op } } }
    static func reset() { lock.withLock { requests.removeAll() } }

    static func cost(_ app: String, daysAgo: Int) -> Double {
        if empty { return 0 }
        if daysAgo < 7 { return week[app]![6 - daysAgo] }
        let wave = (sin(Double(daysAgo) * 0.37) + 1.2) * (app == "claude" ? 60 : app == "codex" ? 30 : 3)
        let quiet = daysAgo % 7 == 2 || daysAgo % 7 == 3 ? 0.25 : 1
        let growth = max(0, 1 - Double(daysAgo) / 330)
        return daysAgo % 11 == 5 ? 0 : (wave * quiet * growth * 100).rounded() / 100
    }

    func query(_ request: UsageRequest) async throws -> Data {
        Self.lock.withLock { Self.requests.append(request) }
        // USAGE_DB=<usage.sqlite3> USAGE_BIN=<usage-service> reads a real database instead (account names stay the fixture's).
        let environment = ProcessInfo.processInfo.environment
        if let database = environment["USAGE_DB"], let binary = environment["USAGE_BIN"] {
            let process = Process()
            process.executableURL = URL(fileURLWithPath: binary)
            process.arguments = [database, "query"]
            let input = Pipe(), output = Pipe()
            process.standardInput = input
            process.standardOutput = output
            try process.run()
            input.fileHandleForWriting.write(try JSONEncoder().encode(request))
            try input.fileHandleForWriting.close()
            let data = output.fileHandleForReading.readDataToEndOfFile()
            process.waitUntilExit()
            let answer = try JSONSerialization.jsonObject(with: data) as? [String: Any]
            return try JSONSerialization.data(withJSONObject: answer?["result"] ?? NSNull(), options: [.fragmentsAllowed])
        }
        let calendar = Calendar.current
        let today = calendar.startOfDay(for: Date())
        let apps = request.app.map { [$0] } ?? ["codex", "claude", "agy"]
        let share = request.account.flatMap { id in Self.accounts.first { $0.id == id }?.share } ?? 1
        let accountApp = request.account.flatMap { id in Self.accounts.first { $0.id == id }?.app }
        let scoped = apps.filter { accountApp == nil || $0 == accountApp }
        let start = request.start.map { Date(timeIntervalSince1970: Double($0)) }
        let days = start.map { (calendar.dateComponents([.day], from: $0, to: today).day ?? 0) + 1 } ?? 300
        func bucket(_ date: Date, _ cost: Double) -> [String: Any] {
            ["date": ISO8601DateFormatter.string(from: date, timeZone: .current, formatOptions: [.withInternetDateTime]),
             "requestCount": Int(cost * 6.4), "totalCost": String(format: "%.6f", cost), "totalTokens": Int(cost * 40_000),
             "totalCacheCreationTokens": Int(cost * 60_000), "totalCacheReadTokens": Int(cost * 2_500_000)]
        }
        func summary(_ cost: Double) -> [String: Any] {
            ["totalRequests": Int(cost * 6.43), "totalCost": String(format: "%.6f", cost), "totalInputTokens": Int(cost * 9_000),
             "totalOutputTokens": Int(cost * 31_000), "totalCacheCreationTokens": Int(cost * 60_000), "totalCacheReadTokens": Int(cost * 2_500_000),
             "realTotalTokens": Int(cost * 2_600_000), "cacheHitRate": 2_450_000.0 / 2_560_000, "successRate": 100]
        }
        func total(_ app: String, from: Int, count: Int) -> Double {
            (from..<(from + count)).map { Self.cost(app, daysAgo: $0) }.reduce(0, +) * share
        }
        let result: Any
        switch request.op {
        case "dashboard":
            var trends: [String: Any] = [:]
            for app in scoped {
                if start == nil || days > 1 {
                    trends[app] = (0..<days).reversed().map { ago in
                        bucket(calendar.date(byAdding: .day, value: -ago, to: today)!, Self.cost(app, daysAgo: ago) * share)
                    }
                } else {
                    let hour = calendar.component(.hour, from: Date())
                    trends[app] = (0...hour).map { h in
                        bucket(calendar.date(byAdding: .hour, value: h, to: today)!, h < 8 ? 0 : Self.cost(app, daysAgo: 0) * share / Double(max(1, hour - 7)))
                    }
                }
            }
            let byApp = scoped.map { ["appType": $0, "summary": summary(total($0, from: 0, count: days))] }
            let sum = scoped.map { total($0, from: 0, count: days) }.reduce(0, +)
            let previous = request.previousStart == nil ? nil : scoped.map { total($0, from: days, count: days) }.reduce(0, +)
            let accounts = Self.accounts.filter { scoped.contains($0.app) && (request.account == nil || request.account == $0.id) }.map { row in
                let cost = total(row.app, from: 0, count: days) * row.share / share
                return ["providerId": row.id, "appType": row.app, "providerName": row.id, "requestCount": Int(cost * 6.4),
                        "totalTokens": Int(cost * 2_600_000), "totalCost": String(format: "%.6f", cost), "cacheReadTokens": Int(cost * 2_450_000),
                        "cacheableInputTokens": Int(cost * 2_560_000), "successRate": 100] as [String: Any]
            }
            let models = Self.models.filter { scoped.contains($0.1) }.map { model in
                let cost = total(model.1, from: 0, count: days) * model.3
                let requests = max(1, Int(Double(model.2) * Double(days) / 7 * share))
                return ["model": model.0, "requestCount": requests, "totalTokens": model.3 == 0 ? 510_000 : Int(cost * 2_600_000),
                        "totalCost": String(format: "%.6f", cost), "avgCostPerRequest": String(format: "%.6f", cost / Double(requests)),
                        "successRate": 100] as [String: Any]
            }
            let heatmap = (0..<372).reversed().map { ago in
                bucket(calendar.date(byAdding: .day, value: -ago, to: today)!, scoped.map { Self.cost($0, daysAgo: ago) }.reduce(0, +) * share)
            }
            var dashboard: [String: Any] = ["summary": summary(sum), "byApp": byApp, "trendsByApp": trends, "heatmap": heatmap,
                                            "accounts": accounts, "models": models, "firstDate": "2026-02-13"]
            if let previous { dashboard["previous"] = summary(previous) }
            if ProcessInfo.processInfo.environment["USAGE"] != "first" { dashboard["lastSync"] = (Date().timeIntervalSince1970 - 120) * 1000 }
            result = dashboard
        case "logs":
            let rows: [(String, String, String, Int, Int, Int, Int, Double)] = [
                ("synthetic-claude", "claude", "claude-opus-5-5", 4, 1_208, 182_440, 3_120, 0.0763),
                ("synthetic-team", "codex", "gpt-6.2-sol", 2_310, 640, 96_512, 0, 0.0207),
                ("synthetic-claude", "claude", "claude-opus-5-5", 1, 312, 181_900, 540, 0.0453),
                ("ag-vega", "agy", "gemini-4-neon", 18_204, 2_115, 64_880, 0, 0.0961),
                ("synthetic-claude", "claude", "claude-fable-5-2", 6, 2_880, 240_310, 12_400, 0.2873),
                ("synthetic-nova", "codex", "codex-auto-review", 1_920, 88, 12_288, 0, 0),
                ("_session", "claude", "claude-opus-5-5", 3, 96, 180_210, 0, 0.0380)]
            let now = Date().timeIntervalSince1970
            let data = rows.enumerated().map { index, row in
                ["requestId": "synthetic-\(index)", "providerId": row.0, "appType": row.1, "model": row.2, "freshInputTokens": row.3,
                 "outputTokens": row.4, "cacheReadTokens": row.5, "cacheCreationTokens": row.6,
                 "inputCostUsd": String(format: "%.6f", Double(row.3) * 8e-6), "outputCostUsd": String(format: "%.6f", Double(row.4) * 40e-6),
                 "cacheReadCostUsd": String(format: "%.6f", Double(row.5) * 0.2e-6), "cacheCreationCostUsd": String(format: "%.6f", Double(row.6) * 10e-6),
                 "totalCostUsd": String(format: "%.6f", row.7), "createdAt": now - 30 - Double(index) * 23] as [String: Any]
            }
            result = ["data": data, "total": 2_657, "page": request.page ?? 0, "pageSize": request.pageSize ?? 50]
        case "summary":
            result = summary(Self.empty ? 0 : 331.6)
        case "pricing":
            let priced: [(String, String, String, String, String)] = [
                ("claude-opus-5-5", "4", "20", "0.20", "5"), ("claude-fable-5-2", "8", "40", "0.20", "10"),
                ("claude-haiku-5-5", "0.10", "0.50", "0.01", "0.125"), ("gpt-6.2-sol", "2", "10", "0.10", "2.50"),
                ("gpt-6.1-terra", "1", "5", "0.05", "1.25"), ("gemini-4-neon", "3", "15", "0.15", "0")]
            let others = (1...239).map { ("synthetic-model-\(String(format: "%03d", $0))", "1", "2", "0.1", "0") }
            result = ["models": (priced + others).map { ["modelId": $0.0, "displayName": $0.0, "inputCostPerMillion": $0.1, "outputCostPerMillion": $0.2,
                                                         "cacheReadCostPerMillion": $0.3, "cacheCreationCostPerMillion": $0.4] },
                      "syncedAt": (Date().timeIntervalSince1970 - 2 * 3600) * 1000]
        default:
            result = NSNull()
        }
        return try JSONSerialization.data(withJSONObject: result, options: [.fragmentsAllowed])
    }

    // The last import ended two minutes before the preview started, and again whenever the page asks for one.
    nonisolated(unsafe) static var lastImport = Date().timeIntervalSince1970 - 120

    func status() async -> UsageServiceStatus? {
        UsageServiceStatus(available: true, running: ProcessInfo.processInfo.environment["USAGE"] == "first",
                           last: .init(at: Self.lock.withLock { Self.lastImport }))
    }

    nonisolated(unsafe) private static var observedPace: [String]?
    static func observePace(_ enabled: Bool) { lock.withLock { observedPace = enabled ? [] : nil } }
    static var paceRequests: [String] { lock.withLock { observedPace ?? [] } }

    func relayPace(provider: String) async -> RelayPaceReply? {
        let observing = Self.lock.withLock {
            Self.observedPace?.append(provider)
            return Self.observedPace != nil
        }
        // Synthetic activity, independent of the real usage store.
        let tokens = Int(ProcessInfo.processInfo.environment["RELAY_TOKENS"] ?? "") ?? (observing ? 12000 : 0)
        return RelayPaceReply(pending: false, sample: .init(tokens: tokens, activeUntil: Date().timeIntervalSince1970 + 60,
                                                          bands: .init(low: 5_000, high: 24_000)))
    }

    func syncSoon() async {
        Self.lock.withLock { Self.lastImport = Date().timeIntervalSince1970 }
    }
}

@main struct Preview {
    static func page(_ name: String) -> Page {
        ["accounts": .accounts, "codex": .codex, "claude": .claude, "antigravity": .antigravity, "grok": .grok, "usage": .usage,
         "clients": .clients, "cloud": .cloud, "network": .network, "settings": .settings][name]!
    }
    @MainActor static func main() {
        let args = CommandLine.arguments
        let app = ActiveApp.shared
        UsageStore.shared.backend = PreviewUsageBackend()
        NSWindow.pretendKey()
        if args.count == 3 && args[1] == "grok" {
            app.setActivationPolicy(.accessory)
            let out = URL(fileURLWithPath: args[2], isDirectory: true)
            try! FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
            let state = ServiceController.shared
            for (scenario, page) in [("grokcloud", Page.grok), ("grokcloudamount", .grok), ("grokcloudcredit", .grok),
                                     ("grokcloudpage", .cloud), ("grokcloudover", .grok), ("grokcloudqueue", .grok), ("grokcloudrevoked", .grok),
                                     ("grokcloudhome", .accounts), ("grok", .grok), ("groksolo", .grok), ("grokon", .grok), ("grokopen", .grok),
                                     ("grokheld", .grok), ("grokwide", .grok), ("grokfirst", .grok), ("grokwait", .grok),
                                     ("grokclients", .clients), ("grokhome", .accounts)] {
                RelayHighlight.shared.previewOpen = scenario == "grokopen"
                UserDefaults.standard.set(scenario == "grokwide", forKey: "grokbuild.deckExpanded")
                Fixture.load(scenario, into: state)
                AppNavigation.shared.show(page)
                let size = NSSize(width: scenario == "grokheld" ? 948 : 1120, height: scenario == "grokwide" ? 960 : 800)
                _ = render(DashboardView(), size: size, appearance: ["grokwait","grokcloudqueue"].contains(scenario) ? "dark" : "light",
                           to: out.appendingPathComponent(scenario + ".png"))
            }
            _ = render(MenuBarPanel(openWindow: {}), size: nil, appearance: "light", to: out.appendingPathComponent("grokmenu.png"))
            Fixture.load("grokcloud", into: state)
            _ = render(MenuBarPanel(openWindow: {}), size: nil, appearance: "light", to: out.appendingPathComponent("grokcloudmenu.png"))
            exit(0)
        }
        if args.count >= 2 && args[1] == "interact" {
            exit(Int32(interact()))
        }
        if args.count >= 2 && args[1] == "perf" {
            app.setActivationPolicy(.accessory)
            let live = args.count > 2 && args[2] != "-" ? args[2] : nil
            exit(Int32(Perf.run(live, rounds: args.count > 3 ? Int(args[3])! : 6)))
        }
        // dump [scenario] [page] [selection]: OCR lines with their window positions, for writing locators.
        if args.count >= 4 && args[1] == "same" {
            // Polls saved from a running service: how many decode to the same directory as the one before,
            // which is how many the app would not redraw for.
            let polls = args[2...].map { try! Fixture.decoder.decode(AccountDirectory.self, from: Data(contentsOf: URL(fileURLWithPath: $0))) }
            let same = zip(polls, polls.dropFirst()).filter { $0 == $1 }.count
            print("相邻两次轮询 \(polls.count - 1) 对，解出来相同 \(same) 对")
            exit(0)
        }
        if args.count >= 2 && args[1] == "dump" {
            app.setActivationPolicy(.accessory)
            Fixture.load(args.count > 2 ? args[2] : "default", into: ServiceController.shared)
            // DEFAULTS="claude.use=both;onboarding.claude=guide" sets (a bare key clears) those first; the one-time
            // 无感换号 sheet stays shut unless claude.relayOffer is cleared there.
            UserDefaults.standard.set(Onboarding.asked, forKey: Onboarding.relayOfferKey)
            for pair in (ProcessInfo.processInfo.environment["DEFAULTS"] ?? "").split(separator: ";") {
                let parts = pair.split(separator: "=", maxSplits: 1).map(String.init)
                if parts.count == 2 { UserDefaults.standard.set(parts[1], forKey: parts[0]) } else { UserDefaults.standard.removeObject(forKey: parts[0]) }
            }
            // EDITING=<account id> draws that queue row's rule line open.
            CodexRelayDeck.previewEditing = ProcessInfo.processInfo.environment["EDITING"]
            ClaudeRelayDeck.previewEditing = ProcessInfo.processInfo.environment["EDITING"]
            // HINT=<account id> draws that queue row's reason bubble; WING=1 opens the relay strip.
            RelayHint.shared.id = ProcessInfo.processInfo.environment["HINT"]
            RelayHighlight.shared.previewOpen = ProcessInfo.processInfo.environment["WING"] != nil
            // EXPANDED=1 draws the Codex and Antigravity queues as cards; OTHERS=1 unfolds Antigravity's other model groups.
            UserDefaults.standard.set(ProcessInfo.processInfo.environment["EXPANDED"] != nil, forKey: CodexRelayDeck.expandedKey)
            UserDefaults.standard.set(ProcessInfo.processInfo.environment["EXPANDED"] != nil, forKey: "antigravity.deckExpanded")
            UserDefaults.standard.set(ProcessInfo.processInfo.environment["OTHERS"] != nil, forKey: AgOtherGroups.openKey)
            UserDefaults.standard.removeObject(forKey: "antigravity.drawerOpen")
            // CHANGELOG=0.37.3 is an update from that version, =first an existing user's first notes, =all every version.
            switch ProcessInfo.processInfo.environment["CHANGELOG"] {
            case nil: UserDefaults.standard.removeObject(forKey: ChangelogModel.seenKey)
            case "all"?: ChangelogModel.shared.showAll()
            case "first"?:
                UserDefaults.standard.removeObject(forKey: ChangelogModel.seenKey)
                ChangelogModel.shared.firstSight(existing: true)
            case let seen?:
                UserDefaults.standard.set(seen, forKey: ChangelogModel.seenKey)
                ChangelogModel.shared.launch()
            }
            if !(args.count > 3 && args[3] == "menubar") {
                AppNavigation.shared.show(page(args.count > 3 ? args[3] : "accounts"), select: args.count > 4 ? args[4] : nil)
            }
            // DETAIL=<entry id> opens that Claude account's detail page.
            if let detail = ProcessInfo.processInfo.environment["DETAIL"] { AppNavigation.shared.claudeDetail = detail }
            // USAGE_TOOL=claude USAGE_RANGE=all USAGE_TAB=models USAGE_METRIC=tokens USAGE_ACCOUNT=<id> USAGE_HOVER=<column>
            // set the usage page's filters; USAGE_SHEET=prices|detail draws that sheet alone; USAGE=empty|first other data.
            let environment = ProcessInfo.processInfo.environment
            let usage = UsageStore.shared
            usage.tool = environment["USAGE_TOOL"].flatMap(UsageTool.init(rawValue:))
            usage.range = environment["USAGE_RANGE"].flatMap(UsageRange.init(rawValue:)) ?? .week
            usage.tab = environment["USAGE_TAB"].flatMap(UsageTab.init(rawValue:)) ?? .accounts
            usage.metric = environment["USAGE_METRIC"].flatMap(UsageMetric.init(rawValue:)) ?? .cost
            usage.account = environment["USAGE_ACCOUNT"]
            UsageChart.previewHover = environment["USAGE_HOVER"].flatMap { Int($0) }
            if let sheet = environment["USAGE_SHEET"] {
                let used = PreviewUsageBackend.models.map { model in
                    try! JSONDecoder().decode(UsageModelRow.self, from: JSONSerialization.data(withJSONObject: [
                        "model": model.0, "requestCount": model.2, "totalTokens": 1000, "totalCost": model.3 == 0 ? "0" : "1", "avgCostPerRequest": "0.1"]))
                }
                let log = try! JSONDecoder().decode(UsageLog.self, from: JSONSerialization.data(withJSONObject: [
                    "requestId": "synthetic-4", "providerId": "synthetic-claude", "appType": "claude", "model": "claude-fable-5-2",
                    "freshInputTokens": 6, "outputTokens": 2_880, "cacheReadTokens": 240_310, "cacheCreationTokens": 12_400,
                    "inputCostUsd": "0.000048", "outputCostUsd": "0.1152", "cacheReadCostUsd": "0.048062", "cacheCreationCostUsd": "0.124",
                    "totalCostUsd": "0.287310", "createdAt": Date().timeIntervalSince1970 - 120]))
                let view: AnyView = sheet == "prices" ? AnyView(UsagePriceSheet(focus: "codex-auto-review", used: used))
                    : AnyView(UsageDetailSheet(log: log, directory: ServiceController.shared.directory))
                let (window, _) = makeWindow(view.fixedSize(), size: NSSize(width: sheet == "prices" ? 442 : 408, height: 700), chrome: false)
                window.orderFrontRegardless()
                Driver.settle(1)
                try! capture(window).representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: NSTemporaryDirectory() + "accounts-preview-dump.png"))
                print("saved", NSTemporaryDirectory() + "accounts-preview-dump.png")
                exit(0)
            }
            // DUMP_SIZE=1020x1500 shows a long page whole; 1600x900 a wide window.
            let size = (ProcessInfo.processInfo.environment["DUMP_SIZE"] ?? "1020x765").split(separator: "x").compactMap { Double($0) }
            let menubar = args.count > 3 && args[3] == "menubar"
            let (window, _) = menubar ? makeWindow(MenuBarPanel(openWindow: {}), size: NSSize(width: 306, height: size.count > 1 ? size[1] : 765), chrome: false)
                : makeWindow(DashboardView(), size: NSSize(width: size.first ?? 1020, height: size.count > 1 ? size[1] : 765),
                             appearance: ProcessInfo.processInfo.environment["APPEARANCE"] ?? "light")
            window.orderFrontRegardless()
            Driver.settle(1)
            for hit in Driver.read(window) { print(String(format: "%5.0f %5.0f  ", hit.rect.minX, hit.rect.minY), hit.text) }
            try! capture(window).representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: NSTemporaryDirectory() + "accounts-preview-dump.png"))
            print("saved", NSTemporaryDirectory() + "accounts-preview-dump.png")
            exit(0)
        }
        if args.count == 3 && args[1] == "agsheets" {
            // Antigravity's sheets (v0.43), each in a window of its own and captured, light and dark.
            app.setActivationPolicy(.accessory)
            let state = ServiceController.shared
            let output = URL(fileURLWithPath: args[2], isDirectory: true)
            try! FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
            let sheets: [(String, String, AgSheet)] = [("antigravity", "switch", .switchTo("ag-orbit")), ("antigravity", "card", .card("ag-vega")),
                                                       ("antigravity", "relay-on", .relay(true)), ("antigravity", "remove", .remove("ag-sol")),
                                                       ("antigravity", "records", .records), ("aglogin", "login-waiting", .add),
                                                       ("agadded", "login-added", .add), ("agagy", "switch-agy", .switchTo("ag-orbit")),
                                                       ("agcloud", "to-cloud", .toCloud("ag-sol")), ("agcloud", "cloud-remove", .cloudRemove("ag-orbit")),
                                                       ("agexternal", "remove-current", .remove("ag-nova")),
                                                       ("antigravity", "pair-first", .toCloud("ag-sol"))]
            for (scenario, name, item) in sheets {
                Fixture.load(scenario, into: state)
                for appearance in ["light", "dark"] {
                    let (window, _) = makeWindow(AgSheetView(item: item, close: {}, present: { _ in }).fixedSize(), size: NSSize(width: 480, height: 600),
                                                 appearance: appearance, chrome: false)
                    window.setContentSize(window.contentView!.fittingSize)
                    window.orderFrontRegardless()
                    Driver.settle(0.6)
                    try! capture(window).representation(using: .png, properties: [:])!.write(to: output.appendingPathComponent("\(name)-\(appearance).png"))
                    window.close()
                }
            }
            exit(0)
        }
        if args.count >= 3 && args[1] == "classes" {
            // Lists the AppKit views behind one page, to find controls OCR cannot read.
            app.setActivationPolicy(.accessory)
            Fixture.load(args.count > 3 ? args[3] : "default", into: ServiceController.shared)
            AppNavigation.shared.show(page(args[2]))
            let (window, _) = makeWindow(DashboardView(), size: NSSize(width: 1020, height: 765))
            window.orderFrontRegardless()
            Driver.settle(1)
            var counts: [String: Int] = [:]
            for view in (window.contentView!.superview ?? window.contentView!).subviewsDeep {
                let name = String(describing: Swift.type(of: view))
                counts[name, default: 0] += 1
                if name.contains("Menu") || name.contains("PopUp") || name.contains("Button") || name.contains("KeyViewProxy") {
                    print(name.prefix(110), view.convert(view.bounds, to: nil).integral)
                }
            }
            for (name, count) in counts.sorted(by: { $0.value > $1.value }).prefix(25) { print(count, name.prefix(110)) }
            exit(0)
        }
        if args.count == 3 && args[1] == "imagerender" {
            // Draws a sheet with SwiftUI's own renderer, to tell window-capture artifacts from real ones.
            app.setActivationPolicy(.accessory)
            Fixture.load("default", into: ServiceController.shared)
            let nova = ServiceController.shared.directory!.accounts.first { $0.id == "synthetic-nova" }!
            let renderer = ImageRenderer(content: SwitchSheet(account: nova, close: {}).environmentObject(ServiceController.shared))
            renderer.scale = 2
            let rep = NSBitmapImageRep(cgImage: renderer.cgImage!)
            try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: args[2]))
            exit(0)
        }
        if args.count == 3 && args[1] == "wingrender" {
            // Render the current account with both faces of the relay strip. Keep the old CLI name for scripts.
            app.setActivationPolicy(.accessory)
            let state = ServiceController.shared
            let output = URL(fileURLWithPath: args[2], isDirectory: true)
            try! FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
            for (scenario, page) in [("inuse", "claude"), ("connected", "codex")] {
                Fixture.load(scenario, into: state)
                let directory = state.directory!
                for open in [false, true] {
                    RelayHighlight.shared.previewOpen = open
                    let stage: AnyView = page == "claude"
                        ? AnyView(ClaudeStage(entries: ClaudeEntry.all(directory, use: .both), use: .both, directory: directory, present: { _ in }, switchTo: { _, _ in }))
                        : AnyView(CodexStage(directory: directory, selection: nil, open: { _ in }))
                    let renderer = ImageRenderer(content: stage.frame(width: 790).padding(24).background(Palette.ground).environmentObject(state))
                    renderer.scale = 2
                    let rep = NSBitmapImageRep(cgImage: renderer.cgImage!)
                    try! rep.representation(using: .png, properties: [:])!.write(to: output.appendingPathComponent("\(page)-\(open ? "open" : "rest").png"))
                }
            }
            RelayHighlight.shared.previewOpen = false
            exit(0)
        }
        if args.count == 5 && args[1] == "live" {
            // Renders a masked directory saved from the running service; nothing is sent back to it.
            app.setActivationPolicy(.accessory)
            let state = ServiceController.shared
            state.directory = try! Fixture.decoder.decode(AccountDirectory.self, from: Data(contentsOf: URL(fileURLWithPath: args[2])))
            state.snapshot = try! Fixture.decoder.decode(Snapshot.self, from: Data(contentsOf: URL(fileURLWithPath: args[3])))
            let output = URL(fileURLWithPath: args[4], isDirectory: true)
            try! FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
            let claude = state.directory!.accounts.first { $0.provider == "claude" }?.id
            for (name, page, selection) in [("accounts", Page.accounts, nil), ("codex", .codex, nil), ("claude-home", .claude, nil), ("claude", .claude, claude),
                                            ("antigravity", .antigravity, nil)] {
                AppNavigation.shared.show(page, select: selection)
                let size = (ProcessInfo.processInfo.environment["DUMP_SIZE"] ?? "1020x660").split(separator: "x").compactMap { Double($0) }
                _ = render(DashboardView(), size: NSSize(width: size[0], height: size[1]), appearance: "light", to: output.appendingPathComponent("live-\(name).png"))
            }
            _ = render(MenuBarPanel(openWindow: {}), size: nil, appearance: "light", to: output.appendingPathComponent("live-menubar.png"))
            print("Rendered live masked data to \(output.path)")
            exit(0)
        }
        precondition(args.count >= 2, "output directory required")
        app.setActivationPolicy(.accessory)
        let output = URL(fileURLWithPath: args[1], isDirectory: true)
        try! FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
        let state = ServiceController.shared
        let window = NSSize(width: 1020, height: 660)
        // APPEARANCE=light or dark draws one of them: render.sh runs each in its own process, since one process
        // drawing every page twice runs SwiftUI's attribute graph out of room.
        for appearance in ProcessInfo.processInfo.environment["APPEARANCE"].map({ [$0] }) ?? ["light", "dark"] {
            // Draws a view to "<appearance>-<name>.png" and prints the size it came out at.
            func shot<V: View>(_ name: String, _ view: V, size: NSSize? = nil) {
                let drawn = render(view, size: size, appearance: appearance, to: output.appendingPathComponent("\(appearance)-\(name).png"))
                print("\(appearance)/\(name): \(drawn.width) × \(drawn.height)")
            }
            let pages: [(String, String, Page, String?)] = [
                ("accounts", "default", .accounts, nil), ("accounts-attention", "attention", .accounts, nil), ("accounts-empty", "empty", .accounts, nil),
                ("accounts-connected", "connected", .accounts, nil), ("accounts-plain", "plain", .accounts, nil), ("accounts-claude2", "claude2", .accounts, nil),
                ("codex", "default", .codex, nil), ("codex-attention", "attention", .codex, nil),
                ("codex-credits", "credits", .codex, nil), ("codex-credits-spent", "creditsSpent", .codex, nil),
                // 按账号选续期方: the centre's accounts next to this Mac's, a move under way or failed, another Mac's new one.
                ("codex-cloudmix", "cloudmix", .codex, nil), ("claude-cloudmix", "cloudmix", .claude, nil),
                ("codex-cloudtransfer", "cloudtransfer", .codex, nil), ("codex-cloudother", "cloudother", .codex, nil),
                ("cloud-paired", "cloudmix", .cloud, nil), ("cloud-trouble", "cloudtrouble", .cloud, nil),
                ("claude-cloudtrouble", "cloudtrouble", .claude, nil), ("claude-cloud-account", "cloudtrouble", .claude, "synthetic-claude"),
                ("codex-unmanaged", "unmanaged", .codex, nil), ("codex-selected", "connected", .codex, "synthetic-nova"),
                ("claude", "default", .claude, nil), ("claude-both", "claudeboth", .claude, nil), ("claude-code", "default", .claude, nil),
                ("claude-desktop", "claude2", .claude, nil), ("claude-account", "default", .claude, "synthetic-claude"),
                ("claude2", "claude2", .claude, "synthetic-claude-b"), ("claude-lab", "default", .claude, "h-lab"),
                ("claude-switchblock", "switchblock", .claude, "synthetic-claude-b"),
                ("claude-low", "claudelow", .claude, nil), ("claude-low5", "claudelow5", .claude, nil), ("claude-lowboth", "claudelowboth", .claude, nil),
                // The relay on each tool's page (11-25): the run, switched off, a rule line open, a drag under way, full.
                ("codex-running", "running", .codex, nil), ("codex-off", "offconnected", .codex, nil), ("codex-rule", "connected", .codex, nil),
                ("codex-expanded", "connected", .codex, nil), ("codex-many", "many", .codex, nil),
                ("claude-inuse", "inuse", .claude, nil), ("claude-rule", "inuse", .claude, nil), ("claude-inusecode", "inusecode", .claude, nil),
                ("claude-inuselow", "inuselow", .claude, nil), ("claude-inusenone", "inusenone", .claude, nil),
                // The relay strip as it appears on hover or focus.
                ("claude-wing", "inuse", .claude, nil), ("codex-wing", "connected", .codex, nil),
                ("codex-connected", "connected", .codex, nil), ("codex-plain", "hotoff", .codex, nil), ("codex-cli", "hotoff", .codex, nil),
                ("codex-onboard", "fresh", .codex, nil), ("claude-onboard", "fresh", .claude, nil), ("codex-next", "codexone", .codex, nil),
                // Claude's guide and what follows it (12-01): a desktop account to sign in to Code, two added, 无感换号;
                // only Claude 桌面's sign-ins with Code 与桌面.
                ("claude-guide", "guidedesk", .claude, nil), ("claude-guide-added", "guidetwo", .claude, nil),
                ("claude-guide-relay", "guidetwo", .claude, nil), ("claude-chatonly", "chatonly", .claude, nil),
                ("claude-desktop-behind", "desktopbehind", .claude, nil), ("claude-deskquota", "deskquota", .claude, nil),
                ("claude-desktop-switching", "desktopswitching", .claude, nil), ("claude-desktop-missing", "desktopmissing", .claude, nil),
                ("clients", "default", .clients, nil), ("cloud", "default", .cloud, nil),
                ("network", "default", .network, nil), ("network-safe", "netsafe", .network, nil),
                ("network-waiting", "netwaiting", .network, nil), ("network-wrong", "netwrong", .network, nil),
                // The page column at other window widths: 1020 is the default, 833 the smallest.
                ("claude-full", "full", .claude, nil), ("claude-full-833", "full", .claude, nil),
                ("claude-full-1300", "full", .claude, nil), ("claude-full-1600", "full", .claude, nil),
                ("codex-1300", "full", .codex, nil), ("codex-relay-1300", "connected", .codex, nil),
                ("accounts-1300", "default", .accounts, nil), ("clients-1300", "default", .clients, nil),
                // External sources (11-27): the group in each mode, two of its rows in the relay, one in use, the pairing lapsed;
                // 个人云端 with the source connected or lapsed (not connected is "cloud").
                ("claude-external", "external", .claude, nil), ("claude-external-queue", "externalqueue", .claude, nil),
                ("claude-external-inuse", "externalinuse", .claude, nil), ("claude-external-error", "externalerror", .claude, nil),
                ("claude-external-page", "externalqueue", .claude, "x-c"),
                ("codex-external", "external", .codex, nil), ("cloud-external", "external", .cloud, nil),
                ("cloud-external-error", "externalerror", .cloud, nil), ("cloud-external-none", "externalnone", .cloud, nil),
                // Auto order (12-01): the queue ranked by the weeks with a*** cooling first, its reason bubble, a switch back
                // waiting (at rest and lifted), the person's order held (plain, and with a week running out), the one-time
                // notice; Codex waiting for its tasks.
                ("claude-order", "order", .claude, nil), ("claude-order-reason", "order", .claude, nil),
                ("claude-order-back", "orderback", .claude, nil), ("claude-order-back-wing", "orderback", .claude, nil),
                ("claude-order-back-other-wing", "orderbackother", .claude, nil),
                ("claude-order-hold", "orderhold", .claude, nil), ("claude-order-urgent", "orderurgent", .claude, nil),
                ("claude-order-notice", "ordernotice", .claude, nil),
                ("codex-order", "codexorder", .codex, nil), ("codex-order-wing", "codexorder", .codex, nil),
                // 自动预热 (12-01): the queue's warmup column wide, narrow and left out; an account's card automatic, skipped on
                // purpose, and a fixed hour whose warmup did not go out.
                ("claude-warm-1600", "warmauto", .claude, nil), ("claude-warm-1300", "warmauto", .claude, nil),
                ("claude-warm", "warmauto", .claude, nil), ("claude-warm-auto", "warmauto", .claude, "c-a"),
                ("claude-warm-skipped", "warmauto", .claude, "c-b4"), ("claude-warm-failed", "warmauto", .claude, "c-b1"),
            ]
            let sizes: [String: NSSize] = ["claude-full-833": NSSize(width: 833, height: 600),
                                           "claude-full-1300": NSSize(width: 1300, height: 830), "claude-full-1600": NSSize(width: 1600, height: 900),
                                           "codex-1300": NSSize(width: 1300, height: 830), "codex-relay-1300": NSSize(width: 1300, height: 830),
                                           "codex-many": NSSize(width: 1020, height: 2300), "claude-inuse": NSSize(width: 1020, height: 1300),
                                           "claude-wing": NSSize(width: 1020, height: 1300),
                                           "claude-rule": NSSize(width: 1020, height: 1300),
                                           "accounts-1300": NSSize(width: 1300, height: 830), "clients-1300": NSSize(width: 1300, height: 830),
                                           "claude-external": NSSize(width: 1020, height: 1520), "claude-external-queue": NSSize(width: 1020, height: 1600),
                                           "claude-external-inuse": NSSize(width: 1020, height: 1600), "claude-external-error": NSSize(width: 1020, height: 1700),
                                           "codex-external": NSSize(width: 1020, height: 1000), "cloud-external": NSSize(width: 1020, height: 1000),
                                           "cloud-external-error": NSSize(width: 1020, height: 1000), "cloud-external-none": NSSize(width: 1020, height: 1000),
                                           "claude-order": NSSize(width: 1020, height: 1300), "claude-order-reason": NSSize(width: 1020, height: 1300),
                                           "claude-order-back": NSSize(width: 1020, height: 1300), "claude-order-back-wing": NSSize(width: 1020, height: 1300),
                                           "claude-order-back-other-wing": NSSize(width: 1020, height: 1300),
                                           "claude-order-hold": NSSize(width: 1020, height: 1300), "claude-order-urgent": NSSize(width: 1020, height: 1300),
                                           "claude-order-notice": NSSize(width: 1020, height: 1300), "codex-order": NSSize(width: 1020, height: 1000),
                                           "codex-order-wing": NSSize(width: 1020, height: 1000),
                                           "claude-warm-1600": NSSize(width: 1600, height: 1300), "claude-warm-1300": NSSize(width: 1300, height: 1300),
                                           "claude-warm": NSSize(width: 1020, height: 1300)]
            // How this Mac uses Claude, for the pages drawn in one mode; the rest decide it themselves.
            let modes: [String: ClaudeUse] = ["claude-code": .code, "claude-desktop": .desktop, "claude-chatonly": .both]
            // Where the Claude guide stands, for the pages drawn at one of its steps or past it.
            let claudeSteps: [String: String] = ["claude-guide-added": Onboarding.guide, "claude-guide-relay": Onboarding.relayStep,
                                                 "claude-chatonly": Onboarding.done]
            let codexModes: [String: CodexUse] = ["codex-plain": .both, "codex-cli": .cli]
            for (name, scenario, page, selection) in pages {
                Fixture.load(scenario, into: state)
                if let mode = modes[name] { UserDefaults.standard.set(mode.rawValue, forKey: ClaudeUse.key) } else { UserDefaults.standard.removeObject(forKey: ClaudeUse.key) }
                // Each page decides its own first run and way of use, except where the scenario pins one.
                for key in [CodexUse.key, CodexUse.hotKey, Onboarding.codexKey, Onboarding.claudeKey] { UserDefaults.standard.removeObject(forKey: key) }
                if let step = claudeSteps[name] { UserDefaults.standard.set(step, forKey: Onboarding.claudeKey) }
                UserDefaults.standard.set(Onboarding.asked, forKey: Onboarding.relayOfferKey)
                if let use = codexModes[name] { UserDefaults.standard.set(use.rawValue, forKey: CodexUse.key) }
                if name == "codex-next" { UserDefaults.standard.set(Onboarding.started, forKey: Onboarding.codexKey) }
                // A rule line drawn open, the queue drawn as cards, only where named so.
                CodexRelayDeck.previewEditing = name == "codex-rule" ? "synthetic-p" : name == "codex-credits" ? "synthetic-orbit" : nil
                ClaudeRelayDeck.previewEditing = name == "claude-rule" ? "c-b3" : nil
                RelayHighlight.shared.previewOpen = name.hasSuffix("-wing")
                RelayHint.shared.id = name == "claude-order-reason" ? "c-a" : nil
                UserDefaults.standard.set(name == "codex-expanded", forKey: CodexRelayDeck.expandedKey)
                AppNavigation.shared.show(page, select: selection)
                if selection == nil { AppNavigation.shared.selection = nil }
                shot(name, DashboardView(), size: sizes[name] ?? window)
            }
            // 更新说明 (12-01): after an update from 0.37.3 (four versions skipped, then opened), an existing user's first notes,
            // every version, and the menu bar's line.
            Fixture.load("default", into: state)
            AppNavigation.shared.show(.accounts)
            let changelog = ChangelogModel.shared
            for (name, shown) in [("changelog-update", ChangelogModel.Shown.update(from: "0.37.3")), ("changelog-first", .update(from: nil)),
                                  ("changelog-all", .all)] {
                changelog.shown = shown
                _ = render(DashboardView(), size: window, appearance: appearance, to: output.appendingPathComponent("\(appearance)-\(name).png"))
                print("\(appearance)/\(name)")
            }
            changelog.shown = nil
            shot("changelog-skipped", ChangelogCard(shown: .update(from: "0.37.3"), current: changelog.current, close: {}, all: {}, expanded: true)
                .padding(24).background(Palette.ground))
            changelog.pending = ChangelogModel.Pending(from: "0.37.3")
            _ = render(MenuBarPanel(openWindow: {}), size: nil, appearance: appearance, to: output.appendingPathComponent("\(appearance)-menubar-changelog.png"))
            changelog.pending = nil
            Fixture.load("default", into: state)
            let claude = state.directory!.accounts.first { $0.provider == "claude" }!
            let nova = state.directory!.accounts.first { $0.id == "synthetic-nova" }!
            let sheets: [(String, AnyView)] = [
                ("sheet-login", AnyView(LoginView(provider: "codex"))),
                ("sheet-add-claude", AnyView(LoginView(provider: "claude"))),
                ("sheet-code-login", AnyView(LoginView(provider: "claude", expect: "orbit@example.invalid"))),
                ("sheet-switch-blocked", AnyView(SwitchSheet(account: nova, close: {}))),
                ("sheet-desktop-connection", AnyView(CodexConnectSheet(close: {}))),
                ("sheet-recover", AnyView(RecoverSaveSheet(account: claude, close: {}))),
                ("sheet-reset", AnyView(ResetSheet(account: nova, creditID: "credit-l1", requestID: "r", expiresAt: Fixture.iso(5 * 86400), retry: false, close: {}))),
                ("sheet-remove", AnyView(RemoveSheet(account: nova, close: {}))),
                ("sheet-rename", AnyView(RenameSheet(account: nova, close: {}))),
                ("history", AnyView(ResetHistoryView(accountID: nil))),
                ("menubar", AnyView(MenuBarPanel(openWindow: {}))),
                // 换号与设置 on the Claude page's desktop bar, drawn as the popover shows it.
                ("claude-desk-panel", AnyView(ClaudeDeskPanel(status: state.directory!.claudeDesktop!, entries: ClaudeEntry.all(state.directory!, use: .both),
                                                              directory: state.directory!, present: { _ in }))),
                ("sheet-desktop-switch", AnyView(ClaudeSwitchSheet(request: ClaudeSwitchRequest(entryID: "synthetic-claude", code: false, desk: true, choice: false), close: {}, login: {}))),
                ("sheet-network-new", AnyView(NetworkSwitchSheet(initial: .wifi("Cafe Guest"), started: {}, close: {}))),
                ("sheet-network-phone", AnyView(NetworkSwitchSheet(initial: .phone("我的 iPhone"), started: {}, close: {}))),
            ]
            for (name, view) in sheets { shot(name, view) }
            // Auto order (12-01): the queue title's popover for each tool, turning Claude's relay on with auto order on, the
            // run history with its two new records, and the menu bar naming an account whose week runs out while held.
            RelayHint.shared.id = nil
            Fixture.load("orderrulesoff", into: state)
            state.historyOrder = true
            let orderViews: [(String, AnyView)] = [
                ("order-menu-claude", AnyView(RelayOrderPanel(provider: "claude", on: true))),
                ("order-menu-codex", AnyView(RelayOrderPanel(provider: "codex", on: false))),
                ("sheet-strategy-start-order", AnyView(StrategyStartSheet(provider: "claude", close: {}))),
                ("history-order", AnyView(ResetHistoryView(accountID: nil))),
            ]
            for (name, view) in orderViews { shot(name, view) }
            state.historyOrder = false
            Fixture.load("orderurgent", into: state)
            _ = render(MenuBarPanel(openWindow: {}), size: nil, appearance: appearance, to: output.appendingPathComponent("\(appearance)-menubar-order.png"))
            UserDefaults.standard.removeObject(forKey: ClaudeUse.key)
            // 按账号选续期方: the two confirmations with their variants, pairing first, removing, leaving, the cloud login,
            // and the menu bar with its quit confirmation.
            Fixture.load("cloudmix", into: state)
            func cloudAccount(_ id: String) -> ManagedAccount { state.directory!.accounts.first { $0.id == id }! }
            let cloudSheets: [(String, AnyView)] = [
                ("sheet-to-cloud", AnyView(ToCloudSheet(account: cloudAccount("synthetic-team"), close: {}))),
                ("sheet-to-cloud-inuse", AnyView(ToCloudSheet(account: cloudAccount("synthetic-orbit"), close: {}))),
                ("sheet-to-local", AnyView(ToLocalSheet(account: cloudAccount("synthetic-nova"), close: {}))),
                ("sheet-to-local-only", AnyView(ToLocalSheet(account: cloudAccount("c-b2"), close: {}))),
                ("sheet-cloud-remove", AnyView(CloudRemoveSheet(account: cloudAccount("synthetic-nova"), close: {}))),
                ("sheet-cloud-leave-inuse", AnyView(CloudLeaveSheet(close: {}))),
                ("sheet-login-cloud", AnyView(LoginView(provider: "codex", account: cloudAccount("synthetic-nova"), cloudAccountID: "cloud-nova"))),
                ("menubar-cloud", AnyView(MenuBarPanel(openWindow: {}))),
            ]
            for (name, view) in cloudSheets { shot(name, view.background(Palette.card)) }
            MenuBarPanel.previewQuitting = true
            _ = render(MenuBarPanel(openWindow: {}), size: nil, appearance: appearance, to: output.appendingPathComponent("\(appearance)-menubar-cloud-quit.png"))
            MenuBarPanel.previewQuitting = false
            Fixture.load("default", into: state)
            _ = render(PairFirstSheet(account: state.directory!.accounts.first { $0.id == "synthetic-team" }!, close: {}).background(Palette.card),
                       size: nil, appearance: appearance, to: output.appendingPathComponent("\(appearance)-sheet-pair-first.png"))
            print("\(appearance)/cloud sheets")
            // External sources: the mode choice (as it opens, lowering a row in the relay, the account in use), the reset card
            // for an external row, letting the source go (plain, and with one of its rows in use), and the menu bar.
            func externalViews(_ scenario: String) -> (ManagedAccount, ManagedAccount, ManagedAccount, ExternalSource) {
                Fixture.load(scenario, into: state)
                let accounts = state.directory!.accounts
                return (accounts.first { $0.id == "x-a" }!, accounts.first { $0.id == "x-b" }!, accounts.first { $0.id == "x-c" }!,
                        state.directory!.external!.sources!.first!)
            }
            var externalRenders: [(String, String, (ManagedAccount, ManagedAccount, ManagedAccount, ExternalSource) -> AnyView)] = []
            externalRenders.append(("external-mode", "external", { a, _, _, _ in AnyView(ExternalModePanel(account: a, directory: state.directory!, close: {})) }))
            externalRenders.append(("external-mode-downgrade", "externalqueue", { _, _, c, _ in
                AnyView(ExternalModePanel(account: c, directory: state.directory!, close: {}, pending: .reset)) }))
            externalRenders.append(("external-mode-locked", "externalinuse", { _, _, c, _ in AnyView(ExternalModePanel(account: c, directory: state.directory!, close: {})) }))
            externalRenders.append(("sheet-reset-external", "external", { _, b, _, _ in
                AnyView(ResetSheet(account: b, creditID: nil, requestID: "r", expiresAt: b.nextReset?.expiresAt, retry: false, close: {})) }))
            externalRenders.append(("sheet-external-disconnect", "external", { _, _, _, source in AnyView(ExternalDisconnectSheet(source: source, close: {})) }))
            externalRenders.append(("sheet-external-disconnect-inuse", "externalinuse", { _, _, _, source in AnyView(ExternalDisconnectSheet(source: source, close: {})) }))
            externalRenders.append(("menubar-external", "externalinuse", { _, _, _, _ in AnyView(MenuBarPanel(openWindow: {})) }))
            for (name, scenario, make) in externalRenders {
                let (a, b, c, source) = externalViews(scenario)
                shot(name, make(a, b, c, source).background(Palette.card))
            }
            UserDefaults.standard.removeObject(forKey: ClaudeUse.key)
            Fixture.load("default", into: state)
            shot("sheet-token-quota", TokenQuotaSheet(close: {}))
            shot("sheet-code-relay", CodeRelaySheet(close: {}))
            shot("sheet-code-relay-uninstall", CodeRelayUninstallSheet(close: {}))
            Fixture.load("coderelayon", into: state)
            AppNavigation.shared.show(.claude, select: nil)
            shot("claude-coderelayon", DashboardView(), size: window)
            Fixture.load("coderelaydeskonly", into: state)
            shot("sheet-desktop-switch-nocode",
                 ClaudeSwitchSheet(request: ClaudeSwitchRequest(entryID: "desktop:h-nova", code: false, desk: true, choice: false), close: {}, login: {}))
            // Both sides can move: the switch sheet offers 一起换 / 只换 Code / 只换桌面.
            Fixture.load("claudeboth", into: state)
            shot("sheet-claude-switch",
                 ClaudeSwitchSheet(request: ClaudeSwitchRequest(entryID: "synthetic-claude-b", code: true, desk: true, choice: true), close: {}, login: {}))
            // A saved Claude account with two kinds of reset card to choose from.
            Fixture.load("claude2", into: state)
            let claudeB = state.directory!.accounts.first { $0.id == "synthetic-claude-b" }!
            shot("sheet-reset-claude", ResetSheet(account: claudeB, creditID: nil, requestID: "r", expiresAt: claudeB.nextReset?.expiresAt, retry: false, close: {}))
            for (name, scenario) in [("sheet-network-waiting", "netwaiting"), ("sheet-network-wrong", "netwrong")] {
                Fixture.load(scenario, into: state)
                shot(name, NetworkProgressSheet(close: {}, retry: { _ in }))
            }
            Fixture.load("netwaiting", into: state)
            _ = render(MenuBarPanel(openWindow: {}), size: nil, appearance: appearance, to: output.appendingPathComponent("\(appearance)-menubar-network-waiting.png"))
            // Only Claude 桌面's sign-ins with Code 与桌面 (12-01, C1): the Chat row's reminder and its button.
            UserDefaults.standard.set(ClaudeUse.both.rawValue, forKey: ClaudeUse.key)
            Fixture.load("chatonly", into: state)
            _ = render(MenuBarPanel(openWindow: {}), size: nil, appearance: appearance, to: output.appendingPathComponent("\(appearance)-menubar-chatonly.png"))
            UserDefaults.standard.removeObject(forKey: ClaudeUse.key)
            Fixture.load("default", into: state)
            ClaudeLogin.waiting(state)
            shot("sheet-login-claude", LoginView(provider: "claude").background(Palette.card))
            state.login = nil
            state.loginTarget = nil
            Fixture.load("connected", into: state)
            shot("sheet-switch-desktop", SwitchSheet(account: state.directory!.accounts.first { $0.id == "synthetic-nova" }!, close: {}).background(Palette.card))
            for (name, scenario, use) in [("sheet-desktop-connection-on", "connected", CodexUse.both), ("sheet-desktop-connection-unmanaged", "unmanaged", .both),
                                          ("sheet-switch-takeover", "unmanaged", .both), ("sheet-switch-plain", "hotoff", .both), ("sheet-switch-cli", "hotoff", .cli)] {
                UserDefaults.standard.set(use.rawValue, forKey: CodexUse.key)
                Fixture.load(scenario, into: state)
                let view = name.hasPrefix("sheet-desktop") ? AnyView(CodexConnectSheet(close: {}))
                    : AnyView(SwitchSheet(account: state.directory!.accounts.first { $0.id == "synthetic-nova" }!, close: {}))
                shot(name, view.background(Palette.card))
            }
            UserDefaults.standard.removeObject(forKey: CodexUse.key)
            Fixture.load("claude2", into: state)
            shot("sheet-switch-claude", SwitchSheet(account: state.directory!.accounts.first { $0.id == "synthetic-claude-b" }!, close: {}).background(Palette.card))
            // The service is gone: nothing it published stays on screen.
            state.isConnected = false
            state.directory = nil
            state.errorText = "后台服务已退出，账号和额度不再更新。重新连接后台服务后恢复。"
            AppNavigation.shared.show(.accounts)
            _ = render(DashboardView(), size: window, appearance: appearance, to: output.appendingPathComponent("\(appearance)-accounts-offline.png"))
            _ = render(MenuBarPanel(openWindow: {}), size: nil, appearance: appearance,
                       to: output.appendingPathComponent("\(appearance)-menubar-offline.png"))
            state.isConnected = true
            state.errorText = nil
            print("\(appearance)/offline")
        }
        print("Rendered with synthetic data only")
    }
}
