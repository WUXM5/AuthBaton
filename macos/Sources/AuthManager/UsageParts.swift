import SwiftUI

// MARK: Trend

struct UsageTrendCard: View {
    @ObservedObject var store: UsageStore
    let dashboard: UsageDashboard

    var body: some View {
        // One tool when the page is narrowed to a tool or to one account.
        let accountTool = store.account.flatMap { id in dashboard.accounts.first { $0.providerId == id } }.flatMap { UsageTool(rawValue: $0.appType) }
        let tools = (store.tool ?? accountTool).map { [$0] } ?? UsageTool.allCases.filter { $0 != .grokbuild }
        let series = Dictionary(uniqueKeysWithValues: tools.map { ($0, dashboard.trendsByApp[$0.rawValue] ?? []) })
        let columns = UsageColumn.build(series, metric: store.metric, range: store.range)
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 16) {
                Text(title(columns.first?.span)).font(.system(size: 13, weight: .semibold))
                HStack(spacing: 16) {
                    ForEach(tools, id: \.self) { tool in
                        HStack(spacing: 0) {
                            RoundedRectangle(cornerRadius: 2.5).fill(tool.color).frame(width: 9, height: 9).padding(.trailing, 6)
                            Text(tool.name).foregroundStyle(Palette.ink2)
                            Text(store.metric.text(total(tool))).fontWeight(.semibold).monospacedDigit().padding(.leading, 5)
                        }
                    }
                }
                .font(.system(size: 12))
                Spacer(minLength: 8)
                PillSegments(segments: UsageMetric.allCases.map { .init(value: $0, title: $0.title) }, selection: store.metric,
                             select: { store.metric = $0 }, compact: true)
            }
            UsageChart(columns: columns, tools: tools, metric: store.metric)
                .frame(height: 214)
        }
        .padding(.horizontal, 18).padding(.top, 14).padding(.bottom, 10)
        .loopCard()
    }

    private func title(_ span: UsageColumn.Span?) -> String {
        let per = span == .hour ? "每小时" : span == .month ? "每月" : "每天"
        return store.metric == .cost ? per + "花费" : "\(per) \(store.metric.title)"
    }

    private func total(_ tool: UsageTool) -> Double {
        dashboard.byApp.first { $0.appType == tool.rawValue }.map { store.metric.value($0.summary) } ?? 0
    }
}

// Stacked columns, one tool per segment in a fixed order, a 2 pt gap between segments and a rounded top. Hovering a
// column shows what each tool used then.
struct UsageChart: View {
    let columns: [UsageColumn]
    let tools: [UsageTool]
    let metric: UsageMetric
    // The preview draws one column hovered; a synthetic pointer does not hover.
    static var previewHover: Int?
    @State private var hovered: Int? = UsageChart.previewHover

    private let top: CGFloat = 24, base: CGFloat = 174
    private var scale: Scale { Scale(max: columns.map(\.total).max() ?? 0, whole: metric != .cost) }
    // Room for the widest gridline label (a token axis reads "7,500 万").
    private var left: CGFloat {
        max(44, (scale.ticks.map { Self.width(metric.text($0, axis: true)) }.max() ?? 0) + 14)
    }

    private static func width(_ text: String, weight: NSFont.Weight = .regular) -> CGFloat {
        ceil((text as NSString).size(withAttributes: [.font: NSFont.systemFont(ofSize: 11, weight: weight)]).width)
    }

