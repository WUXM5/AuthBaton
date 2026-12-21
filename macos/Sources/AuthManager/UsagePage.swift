import SwiftUI

// 用量 (v0.45, canvas 12-08 稿 A): what this Mac's Claude Code, Codex and Antigravity sessions used, by account, priced
// at public API rates. Everything on the page comes from UsageStore; the service only imports.
struct UsagePage: View {
    @EnvironmentObject private var service: ServiceController
    @ObservedObject private var store = UsageStore.shared
    @State private var detail: UsageLog?
    @State private var prices: UsagePriceRequest?

    var body: some View {
        PageScaffold(title: "用量", subtitle: Text(store.tool == .grokbuild ? "本机会话记录 · 费用由 Grok CLI 报告" : "本机会话记录 · API 价折算，Grok 费用单列"), glyph: .usage, spacing: 14) {
            RefreshPill(checkedAt: store.dashboard?.lastSync.map { $0 / 1000 }, busy: store.syncing,
                        help: "每 10 分钟自动读一次本机的会话记录；点一下立即读") { store.requestSync() }
                .disabled(store.backend == nil)
        } content: {
            UsageFilters(store: store, directory: service.directories.accounts)
            content
        }
        .onChange(of: store.tool) { _, tool in
            if tool == .grokbuild {
                Task {
                    await service.grok(.init(action: "usage"))
                    store.requestSync()
                }
            }
        }
        .onAppear { store.pageAppeared() }
        .onDisappear { store.pageDisappeared() }
        .sheet(item: $detail) { log in UsageDetailSheet(log: log, directory: service.directories.accounts) }
        .sheet(item: $prices) { request in UsagePriceSheet(focus: request.focus, used: store.dashboard?.models ?? []) }
    }

    @ViewBuilder private var content: some View {
        if let dashboard = store.dashboard, dashboard.lastSync != nil {
            UsageHero(dashboard: dashboard, range: store.range, grok: store.tool == .grokbuild, account: store.account.map { usageAccountName($0, directory: service.directories.accounts) })
            UsageTrendCard(store: store, dashboard: dashboard)
            UsageTableCard(store: store, dashboard: dashboard, directory: service.directories.accounts,
                           openDetail: { detail = $0 }, openPrices: { prices = UsagePriceRequest(focus: $0) })
            UsageHeatmapCard(dashboard: dashboard, metric: store.metric)
        } else if store.dashboard != nil {
            UsageImporting(running: store.status?.running == true || store.syncing, available: store.status?.available != false)
        } else if let error = store.error {
            Text(error).font(.system(size: 12)).foregroundStyle(Palette.ink3)
                .frame(maxWidth: .infinity).padding(.vertical, 51).loopCard()
        } else {
            ProgressView().controlSize(.small).frame(maxWidth: .infinity).padding(.vertical, 51)
        }
    }
}

struct UsagePriceRequest: Identifiable {
    // The model to fill in first (补价格), or nil for the whole table.
    let focus: String?
    var id: String { focus ?? "" }
}

// The name an account goes by on this page: its AuthBaton name, 未知账号 for usage no account was found for.
func usageAccountName(_ id: String, directory: AccountDirectory?) -> String {
    if id == "_grok_session" { return "未归属" }
    if let row = directory?.grok?.accounts.first(where: { $0.id == id }) { return row.label }
    if UsageTool.isUnknown(id) { return "未知账号" }
    if let account = directory?.accounts.first(where: { $0.id == id }) { return account.displayName }
    if let account = directory?.antigravity?.accounts.first(where: { $0.id == id }) { return account.label }
    return "已移除的账号"
}

// MARK: Filters

private struct UsageFilters: View {
    @ObservedObject var store: UsageStore
    let directory: AccountDirectory?

    var body: some View {
        HStack(spacing: 10) {
            PillSegments(segments: [.init(value: nil, title: "全部")] + UsageTool.allCases.map {
                .init(value: Optional($0), title: $0.name, glyph: .provider($0.provider))
            }, selection: store.tool) { store.tool = $0 }
            if let account = store.account {
                let tool = store.dashboard?.accounts.first { $0.providerId == account }.flatMap { UsageTool(rawValue: $0.appType) }
                HStack(spacing: 6) {
                    if let tool { Icon(.provider(tool.provider), size: 12) }
                    AccountText(usageAccountName(account, directory: directory)).lineLimit(1)
                    Button { store.account = nil } label: { Icon(.close, size: 10, color: Palette.deep) }
                        .buttonStyle(.plain)
                        .accessibilityLabel("不再只看这个账号")
                }
                .font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.deep)
                .padding(.leading, 8).padding(.trailing, 7).frame(height: 24)
                .background(Palette.wash, in: Capsule())
                .overlay(Capsule().strokeBorder(Palette.brand.opacity(0.3), lineWidth: 0.5))
            }
            Spacer(minLength: 10)
            PillSegments(segments: UsageRange.allCases.map { .init(value: $0, title: $0.title) }, selection: store.range) { store.range = $0 }
        }
    }
}

// MARK: Hero

private struct UsageHero: View {
    let dashboard: UsageDashboard
    let range: UsageRange
    let grok: Bool
    let account: String?

