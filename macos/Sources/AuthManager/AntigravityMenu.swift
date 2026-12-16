import SwiftUI

// Antigravity in the menu bar panel (v0.43): the line under its ring, and its accounts to switch to.

extension AntigravityStatus {
    // Under the menu bar's ring: Gemini's name before its numbers, the name alone on a small card.
    func ringCaption(compact: Bool) -> String {
        guard let group = currentAccount.flatMap({ gemini($0) }) else { return " " }
        if compact { return group.short }
        let windows = group.live.sorted { $0.span == "five" && $1.span != "five" }
        return group.short + " " + windows.map { "\($0.span == "five" ? "5h" : "周") \($0.percent)%" }.joined(separator: " · ")
    }
}

// 换 Antigravity 账号: the accounts in the order the relay would take them; a click opens the confirmation below it.
struct AgMenuSwitchList: View {
    @EnvironmentObject private var service: ServiceController
    let status: AntigravityStatus
    @Binding var expanded: String?
    let openWindow: () -> Void

    var body: some View {
        let order = status.relay.queue
        // As in Codex and Claude's lists, a source's account kept only for its cards cannot be switched to.
        let others = status.accounts.filter { !$0.current && status.managed($0).external?.allowsSwitch != false }.enumerated()
            .sorted { (order.firstIndex(of: $0.element.id) ?? order.count + $0.offset) < (order.firstIndex(of: $1.element.id) ?? order.count + $1.offset) }
            .map(\.element)
        if !others.isEmpty {
            VStack(alignment: .leading, spacing: 0) {
                Text("换 Antigravity 账号").font(.system(size: 10, weight: .semibold)).foregroundStyle(Palette.ink3)
                    .padding(.horizontal, 7).padding(.top, 12).padding(.bottom, 3.5)
                ForEach(others) { account in
                    row(account, next: status.relay.enabled && status.relay.next == account.id)
                    if expanded == key(account) { confirm(account) }
                }
            }
            .onChange(of: status.operation) { _, operation in
                // A switch made from here closes its row once it went through.
                if let operation, operation.kind == "switch", operation.ok == true, let id = operation.account, expanded == "antigravity-\(id)" {
                    expanded = nil
                }
            }
        }
    }

    private func key(_ account: AntigravityAccount) -> String { "antigravity-\(account.id)" }

    private func row(_ account: AntigravityAccount, next: Bool) -> some View {
        SwitchRow(account: status.managed(account), open: expanded == key(account), next: next,
                  notch: status.relay.enabled && account.rule.participate ? account.rule.below : nil) {
            service.clearAccountError()
            expanded = expanded == key(account) ? nil : key(account)
        }
    }

    private func confirm(_ account: AntigravityAccount) -> some View {
        let operation = status.operation.flatMap { $0.kind == "switch" && $0.account == account.id ? $0 : nil }
        let blocked = status.agyRunning || account.needsLogin
        let text = account.needsLogin ? "这个账号的登录已失效，先在窗口里重新登录。"
            : status.agyRunning ? "agy 正在运行，现在换号会被它写回旧登录。先关掉终端里的 agy。"
            : status.desktopRunning ? "先把在用的登录存回去，再写入这个号；Antigravity 桌面几秒内换上，不用退出。"
            : "桌面没开：登录先写好，下次打开桌面就用这个号。"
        return VStack(alignment: .leading, spacing: 7) {
            Text(text).font(.system(size: 11)).foregroundStyle(blocked ? Palette.attentionInk : Palette.ink2).fixedSize(horizontal: false, vertical: true)
            ErrorNote(text: service.accountError)
            if let operation, let message = operation.running ? "正在换号…" : operation.message {
                HStack(alignment: .top, spacing: 5) {
                    if operation.running { ProgressView().controlSize(.mini) }
                    Text(message).font(.system(size: 11)).foregroundStyle(operation.ok == false ? Palette.attentionText : Palette.ink3)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            HStack(spacing: 5) {
                Spacer()
                Button("取消") { expanded = nil }.buttonStyle(.pill(.secondary, height: 20))
                if account.needsLogin {
                    Button("打开窗口") {
                        AppNavigation.shared.show(.antigravity)
                        openWindow()
                    }
                    .buttonStyle(.pill(.primary, height: 20))
                } else {
                    Button(operation?.ok == false ? "重试" : "换上 \(account.label)") {
                        Task { await service.antigravity("switch", account: account.id, confirm: true) }
                    }
                    .buttonStyle(.pill(.primary, height: 20))
                    .disabled(!status.canSwitch || service.accountBusy)
                }
            }
        }
        .padding(10)
        .background(blocked ? Palette.attentionWash : Palette.wash, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .padding(.horizontal, 3.5).padding(.bottom, 3.5)
    }
}