    var body: some View {
        GeometryReader { geometry in
            let width = geometry.size.width
            let left = self.left
            let scale = self.scale
            let slot = columns.isEmpty ? 0 : (width - left - 4) / CGFloat(columns.count)
            ZStack(alignment: .topLeading) {
                Canvas { context, _ in
                    draw(&context, width: width, left: left, scale: scale, slot: slot)
                }
                if columns.allSatisfy({ $0.total == 0 }) {
                    Text("这段时间没有用量").font(.system(size: 12)).foregroundStyle(Palette.ink3)
                        .frame(width: width - left, height: base - top).offset(x: left, y: top)
                }
                if let hovered, columns.indices.contains(hovered), columns[hovered].total > 0 {
                    PageTip(position: .inside(x: tipX(hovered, left: left, slot: slot, width: width), y: 34)) {
                        tooltip(columns[hovered])
                    }
                }
            }
            .contentShape(Rectangle())
            .onContinuousHover { phase in
                switch phase {
                case .active(let point):
                    let index = Int((point.x - left) / max(slot, 1))
                    hovered = point.x >= left && columns.indices.contains(index) ? index : nil
                case .ended: hovered = nil
                }
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(columns.map { "\($0.label) \(metric.text($0.total))" }.joined(separator: "，"))
    }

    private func draw(_ context: inout GraphicsContext, width: CGFloat, left: CGFloat, scale: Scale, slot: CGFloat) {
        let height = base - top
        let empty = columns.allSatisfy { $0.total == 0 }
        // Gridlines and their labels; with nothing to show, only the baseline and its $0.
        for (index, tick) in scale.ticks.enumerated() where !empty || index == 0 {
            let y = base - CGFloat(tick / scale.top) * height
            var line = Path()
            line.move(to: CGPoint(x: left, y: y))
            line.addLine(to: CGPoint(x: width - 4, y: y))
            context.stroke(line, with: .color(index == 0 ? Palette.dash : Palette.divider), lineWidth: 1)
            context.draw(Text(metric.text(tick, axis: true)).font(.system(size: 11)).foregroundColor(Palette.ink3).monospacedDigit(),
                         at: CGPoint(x: left - 10, y: y), anchor: .trailing)
        }
        let bar = min(24, max(4, slot * 0.55))
        let stride = max(1, Int((Double(columns.count) / 10).rounded(.up)))
        for column in columns {
            let center = left + slot * (CGFloat(column.id) + 0.5)
            if column.id == hovered && column.total > 0 {
                let band = min(slot - 4, 58)
                context.fill(Path(roundedRect: CGRect(x: center - band / 2, y: top - 10, width: band, height: 212 - top + 10), cornerRadius: 8),
                             with: .color(Palette.panel))
            }
            // Bottom up; every drawn segment at least 3 pt so a small tool still shows, 2 pt apart.
            var y = base
            let drawn = tools.filter { (column.values[$0] ?? 0) > 0 }
            for (index, tool) in drawn.enumerated() {
                let value = column.values[tool] ?? 0
                let h = max(3, CGFloat(value / scale.top) * height)
                let rect = CGRect(x: center - bar / 2, y: y - h, width: bar, height: h)
                let shape = index == drawn.count - 1
                    ? UnevenRoundedRectangle(topLeadingRadius: min(4, h), topTrailingRadius: min(4, h)).path(in: rect)
                    : Path(rect)
                context.fill(shape, with: .color(tool.color))
                y -= h + 2
            }
            if column.current && column.total > 0 {
                let label = metric.text(column.total)
                let half = Self.width(label, weight: .semibold) / 2
                context.draw(Text(label).font(.system(size: 11, weight: .semibold)).foregroundColor(Palette.ink2).monospacedDigit(),
                             at: CGPoint(x: min(center, width - half - 2), y: y - 6), anchor: .bottom)
            }
            if column.id % stride == 0 || column.current || column.id == columns.count - 1 {
                let weight: Font.Weight = column.current ? .semibold : .regular
                context.draw(Text(column.label).font(.system(size: 11, weight: weight)).foregroundColor(column.current ? Palette.ink : Palette.ink3).monospacedDigit(),
                             at: CGPoint(x: center, y: 191), anchor: .center)
                if let sub = column.sub {
                    context.draw(Text(sub).font(.system(size: 10.5, weight: weight)).foregroundColor(column.current ? Palette.ink : Palette.disabled),
                                 at: CGPoint(x: center, y: 205), anchor: .center)
                }
            }
        }
    }

    // Left of the column when there is room, so the pointer never covers the numbers.
    private func tipX(_ index: Int, left: CGFloat, slot: CGFloat, width: CGFloat) -> CGFloat {
        let center = left + slot * (CGFloat(index) + 0.5)
        let leftSide = center - slot / 2 - 186 - 6
        return leftSide >= left ? leftSide : min(center + slot / 2 + 6, width - 186)
    }

    private func tooltip(_ column: UsageColumn) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(column.title).font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.ink).padding(.bottom, 6)
            ForEach(tools, id: \.self) { tool in
                HStack(spacing: 7) {
                    RoundedRectangle(cornerRadius: 2).fill(tool.color).frame(width: 8, height: 8)
                    Text(tool.name)
                    Spacer(minLength: 8)
                    Text(metric.text(column.values[tool] ?? 0)).foregroundStyle(Palette.ink).monospacedDigit()
                }
                .frame(height: 19)
            }
            if tools.count > 1 {
                HStack {
                    Text("合计")
                    Spacer()
                    Text(metric.text(column.total)).fontWeight(.semibold).foregroundStyle(Palette.ink).monospacedDigit()
                }
                .frame(height: 19)
                .padding(.top, 5)
                .overlay(alignment: .top) { Rectangle().fill(Palette.edge).frame(height: 0.5) }
                .padding(.top, 5)
            }
        }
        .font(.system(size: 11.5)).foregroundStyle(Palette.ink2)
        .padding(.horizontal, 11).padding(.vertical, 9)
        .frame(width: 186)
        .background(Palette.card, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Palette.edge, lineWidth: 0.5))
        .shadow(color: .black.opacity(0.12), radius: 13, y: 10)
    }

    // A round step (1, 2, 2.5 or 5 times a power of ten) and the gridlines it gives, at most about five.
    // Requests and tokens are counted (whole): their labels are whole numbers, so the step is one too, never
    // under 1 and never 2.5, or two gridlines would read the same and others as rounded.
    struct Scale {
        let ticks: [Double]
        let top: Double

        init(max: Double, whole: Bool = false) {
            guard max > 0 else { ticks = [0]; top = 1; return }
            let raw = whole ? Swift.max(1, max / 4) : max / 4
            let magnitude = pow(10, floor(log10(raw)))
            let residual = raw / magnitude
            let step = (residual <= 1 ? 1 : residual <= 2 ? 2 : residual <= 2.5 && !(whole && magnitude == 1) ? 2.5 : residual <= 5 ? 5 : 10) * magnitude
            let count = Int((max / step).rounded(.up))
            ticks = (0...count).map { Double($0) * step }
            top = Double(count) * step
        }
    }
}

