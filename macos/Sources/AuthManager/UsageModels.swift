import Foundation
import SwiftUI

// The usage page (v0.45): what `usage-service query` answers (services/usage, derived from cc-switch 4.0.50).
// Costs come as decimal strings, as cc-switch keeps them; tokens and counts are integers. The page reads the
// usage database through that binary itself (UsageBackend); the service only imports.

struct UsageSummary: Decodable, Equatable, Sendable {
    let totalRequests: Int
    let totalCost: String
    // Input, output and both cache counts: what the model processed.
    let realTotalTokens: Int
    let cacheHitRate: Double
    var incomplete: Int? = nil
    var cost: Double { Double(totalCost) ?? 0 }
}

struct UsageAppSummary: Decodable, Equatable, Sendable {
    let appType: String
    let summary: UsageSummary
}

// One column of a trend: an hour (today) or a day; `date` is RFC 3339 in local time.
struct UsageBucket: Decodable, Equatable, Sendable {
    let date: String
    let requestCount: Int
    let totalCost: String
    // Fresh input and output only; with the cache counts it is what the hero calls Tokens.
    let totalTokens: Int
    let totalCacheCreationTokens: Int
    let totalCacheReadTokens: Int
    var cost: Double { Double(totalCost) ?? 0 }
    var tokens: Int { totalTokens + totalCacheCreationTokens + totalCacheReadTokens }
}

struct UsageAccountRow: Decodable, Equatable, Sendable {
    // The AuthBaton account ID, or a placeholder for usage no account could be found for.
    let providerId: String
    let appType: String
    let requestCount: Int
    let totalTokens: Int
    let totalCost: String
    let cacheReadTokens: Int
    let cacheableInputTokens: Int
    var cost: Double { Double(totalCost) ?? 0 }
    var hitRate: Double? { cacheableInputTokens > 0 ? Double(cacheReadTokens) / Double(cacheableInputTokens) : nil }
}

struct UsageModelRow: Decodable, Equatable, Sendable {
    let model: String
    let requestCount: Int
    let totalTokens: Int
    let totalCost: String
    let avgCostPerRequest: String
    var cost: Double { Double(totalCost) ?? 0 }
}

struct UsageDashboard: Decodable, Equatable, Sendable {
    let summary: UsageSummary
    // The period before this one, for 「上 7 天」; none for 全部.
    let previous: UsageSummary?
    let byApp: [UsageAppSummary]
    let trendsByApp: [String: [UsageBucket]]
    let heatmap: [UsageBucket]
    let accounts: [UsageAccountRow]
    let models: [UsageModelRow]
    let firstDate: String?
    // When the service last finished an import, in unix milliseconds; nil before the first.
    let lastSync: Double?
}

struct UsageLog: Decodable, Equatable, Sendable, Identifiable {
    let requestId: String
    let providerId: String
    let appType: String
    let model: String
    let freshInputTokens: Int
    let outputTokens: Int
    let cacheReadTokens: Int
    let cacheCreationTokens: Int
    let inputCostUsd: String
    let outputCostUsd: String
    let cacheReadCostUsd: String
    let cacheCreationCostUsd: String
    let totalCostUsd: String
    let createdAt: Double
    var calls: Int? = nil
    var costMissing: Bool? = nil
    var incomplete: Bool? = nil
    var id: String { requestId }
    var cost: Double { Double(totalCostUsd) ?? 0 }
    var priced: Bool { if let costMissing { return !costMissing }; return cost > 0 || freshInputTokens + outputTokens + cacheReadTokens + cacheCreationTokens == 0 }
}

struct UsageLogPage: Decodable, Equatable, Sendable {
    let data: [UsageLog]
    let total: Int
    let page: Int
}

