import SwiftUI

// MARK: 请求详情

struct UsageDetailSheet: View {
    let log: UsageLog
    let directory: AccountDirectory?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let tool = UsageTool(rawValue: log.appType) ?? .claude
        SheetScaffold(title: tool == .grokbuild ? "轮次用量" : "请求详情") {
            Grid(alignment: .leading, horizontalSpacing: 0, verticalSpacing: 9) {
                row("时间") { Text(Self.time(log.createdAt)) }
                row("账号") {
                    HStack(spacing: 7) {
                        UsageTile(tool: tool, unknown: UsageTool.isUnknown(log.providerId), size: 18)
                        AccountText(usageAccountName(log.providerId, directory: directory))
                    }
                }
                row("工具") { Text(tool == .claude ? "Claude Code" : tool.name) }
                if let calls = log.calls { row("模型调用") { Text("\(calls) 次") } }
                row("模型") { Text(log.model).textSelection(.enabled) }
            }
            .font(.system(size: 12.5))
            VStack(spacing: 0) {
                line("项目", "Tokens", "每百万", "花费", header: true)
                line("输入", log.freshInputTokens, log.inputCostUsd)
                line("输出", log.outputTokens, log.outputCostUsd)
                line("缓存写", log.cacheCreationTokens, log.cacheCreationCostUsd)
                line("缓存读", log.cacheReadTokens, log.cacheReadCostUsd)
                HStack {
                    Text("合计").fontWeight(.semibold).foregroundStyle(Palette.ink)
                    Spacer()
                    Text(log.priced ? UsageFormat.requestCost(log.cost) : tool == .grokbuild ? "未报告" : "未定价").fontWeight(.semibold)
                        .foregroundStyle(log.priced ? Palette.ink : Palette.attentionText)
                }
                .frame(height: 30)
                .overlay(alignment: .top) { Rectangle().fill(Palette.edge).frame(height: 0.5) }
            }
            .font(.system(size: 12)).foregroundStyle(Palette.ink2).monospacedDigit()
            .padding(.horizontal, 12).padding(.vertical, 4)
            .loopPanel()
            Text(tool == .grokbuild ? "使用 CLI 报告的费用。缓存包含在输入里，不重复相加。" : log.priced ? "按价格表折算；改价格只影响之后的记录。" : "这个模型还没有价格，补上后这条会重算。")
                .font(.system(size: 11)).foregroundStyle(Palette.ink3)
        } actions: {
            Button("关闭") { dismiss() }.buttonStyle(.pill(.secondary, height: 27)).keyboardShortcut(.cancelAction)
        }
    }

    private func row<Value: View>(_ label: String, @ViewBuilder value: () -> Value) -> some View {
        GridRow {
            Text(label).foregroundStyle(Palette.ink3).frame(width: 64, alignment: .leading)
            value().foregroundStyle(Palette.ink)
        }
    }

    private func line(_ label: String, _ tokens: Int, _ cost: String) -> some View {
        let value = Double(cost) ?? 0
        let price = tokens > 0 && value > 0 ? "$" + UsageFormat.price(String(format: "%.4f", value / Double(tokens) * 1_000_000)) : "—"
        return line(label, UsageFormat.count(tokens), price, UsageFormat.requestCost(value), header: false)
    }

    private func line(_ label: String, _ tokens: String, _ price: String, _ cost: String, header: Bool) -> some View {
        HStack(spacing: 10) {
            Text(label).frame(maxWidth: .infinity, alignment: .leading)
            Text(tokens).cell(80)
            Text(price).cell(74)
            Text(cost).cell(70)
        }
        .font(.system(size: header ? 11 : 12)).foregroundStyle(header ? Palette.ink3 : Palette.ink2)
        .frame(height: header ? 26 : 30)
    }

    static func time(_ timestamp: Double) -> String {
        let formatter = DateFormatter()
        formatter.dateFormat = "M 月 d 日 HH:mm:ss"
        return formatter.string(from: Date(timeIntervalSince1970: timestamp))
    }
}

// MARK: 价格表

// The models this range used, the ones without a price first and open for editing; any row opens on a click.
// Saving one the binary had no price for reprices its past requests (cc-switch's backfill).
struct UsagePriceSheet: View {
    let focus: String?
    let used: [UsageModelRow]
    @ObservedObject private var store = UsageStore.shared
    @Environment(\.dismiss) private var dismiss
    @State private var edits: [String: UsagePrice] = [:]
    @State private var showAll = false
    @State private var saving = false
    @State private var error: String?

