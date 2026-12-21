import SwiftUI

private func dollars(_ cents: Int) -> String {
    "$\(cents / 100)." + String(format: "%02d", cents % 100)
}

extension GrokStatus.Reading {
    var due: When.Due? { When.due(Date(timeIntervalSince1970: end)) }
    var clock: String { due?.clockText("回满") ?? "等待重新查询" }
}

private struct GrokPrompt: Identifiable {
    let id = UUID()
    let title: String
    let detail: String
    let button: String
    let request: GrokRequest
    init(_ title: String, _ detail: String, _ button: String, _ request: GrokRequest) {
        self.title = title
        self.detail = detail
        self.button = button
        self.request = request
    }
}
private struct ConfirmGrok: View {
    @EnvironmentObject private var service: ServiceController
    @Environment(\.dismiss) private var dismiss
    let prompt: GrokPrompt
    var body: some View {
        SheetScaffold(title: prompt.title, width: 430) {
            Text(prompt.detail).font(.system(size: 13)).foregroundStyle(Palette.ink2)
                .fixedSize(horizontal: false, vertical: true).lineSpacing(4)
        } actions: {
            Button("取消") { dismiss() }.buttonStyle(.pill(.secondary, height: 27)).keyboardShortcut(.cancelAction)
            Button(prompt.button) {
                var req = prompt.request
                req.confirm = true
                dismiss()
                Task { await service.grok(req) }
            }.buttonStyle(.pill(.primary, height: 27))
        }
    }
}

private struct GrokStartup: View {
    @EnvironmentObject private var service: ServiceController
    @Environment(\.dismiss) private var dismiss
    let status: GrokStatus
    @State private var enabled = true
    var body: some View {
        SheetScaffold(title: "终端启动方式", width: 448) {
            HStack {
                VStack(alignment: .leading, spacing: 4) {
                    Text("直接启动时启用无感换号").font(.system(size: 13, weight: .semibold))
                    Text("开启后直接输入 grok 即可。").foregroundStyle(Palette.ink3)
                }
                Spacer()
                Toggle("Leader", isOn: $enabled).toggleStyle(.switch).controlSize(.small)
            }
            VStack(alignment: .leading, spacing: 7) {
                HStack { Text(status.dir + "/config.toml").lineLimit(1).truncationMode(.middle); Spacer(); Pill("预览") }
                Divider()
                Text("[cli]\nuse_leader = \(enabled ? "true" : "false")").font(.system(size: 12, design: .monospaced))
            }.padding(13).loopPanel()
            Text("只影响这台 Mac 以后新开的交互终端。同组窗口共享登录。单次跳过可用 grok --no-leader。")
                .fixedSize(horizontal: false, vertical: true)
            if status.managed {
                Text("已检测到其他登录或自定义配置，原设置会保留。请先切到空白独立组。").foregroundStyle(Palette.attentionText)
            } else {
                Text("登录助手需在选择云端或外部账号时单独确认。").foregroundStyle(Palette.ink3)
            }
        } actions: {
            if status.edited {
                Button("恢复原设置") { apply(.init(action: "restore", confirm: true)) }.buttonStyle(.plain)
                Spacer()
            }
            Button("取消") { dismiss() }.buttonStyle(.pill(.secondary, height: 27)).keyboardShortcut(.cancelAction)
            Button("应用") { apply(.init(action: "leader", enabled: enabled, confirm: true)) }
                .buttonStyle(.pill(.primary, height: 27)).disabled(status.managed)
        }.font(.system(size: 12))
    }
    private func apply(_ req: GrokRequest) { dismiss(); Task { await service.grok(req) } }
}

private struct GrokQueueEntry: Identifiable {
    let account: GrokStatus.Account
    let rank: Int
    let native: Bool
    var id: String { account.id }
    var place: String { "第 \(rank) 位" }
}

struct GrokPage: View {
    @EnvironmentObject private var service: ServiceController
    @State private var prompt: GrokPrompt?
    @State private var startup = false
    @State private var records = false
    @AppStorage("grokbuild.deckExpanded") private var wide = false
    @State private var openRow: String?
    @State private var drawer = false
    @State private var editing: String?
    @State private var showFees = false
    @State private var showOverage = false
    @State private var webLogin: GrokWeek.Request?
    @State private var weekly: (GrokWeek.Request, GrokWeek)?
    @State private var webFailure: (GrokWeek.Request, GrokWeek.Failure)?
    @Environment(\.grokWeeklyRead) private var readWeek
    @State private var showLaunch = false
    @State private var adding = false
    @State private var leadAfterImport = false