    var body: some View {
        let summary = dashboard.summary
        WeightedColumns(weights: [1.25, 1, 1, 1]) {
            cell(label: costLabel, divider: false) {
                let (sign, whole, cents) = UsageFormat.heroCost(summary.cost)
                HStack(alignment: .firstTextBaseline, spacing: 0) {
                    Text(sign).font(.system(size: 26, weight: .semibold)).foregroundStyle(Palette.ink2).padding(.trailing, 2)
                    Text(whole).font(.system(size: 48, weight: .bold)).kerning(-1.4)
                    Text(cents).font(.system(size: 26, weight: .semibold)).foregroundStyle(Palette.ink2)
                }
                .lineLimit(1).minimumScaleFactor(0.6)
            } note: {
                Text(note).font(.system(size: 11.5)).foregroundStyle(Palette.ink3).lineLimit(1)
            }
            cell(label: Text("请求")) {
                Text(UsageFormat.count(summary.totalRequests)).font(.system(size: 24, weight: .semibold)).kerning(-0.5)
            } note: { EmptyView() }
            cell(label: Text("Tokens")) {
                unit(UsageFormat.tokens(summary.realTotalTokens))
            } note: { EmptyView() }
            cell(label: Text("缓存命中")) {
                if summary.realTotalTokens > 0 {
                    unit([String(format: "%.1f", summary.cacheHitRate * 100), "%"])
                } else {
                    unit(["—"])
                }
            } note: { EmptyView() }
        }
        .padding(.horizontal, 20).padding(.vertical, 18)
        .loopCard()
    }

    private var costLabel: some View {
        AccountText(grok ? "CLI 报告费用" : account.map { "\($0) · 等价 API 花费" } ?? "等价 API 花费")
    }

    private var note: String {
        if grok, let n = dashboard.summary.incomplete, n > 0 { return "\(n) 条不完整 · 仅计已知费用" }
        if let previous = dashboard.previous { return "\(range.previousName) \(UsageFormat.cost(previous.cost))" }
        if range == .all, let first = dashboard.firstDate { return "从 \(first.replacingOccurrences(of: "-", with: "/")) 起" }
        return " "
    }

    private func unit(_ parts: [String]) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 2) {
            Text(parts[0]).font(.system(size: 24, weight: .semibold)).kerning(-0.5)
            if parts.count > 1 {
                Text(parts[1].trimmingCharacters(in: .whitespaces)).font(.system(size: 14, weight: .semibold)).foregroundStyle(Palette.ink2)
            }
        }
    }

    private func cell<Value: View, Note: View>(label: some View, divider: Bool = true, @ViewBuilder value: () -> Value,
                                              @ViewBuilder note: () -> Note) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 5) {
                label.font(.system(size: 12)).foregroundStyle(Palette.ink2).lineLimit(1)
                if !divider {
                    Icon(.info, size: 12, color: Palette.ink3)
                        .help("按各模型的公开 API 价折算。订阅账号实际不按这个扣费，只用来比较各账号、各模型用了多少。")
                }
            }
            value().frame(height: 54, alignment: .bottomLeading).padding(.bottom, 3)
            note()
        }
        .frame(maxWidth: .infinity, alignment: .topLeading)
        .padding(.leading, divider ? 20 : 0)
        .overlay(alignment: .leading) { if divider { Rectangle().fill(Palette.edge.opacity(0.8)).frame(width: 0.5) } }
    }
}

// Columns in proportion to their weights, laid out once at the width they get.
struct WeightedColumns: Layout {
    let weights: [CGFloat]

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? 760
        let total = weights.reduce(0, +)
        let height = subviews.enumerated().map { index, view in
            view.sizeThatFits(ProposedViewSize(width: width * weights[index] / total, height: nil)).height
        }.max() ?? 0
        return CGSize(width: width, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let total = weights.reduce(0, +)
        var x = bounds.minX
        for (index, view) in subviews.enumerated() {
            let width = bounds.width * weights[index] / total
            view.place(at: CGPoint(x: x, y: bounds.minY), proposal: ProposedViewSize(width: width, height: bounds.height))
            x += width
        }
    }
}

// MARK: First import

private struct UsageImporting: View {
    let running: Bool
    let available: Bool
    @State private var phase: CGFloat = 0

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(alignment: .top, spacing: 10) {
                Icon(.refresh, size: 14, color: Palette.solid)
                    .frame(width: 26, height: 26)
                    .background(Palette.wash, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                VStack(alignment: .leading, spacing: 2) {
                    Text(available ? "正在读取本机的会话记录" : "后台服务还没开始读会话记录").font(.system(size: 13, weight: .semibold))
                    Text(available ? "第一次要把 Claude Code、Codex、Antigravity 的历史都读一遍，大约半分钟"
                                   : "后台服务连上后会自动读取")
                        .font(.system(size: 11.5)).foregroundStyle(Palette.ink3)
                }
            }
            if available {
                GeometryReader { geometry in
                    Capsule().fill(Palette.wash)
                        .overlay(alignment: .leading) {
                            Capsule().fill(Palette.brand).frame(width: geometry.size.width * 0.3)
                                .offset(x: geometry.size.width * 0.7 * phase)
                        }
                        .clipShape(Capsule())
                }
                .frame(height: 4)
                .onAppear { withAnimation(.easeInOut(duration: 1.2).repeatForever(autoreverses: true)) { phase = 1 } }
            }
        }
        .padding(.horizontal, 20).padding(.vertical, 18)
        .frame(maxWidth: .infinity, alignment: .leading)
        .loopCard()
    }
}
