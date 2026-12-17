import SwiftUI

// Antigravity 桌面 (v0.43), laid out by the views the Codex page uses (12-08): 在用 with the account the rules would
// switch to beside it, the relay queue, and a drawer of the accounts outside it. Every number is Gemini's; the other
// model groups sit folded on each card. Only the desktop: agy is never switched, and while it runs nothing is.
struct AntigravityPage: View {
    @EnvironmentObject private var service: ServiceController
    @State private var sheet: AgSheet?

    var body: some View {
        let status = service.directories.antigravity
        PageScaffold(title: "Antigravity", subtitle: subtitle(status), provider: "antigravity") {
            if let status, status.installed || !status.accounts.isEmpty {
                RefreshPill(checkedAt: status.checkedAt, busy: status.running && status.operation?.kind == "refresh") {
                    Task { await service.antigravity("refresh") }
                }
                .disabled(status.accounts.isEmpty || status.running)
                Button { addAccount() } label: {
                    HStack(spacing: 5) {
                        Icon(.plus, size: 12, color: .white)
                        Text("添加账号")
                    }
                }
                .buttonStyle(.pill(.primary, height: 27))
                .disabled(!status.installed || status.running)
                .help("在浏览器里登录一个 Google 账号；桌面在用的账号不变")
            }
        } content: {
            if let status { content(status) } else { Text("正在载入…").font(.system(size: 12)).foregroundStyle(Palette.ink3) }
        }
        .overlay(alignment: .bottom) { RelayUndoToast(provider: "antigravity") }
        .alert("自动接力队列暂无可用账号", isPresented: Binding(
            get: { status?.operation?.activeTurns != nil && status?.operation?.running == false },
            set: { if !$0 { Task { await service.antigravity("dismiss") } } }
        )) {
            Button("知道了", role: .cancel) {}
        } message: {
            Text("还有 \(status?.operation?.activeTurns ?? 0) 个对话正在进行。请先在 Antigravity 停止当前回合，再移出账号。")
        }
        .sheet(item: $sheet) { item in
            AgSheetView(item: item, close: { sheet = nil }, present: { sheet = $0 }).environmentObject(service)
        }
    }

    private func subtitle(_ status: AntigravityStatus?) -> Text? {
        guard let status else { return nil }
        if !status.installed && status.accounts.isEmpty { return Text("这台 Mac 上没有 Antigravity 桌面版") }
        // An external source's accounts are not counted, as on the Codex and Claude pages.
        let count = "\(status.accounts.filter { $0.external == nil }.count) 个账号"
        if !status.desktopRunning {
            // Not running is normal: a switch still writes the sign-in, and the desktop takes it when it opens.
            let written = status.currentAccount.map { " · 已写入 \($0.label)，打开桌面就用这个号" } ?? ""
            return Text(count + " · 桌面未开" + written)
        }
        return Text(count + (status.currentAccount.map { " · 桌面在用 \($0.label)" } ?? ""))
    }

    // The sheet opens once the service has the new sign-in under way (or said why not), so it never shows the last one's end.
    private func addAccount() {
        service.clearAccountError()
        Task {
            await service.antigravity("login")
            sheet = .add
        }
    }

    @ViewBuilder private func content(_ status: AntigravityStatus) -> some View {
        strips(status)
        // The snapshot as the shared views read a tool; what they open comes back as this page's own sheets.
        let directory = page(status)
        if status.accounts.isEmpty {
            if status.installed { empty(status) }
        } else {
            CodexStage(directory: directory, selection: nil, provider: "antigravity", open: present)
            CodexRelayDeck(directory: directory, provider: "antigravity", open: present)
            // An external source's accounts outside the relay are in their own group below.
            let out = directory.accounts.filter { $0.external == nil && directory.rule(for: $0.id)?.participate != true }
            if !out.isEmpty { CodexDrawer(accounts: out, directory: directory, provider: "antigravity", open: present) }
        }
        ExternalGroups(provider: "antigravity", directory: directory, switchTitle: "换上", switchTo: { present(.switchTo($0.id)) }, open: present)
    }

    private func page(_ status: AntigravityStatus) -> AccountDirectory {
        var directory = status.directory
        directory.external = status.sources(service.directories.codex?.external)
        return directory
    }