// MARK: Tables

struct UsageTableCard: View {
    @ObservedObject var store: UsageStore
    let dashboard: UsageDashboard
    let directory: AccountDirectory?
    let openDetail: (UsageLog) -> Void
    let openPrices: (String?) -> Void

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                PillSegments(segments: UsageTab.allCases.map { .init(value: $0, title: store.tool == .grokbuild && $0 == .logs ? "轮次明细" : $0.title) }, selection: store.tab) { store.tab = $0 }
                Spacer()
                if store.tool == .grokbuild {
                    Text("按模型调用计数 · 未知账号保留为未归属").font(.system(size: 11)).foregroundStyle(Palette.ink3)
                } else {
                    Button { openPrices(nil) } label: {
                        HStack(spacing: 6) {
                            Icon(.tag, size: 13, color: Palette.ink2)
                            Text("价格表")
                        }
                        .font(.system(size: 12, weight: .medium)).foregroundStyle(Palette.ink)
                        .padding(.horizontal, 6).frame(height: 26)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
            }
            .padding(.horizontal, 18).padding(.top, 14).padding(.bottom, 6)
            switch store.tab {
            case .accounts: accounts
            case .models: models
            case .logs: logs
            }
        }
        .padding(.bottom, 6)
        .loopCard()
    }

    // MARK: 按账号

    private var accounts: some View {
        let rows = dashboard.accounts.sorted { $0.cost > $1.cost }
        let top = rows.map(\.cost).max() ?? 0
        return VStack(spacing: 0) {
            HStack(spacing: 14) {
                Text("账号").frame(maxWidth: .infinity, alignment: .leading)
                Text("请求").cell(64); Text("Tokens").cell(76); Text("缓存命中").cell(60); Text("花费").cell(84); Color.clear.cell(92)
            }
            .modifier(UsageHeader())
            ForEach(rows, id: \.providerId) { row in
                let tool = UsageTool(rawValue: row.appType) ?? .claude
                let unknown = UsageTool.isUnknown(row.providerId)
                AccountButton { store.account = store.account == row.providerId ? nil : row.providerId } label: {
                    HStack(spacing: 14) {
                        UsageWho(tool: tool, name: usageAccountName(row.providerId, directory: directory),
                                 sub: unknown ? (tool == .grokbuild ? "Grok · 缺少可核实的账号记录" : "\(tool.name) · 开始记录账号之前") : tool.name, unknown: unknown)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        Text(UsageFormat.count(row.requestCount)).cell(64)
                        Text(UsageFormat.tokens(row.totalTokens).joined()).cell(76)
                        Text(row.hitRate.map(UsageFormat.percent) ?? "—").cell(60)
                        Text(UsageFormat.cost(row.cost)).fontWeight(.semibold).foregroundStyle(Palette.ink).cell(84)
                        UsageShare(fraction: top > 0 ? row.cost / top : 0).cell(92, .leading)
                    }
                    .modifier(UsageLine(selected: store.account == row.providerId))
                }
                .help(store.account == row.providerId ? "再点一下看全部账号" : "只看这个账号")
            }
            if rows.isEmpty { UsageEmptyRows() }
        }
    }

    // MARK: 按模型

    private var models: some View {
        let rows = dashboard.models.sorted { $0.cost == $1.cost ? $0.totalTokens > $1.totalTokens : $0.cost > $1.cost }
        let top = rows.map(\.cost).max() ?? 0
        return VStack(spacing: 0) {
            HStack(spacing: 14) {
                Text("模型").frame(maxWidth: .infinity, alignment: .leading)
                Text("请求").cell(64); Text("Tokens").cell(76); Text("每次均价").cell(72); Text("花费").cell(84); Color.clear.cell(92)
            }
            .modifier(UsageHeader())
            ForEach(rows, id: \.model) { row in
                let tool: UsageTool = store.tool == .grokbuild ? .grokbuild : UsageTool.of(model: row.model)
                let unpriced = store.tool != .grokbuild && row.cost == 0 && row.totalTokens > 0
                HStack(spacing: 14) {
                    UsageWho(tool: tool, name: row.model, sub: tool.name, unknown: false)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    Text(UsageFormat.count(row.requestCount)).cell(64)
                    Text(UsageFormat.tokens(row.totalTokens).joined()).cell(76)
                    Text(unpriced ? "—" : UsageFormat.average(Double(row.avgCostPerRequest) ?? 0)).cell(72)
                    Group {
                        if unpriced {
                            Text("未定价").font(.system(size: 11, weight: .semibold)).foregroundStyle(Palette.attentionText)
                                .padding(.horizontal, 7).padding(.vertical, 1)
                                .background(Palette.attentionFill, in: RoundedRectangle(cornerRadius: 5, style: .continuous))
                        } else {
                            Text(UsageFormat.cost(row.cost)).fontWeight(.semibold).foregroundStyle(Palette.ink)
                        }
                    }
                    .cell(84)
                    Group {
                        if unpriced {
                            Button("补价格") { openPrices(row.model) }
                                .buttonStyle(.plain).font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.attentionText)
                        } else {
                            UsageShare(fraction: top > 0 ? row.cost / top : 0)
                        }
                    }
                    .cell(92, .leading)
                }
                .modifier(UsageLine(selected: false))
            }
            if rows.isEmpty { UsageEmptyRows() }
        }
    }

    // MARK: 请求明细

    private var logs: some View {
        VStack(spacing: 0) {
            HStack(spacing: 14) {
                Text("时间").cell(62, .leading)
                Text("账号").cell(112, .leading)
                Text("模型").frame(maxWidth: .infinity, alignment: .leading)
                Text("输入").cell(58); Text("输出").cell(58); Text("缓存读").cell(74); Text("缓存写").cell(64); Text("花费").cell(68)
            }
            .modifier(UsageHeader())
            if let page = store.logs {
                ForEach(page.data) { log in
                    let tool = UsageTool(rawValue: log.appType) ?? .claude
                    AccountButton { openDetail(log) } label: {
                        HStack(spacing: 14) {
                            Text(time(log.createdAt)).cell(62, .leading)
                            HStack(spacing: 7) {
                                UsageTile(tool: tool, unknown: UsageTool.isUnknown(log.providerId), size: 18)
                                AccountText(usageAccountName(log.providerId, directory: directory)).foregroundStyle(Palette.ink).lineLimit(1)
                            }
                            .cell(112, .leading)
                            Text(log.model).truncationMode(.middle).frame(maxWidth: .infinity, alignment: .leading)
                            Text(UsageFormat.count(log.freshInputTokens)).cell(58)
                            Text(UsageFormat.count(log.outputTokens)).cell(58)
                            Text(log.cacheReadTokens > 0 ? UsageFormat.count(log.cacheReadTokens) : "—").cell(74)
                            Text(log.cacheCreationTokens > 0 ? UsageFormat.count(log.cacheCreationTokens) : "—").cell(64)
                            Group {
                                if log.priced {
                                    Text(UsageFormat.requestCost(log.cost)).fontWeight(.semibold).foregroundStyle(Palette.ink)
                                } else {
                                    Text(log.appType == "grokbuild" ? "未报告" : "未定价").fontWeight(.semibold).foregroundStyle(Palette.attentionText)
                                }
                            }
                            .cell(68)
                        }
                        .modifier(UsageLine(selected: false, height: 40))
                    }
                }
                if page.data.isEmpty { UsageEmptyRows() }
                HStack(spacing: 10) {
                    Text("共 \(UsageFormat.count(page.total)) 条 · 明细留 30 天，更早的只有每天合计")
                    Spacer()
                    let pages = max(1, (page.total + UsageStore.logPageSize - 1) / UsageStore.logPageSize)
                    Button { store.logPage -= 1 } label: { Icon(.chevronLeft, size: 13, color: Palette.ink2) }
                        .buttonStyle(.plain).disabled(store.logPage == 0).opacity(store.logPage == 0 ? 0.4 : 1)
                        .accessibilityLabel("上一页")
                    Text("\(store.logPage + 1) / \(pages)").monospacedDigit().foregroundStyle(Palette.ink2)
                    Button { store.logPage += 1 } label: { Icon(.chevronRight, size: 13, color: Palette.ink2) }
                        .buttonStyle(.plain).disabled(store.logPage + 1 >= pages).opacity(store.logPage + 1 >= pages ? 0.4 : 1)
                        .accessibilityLabel("下一页")
                }
                .font(.system(size: 11.5)).foregroundStyle(Palette.ink3)
                .padding(.horizontal, 18).frame(height: 36)
                .overlay(alignment: .top) { Rectangle().fill(Palette.divider).frame(height: 0.5) }
            } else {
                ProgressView().controlSize(.small).frame(maxWidth: .infinity).padding(.vertical, 30)
            }
        }
    }

    private func time(_ timestamp: Double) -> String {
        let date = Date(timeIntervalSince1970: timestamp)
        let formatter = DateFormatter()
        formatter.dateFormat = Calendar.current.isDateInToday(date) ? "HH:mm:ss" : "M/d HH:mm"
        return formatter.string(from: date)
    }
}