    var body: some View {
        Group {
            if let s = service.directories.grok {
                PageScaffold(title: "Grok", subtitle: Text(subtitle(s)), provider: "grokbuild", spacing: 13) {
                    RefreshPill(checkedAt: s.checked > 0 ? s.checked : nil, busy: s.busy) { run(.init(action: "refresh")) }
                    settings(s)
                    add(s)
                } content: {
                    if s.busy || service.accountError != nil || s.message != nil || s.review != nil || (s.group == 1 && s.current == nil)
                        || s.needsStartupOffer {
                        messages(s)
                    }
                    if s.bound && s.current == nil {
                        Text(s.remote.leaseStatus ?? "正在核对独立组授权…").foregroundStyle(Palette.ink2)
                    } else if s.accounts.isEmpty { discovery(s) }
                    else {
                        if let current = s.current { stage(s, current) }
                        else { discovery(s) }
                        relay(s)
                        queue(s)
                    }
                    if !s.remote.external.isEmpty { external(s) }
                }
                .sheet(item: $webLogin) { target in
                    if let current = s.current, current.id == target.account, current.dashboard == target.identity {
                        let latest = GrokWeek.Request(current) ?? target
                        GrokUsageLogin(target: latest, label: current.label + " · " + current.team) { amount in
                            weekly = (latest, amount)
                            webFailure = nil
                        }
                    } else {
                        VStack {
                            Text("在用账号已改变，请重新选择。")
                            Button("关闭") { webLogin = nil }
                        }.padding()
                    }
                }
                .sheet(isPresented: $startup) { GrokStartup(status: s) }
                .sheet(isPresented: $records) { history(s) }
                .onAppear { if s.checked == 0 && !s.busy { run(.init(action: "inspect")) } }
                .onChange(of: s.busy) { _, busy in
                    if !busy && leadAfterImport {
                        leadAfterImport = false
                        if s.current != nil && s.leader != true { startup = true }
                    }
                }
            } else {
                PageScaffold(title: "Grok") { Text("等待连接账号服务…") }
            }
        }
        .sheet(item: $prompt) { ConfirmGrok(prompt: $0) }
    }

