import SwiftUI

// Grok Build, on the cards the Codex and Antigravity pages use: what the plain `grok` and the separate directory are
// signed in with, then the other accounts. Switching is by hand.
struct GrokPage: View {
    @EnvironmentObject private var service: ServiceController
    @State private var sheet: GrokSheet?
    @State private var showLaunch = false

    var body: some View {
        let status = service.directories.grok
        PageScaffold(title: "Grok", subtitle: status.map { Text(subtitle($0)) }, provider: "grokbuild") {
            if let status, status.installed || !status.accounts.isEmpty {
                RefreshPill(checkedAt: status.checkedAt, busy: status.busy) { run(.init(action: "refresh")) }
                    .disabled(status.accounts.isEmpty || status.busy)
                Menu {
                    Button("终端启动方式…") { sheet = .startup }
                    Button("检查本机登录") { run(.init(action: "inspect")) }.disabled(status.busy)
                    Button("执行记录") { sheet = .records }
                } label: { UseMenuLabel(title: "设置") }
                .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
                Button { sheet = .login(nil) } label: {
                    HStack(spacing: 5) {
                        Icon(.plus, size: 12, color: .white)
                        Text("添加账号")
                    }
                }
                .buttonStyle(.pill(.primary, height: 27)).disabled(!status.installed || status.busy)
            }
        } content: {
            if let status { content(status) } else { Text("正在载入…").font(.system(size: 12)).foregroundStyle(Palette.ink3) }
        }
        .onAppear { if let status, status.checked == 0, !status.busy { run(.init(action: "inspect")) } }
        .sheet(item: $sheet) { item in
            if let status = service.directories.grok {
                GrokSheetView(item: item, status: status, close: { sheet = nil }).environmentObject(service)
            }
        }
    }

    private func run(_ request: GrokRequest) {
        service.clearAccountError()
        Task { await service.grok(request) }
    }

    private func subtitle(_ status: GrokStatus) -> String {
        guard status.installed || !status.accounts.isEmpty else { return "这台 Mac 上没有 Grok CLI" }
        return "\(status.accounts.count) 个账号" + (status.version.map { " · Grok CLI \($0)" } ?? "")
    }