extension View {
    // A fixed table column; numbers sit on the right.
    func cell(_ width: CGFloat, _ alignment: Alignment = .trailing) -> some View {
        frame(width: width, alignment: alignment)
    }
}

private struct UsageHeader: ViewModifier {
    func body(content: Content) -> some View {
        content.font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
            .padding(.horizontal, 18).frame(height: 30)
    }
}

private struct UsageLine: ViewModifier {
    let selected: Bool
    var height: CGFloat = 46
    @State private var hover = false

    func body(content: Content) -> some View {
        content.font(.system(size: 12.5)).foregroundStyle(Palette.ink2).monospacedDigit().lineLimit(1)
            .padding(.horizontal, 18).frame(minHeight: height)
            .background(selected ? Palette.wash : hover ? Palette.hover : .clear)
            .overlay(alignment: .top) { Rectangle().fill(Palette.divider).frame(height: 0.5) }
            .contentShape(Rectangle())
            .onHover { hover = $0 }
    }
}

private struct UsageEmptyRows: View {
    var body: some View {
        Text("这段时间没有用量").font(.system(size: 12)).foregroundStyle(Palette.ink3)
            .frame(maxWidth: .infinity).frame(height: 60)
            .overlay(alignment: .top) { Rectangle().fill(Palette.divider).frame(height: 0.5) }
    }
}