// One model's price, US dollars per million tokens.
struct UsagePrice: Codable, Equatable, Sendable, Identifiable {
    var modelId: String
    var displayName: String
    var inputCostPerMillion: String
    var outputCostPerMillion: String
    var cacheReadCostPerMillion: String
    var cacheCreationCostPerMillion: String
    var id: String { modelId }
}

struct UsagePricing: Decodable, Equatable, Sendable {
    let models: [UsagePrice]
    // When the common models' prices last came from models.dev, unix milliseconds.
    let syncedAt: Double?
}

// The service's import (IPC usage.status / usage.sync).
struct UsageServiceStatus: Decodable, Equatable, Sendable {
    struct Run: Decodable, Equatable, Sendable {
        let at: Double
    }
    let available: Bool
    let running: Bool
    let last: Run?
}

// What the page asks `usage-service query`; the keys are the binary's.
struct UsageRequest: Encodable, Equatable, Sendable {
    var op: String
    var start: Int?
    var end: Int?
    var app: String?
    var account: String?
    var model: String?
    var previousStart: Int?
    var previousEnd: Int?
    var page: Int?
    var pageSize: Int?
    var entry: UsagePrice?
}

protocol UsageBackend: Sendable {
    // The `result` of one query, as JSON.
    func query(_ request: UsageRequest) async throws -> Data
    func status() async -> UsageServiceStatus?
    func relayPace(provider: String) async -> RelayPaceReply?
    // Asks the service to import at its next tick.
    func syncSoon() async
}

struct UsageFailure: LocalizedError {
    let message: String
    var errorDescription: String? { message }
}

// MARK: Filters

// Tools in the order their columns stack, bottom up, and their legend reads: Codex next to Antigravity would be
// too close in colour for some readers (dataviz check, 12-08), so Claude sits between them.
enum UsageTool: String, CaseIterable, Sendable {
    case codex, claude, agy, grokbuild

    var name: String {
        switch self {
        case .codex: "Codex"
        case .claude: "Claude"
        case .agy: "Antigravity"
        case .grokbuild: "Grok"
        }
    }
    // The name the rest of the app uses for the tool (GlyphTile, Glyph.provider).
    var provider: String { self == .agy ? "antigravity" : rawValue }
    var color: Color {
        switch self {
        case .codex: Palette.codex
        case .claude: Palette.claude
        case .agy: Palette.antigravity
        case .grokbuild: Palette.brand
        }
    }
    // cc-switch's placeholder for usage no account was found for.
    var unknownAccount: String {
        switch self {
        case .codex: "_codex_session"
        case .claude: "_session"
        case .agy: "_agy_session"
        case .grokbuild: "_grok_session"
        }
    }

    // The tool a model belongs to, for the model table's tile.
    static func of(model: String) -> UsageTool {
        let id = model.lowercased()
        if id.hasPrefix("claude") { return .claude }
        if id.hasPrefix("grok") { return .grokbuild }
        if id.hasPrefix("gemini") { return .agy }
        return .codex
    }

    static func isUnknown(_ account: String) -> Bool { allCases.contains { $0.unknownAccount == account } }
}

enum UsageRange: String, CaseIterable, Sendable {
    case today, week, month, all

    var title: String {
        switch self {
        case .today: "今天"
        case .week: "7 天"
        case .month: "30 天"
        case .all: "全部"
        }
    }

    private var days: Int {
        switch self {
        case .today: 1
        case .week: 7
        case .month: 30
        case .all: 0
        }
    }

    // From midnight, counted in calendar days so a daylight-saving change does not shift the start.
    func start(now: Date, calendar: Calendar = .current) -> Date? {
        guard self != .all else { return nil }
        return calendar.date(byAdding: .day, value: 1 - days, to: calendar.startOfDay(for: now))
    }

    // The same number of whole days before `start`: 昨天, 上 7 天, 上 30 天.
    func previous(now: Date, calendar: Calendar = .current) -> (Date, Date)? {
        guard let start = start(now: now, calendar: calendar),
              let from = calendar.date(byAdding: .day, value: -days, to: start) else { return nil }
        return (from, start)
    }