    private func run(_ request: GrokRequest) { Task { await service.grok(request) } }
    private func subtitle(_ s: GrokStatus) -> String {
        if let row = s.current {
            let action = row.cloud ? "已选" : "登录"
            return "\(s.accounts.count) 个账号 · \(s.groupName)\(action) \(row.label) · Grok CLI"
        }
        return "\(s.groupName) · \(s.installed ? "Grok CLI " + (s.version ?? "") : "未安装 Grok CLI")"
    }
    private var launchCommand: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("使用独立配置目录启动").fontWeight(.medium)
            Text("GROK_HOME=\"$HOME/.grok-authbaton\" grok --leader --leader-socket \"$HOME/.grok-authbaton/leader.sock\"")
                .font(.system(size: 11, design: .monospaced)).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
        }
    }
    private func messages(_ s: GrokStatus) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if s.busy {
                HStack {
                    ProgressView().controlSize(.small)
                    Text("正在检查登录或额度…")
                    if let code = s.userCode { Text("设备码 \(code)").textSelection(.enabled) }
                    Spacer()
                    Button("停止等待") { run(.init(action: "stop")) }.buttonStyle(.plain)
                }
            } else if let message = service.accountError ?? s.message {
                Text(message).foregroundStyle(Palette.deep).textSelection(.enabled)
            }
            if let review = s.review {
                HStack {
                    Text("确认新登录").fontWeight(.medium)
                    AccountText(name: review.label)
                    Text(review.team ?? "个人")
                    Spacer()
                    Button("放弃") { run(.init(action: "discard")) }.buttonStyle(.pill(.secondary, height: 24))
                    Button("保存到本机") { run(.init(action: "accept", account: review.id, confirm: true)) }
                        .buttonStyle(.pill(.primary, height: 24))
                }.padding(12).loopCard().disabled(s.busy)
            }
            if s.group == 1 && s.current == nil { launchCommand }
            if s.needsStartupOffer {
                HStack {
                    Text("以后直接输入 grok 即可启用 Leader。")
                    Spacer()
                    Button("设置启动方式") { startup = true }.buttonStyle(.pill(.secondary, height: 23))
                }.padding(10).background(Palette.wash, in: RoundedRectangle(cornerRadius: 10))
            }
        }.font(.system(size: 12))
    }
    private func add(_ s: GrokStatus) -> some View {
        Button { adding = true } label: {
            HStack(spacing: 5) {
                Icon(.plus, size: 12, color: .white, weight: 2)
                Text("添加账号")
            }
        }
        .buttonStyle(.pill(.primary, height: 27)).disabled(s.busy)
        .popover(isPresented: $adding, arrowEdge: .bottom) {
            VStack(alignment: .leading, spacing: 12) {
                Button("检查本机登录") { adding = false; run(.init(action: "inspect")) }
                Button("浏览器登录…") { adding = false; login(false) }
                Button("设备码登录…") { adding = false; login(true) }
                Button("从个人云端选择…") { adding = false; AppNavigation.shared.show(.cloud) }
            }.buttonStyle(.plain).padding(16)
        }
    }
    private func login(_ device: Bool, account: String? = nil) {
        prompt = .init(device ? "设备码登录" : "在浏览器登录 Grok",
                       "只在临时目录启动官方 Grok CLI。授权后请核对用户和团队，确认后才保存在本机。当前窗口不受影响。\(device ? "请按官方页面提示输入设备码。" : "")",
                       "继续", .init(action: device ? "device" : "browser", account: account))
    }
    private static let limits = [0, 1, 2, 3, 5, 10]
    private func settings(_ s: GrokStatus) -> some View {
        Menu {
            Button("终端启动方式…") { startup = true }
            Button("检查连接") { run(.init(action: "inspect")) }
            Menu("窗口组") {
                Button("默认组") { run(.init(action: "group", number: 0)) }
                Button("独立组") { run(.init(action: "group", number: 1)) }
            }
            Menu("额度见底线 · \(s.limit)%") {
                ForEach(Self.limits, id: \.self) { n in
                    Button("\(n)%") { run(.init(action: "limit", number: n)) }
                }
            }
            Button("个人云端与设备权限") { AppNavigation.shared.show(.cloud) }
            Button("客户端与服务") { AppNavigation.shared.show(.clients) }
            Button("执行记录") { records = true }
        } label: { UseMenuLabel(title: "换号与设置") }
        .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize().disabled(s.busy)
    }
    private func discovery(_ s: GrokStatus) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                GlyphTile(provider: "grokbuild", size: 36)
                VStack(alignment: .leading) {
                    Text(s.login == nil ? "添加 Grok 账号" : "发现已登录的 Grok 账号").font(.system(size: 17, weight: .semibold))
                    Text(s.dir).foregroundStyle(Palette.ink3).textSelection(.enabled)
                }
                Spacer()
                Pill(s.managed ? "其他登录方式" : "尚未接管")
            }
            if let login = s.login {
                HStack {
                    Seal(login, style: .inUse, size: 24)
                    AccountText(name: login)
                    Text(s.team ?? "").foregroundStyle(Palette.ink3)
                }.padding(12).frame(maxWidth: .infinity, alignment: .leading).loopPanel()
            }
            Text(s.managed ? "已有登录助手、自定义认证或密钥设置。请保留原配置，改用独立组。" :
                 "加入后可查看套餐额度、管理登录与接力。新账号先保存在这台 Mac，不会自动上传云端。")
                .foregroundStyle(Palette.ink2).fixedSize(horizontal: false, vertical: true)
            HStack {
                if s.login != nil && !s.managed {
                    Button("加入 AuthBaton") {
                        leadAfterImport = true
                        run(.init(action: "adopt", confirm: true))
                    }.buttonStyle(.pill(.primary, height: 27))
                } else if s.installed {
                    Button("浏览器登录") { login(false) }.buttonStyle(.pill(.primary, height: 27))
                    Button("设备码登录") { login(true) }.buttonStyle(.pill(.secondary, height: 27))
                } else {
                    Text("请先安装官方 Grok Build CLI，再点「检查连接」。")
                }
                Button("检查连接") { run(.init(action: "inspect")) }.buttonStyle(.pill(.secondary, height: 27))
            }.disabled(s.busy)
        }.padding(20).loopCard()
    }
    private func stage(_ s: GrokStatus, _ a: GrokStatus.Account) -> some View {
        let request = GrokWeek.Request(a)
        let totals = weekly?.0 == request ? weekly?.1 : nil
        return VStack(alignment: .leading, spacing: 8) {
            Text("在用").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.ink).padding(.horizontal, 3.5)
            VStack(spacing: 0) {
                HStack(spacing: 9) {
                    AccountChannel(glyphs: [.terminal], title: "Grok CLI · " + s.groupName, highlighted: true)
                    Rectangle().fill(Palette.brandLine).frame(width: 1, height: 23)
                    Seal(a.label, style: .inUse, size: 21)
                    AccountText(name: a.label).font(.system(size: 13, weight: .semibold)).lineLimit(1).layoutPriority(1)
                    CloudBadge(account: s.managed(a), size: 11)
                    Text(a.team).font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
                    Spacer()
                    Button { run(.init(action: "inspect")) } label: { Pill(s.connection, style: .brand) }.buttonStyle(.plain)
                    accountMenu(s, a)
                }.padding(.horizontal, 14).frame(height: 45).background(Palette.wash.opacity(0.55))
                    .overlay(alignment: .bottom) { Rectangle().fill(Palette.divider).frame(height: 1) }
                HStack(spacing: 12) {
                    if a.usable != nil {
                        QuotaFigures(account: s.managed(a), notch: s.notch(a), size: 36, providerCard: true,
                                     remainingAmount: totals.map { dollars($0.remaining) }) {
                            if let totals {
                                Text("已用 \(dollars(totals.used)) / \(dollars(totals.budget))")
                                    .font(.system(size: 12, weight: .medium)).monospacedDigit()
                                    .foregroundStyle(Palette.ink2).lineLimit(1).minimumScaleFactor(0.75)
                                    .help("本周已用 / 每周包含额度 · 来自 Grok 网页用量")
                            }
                        }.frame(maxWidth: .infinity, alignment: .leading)
                    } else {
                        VStack(alignment: .leading, spacing: 6) {
                            Text("套餐额度暂不可读").fontWeight(.semibold)
                            Text(a.error ?? "等待重新查询").foregroundStyle(Palette.ink3)
                            if let q = a.quota { Text("上次查询 \(When.text(q.checked)) · \(q.percent)%").foregroundStyle(Palette.ink3) }
                        }.frame(maxWidth: .infinity, alignment: .leading)
                    }
                    if let cents = a.usable?.prepaidBalance {
                        VStack(alignment: .leading, spacing: 12) {
                            HStack {
                                Text("额外消费").fontWeight(.medium)
                                Spacer()
                                Button("费用说明  ⓘ") { showFees.toggle() }.buttonStyle(.plain).foregroundStyle(Palette.deep)
                                    .popover(isPresented: $showFees) {
                                        Text("套餐额度与额外消费分开计算。是否继续付费由 xAI 设置决定。AuthBaton 不会购买额度或改变扣费开关。")
                                            .frame(width: 256).padding(16)
                                    }
                            }
                            amount("预付余额", dollars(cents))
                        }.frame(maxWidth: .infinity)
                    }
                }.padding(14).fixedSize(horizontal: false, vertical: true)
                Rectangle().fill(Palette.divider).frame(height: 1)
                HStack(spacing: 6) {
                    if let rank = s.accounts.filter(\.participate).firstIndex(where: { $0.id == a.id }) {
                        Pill("第 \(rank + 1) 位", small: true)
                    }
                    if a.cloud {
                        Button { AppNavigation.shared.show(.cloud) } label: {
                            Pill(a.renewalText, style: .brand, small: true)
                        }.buttonStyle(.plain).help("前往个人云端管理授权与续期")
                    } else { Pill(a.renewalText, style: .brand, small: true) }
                    if let q = a.usable, let cost = q.used, cost > 0 {
                        Button("按量消费 \(dollars(cost))") { showOverage.toggle() }
                            .buttonStyle(.pill(.link)).popover(isPresented: $showOverage) {
                                VStack(alignment: .leading, spacing: 8) {
                                    amount("本月按量已用", dollars(cost))
                                    if let cap = q.cap, cap > 0 { amount("本月上限", dollars(cap)) }
                                }.padding(16)
                            }
                    }
                    if let failure = webFailure, failure.0 == request {
                        switch failure.1 {
                        case .login, .account, .team:
                            Button("重新连接网页用量") { webLogin = request }.buttonStyle(.pill(.link)).help(failure.1.rawValue)
                        case .period, .unavailable:
                            Text("金额待更新").foregroundStyle(Palette.ink3).help(failure.1.rawValue)
                        }
                    }
                    if s.group == 1 {
                        Button("启动命令") { showLaunch.toggle() }.buttonStyle(.pill(.link))
                            .popover(isPresented: $showLaunch) { launchCommand.frame(width: 355).padding(14) }
                    }
                    Spacer()
                    if let q = a.quota { Text("最近核对 \(When.text(q.checked))").foregroundStyle(Palette.ink3) }
                    Button("查询额度") { run(.init(action: "check", account: a.id)) }.buttonStyle(.pill(.secondary, height: 24))
                }.font(.system(size: 11.5)).frame(height: 42).padding(.horizontal, 14)
            }
            .clipShape(RoundedRectangle(cornerRadius: 17, style: .continuous))
            .loopCard(radius: 17, raised: true)
            .disabled(s.busy)
        }
        .task(id: request) {
            weekly = nil
            webFailure = nil
            guard let request else { return }
            do {
                if let amount = try await readWeek(request), !Task.isCancelled {
                    weekly = (request, amount)
                }
            } catch {
                guard !Task.isCancelled else { return }
                webFailure = (request, (error as? GrokWeek.Failure) ?? .unavailable)
            }
        }
    }
    private func amount(_ title: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.system(size: 11.5)).foregroundStyle(Palette.ink3)
            Text(value).font(.system(size: 20, weight: .semibold)).lineLimit(1).minimumScaleFactor(0.65).monospacedDigit()
        }
    }
    private func switchTo(_ a: GrokStatus.Account, _ s: GrokStatus) {
        let waiting = s.pending?.target == a.id
        let queue = s.windows != nil && !waiting
        let title = queue ? "本轮结束后换到 \(a.label)？" : "换到 \(a.label)？"
        let desc = queue ? "当前请求继续使用原账号。先排队，等同组任务结束后再确认。" :
            (s.windows == nil ? (a.cloud ? "切换独立组和跟随它的 Pi 账号，下一次使用时领取新登录。" : "把登录写入所选组，普通终端下次启动时生效。") :
                "请确认所有窗口、工具、审批和后台任务均已结束。当前版本无法自动确认整组空闲。")
        prompt = .init(title, "\(s.groupName) · \(s.connection)\n\(desc)\n同组窗口会共享登录，后续请求可能带上之前的会话内容。", queue ? "安排换号" : waiting ? "整组已空闲，确认换号" : "确认换号", .init(action: queue ? "queue" : "switch", account: a.id, expected: s.active))
    }
    @ViewBuilder private func relay(_ s: GrokStatus) -> some View {
        if let a = s.target {
            if s.pending != nil {
                HStack(spacing: 10) {
                    Icon(.clock, size: 16, color: Palette.deep)
                    VStack(alignment: .leading, spacing: 3) {
                        AccountText("等待换到 \(a.label)").fontWeight(.semibold).lineLimit(1)
                        Text("请确认同组窗口都已空闲。").font(.system(size: 11)).foregroundStyle(Palette.ink3)
                    }
                    Spacer()
                    Button("取消换号") { run(.init(action: "cancel")) }.buttonStyle(.pill(.secondary, height: 24))
                    Button("核对并换号") { switchTo(a, s) }.buttonStyle(.pill(.secondary, height: 25))
                }.foregroundStyle(Palette.deep).padding(.horizontal, 15).frame(minHeight: 62)
                    .background(Palette.wash, in: RoundedRectangle(cornerRadius: 14))
                    .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(Palette.brandLine)).disabled(s.busy)
            } else if let current = s.current, let rank = s.accounts.filter(\.participate).firstIndex(where: { $0.id == a.id }) {
                RelayNextStrip(current: s.managed(current), account: s.managed(a), rank: rank + 1, rule: nil, back: nil,
                               notch: s.notch(a), cards: nil, available: a.eligible && !s.busy, queueBelow: s.limit) {
                    switchTo(a, s)
                }
            }
        }
    }
    private func accountMenu(_ s: GrokStatus, _ a: GrokStatus.Account) -> some View {
        AccountActionsMenu {
            Button("查询此账号额度") { run(.init(action: "check", account: a.id)) }
            if s.active == a.id, let identity = a.dashboard {
                let connected = GrokWebUsage.connection(identity.owner) != nil
                if let request = GrokWeek.Request(a) {
                    Button(connected ? "重新连接 Grok 网页用量…" : "连接 Grok 网页用量…") { webLogin = request }
                }
                if connected {
                    Button("断开网页用量") {
                        weekly = nil
                        webFailure = nil
                        Task { await GrokWebUsage.forget(identity.owner) }
                    }
                }
            }
            Button(a.participate ? "不参与接力" : "加入接力") { run(.init(action: "participate", account: a.id, enabled: !a.participate)) }
            if a.cloud {
                Button("管理云端授权与续期…") { AppNavigation.shared.show(.cloud) }
            } else {
                if s.active != a.id { Button("重新登录") { login(false, account: a.id) } }
                if s.remote.paired {
                    Button("同步到个人云端…") {
                        prompt = .init("同步 Grok 目录", "只同步脱敏标签和账号标识。登录和续期仍留在本机。", "同步", .init(action: "publish", account: a.id))
                    }.disabled(!s.remote.enabled)
                }
                Button("从本机移除…") {
                    prompt = .init("移除 \(a.label)？", "仅删除本机管理记录，不退出官方客户端，不删除会话或云端授权。", "移除", .init(action: "remove", account: a.id))
                }.disabled(s.active == a.id)
            }
        }
        .disabled(s.busy)
        .accessibilityLabel("\(a.label) 的更多操作")
    }

    private func queue(_ s: GrokStatus) -> some View {
        let rows = s.accounts.filter(\.participate).enumerated().map {
            GrokQueueEntry(account: $1, rank: $0 + 1, native: $1.id == s.active)
        }
        let spares = s.accounts.filter { !$0.participate }
        let movable = !wide && rows.count > 1 && !service.accountBusy && !s.busy
        let next = s.target?.id
        let order = s.relayOrder
        return VStack(alignment: .leading, spacing: 7) {
            RelayQueueHeader(provider: "grokbuild", count: rows.count, expanded: rows.isEmpty ? nil : $wide,
                             enabled: s.automatic, queue: order, locked: s.busy) { on in
                prompt = on
                    ? .init("开启自动接力？", "到见底线时，只在已确认的独立额度池之间排队。确认同组任务都已结束后才会换号。",
                            "开启", .init(action: "automatic", enabled: true))
                    : .init("关闭自动接力？", "停止到线排队，取消自动安排的换号。手动安排的换号会保留。",
                            "关闭", .init(action: "automatic", enabled: false))
            } history: { records = true }
            if s.automatic, let until = order.holdUntil {
                RelayOrderHold(provider: "grokbuild", until: until, queue: order)
            }
            if rows.isEmpty {
                RelayQueueEmpty()
            } else {
                RelayCollection(items: rows, active: \.native, expanded: wide, movable: movable) { id, target in
                    if let ids = moved(id, to: target, in: s.accounts.map(\.id)) { run(.init(action: "order", ids: ids)) }
                } row: { row, drag in
                    accountRow(s, row, next: row.id == next, movable: movable)
                        .queueRow(row.id, drag: drag)
                        .relayLinked(row.id, radius: wide || openRow == row.id ? 19 : 12)
                }
            }
            if !spares.isEmpty {
                RelayDrawer(title: "不参与自动接力", names: spares.map(\.label), open: $drawer) {
                    ForEach(spares) { a in
                        standby(s, a, expand: nil)
                            .padding(9).relayRowStyle(active: false, next: a.id == next)
                    }
                }
            }
        }
        .disabled(s.busy)
        .onChange(of: wide) { openRow = nil }
    }

    private func threshold(_ s: GrokStatus, _ a: GrokStatus.Account) -> some View {
        let open = Binding(get: { editing == a.id }, set: { editing = $0 ? a.id : nil })
        return RelayThresholdChip(title: "≤\(s.limit)% · 排队", open: open)
            .help("Grok 账号共用见底线。开启自动接力后生效。")
            .popover(isPresented: open, arrowEdge: .bottom) {
                VStack(alignment: .leading, spacing: 10) {
                    Text("Grok 账号共用见底线").font(.system(size: 12, weight: .semibold))
                    PillSegments(segments: Self.limits.map { .init(value: $0, title: "\($0)%") }, selection: s.limit) { value in
                        editing = nil
                        run(.init(action: "limit", number: value))
                    }
                    Text("自动接力开启时，到线后排队，确认空闲后换号。").font(.system(size: 11)).foregroundStyle(Palette.ink2)
                }.padding(14).fixedSize()
            }
    }

    private func accountRow(_ s: GrokStatus, _ row: GrokQueueEntry, next: Bool, movable: Bool) -> some View {
        let a = row.account
        let card = !row.native && (wide || openRow == row.id)
        return RelayFold(open: card, radius: 19, enabled: !row.native) {
            if row.native {
                RelayAnchorLine(account: s.managed(a), place: row.place, next: next, movable: movable) {
                    threshold(s, a)
                }.relayRowStyle(active: true, next: next)
            } else if card {
                expandedCard(s, row, next: next)
            } else {
                HStack(spacing: 9) {
                    DragGrip(active: movable)
                    RankMark(place: row.place, next: next)
                    standby(s, a) { openRow = a.id }
                }
                .padding(.horizontal, 9).padding(.vertical, 8)
                .relayRowStyle(active: false, next: next)
            }
        }
    }

    private func standby(_ s: GrokStatus, _ a: GrokStatus.Account, expand: (() -> Void)?) -> some View {
        let account = s.managed(a)
        return RelayColumns {
            HStack(spacing: 8) {
                Seal(a.label, style: account.native ? .inUse : .standby, size: 24).relayPart(.avatar)
                VStack(alignment: .leading, spacing: 3) {
                    AccountText(name: a.label).font(.system(size: 13, weight: .semibold)).lineLimit(1)
                    HStack(spacing: 6) {
                        if a.participate { threshold(s, a) }
                        Text(a.team).font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
                    }
                }.relayPart(.identity)
            }
        } quota: { wide in
            if !account.primaryWindows.isEmpty {
                ClaudeMiniQuota(windows: account.primaryWindows, extras: [], notch: s.notch(a), skipped: false, wide: wide, plain: true, fillColumn: true)
            } else {
                Text(a.error ?? "等待查询额度").font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
            }
        } actions: {
            HStack(spacing: 6) {
                switchButton(s, a)
                accountMenu(s, a)
                if let expand { FoldButton(open: false, label: a.label, action: expand) }
            }
        }
    }

    @ViewBuilder private func switchButton(_ s: GrokStatus, _ a: GrokStatus.Account) -> some View {
        if s.active == a.id { Pill("在用", style: .brand) }
        else if !a.eligible {
            Pill(a.cloud ? (a.usable == nil ? "待核对" : "不同团队") : "需独立组", style: .attention)
        }
        else {
            Button(s.pending?.target == a.id ? "核对并换号" : "换上") { switchTo(a, s) }.buttonStyle(.pill(.secondary, height: 24))
        }
    }

    private func expandedCard(_ s: GrokStatus, _ row: GrokQueueEntry, next: Bool) -> some View {
        let a = row.account
        return VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Seal(a.label, style: .standby, size: 26).relayPart(.avatar)
                VStack(alignment: .leading, spacing: 2) {
                    AccountText(name: a.label).fontWeight(.semibold).lineLimit(1)
                    Text(a.team).font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
                }.relayPart(.identity)
                Spacer()
                accountMenu(s, a)
                if !wide { FoldButton(open: true, label: a.label) { openRow = nil } }
            }
            if a.usable != nil {
                QuotaFigures(account: s.managed(a), notch: s.notch(a), size: 32, providerCard: true)
            } else { Text(a.error ?? "等待查询额度").foregroundStyle(Palette.ink3) }
            Text(a.cloud ? a.renewalText : (a.expires.map { "登录有效至 " + When.text($0) } ?? "由官方 CLI 维护登录"))
                .font(.system(size: 11)).foregroundStyle(Palette.ink3)
            Spacer(minLength: 0)
            HStack(spacing: 6) {
                RankMark(place: row.place, next: next)
                threshold(s, a)
                Spacer(minLength: 0)
                switchButton(s, a)
            }
        }
        .padding(14).frame(maxHeight: wide ? .infinity : nil, alignment: .top)
        .loopCard(radius: 19)
    }

    private func external(_ s: GrokStatus) -> some View {
        let groups = Dictionary(grouping: s.remote.external) { $0.sourceId ?? $0.source }
        return ForEach(groups.keys.sorted(), id: \.self) { id in
            if let rows = groups[id], let first = rows.first {
                let source = service.directories.codex?.external?.sources?.first { $0.id == id }
                    ?? ExternalSource(id: id, label: first.source)
                ExternalGroupFrame(source: source, waiting: rows.count, queued: 0) {
                    VStack(spacing: 0) {
                        ForEach(Array(rows.enumerated()), id: \.element.id) { index, row in
                            externalRow(row)
                                .overlay(alignment: .top) { if index > 0 { Rectangle().fill(Palette.divider).frame(height: 1) } }
                        }
                    }
                }
            }
        }
    }

    private func externalRow(_ a: GrokStatus.External) -> some View {
        HStack(spacing: 9) {
            Seal(a.label, style: .external, size: 22)
            AccountText(name: a.label).font(.system(size: 13, weight: .semibold)).lineLimit(1)
            Pill(!a.granted ? "只看" : a.joined ? "已参与" : a.allowed ? "可在本机使用" : "只看")
            Spacer()
            if let n = a.remaining, let t = a.checked { Text("\(Int(n))% · \(When.text(t)) 读取").foregroundStyle(Palette.ink3) }
            if a.granted {
                Menu {
                    if a.allowed {
                        Button("在独立组使用…") { prompt = .init("使用 \(a.label)", "仅在独立目录启用登录助手，来源负责续期。", "确认", .init(action: "external-use", account: a.id)) }
                        if !a.joined { Button("加入接力…") { prompt = .init("加入手动接力", "使用时才向来源领取短期登录。", "加入", .init(action: "external-join", account: a.id)) } }
                        Button("改为只看…") { prompt = .init("改为只看", "停止新领取，既有授权在到期前可能仍有效。", "确认", .init(action: "external-allow", account: a.id, enabled: false)) }
                    } else {
                        Button("允许本机使用…") { prompt = .init("授权 \(a.label)", "使用范围仅限 Grok CLI，不会转存到个人云端。加入接力需另行确认。", "允许", .init(action: "external-allow", account: a.id, enabled: true)) }
                    }
                } label: { UseMenuLabel(title: "权限") }
                .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
            }
        }
        .font(.system(size: 12))
        .padding(.horizontal, 14).frame(minHeight: 46)
    }

    private func history(_ s: GrokStatus) -> some View {
        SheetScaffold(title: "执行记录", lead: "仅保存在本机，按本机时区显示。", width: 510) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if s.records.isEmpty { Text("暂无执行记录") }
                    ForEach(Array(s.records.enumerated()), id: \.offset) { _, r in
                        HStack {
                            Icon(r.ok ? .check : .alert, size: 13)
                            Text(Date(timeIntervalSince1970: r.time).formatted(date: .numeric, time: .standard)).monospacedDigit()
                            Pill(r.group == 0 ? "默认组" : "独立组")
                            Text(r.message)
                            Spacer()
                        }.font(.system(size: 12))
                    }
                }
            }.frame(height: 290)
        } actions: { Button("完成") { records = false }.buttonStyle(.pill(.primary)) }
    }
}