    @ViewBuilder private func content(_ status: GrokStatus) -> some View {
        strips(status)
        let directory = status.directory
        if status.accounts.isEmpty {
            empty(status)
        } else {
            if let account = directory.accounts.first(where: { $0.id == status.active?.id }) {
                stage("在用 · 直接运行 grok", account, directory) {
                    if let windows = status.windows { note("\(windows) 个窗口开着") }
                    Button("启动方式…") { sheet = .startup }.buttonStyle(.pill(.link))
                }
            }
            if let account = directory.accounts.first(where: { $0.id == status.bound?.id }) {
                stage("在用 · 独立目录", account, directory) {
                    if let helper = status.helper, !account.needsAction { note(helper) }
                    Button("启动命令") { showLaunch.toggle() }.buttonStyle(.pill(.link))
                        .popover(isPresented: $showLaunch) { LaunchCommand().padding(14) }
                    Button("停止使用…") { sheet = .unbind }.buttonStyle(.pill(.link)).disabled(status.busy)
                }
            }
            let rest = directory.accounts.filter { !$0.native }
            if !rest.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    heading(status.current == nil ? "还没有在用的账号" : "其他账号")
                    CardGrid(anchors: 0) {
                        ForEach(rest) { account in
                            CodexCard(account: account, directory: directory, selected: false, open: present)
                                .frame(maxHeight: .infinity, alignment: .top)
                        }
                    }
                }
            }
        }
    }

    private func heading(_ text: String) -> some View {
        Text(text).font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.ink).padding(.horizontal, 3.5)
    }

    private func note(_ text: String) -> some View {
        Text(text).font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
    }

    private func stage<Trailing: View>(_ title: String, _ account: ManagedAccount, _ directory: AccountDirectory,
                                       @ViewBuilder trailing: () -> Trailing) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 9) {
                heading(title)
                Spacer(minLength: 8)
                trailing()
            }
            CodexCard(account: account, directory: directory, selected: false, open: present)
                .frame(maxWidth: .infinity)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    // What the shared cards open comes back as this page's own sheets.
    private func present(_ item: AccountSheet) {
        switch item {
        case let .login(_, id): sheet = .login(id)
        case let .switchTo(id): sheet = .switchTo(id)
        case let .toCloud(id): sheet = .toCloud(id)
        case let .toLocal(id): sheet = .toLocal(id)
        case let .cloudRemove(id): sheet = .cloudRemove(id)
        case let .remove(id): sheet = .remove(id)
        case .history: sheet = .records
        default: break
        }
    }

    @ViewBuilder private func strips(_ status: GrokStatus) -> some View {
        if status.busy {
            IssueStrip(busy: true, text: status.userCode.map { "请在浏览器里核对设备码：\($0)" } ?? "正在处理…", tone: .neutral) {
                Button("停止") { run(.init(action: "stop")) }.buttonStyle(.pill(.secondary, height: 20))
            }
        } else if let error = service.accountError {
            IssueStrip(text: error) {
                Button("知道了") { service.clearAccountError() }.buttonStyle(.pill(.onAttention, height: 20))
            }
        } else if let message = status.message {
            IssueStrip(glyph: .info, text: message, tone: .neutral) {
                Button("知道了") { run(.init(action: "dismiss")) }.buttonStyle(.pill(.secondary, height: 20))
            }
        }
        if let review = status.review {
            IssueStrip(glyph: .accounts, text: "新登录：\(review.label) · \(review.team ?? "个人")。核对后保存到本机。", tone: .active) {
                Button("放弃") { run(.init(action: "discard")) }.buttonStyle(.pill(.secondary, height: 24))
                Button("保存") { run(.init(action: "accept", account: review.id, confirm: true)) }.buttonStyle(.pill(.primary, height: 24))
            }
            .disabled(status.busy)
        }
        if let login = status.unsaved {
            IssueStrip(glyph: .accounts, text: "本机 Grok 正在用 \(login)\(status.team.map { " · \($0)" } ?? "")，还没加入 AuthBaton。", tone: .active) {
                Button("加入") { run(.init(action: "adopt", confirm: true)) }.buttonStyle(.pill(.primary, height: 24)).disabled(status.busy)
            }
        } else if status.managed {
            IssueStrip(glyph: .info, text: "本机 Grok 用的是其他登录方式，AuthBaton 不会改动它。", tone: .neutral)
        }
    }

    private func empty(_ status: GrokStatus) -> some View {
        VStack(alignment: .leading, spacing: 9) {
            Text("还没有 Grok 账号").font(.system(size: 13, weight: .semibold))
            Text(status.installed ? "登录只在临时目录里进行，正在用的窗口不受影响。加入后可以查额度、换号，或转到个人云端续期。"
                 : "先安装官方 Grok Build CLI，再回来检查。")
                .font(.system(size: 12)).foregroundStyle(Palette.ink2).fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 7) {
                if status.installed { Button("添加账号") { sheet = .login(nil) }.buttonStyle(.pill(.primary, height: 27)) }
                Button("检查本机登录") { run(.init(action: "inspect")) }.buttonStyle(.pill(.secondary, height: 27))
            }
            .disabled(status.busy).padding(.top, 3)
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .loopCard()
    }
}

private struct LaunchCommand: View {
    // With a leader of its own, AuthBaton can tell whether windows are open there.
    var body: some View {
        Text("GROK_HOME=\"$HOME/.grok-authbaton\" grok --leader --leader-socket \"$HOME/.grok-authbaton/leader.sock\"")
            .font(.system(size: 11, design: .monospaced)).textSelection(.enabled).fixedSize(horizontal: false, vertical: true).frame(width: 355)
    }
}

// MARK: On the shared cards

// Credit beside the plan's quota: what was bought ahead, and what this month's use beyond the plan came to.
struct GrokSpend: View {
    let reading: GrokStatus.Reading?

    var body: some View {
        if let prepaid = reading?.prepaid, prepaid > 0 { Pill("预付余额 \(Self.dollars(prepaid))") }
        if let used = reading?.used, used > 0 {
            Pill("按量已用 \(Self.dollars(used))" + (reading?.cap.flatMap { $0 > 0 ? " / \(Self.dollars($0))" : nil } ?? ""))
        }
    }