    var previousName: String {
        switch self {
        case .today: "昨天"
        case .week: "上 7 天"
        case .month: "上 30 天"
        case .all: ""
        }
    }
}

enum UsageMetric: String, CaseIterable, Sendable {
    case cost, tokens, requests

    var title: String {
        switch self {
        case .cost: "花费"
        case .tokens: "Tokens"
        case .requests: "请求"
        }
    }

    func value(_ bucket: UsageBucket) -> Double {
        switch self {
        case .cost: bucket.cost
        case .tokens: Double(bucket.tokens)
        case .requests: Double(bucket.requestCount)
        }
    }

    func value(_ summary: UsageSummary) -> Double {
        switch self {
        case .cost: summary.cost
        case .tokens: Double(summary.realTotalTokens)
        case .requests: Double(summary.totalRequests)
        }
    }

    func text(_ value: Double, axis: Bool = false) -> String {
        switch self {
        case .cost: axis ? UsageFormat.dollars(value) : UsageFormat.cost(value)
        case .tokens: axis ? UsageFormat.tokenAxis(value) : UsageFormat.tokens(Int(value.rounded())).joined()
        case .requests: UsageFormat.count(Int(value.rounded()))
        }
    }
}

enum UsageTab: String, CaseIterable, Sendable {
    case accounts, models, logs

    var title: String {
        switch self {
        case .accounts: "按账号"
        case .models: "按模型"
        case .logs: "请求明细"
        }
    }
}

// MARK: Formatting

enum UsageFormat {
    private static let grouped: NumberFormatter = {
        let formatter = NumberFormatter()
        formatter.numberStyle = .decimal
        formatter.groupingSeparator = ","
        formatter.decimalSeparator = "."
        formatter.usesGroupingSeparator = true
        return formatter
    }()

    static func count(_ value: Int) -> String { grouped.string(from: NSNumber(value: value)) ?? "\(value)" }

    private static func fixed(_ value: Double, _ digits: Int) -> String {
        grouped.minimumFractionDigits = digits
        grouped.maximumFractionDigits = digits
        defer { grouped.minimumFractionDigits = 0; grouped.maximumFractionDigits = 0 }
        return grouped.string(from: NSNumber(value: value)) ?? String(format: "%.\(digits)f", value)
    }

    // $1,284.60; a cost too small for cents still shows it is not nothing.
    static func cost(_ value: Double) -> String {
        if value > 0 && value < 0.005 { return "<$0.01" }
        return "$" + fixed(value, 2)
    }

    // One request: four places, as cc-switch shows them.
    static func requestCost(_ value: Double) -> String { "$" + fixed(value, 4) }

    // Whole dollars for axes and the sidebar: $331; under $10 keeps cents.
    static func dollars(_ value: Double) -> String {
        value >= 10 || value == 0 ? "$" + fixed(value.rounded(), 0) : "$" + fixed(value, 2)
    }

    // The hero's cost in three sizes: "$", "1,284", ".60".
    static func heroCost(_ value: Double) -> (String, String, String) {
        let cents = (value * 100).rounded()
        let whole = (cents / 100).rounded(.down)
        let fraction = Int(cents - whole * 100)
        return ("$", fixed(whole, 0), String(format: ".%02d", fraction))
    }

    // 8,255 · 9,410 万 · 21.4 亿: the number and its unit apart, so the unit can be set smaller.
    static func tokens(_ value: Int) -> [String] {
        let amount = Double(value)
        if amount >= 100_000_000 { return [fixed(amount / 100_000_000, amount >= 10_000_000_000 ? 0 : 1), " 亿"] }
        if amount >= 10_000 { return [fixed((amount / 10_000).rounded(), 0), " 万"] }
        return [count(value)]
    }