struct GrokOverview: View {
    @EnvironmentObject private var service: ServiceController
    let status: GrokStatus

    private func title(_ provider: String, _ label: String) -> some View {
        HStack {
            GlyphTile(provider: provider)
            Text(GlyphTile.name(provider)).font(.system(size: 13, weight: .semibold))
            Spacer()
            Seal(label, style: .inUse, size: 16)
            AccountText(name: label).font(.system(size: 12, weight: .medium)).lineLimit(1)
            Icon(.chevronRight, size: 11)
        }
    }

    var body: some View {
        HStack(alignment: .top, spacing: 14) {
            if let ag = service.directories.antigravity, let a = ag.currentAccount {
                AccountButton { AppNavigation.shared.show(.antigravity) } label: {
                    VStack(alignment: .leading, spacing: 14) {
                        title("antigravity", a.label)
                        QuotaFigures(account: ag.managed(a), size: 38) { EmptyView() }
                    }
                    .padding(18).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading).loopCard()
                }
            }
            AccountButton { AppNavigation.shared.show(.grok) } label: {
                VStack(alignment: .leading, spacing: 12) {
                    title("grokbuild", status.current?.label ?? "选择登录")
                    if let current = status.current, current.usable != nil {
                        QuotaFigures(account: status.managed(current), notch: status.notch(current), size: 36, providerCard: true)
                    }
                    else { Text(status.current?.error ?? "等待查询额度").foregroundStyle(Palette.ink3) }
                    HStack {
                        Pill(status.groupName, style: .brand)
                        Text(status.connection).foregroundStyle(Palette.ink3).lineLimit(1)
                    }.font(.system(size: 11))
                }
                .padding(18).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading).loopCard()
            }
        }.fixedSize(horizontal: false, vertical: true)
    }
}