// A tool's tile, or the dashed question mark of usage no account was found for.
struct UsageTile: View {
    let tool: UsageTool
    let unknown: Bool
    var size: CGFloat = 26

    var body: some View {
        if unknown {
            Icon(.question, size: size * 0.5, color: Palette.disabled)
                .frame(width: size * 0.85, height: size * 0.85)
                .overlay(RoundedRectangle(cornerRadius: size * 0.24, style: .continuous)
                    .strokeBorder(Palette.dashStrong, style: StrokeStyle(lineWidth: 1, dash: [2.5, 2])))
                .frame(width: size, height: size)
        } else {
            GlyphTile(provider: tool.provider, size: size)
        }
    }
}

private struct UsageWho: View {
    let tool: UsageTool
    let name: String
    let sub: String
    let unknown: Bool
    @State private var explain = false

    var body: some View {
        HStack(spacing: 10) {
            UsageTile(tool: tool, unknown: unknown)
                .onHover { explain = unknown && $0 }
                .popover(isPresented: $explain, arrowEdge: .bottom) { UsageUnknownNote() }
            VStack(alignment: .leading, spacing: 1) {
                AccountText(name).font(.system(size: 13, weight: unknown ? .medium : .semibold))
                    .foregroundStyle(unknown ? Palette.ink2 : Palette.ink).lineLimit(1).truncationMode(.middle)
                Text(sub).font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
            }
        }
    }
}