    // A request's average: three places under a dollar ($0.111), cents above.
    static func average(_ value: Double) -> String {
        value < 1 ? "$" + fixed(value, 3) : cost(value)
    }

    // A gridline: 40 亿, 2.5 亿, 500 万, without the hero's fixed decimal.
    static func tokenAxis(_ value: Double) -> String {
        if value >= 100_000_000 { return trimmed(value / 100_000_000) + " 亿" }
        if value >= 10_000 { return trimmed(value / 10_000) + " 万" }
        return count(Int(value))
    }

    private static func trimmed(_ value: Double) -> String {
        value == value.rounded() ? fixed(value, 0) : fixed(value, 1)
    }

    static func percent(_ fraction: Double) -> String { String(format: "%.1f%%", fraction * 100) }

    // A price per million: 4, 0.20, 0.125 (no trailing zeros past the cents).
    static func price(_ text: String) -> String {
        guard let value = Double(text) else { return text }
        if value == value.rounded() { return fixed(value, 0) }
        let two = fixed(value, 2)
        return Double(two.replacingOccurrences(of: ",", with: "")) == value ? two : String(format: "%g", value)
    }
}

// MARK: Trend columns

// What the trend chart draws: one column per hour (今天), day, or month (全部 over two months).
struct UsageColumn: Identifiable, Equatable {
    enum Span { case hour, day, month }
    let id: Int
    let start: Date
    let span: Span
    let label: String
    let sub: String?
    let current: Bool
    var values: [UsageTool: Double]
    var total: Double { values.values.reduce(0, +) }

    var title: String {
        let calendar = Calendar.current
        let parts = calendar.dateComponents([.year, .month, .day, .hour, .weekday], from: start)
        switch span {
        case .hour: return "\(parts.month ?? 0) 月 \(parts.day ?? 0) 日 \(parts.hour ?? 0):00"
        case .day: return "\(parts.month ?? 0) 月 \(parts.day ?? 0) 日 周\(When.weekday(parts.weekday))"
        case .month: return "\(parts.year ?? 0) 年 \(parts.month ?? 0) 月"
        }
    }

    // The buckets of each tool, side by side, folded into months when 全部 runs past two months.
    static func build(_ series: [UsageTool: [UsageBucket]], metric: UsageMetric, range: UsageRange, now: Date = Date()) -> [UsageColumn] {
        let calendar = Calendar.current
        let parser = ISO8601DateFormatter()
        var starts: [Date] = []
        var values: [Date: [UsageTool: Double]] = [:]
        for (tool, buckets) in series {
            for bucket in buckets {
                guard let date = parser.date(from: bucket.date) else { continue }
                if values[date] == nil { starts.append(date); values[date] = [:] }
                values[date]![tool, default: 0] += metric.value(bucket)
            }
        }
        starts.sort()
        let hourly = range == .today
        let monthly = range == .all && starts.count > 62
        var columns: [UsageColumn] = []
        for date in starts {
            let key = monthly ? calendar.date(from: calendar.dateComponents([.year, .month], from: date))! : date
            if let last = columns.last, last.start == key {
                for (tool, value) in values[date] ?? [:] { columns[columns.count - 1].values[tool, default: 0] += value }
                continue
            }
            let parts = calendar.dateComponents([.year, .month, .day, .hour, .weekday], from: key)
            let span: Span = hourly ? .hour : monthly ? .month : .day
            let label: String
            var sub: String? = nil
            switch span {
            case .hour: label = "\(parts.hour ?? 0) 时"
            case .day: label = "\(parts.month ?? 0)/\(parts.day ?? 0)"
            case .month:
                label = "\(parts.month ?? 0)月"
                if columns.isEmpty || parts.month == 1 { sub = "\(parts.year ?? 0)" }
            }
            columns.append(UsageColumn(id: columns.count, start: key, span: span, label: label, sub: sub, current: false,
                                       values: values[date] ?? [:]))
        }
        guard !columns.isEmpty else { return [] }
        // Weekdays under the days of a week; 今天 (or this hour, this month) under the last column when it is now.
        let lastIndex = columns.count - 1
        let last = columns[lastIndex]
        let isNow: Bool
        switch last.span {
        case .hour: isNow = calendar.isDate(last.start, equalTo: now, toGranularity: .hour)
        case .day: isNow = calendar.isDate(last.start, inSameDayAs: now)
        case .month: isNow = calendar.isDate(last.start, equalTo: now, toGranularity: .month)
        }
        if columns.count <= 7 && last.span == .day {
            for index in columns.indices {
                columns[index] = columns[index].with(sub: "周" + When.weekday(calendar.component(.weekday, from: columns[index].start)))
            }
        }
        if isNow {
            columns[lastIndex] = columns[lastIndex].with(sub: last.span == .day && columns.count <= 7 ? "今天" : columns[lastIndex].sub, current: true)
            if last.span == .day && columns.count > 7 { columns[lastIndex] = columns[lastIndex].with(label: "今天") }
        }
        return columns
    }