    // A sign-in again is a sign-in: Antigravity has one way in, the browser.
    private func present(_ item: AccountSheet) {
        switch item {
        case .login: addAccount()
        case let .switchTo(id): sheet = .switchTo(id)
        case let .reset(id, _, _, _, _): sheet = .card(id)
        case let .remove(id): sheet = .remove(id)
        case let .rename(id): sheet = .rename(id)
        case .history: sheet = .records
        case let .toCloud(id): sheet = .toCloud(id)
        case let .cloudRemove(id): sheet = .cloudRemove(id)
        case .strategyStart: sheet = .relay(true)
        case .strategyStop: sheet = .relay(false)
        default: break
        }
    }

    // Above everything: what keeps a switch from happening, and a sign-in AuthBaton has not saved.
    @ViewBuilder private func strips(_ status: AntigravityStatus) -> some View {
        if status.agyRunning {
            Banner(text: "agy 正在运行，暂时不能换号。关掉终端里的 agy 后再换，免得它把旧登录写回去。")
        }
        if let operation = status.operation, operation.running, operation.kind == "switch" {
            IssueStrip(busy: true, text: "正在把桌面换到 \(operation.account.flatMap { status.account($0)?.label } ?? "新账号")…", tone: .neutral)
        }
        if let operation = status.operation, operation.running, operation.kind == "leave_relay" {
            IssueStrip(busy: true, text: "正在核对可用账号和对话…", tone: .neutral)
        }
        // The desktop's backend takes the new sign-in at once, but its window reads the account only when it loads and
        // every 10 minutes (12-09): say so for those 10 minutes after a switch the person made.
        if let operation = status.operation, operation.kind == "switch", !operation.running, operation.ok == true, status.desktopRunning,
           let id = operation.account, status.current == id, let account = status.account(id),
           let at = status.records.first(where: { $0.kind == "switch" && $0.account == id && $0.ok })?.at {
            TimelineView(.periodic(from: .now, by: 30)) { context in
                if context.date.timeIntervalSince1970 - at < 600 {
                    IssueStrip(glyph: .info, text: "新对话已经用 \(account.label)；Antigravity 窗口里显示的账号最多 10 分钟后更新，想马上看在窗口里按 ⌘R。",
                               tone: .neutral) {
                        Button("知道了") { Task { await service.antigravity("dismiss") } }.buttonStyle(.pill(.secondary, height: 20))
                    }
                }
            }
        }
        if let email = status.unknownLogin {
            IssueStrip(glyph: .accounts, text: email.isEmpty ? "桌面正在用一个还没存到 AuthBaton 的登录。" : "桌面正在用 \(email)，还没存到 AuthBaton。",
                       tone: .active) {
                Button("保存这个登录") { Task { await service.antigravity("import") } }
                    .buttonStyle(.pill(.primary, height: 24))
                    .disabled(status.running)
                    .help("存成一个新账号；直接换到别的号时也会先这样存好")
            }
        } else if status.unreadable {
            IssueStrip(text: "读不出 Antigravity 桌面现在的登录，暂时不能换号。")
        } else if status.signedOut && !status.accounts.isEmpty {
            IssueStrip(glyph: .info, text: "Antigravity 桌面没有登录。换上一个账号，桌面就用它。", tone: .neutral)
        }
        if let notice = status.notice { IssueStrip(glyph: .info, text: notice, tone: .neutral) }
        // How the person's last action ended, when it did not go through (a sign-in reports in its own sheet).
        if let operation = status.operation, operation.ok == false, operation.kind != "login", sheet == nil, let message = operation.message {
            IssueStrip(text: message) {
                Button("知道了") { Task { await service.antigravity("dismiss") } }.buttonStyle(.pill(.onAttention, height: 20))
            }
        }
        if let error = service.accountError { IssueStrip(text: error) }
    }

    private func empty(_ status: AntigravityStatus) -> some View {
        VStack(alignment: .leading, spacing: 9) {
            Text("还没有 Antigravity 账号").font(.system(size: 13, weight: .semibold))
            Text("添加时在浏览器里登录，登录留在 AuthBaton 里，桌面在用的号不受影响。之后在这里一键换号，桌面不用退出。")
                .font(.system(size: 12)).foregroundStyle(Palette.ink2).fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 7) {
                Button("添加账号") { addAccount() }.buttonStyle(.pill(.primary, height: 27)).disabled(status.running)
                if status.unknownLogin == nil, status.current == nil, !status.signedOut, !status.unreadable {
                    Button("导入桌面现在的登录") { Task { await service.antigravity("import") } }
                        .buttonStyle(.pill(.secondary, height: 27)).disabled(status.running)
                }
            }
            .padding(.top, 3)
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .loopCard()
    }
}