    static func dollars(_ cents: Int) -> String { "$\(cents / 100)." + String(format: "%02d", cents % 100) }
}

struct GrokMenuItems: View {
    let service: ServiceController
    let account: ManagedAccount
    let directory: AccountDirectory
    let open: (AccountSheet) -> Void

    var body: some View {
        let row = directory.grok?.account(account.id)
        Button("查询额度") { Task { await service.grok(.init(action: "check", account: account.id)) } }
        Divider()
        if account.cloudRenewed {
            Button("更新云端登录…") { open(.login(provider: account.provider, accountID: account.id)) }
            if row?.cloud?.here == true { Button("转回本机续期…") { open(.toLocal(account.id)) }.disabled(row?.bound == true) }
        } else {
            // The one `grok` uses is signed in again in its own terminal.
            Button("重新登录…") { open(.login(provider: account.provider, accountID: account.id)) }.disabled(row?.active == true)
            Button("转到云端续期…") { open(.toCloud(account.id)) }.disabled(directory.grok?.paired != true)
        }
        Button("执行记录") { open(.history(account.id)) }
        Divider()
        removalItem(account, directory, open: open)
    }
}

// MARK: Sheets

enum GrokSheet: Identifiable, Hashable {
    case login(String?), switchTo(String), toCloud(String), toLocal(String), cloudRemove(String), remove(String)
    case unbind, startup, records
    var id: Self { self }
}

private struct GrokSheetView: View {
    let item: GrokSheet
    let status: GrokStatus
    let close: () -> Void

    var body: some View {
        switch item {
        case let .login(id): GrokLoginSheet(account: status.account(id), close: close)
        case .startup: GrokStartup(status: status, close: close)
        case .records: GrokRecords(records: status.records, close: close)
        case .unbind:
            GrokConfirm(title: "停止在独立目录使用？", items: [
                .init(kind: .info, text: "撤掉 ~/.grok-authbaton 的登录助手，会话和设置都保留。"),
                .init(kind: .info, text: "已经领到的短期登录，到期前可能还能用。"),
            ], button: "停止使用", request: .init(action: "unbind"), close: close)
        case let .switchTo(id): if let account = status.account(id) { change(account) }
        case let .toCloud(id):
            if let account = status.account(id) {
                GrokConfirm(title: "将「\(account.label)」转到云端续期？", items: [
                    .init(kind: .system, text: "由认证中心保管并自动续期，已配对的 Mac 都能使用。"),
                    .init(kind: .info, text: "之后在这台 Mac 上用独立目录启动 grok，pi 也能直接用。"),
                ] + (account.active ? [.init(kind: .you, text: "先退出所有 Grok 窗口。转过去后，直接运行的 grok 会退出登录。")] : []),
                            button: "转到云端", request: .init(action: "to-cloud", account: id), close: close)
            }
        case let .toLocal(id):
            if let account = status.account(id) {
                GrokConfirm(title: "将「\(account.label)」转回本机续期？", items: [
                    .init(kind: .system, text: "登录存回这台 Mac，以后由官方 CLI 续期。"),
                    .init(kind: .you, text: "其他 Mac 不能再领取它的登录。"),
                ], button: "转回本机", request: .init(action: "from-cloud", account: id), close: close)
            }
        case let .cloudRemove(id):
            if let account = status.account(id) {
                GrokConfirm(title: "从认证中心移除「\(account.label)」？", items: [
                    .init(kind: .you, text: "云端保存的登录会删掉，所有 Mac 都不能再领取。以后要用，需重新登录。"),
                ], button: "移除", destructive: true, request: .init(action: "cloud-remove", account: id), close: close)
            }
        case let .remove(id):
            if let account = status.account(id) {
                GrokConfirm(title: "移除「\(account.label)」？", items: [
                    .init(kind: .info, text: "只删掉 AuthBaton 存的这份登录，不动 Grok 的会话。"),
                ], button: "移除", destructive: true, request: .init(action: "remove", account: id), close: close)
            }
        }
    }