struct UsageUnknownNote: View {
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("分不到账号的用量").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.ink)
            Text("AuthBaton 从这一版开始记录每个工具在用哪个账号。之前的 Claude 和 Antigravity 用量只知道是哪个工具，记在这里；用 AuthBaton 没管理的登录时也记在这里。")
            Text("Codex 的会话自带账号，以前的也能分开。")
        }
        .font(.system(size: 12)).foregroundStyle(Palette.ink2).lineSpacing(2)
        .fixedSize(horizontal: false, vertical: true)
        .frame(width: 300, alignment: .leading)
        .padding(.horizontal, 14).padding(.vertical, 12)
    }
}

private struct UsageShare: View {
    let fraction: Double
    var body: some View {
        Capsule().fill(Palette.chip).frame(height: 4)
            .overlay(alignment: .leading) {
                GeometryReader { geometry in
                    Capsule().fill(Palette.brand).frame(width: max(fraction > 0 ? 4 : 0, geometry.size.width * fraction))
                }
            }
    }
}

// MARK: Heatmap

struct UsageHeatmapCard: View {
    let dashboard: UsageDashboard
    let metric: UsageMetric
    @State private var hovered: Int?

    private static let ramp: [Color] = [Palette.divider, Palette.soft, Palette.heat2, Palette.heat3, Palette.brand, Palette.deep]