    private func with(label: String? = nil, sub: String?? = nil, current: Bool? = nil) -> UsageColumn {
        UsageColumn(id: id, start: start, span: span, label: label ?? self.label, sub: sub ?? self.sub, current: current ?? self.current, values: values)
    }
}

// MARK: Store

@MainActor
final class UsageStore: ObservableObject {
    static let shared = UsageStore()

    // Set at launch (UsageBackend.swift); the preview sets its own.
    var backend: (any UsageBackend)?

    @Published var tool: UsageTool? = nil { didSet { if oldValue != tool { toolChanged() } } }
    @Published var range: UsageRange = .week { didSet { if oldValue != range { reload() } } }
    @Published var account: String? = nil { didSet { if oldValue != account { reload() } } }
    @Published var metric: UsageMetric = .cost
    @Published var tab: UsageTab = .accounts { didSet { if tab == .logs && logs == nil { loadLogs() } } }
    @Published var logPage = 0 { didSet { if oldValue != logPage { loadLogs() } } }

    @Published private(set) var dashboard: UsageDashboard?
    @Published private(set) var logs: UsageLogPage?
    @Published private(set) var pricing: UsagePricing?
    @Published private(set) var status: UsageServiceStatus?
    @Published private(set) var todayCost: Double?
    @Published private(set) var loading = false
    @Published private(set) var error: String?
    // The service has been asked to import; the refresh pill spins until its next result lands.
    @Published private(set) var syncing = false

    private var generation = 0
    private var watcher: Task<Void, Never>?
    private var pageVisible = false
    private var lastImport: Double?
    private var syncAsked: Double?
    private var day = Calendar.current.startOfDay(for: Date())

    static let logPageSize = 50

    private func toolChanged() {
        // An account of another tool would leave nothing to show.
        if let account, let tool, let row = dashboard?.accounts.first(where: { $0.providerId == account }), row.appType != tool.rawValue {
            self.account = nil
        }
        reload()
    }

    private func scope(_ op: String, now: Date = Date()) -> UsageRequest {
        var request = UsageRequest(op: op)
        request.start = range.start(now: now).map { Int($0.timeIntervalSince1970) }
        request.end = Int(now.timeIntervalSince1970)
        request.app = tool?.rawValue
        request.account = account
        return request
    }

    private func decode<T: Decodable>(_ type: T.Type, _ request: UsageRequest) async throws -> T {
        guard let backend else { throw UsageFailure(message: "这个构建没有带用量统计程序") }
        return try JSONDecoder().decode(type, from: try await backend.query(request))
    }