    private func change(_ account: GrokStatus.Account) -> some View {
        let cloud = account.cloud != nil
        var items: [CheckItem] = []
        if cloud {
            items.append(.init(kind: .system, text: "独立目录 ~/.grok-authbaton 下次启动时用它；直接运行的 grok 不变。"))
            if status.boundWindows != nil { items.append(.init(kind: .you, text: "先关掉独立目录里打开的 Grok 窗口。")) }
        } else {
            items.append(.init(kind: .system, text: "写入 ~/.grok；现在的登录先存回原账号。"))
            if let windows = status.windows {
                items.append(.init(kind: .you, text: "有 \(windows) 个 Grok 窗口开着，会一起换过去。确认里面没有正在进行的任务。"))
            } else {
                items.append(.init(kind: .info, text: "下次打开 grok 时生效。"))
            }
        }
        let request = GrokRequest(action: "switch", account: account.id, expected: (cloud ? status.bound : status.active)?.id,
                                  live: !cloud && status.windows != nil ? true : nil)
        return GrokConfirm(title: "换上「\(account.label)」？", items: items, button: "换上", request: request,
                           blocked: cloud && status.boundWindows != nil, close: close)
    }
}

private struct GrokConfirm: View {
    @EnvironmentObject private var service: ServiceController
    let title: String
    let items: [CheckItem]
    let button: String
    var destructive = false
    let request: GrokRequest
    var blocked = false
    let close: () -> Void

    var body: some View {
        SheetScaffold(title: title) {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(Array(items.enumerated()), id: \.offset) { _, item in item }
            }
        } actions: {
            Button("取消", action: close).buttonStyle(.pill(.secondary, height: 27)).keyboardShortcut(.cancelAction)
            Button(button) {
                var request = request
                request.confirm = true
                service.clearAccountError()
                Task { await service.grok(request) }
                close()
            }
            .buttonStyle(.pill(destructive ? .destructive : .primary, height: 27)).disabled(blocked)
        }
    }
}

private struct GrokLoginSheet: View {
    @EnvironmentObject private var service: ServiceController
    let account: GrokStatus.Account?
    let close: () -> Void

    var body: some View {
        SheetScaffold(title: account.map { "重新登录「\($0.label)」" } ?? "添加 Grok 账号") {
            VStack(alignment: .leading, spacing: 8) {
                CheckItem(kind: .system, text: "由官方 Grok CLI 在临时目录里登录，正在用的窗口不受影响。")
                if account != nil { CheckItem(kind: .you, text: "要登录原来的用户和团队。") }
                if account?.cloud != nil { CheckItem(kind: .info, text: "新登录直接交给云端续期。") }
            }
        } actions: {
            Button("取消", action: close).buttonStyle(.pill(.secondary, height: 27)).keyboardShortcut(.cancelAction)
            Button("用设备码登录") { login("device") }.buttonStyle(.pill(.secondary, height: 27))
            Button("在浏览器登录") { login("browser") }.buttonStyle(.pill(.primary, height: 27)).keyboardShortcut(.defaultAction)
        }
    }

    private func login(_ action: String) {
        service.clearAccountError()
        Task { await service.grok(.init(action: action, account: account?.id, confirm: true)) }
        close()
    }
}

// Whether the CLI starts with one leader for all its windows, so that they follow a switch.
private struct GrokStartup: View {
    @EnvironmentObject private var service: ServiceController
    let status: GrokStatus
    let close: () -> Void
    @State private var enabled = true