    var body: some View {
        let known = store.pricing?.models ?? []
        let byId = Dictionary(known.map { ($0.modelId.lowercased(), $0) }, uniquingKeysWith: { first, _ in first })
        let usedIds = used.map(\.model)
        let unpriced = usedIds.filter { byId[$0.lowercased()] == nil }
        let priced = usedIds.compactMap { byId[$0.lowercased()] }
        let rest = showAll ? known.filter { !usedIds.map { $0.lowercased() }.contains($0.modelId.lowercased()) }.sorted { $0.modelId < $1.modelId } : []
        SheetScaffold(title: "价格表", lead: "美元 / 每百万 tokens，用来折算花费", width: 442) {
            VStack(spacing: 0) {
                HStack(spacing: 10) {
                    Text("模型").frame(maxWidth: .infinity, alignment: .leading)
                    ForEach(["输入", "输出", "缓存写", "缓存读"], id: \.self) { Text($0).cell(54) }
                }
                .font(.system(size: 11)).foregroundStyle(Palette.ink3).frame(height: 26)
                ScrollView {
                    VStack(spacing: 0) {
                        ForEach(unpriced, id: \.self) { model in
                            priceRow(UsagePrice(modelId: model, displayName: model, inputCostPerMillion: "", outputCostPerMillion: "",
                                                cacheReadCostPerMillion: "", cacheCreationCostPerMillion: ""), missing: true)
                        }
                        ForEach(priced + rest) { price in priceRow(price, missing: false) }
                    }
                }
                .frame(maxHeight: showAll ? 360 : 300)
                .fixedSize(horizontal: false, vertical: !showAll)
            }
            VStack(alignment: .leading, spacing: 6) {
                Text("补上价格后，这个模型以前没算出花费的记录会重算；改已有的价格只影响之后的记录。")
                Text(syncLine)
                if let error { Text(error).foregroundStyle(Palette.attentionText) }
            }
            .font(.system(size: 11)).foregroundStyle(Palette.ink3).fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 4) {
                Text("只列用到的 \(usedIds.count) 个 ·")
                Button(showAll ? "只看用到的" : "显示全部 \(known.count) 个") { showAll.toggle() }
                    .buttonStyle(.plain).foregroundStyle(Palette.deep).fontWeight(.medium)
            }
            .font(.system(size: 11.5)).foregroundStyle(Palette.ink2)
        } actions: {
            Button("取消") { dismiss() }.buttonStyle(.pill(.secondary, height: 27)).keyboardShortcut(.cancelAction)
            Button(saving ? "保存中…" : "完成") { save() }
                .buttonStyle(.pill(.primary, height: 27)).keyboardShortcut(.defaultAction).disabled(saving)
        }
        .task {
            await store.loadPricing()
            if let focus, edits[focus] == nil {
                edits[focus] = UsagePrice(modelId: focus, displayName: focus, inputCostPerMillion: "", outputCostPerMillion: "",
                                          cacheReadCostPerMillion: "", cacheCreationCostPerMillion: "")
            }
        }
    }

    private var syncLine: String {
        guard let synced = store.pricing?.syncedAt else { return "常用模型的价格每 6 小时按 models.dev 更新，手改的也会换成那边的价。" }
        return "常用模型的价格每 6 小时按 models.dev 更新（上次 \(When.text(synced / 1000))），手改的也会换成那边的价。"
    }

    @ViewBuilder private func priceRow(_ price: UsagePrice, missing: Bool) -> some View {
        let editing = missing || edits[price.modelId] != nil
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 1) {
                Text(price.modelId).font(.system(size: 12)).foregroundStyle(Palette.ink).lineLimit(1).truncationMode(.middle)
                if missing { Text("未定价").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(Palette.attentionText) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if editing {
                field(price, \.inputCostPerMillion, missing: missing)
                field(price, \.outputCostPerMillion, missing: missing)
                field(price, \.cacheCreationCostPerMillion, missing: missing)
                field(price, \.cacheReadCostPerMillion, missing: missing)
            } else {
                ForEach([price.inputCostPerMillion, price.outputCostPerMillion, price.cacheCreationCostPerMillion, price.cacheReadCostPerMillion],
                        id: \.self) { Text(UsageFormat.price($0)).cell(54) }
                    .font(.system(size: 12)).foregroundStyle(Palette.ink2).monospacedDigit()
            }
        }
        .padding(.horizontal, 8)
        .frame(height: missing ? 40 : 34)
        .background(missing ? Palette.attentionWash : .clear)
        .overlay(alignment: .top) { Rectangle().fill(Palette.divider).frame(height: 0.5) }
        .contentShape(Rectangle())
        .onTapGesture { if edits[price.modelId] == nil { edits[price.modelId] = price } }
        .help(editing ? "" : "点一下改这个模型的价格")
    }

    private func field(_ price: UsagePrice, _ key: WritableKeyPath<UsagePrice, String>, missing: Bool) -> some View {
        let binding = Binding<String>(
            get: { (edits[price.modelId] ?? price)[keyPath: key] },
            set: { value in
                var entry = edits[price.modelId] ?? price
                entry[keyPath: key] = value
                edits[price.modelId] = entry
            })
        return TextField("—", text: binding)
            .textFieldStyle(.plain).multilineTextAlignment(.trailing)
            .font(.system(size: 12)).monospacedDigit()
            .padding(.horizontal, 6).frame(width: 54, height: 22)
            .background(Palette.card, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(Palette.edge, lineWidth: 1))
    }

    private func save() {
        // A row left blank is not a price; one partly filled takes 0 for the rest, as cc-switch's form does.
        let entries = edits.values.compactMap { price -> UsagePrice? in
            let fields = [price.inputCostPerMillion, price.outputCostPerMillion, price.cacheReadCostPerMillion, price.cacheCreationCostPerMillion]
                .map { $0.trimmingCharacters(in: .whitespaces) }
            guard fields.contains(where: { !$0.isEmpty }) else { return nil }
            let numbers = fields.map { $0.isEmpty ? "0" : $0 }
            return UsagePrice(modelId: price.modelId, displayName: price.displayName, inputCostPerMillion: numbers[0],
                              outputCostPerMillion: numbers[1], cacheReadCostPerMillion: numbers[2], cacheCreationCostPerMillion: numbers[3])
        }
        if let bad = entries.first(where: { entry in
            [entry.inputCostPerMillion, entry.outputCostPerMillion, entry.cacheReadCostPerMillion, entry.cacheCreationCostPerMillion]
                .contains { Double($0).map { $0 < 0 } ?? true }
        }) {
            error = "\(bad.modelId) 的价格要写成不小于 0 的数字"
            return
        }
        guard !entries.isEmpty else { dismiss(); return }
        saving = true
        Task {
            error = await store.savePrices(entries)
            saving = false
            if error == nil { dismiss() }
        }
    }
}