    // The dashboard for the current filters; a newer request wins over one still running. Other filters list
    // other requests, from their first page. With the same filters (an import ended, a new day) the page of
    // requests being read stays, and stays on screen until it has been read again.
    func reload(sameFilters: Bool = false) {
        generation += 1
        let mine = generation
        var request = scope("dashboard")
        if let (from, to) = range.previous(now: Date()) {
            request.previousStart = Int(from.timeIntervalSince1970)
            request.previousEnd = Int(to.timeIntervalSince1970)
        }
        loading = true
        if !(sameFilters && tab == .logs) { logs = nil }
        if !sameFilters, logPage != 0 { logPage = 0 }
        Task {
            do {
                let result = try await decode(UsageDashboard.self, request)
                guard mine == generation else { return }
                dashboard = result
                error = nil
                if tab == .logs { loadLogs() }
            } catch {
                guard mine == generation else { return }
                self.error = error.localizedDescription
            }
            if mine == generation { loading = false }
        }
    }

    func loadLogs() {
        var request = scope("logs")
        request.page = logPage
        request.pageSize = Self.logPageSize
        let mine = generation
        Task {
            // Two pages asked for in a row can answer in either order: only the one being shown is kept.
            guard let page = try? await decode(UsageLogPage.self, request), mine == generation, page.page == logPage else { return }
            logs = page
        }
    }

    func loadPricing() async {
        pricing = try? await decode(UsagePricing.self, UsageRequest(op: "pricing"))
    }

    // Saves edited prices; the binary then prices the requests that had none for these models.
    func savePrices(_ entries: [UsagePrice]) async -> String? {
        for entry in entries {
            do {
                var request = UsageRequest(op: "pricing_update")
                request.entry = entry
                _ = try await backend?.query(request)
            } catch {
                return error.localizedDescription
            }
        }
        await loadPricing()
        reload()
        await refreshToday()
        return nil
    }

    func refreshToday() async {
        var request = UsageRequest(op: "summary")
        request.start = Int(Calendar.current.startOfDay(for: Date()).timeIntervalSince1970)
        request.end = Int(Date().timeIntervalSince1970)
        todayCost = (try? await decode(UsageSummary.self, request))?.cost
    }

    // The page came into view: show what is there, and have the service import what is new.
    func pageAppeared() {
        pageVisible = true
        reload()
        // Flipping between pages does not start an import each time: one in the last minute is fresh enough.
        if (status?.last?.at).map({ Date().timeIntervalSince1970 - $0 > 60 }) ?? true { requestSync() }
    }

    func pageDisappeared() { pageVisible = false }

    func requestSync() {
        guard let backend else { return }
        syncing = true
        syncAsked = Date().timeIntervalSince1970
        Task {
            await backend.syncSoon()
            await poll()
        }
    }

    // While the window is open: notice each finished import (and a new day) and reread what it changed.
    func watch() {
        guard watcher == nil else { return }
        watcher = Task { [weak self] in
            await self?.refreshToday()
            while !Task.isCancelled {
                await self?.poll()
                try? await Task.sleep(for: .seconds(self?.syncing == true ? 3 : 20))
            }
        }
    }

    func stopWatching() {
        watcher?.cancel()
        watcher = nil
    }

    private func poll() async {
        guard let backend else { return }
        let current = await backend.status()
        status = current
        let finished = current?.last?.at
        let changed = finished != nil && lastImport != nil && finished != lastImport
        // The first import this window sees: news only when the page has nothing yet.
        let firstSeen = finished != nil && lastImport == nil
        if finished != nil { lastImport = finished }
        let today = Calendar.current.startOfDay(for: Date())
        let newDay = today != day
        day = today
        if changed || newDay {
            await refreshToday()
            if pageVisible { reload(sameFilters: true) }
        } else if firstSeen && pageVisible && dashboard != nil && dashboard?.lastSync == nil {
            reload(sameFilters: true)
        }
        // The import asked for has run (its start is after the ask), or there is no service to run it.
        if syncing, let asked = syncAsked,
           current?.available != true || (current?.running == false && (finished ?? 0) >= asked - 1) {
            syncing = false
        }
    }
}