struct GrokClientCard: View {
    @EnvironmentObject private var service: ServiceController
    let status: GrokStatus
    @State private var startup = false
    var body: some View {
        VStack(alignment: .leading, spacing: 11) {
            HStack {
                GlyphTile(provider: "grokbuild")
                Text("Grok CLI").fontWeight(.semibold)
                if let version = status.version { Pill(version) }
                Text(status.cli ?? "未安装").lineLimit(1).truncationMode(.middle).foregroundStyle(Palette.ink3).textSelection(.enabled)
                Spacer()
                Pill(status.connection, style: .brand)
            }
            HStack {
                Text(status.groupName)
                Text(status.leader == true ? "默认 Leader" : "沿用 CLI 设置")
                Text(status.remote.binding != nil ? "独立组 · AuthBaton 助手" : "由 Grok 提供登录")
                if status.checked > 0 { Text("核对于 \(When.text(status.checked))") }
                Spacer()
                Button("检查连接") { Task { await service.grok(.init(action: "inspect")) } }
                Button("终端启动方式") { startup = true }
            }.font(.system(size: 11.5)).buttonStyle(.pill(.secondary, height: 24))
        }.padding(15).loopCard().sheet(isPresented: $startup) { GrokStartup(status: status) }
    }
}

struct GrokCloudCard: View {
    @EnvironmentObject private var service: ServiceController
    let status: GrokStatus
    @State private var prompt: GrokPrompt?
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                GlyphTile(provider: "grokbuild")
                Text("Grok · 个人云端").fontWeight(.semibold)
                if status.remote.enabled { Pill(status.remote.custody ? "支持托管" : "目录同步", style: .brand) }
                Spacer()
                Button("同步目录") { Task { await service.grok(.init(action: "cloud-sync")) } }
            }
            Text(status.remote.custody ? "个人云端统一续期。授权设备上的 Grok 独立组和 Pi 只领取短期登录。" : "目录只同步脱敏信息。当前需在每台 Mac 上分别登录。")
                .font(.system(size: 11.5)).foregroundStyle(Palette.ink3)
            if let message = status.message, AppNavigation.shared.page == .cloud {
                Text(message).font(.system(size: 11.5)).foregroundStyle(Palette.deep)
            }
            if status.remote.transfer {
                Button("中止未提交的交接…") { prompt = .init("中止交接", "先向云端核对。已提交的交接不会撤回。", "中止", .init(action: "abort-transfer")) }
                Button("核对上次交接") { Task { await service.grok(.init(action: "resume-transfer", confirm: true)) } }
            }
            if status.remote.binding != nil {
                Text(status.remote.leaseStatus ?? "已绑定独立组，启动 Grok 时自动领取登录。").font(.system(size: 11.5)).foregroundStyle(Palette.deep)
                Button("解除独立组登录助手…") { prompt = .init("停止领取", "已签发的短期登录在到期前可能仍有效。", "解除", .init(action: "unbind")) }
            }
            ForEach(status.remote.rows) { a in
                Divider()
                HStack {
                    AccountText(name: a.label).lineLimit(1)
                    Pill(a.status)
                    if a.granted && a.state == "ready" && status.remote.custody && status.current?.id != a.id {
                        if let quota = a.usable {
                            Text("\(quota.period)额度 \(quota.percent)%").monospacedDigit().help(quota.clock)
                        }
                        Button("查询额度") { Task { await service.grok(.init(action: "cloud-check", account: a.id)) } }
                            .help(a.error ?? "查询此账号额度，不切换登录")
                    } else if let last = a.lastUsed {
                        Text("上次领取 \(When.text(last))").foregroundStyle(Palette.ink3).lineLimit(1)
                    }
                    Spacer()
                    controls(a)
                }
                ForEach(a.devices?.filter { $0.pending || $0.permitted } ?? []) { device in
                    HStack {
                        Icon(.mac, size: 13)
                        Text(device.label)
                        if let used = device.last { Text(When.text(used)) }
                        Spacer()
                        Button(device.pending ? "允许此设备…" : "撤销权限…") {
                            prompt = .init(device.label, "影响此设备上 Grok CLI 和 Pi 对 \(a.label) 的新领取。既有短期授权在到期前可能仍有效。",
                                           device.pending ? "允许" : "撤销", .init(action: device.pending ? "grant" : "revoke", account: a.id, expected: device.id))
                        }
                    }.padding(.leading, 22).font(.system(size: 11))
                }
            }
        }.buttonStyle(.pill(.secondary, height: 24)).padding(15).loopCard().disabled(status.busy)
            .sheet(item: $prompt) { ConfirmGrok(prompt: $0) }
    }
    @ViewBuilder private func controls(_ a: GrokStatus.CloudRow) -> some View {
        if !a.granted {
            Button("请求使用权限") { prompt = .init("申请使用权限", "批准后仍需单独选择账号，现有窗口保持原登录。", "请求", .init(action: "request", account: a.id)) }.disabled(a.requested)
        } else if a.state == "ready" && status.remote.custody {
            if status.remote.binding == a.id {
                if status.bound && status.current?.id == a.id {
                    Pill("独立组在用", style: .brand)
                    Button("查看额度") { AppNavigation.shared.show(.grok) }.buttonStyle(.pill(.link))
                } else {
                    Pill("独立组已绑定", style: .brand)
                }
            } else {
                Button("在独立组使用…") {
                    prompt = .init("由 AuthBaton 提供登录", "为 ~/.grok-authbaton 配置登录助手并选中独立组。Pi 可跟随此账号，默认组原有登录不受影响。",
                                   "启用", .init(action: "cloud-use", account: a.id))
                }.disabled(status.remote.binding != nil)
            }
            if a.creator {
                Menu {
                    Button(a.automatic ? "暂停自动续期" : "开启自动续期") { prompt = .init("更改续期设置", "已有授权仍会按上游时间到期。", "确认", .init(action: "automatic-cloud", account: a.id, enabled: !a.automatic)) }
                    Button("转回本机…") { prompt = .init("转回本机续期", "其他设备将不能再领取此账号。若原窗口组仍为空，将同时恢复该组的本机登录。", "转回", .init(action: "from-cloud", account: a.id)) }.disabled(status.remote.binding == a.id)
                } label: { UseMenuLabel(title: "管理续期") }
                .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
            }
        } else if a.creator {
            if status.remote.custody && (a.state == "directory" || a.state == "uncertain") {
                Button("转到云端…") { prompt = .init("将续期交给个人云端", "请先退出 Grok CLI。若当前正在用此账号，交接时会移除原窗口组的本机登录。以后由个人云端续期，授权设备可用独立组或 Pi 领取短期登录。", "确认交接", .init(action: "to-cloud", account: a.id, enabled: true)) }
            }
            if a.state == "directory" {
                Button("移出目录…") { prompt = .init("移出云端目录", "保留各台设备上的本机登录。", "移除", .init(action: "cloud-remove", account: a.id)) }
            }
        }
    }
}
