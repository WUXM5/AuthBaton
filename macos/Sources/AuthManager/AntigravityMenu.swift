import SwiftUI

// Antigravity in the menu bar panel (v0.43): its ring beside Codex and Claude, and its accounts to switch to.

struct AgMenuRing: View {
    let status: AntigravityStatus
    let shown: Bool
    var size: CGFloat = 65
    let openWindow: () -> Void

    var body: some View {
        let current = status.currentAccount
        // Gemini's windows: the ones the relay goes by.
        let group = current.flatMap { status.gemini($0) }
        let windows = (group?.live ?? []).sorted { $0.span == "five" && $1.span != "five" }
        let compact = size < 60
        Button {
            AppNavigation.shared.show(.antigravity)
            openWindow()
        } label: {
            VStack(spacing: 0) {
                HStack(spacing: 5) {
                    Icon(.antigravity, size: 12)
                    Text("Antigravity").font(.system(size: compact ? 10 : 11, weight: .semibold)).foregroundStyle(Palette.ink2)
                        .lineLimit(1).minimumScaleFactor(0.8)
                    Spacer(minLength: 0)
                    if shown && !compact { Pill("菜单栏", style: .brand, small: true).fixedSize().help("菜单栏显示的是它；右键菜单栏图标可以改") }
                }
                Ring(values: windows.prefix(2).map(\.percent), size: size).padding(.top, 7)
                HStack(spacing: 5) {
                    if let current { Seal(current.label, style: .inUse, size: 15) }
                    Text(accountName: current?.label ?? (status.unknownLogin != nil ? "没存的登录" : "没有在用的账号"))
                        .font(.system(size: 11, weight: .semibold)).lineLimit(1)
                }
                .padding(.top, 7)
                Text(caption(group, windows)).font(.system(size: 10)).foregroundStyle(Palette.ink3).monospacedDigit().lineLimit(1)
                    .padding(.top, 2)
            }
            .padding(compact ? 8 : 10)
            .frame(maxWidth: .infinity)
            .loopCard(radius: 14)
            .overlay { if shown { RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(Palette.brand.opacity(0.55), lineWidth: 1.2) } }
            .contentShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
        }
        .buttonStyle(.plain)
        .help("在 AuthBaton 里查看 Antigravity")
    }

    private func caption(_ group: AntigravityAccount.Group?, _ windows: [AntigravityAccount.Window]) -> String {
        guard let group else { return " " }
        if size < 60 { return group.short }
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
        AgMenuRow(account: account, lowest: status.lowest(account), open: expanded == key(account), next: next) {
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
            if let error = service.accountError {
                Text(error).font(.system(size: 11)).foregroundStyle(Palette.attentionText).fixedSize(horizontal: false, vertical: true)
            }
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

private struct AgMenuRow: View {
    let account: AntigravityAccount
    // What is left of Gemini.
    let lowest: Int?
    let open: Bool
    let next: Bool
    let action: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 9) {
                Seal(account.label, style: account.needsLogin ? .out : .standby, size: 19)
                Text(accountName: account.label).font(.system(size: 12)).lineLimit(1)
                if next { PointerMark().fill(Palette.brand).frame(width: 6, height: 7.5).help("在用的号见底后换到这个号") }
                if account.needsLogin { Circle().fill(Palette.attentionDot).frame(width: 5, height: 5) }
                Spacer(minLength: 3.5)
                if let lowest {
                    QuotaBar(remaining: lowest, height: 3.5).frame(width: 44)
                    Text("\(lowest)%").font(.system(size: 11)).foregroundStyle(Palette.ink2).monospacedDigit()
                        .lineLimit(1).frame(width: 34, alignment: .trailing)
                } else {
                    Text(account.needsLogin ? "要重新登录" : "—").font(.system(size: 10)).foregroundStyle(Palette.ink3).lineLimit(1)
                }
            }
            .padding(.horizontal, 7)
            .frame(minHeight: 31)
            .background(open || hovering ? Palette.rail : .clear, in: RoundedRectangle(cornerRadius: 9, style: .continuous))
            .contentShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .accessibilityLabel("换上 \(account.label)" + (lowest.map { "，剩余 \($0)%" } ?? ""))
    }
}