    var body: some View {
        let days = Days(dashboard.heatmap, metric: metric)
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                Text("过去一年").font(.system(size: 13, weight: .semibold))
                Text("\(days.active) 天有用量 · 按每天\(metric.title)").font(.system(size: 12)).foregroundStyle(Palette.ink2)
                Spacer()
                HStack(spacing: 4) {
                    Text("少")
                    ForEach(0..<6, id: \.self) { level in
                        RoundedRectangle(cornerRadius: 2.5).fill(Self.ramp[level]).frame(width: 11, height: 11)
                    }
                    Text("多")
                }
                .font(.system(size: 11)).foregroundStyle(Palette.ink3)
            }
            GeometryReader { geometry in
                let grid = Grid(width: geometry.size.width, start: days.start)
                ZStack(alignment: .topLeading) {
                    Canvas { context, _ in
                        for (index, label) in grid.months where grid.x(index) + 26 <= geometry.size.width {
                            context.draw(Text(label).font(.system(size: 11)).foregroundColor(Palette.ink3),
                                         at: CGPoint(x: grid.x(index), y: 6), anchor: .leading)
                        }
                        for (row, label) in [(0, "一"), (2, "三"), (4, "五")] {
                            context.draw(Text(label).font(.system(size: 10.5)).foregroundColor(Palette.ink3),
                                         at: CGPoint(x: 0, y: grid.y(row) + grid.cell / 2), anchor: .leading)
                        }
                        for (index, value) in days.values.enumerated() {
                            let rect = CGRect(x: grid.x(index / 7), y: grid.y(index % 7), width: grid.cell, height: grid.cell)
                            context.fill(Path(roundedRect: rect, cornerRadius: 2.5), with: .color(Self.ramp[days.level(value)]))
                        }
                    }
                    if let hovered, days.values.indices.contains(hovered) {
                        Text("\(days.title(hovered)) · \(metric.text(days.values[hovered]))")
                            .font(.system(size: 11, weight: .medium)).foregroundStyle(Palette.ink).monospacedDigit()
                            .padding(.horizontal, 8).frame(height: 22)
                            .background(Palette.card, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                            .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(Palette.edge, lineWidth: 0.5))
                            .shadow(color: .black.opacity(0.1), radius: 6, y: 3)
                            .fixedSize()
                            .offset(x: min(grid.x(hovered / 7), geometry.size.width - 150), y: grid.y(hovered % 7) - 26)
                            .allowsHitTesting(false)
                    }
                }
                .contentShape(Rectangle())
                .onContinuousHover { phase in
                    switch phase {
                    case .active(let point): hovered = grid.index(at: point).flatMap { days.values.indices.contains($0) ? $0 : nil }
                    case .ended: hovered = nil
                    }
                }
            }
            .frame(height: 20 + 7 * 14)
        }
        .padding(.horizontal, 18).padding(.vertical, 14)
        .loopCard()
    }

    // 53 weeks down to today, Monday first, one value per day.
    struct Days {
        let start: Date
        let values: [Double]
        let active: Int
        private let thresholds: [Double]

        init(_ buckets: [UsageBucket], metric: UsageMetric, now: Date = Date()) {
            var calendar = Calendar.current
            calendar.firstWeekday = 2
            let today = calendar.startOfDay(for: now)
            let week = calendar.dateInterval(of: .weekOfYear, for: today)?.start ?? today
            let first = calendar.date(byAdding: .weekOfYear, value: -52, to: week) ?? week
            start = first
            var byDay: [String: Double] = [:]
            for bucket in buckets { byDay[String(bucket.date.prefix(10)), default: 0] += metric.value(bucket) }
            let formatter = DateFormatter()
            formatter.dateFormat = "yyyy-MM-dd"
            let count = (calendar.dateComponents([.day], from: first, to: today).day ?? 0) + 1
            let days = (0..<count).map { offset in
                byDay[formatter.string(from: calendar.date(byAdding: .day, value: offset, to: first)!)] ?? 0
            }
            values = days
            let nonzero = days.filter { $0 > 0 }.sorted()
            active = nonzero.count
            thresholds = nonzero.isEmpty ? [] : [0.2, 0.4, 0.6, 0.8].map { nonzero[min(nonzero.count - 1, Int(Double(nonzero.count) * $0))] }
        }

        func level(_ value: Double) -> Int {
            guard value > 0 else { return 0 }
            return 1 + thresholds.filter { value > $0 }.count
        }

        func title(_ index: Int) -> String {
            let date = Calendar.current.date(byAdding: .day, value: index, to: start) ?? start
            let parts = Calendar.current.dateComponents([.month, .day], from: date)
            return "\(parts.month ?? 0) 月 \(parts.day ?? 0) 日"
        }
    }

    struct Grid {
        let cell: CGFloat
        let gap: CGFloat = 2
        let left: CGFloat = 26
        let top: CGFloat = 20
        let months: [(Int, String)]

        init(width: CGFloat, start: Date) {
            cell = max(6, min(13, floor((width - left - 52 * gap) / 53)))
            var labels: [(Int, String)] = []
            let calendar = Calendar.current
            for week in 0..<53 {
                let monday = calendar.date(byAdding: .weekOfYear, value: week, to: start)!
                let month = calendar.component(.month, from: monday)
                let previous = week == 0 ? nil : calendar.component(.month, from: calendar.date(byAdding: .weekOfYear, value: week - 1, to: start)!)
                if month != previous && (labels.last.map { week - $0.0 >= 3 } ?? true) { labels.append((week, "\(month)月")) }
            }
            months = labels
        }

        func x(_ column: Int) -> CGFloat { left + CGFloat(column) * (cell + gap) }
        func y(_ row: Int) -> CGFloat { top + CGFloat(row) * (cell + gap) }
        func index(at point: CGPoint) -> Int? {
            let column = Int((point.x - left) / (cell + gap)), row = Int((point.y - top) / (cell + gap))
            guard point.x >= left, point.y >= top, (0..<53).contains(column), (0..<7).contains(row) else { return nil }
            return column * 7 + row
        }
    }
}