    var body: some View {
        SheetScaffold(title: "终端启动方式", width: 440) {
            Toggle(isOn: $enabled) {
                VStack(alignment: .leading, spacing: 3) {
                    Text("窗口共用登录").font(.system(size: 13, weight: .semibold))
                    Text("换号后，打开着的 Grok 窗口一起换过去。").font(.system(size: 11)).foregroundStyle(Palette.ink3)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .toggleStyle(.switch).controlSize(.small)
            VStack(alignment: .leading, spacing: 8) {
                CheckItem(kind: .system, text: "写入 \(status.dir)/config.toml：use_leader = \(enabled ? "true" : "false")。")
                CheckItem(kind: .info, text: "只影响以后新开的窗口；单次跳过用 grok --no-leader。")
                if status.managed { CheckItem(kind: .you, text: "这里用的是其他登录方式，AuthBaton 不会改动它。") }
            }
        } actions: {
            if status.edited {
                Button("恢复原设置") { apply(.init(action: "restore", confirm: true)) }.buttonStyle(.pill(.secondary, height: 27))
            }
            Button("取消", action: close).buttonStyle(.pill(.secondary, height: 27)).keyboardShortcut(.cancelAction)
            Button("应用") { apply(.init(action: "leader", enabled: enabled, confirm: true)) }
                .buttonStyle(.pill(.primary, height: 27)).keyboardShortcut(.defaultAction).disabled(status.managed)
        }
        .onAppear { enabled = status.leader ?? true }
    }

    private func apply(_ request: GrokRequest) {
        service.clearAccountError()
        Task { await service.grok(request) }
        close()
    }
}

private struct GrokRecords: View {
    let records: [GrokStatus.Record]
    let close: () -> Void

    var body: some View {
        SheetScaffold(title: "Grok 执行记录", lead: records.isEmpty ? "还没有记录。" : "最近 \(records.count) 条，新的在上面。", width: 480) {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(records.enumerated()), id: \.offset) { index, record in
                        HStack(alignment: .top, spacing: 9) {
                            Icon(record.ok ? .check : .alert, size: 13, color: record.ok ? Palette.solid : Palette.attention).padding(.top, 1)
                            Text(record.message).font(.system(size: 11)).foregroundStyle(Palette.ink2)
                                .frame(maxWidth: .infinity, alignment: .leading).fixedSize(horizontal: false, vertical: true)
                            Text(When.text(record.time)).font(.system(size: 10)).foregroundStyle(Palette.ink3).monospacedDigit()
                                .help(When.exact(record.time))
                        }
                        .padding(.vertical, 8)
                        .overlay(alignment: .top) { if index > 0 { Rectangle().fill(Palette.divider).frame(height: 1) } }
                    }
                }
            }
            .frame(maxHeight: 360)
        } actions: {
            Button("关闭", action: close).buttonStyle(.pill(.primary, height: 27)).keyboardShortcut(.defaultAction)
        }
    }
}

// MARK: On other pages

// 账号: Antigravity's and Grok's accounts in use, each opening its page.
struct GrokOverview: View {
    @EnvironmentObject private var service: ServiceController
    let status: GrokStatus

    var body: some View {
        HStack(alignment: .top, spacing: 14) {
            if let ag = service.directories.antigravity, let account = ag.currentAccount {
                card(.antigravity, "antigravity", ag.managed(account))
            }
            card(.grok, "grokbuild", status.current.map { status.managed($0) })
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    private func card(_ page: Page, _ provider: String, _ account: ManagedAccount?) -> some View {
        AccountButton { AppNavigation.shared.show(page) } label: {
            VStack(alignment: .leading, spacing: 14) {
                HStack {
                    GlyphTile(provider: provider)
                    Text(GlyphTile.name(provider)).font(.system(size: 13, weight: .semibold))
                    Spacer()
                    if let account {
                        if account.needsAction { Pill(account.health.title, style: .attention, small: true) }
                        Seal(account.displayName, style: .inUse, size: 16)
                        AccountText(name: account.displayName).font(.system(size: 12, weight: .medium)).lineLimit(1)
                    }
                    Icon(.chevronRight, size: 11)
                }
                if let account {
                    QuotaFigures(account: account, size: 38) { EmptyView() }
                } else {
                    Text("没有在用的账号").font(.system(size: 12)).foregroundStyle(Palette.ink3)
                }
            }
            .padding(18).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading).loopCard()
        }
    }
}

// 客户端与服务: where the CLI is and who it is signed in with.
struct GrokClientCard: View {
    @EnvironmentObject private var service: ServiceController
    let status: GrokStatus

    var body: some View {
        HStack(spacing: 9) {
            GlyphTile(provider: "grokbuild")
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 7) {
                    Text("Grok CLI").font(.system(size: 13, weight: .semibold))
                    if let version = status.version { Pill(version, small: true) }
                }
                AccountText(status.active?.label ?? status.login ?? "还没查到登录").font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
            }
            Spacer(minLength: 8)
            Text(status.cli ?? "").font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1).truncationMode(.middle).textSelection(.enabled)
            Button("检查") { Task { await service.grok(.init(action: "inspect")) } }
                .buttonStyle(.pill(.secondary, height: 24)).disabled(status.busy)
        }
        .padding(14).loopCard()
    }
}
