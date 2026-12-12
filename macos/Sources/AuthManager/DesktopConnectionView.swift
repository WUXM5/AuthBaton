import SwiftUI

// Codex 桌面连接: everything the old Codex 桌面 page had, in a sheet behind the Codex page's header capsule.
// AuthBaton and the desktop joined by a line that says whether hot switch can work, the one action that fixes
// it, the three steps a relaunch takes, and the hot switch itself.
struct CodexConnectSheet: View {
    @EnvironmentObject private var service: ServiceController
    let close: () -> Void
    @State private var takingOver: ManagedAccount?

    private var directory: AccountDirectory? { service.directory }
    private var desktop: DesktopConnection? { directory?.desktop }
    private var current: ManagedAccount? { directory?.current("codex") }
    private var disabled: Bool { service.accountBusy || directory?.busy == true || directory?.recoveryNeeded == true }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                Text("Codex 桌面连接").font(.system(size: 15, weight: .bold))
                Spacer(minLength: 10)
                if desktop?.busy == true { ProgressView().controlSize(.small) }
                Button(action: close) {
                    Icon(.close, size: 9, color: Palette.ink2, weight: 1.8)
                        .frame(width: 22, height: 22)
                        .background(Palette.chip, in: Circle())
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .keyboardShortcut(.cancelAction)
                .accessibilityLabel("关闭")
            }
            if let error = service.accountError { Banner(text: error).padding(.top, 12) }
            if let desktop {
                connection(desktop).padding(.top, 14)
                if desktop.canRelaunch { steps.padding(.top, 14) }
                hotSwitch(desktop).padding(.top, 16)
            } else {
                ProgressView("正在读取桌面状态…").frame(maxWidth: .infinity).padding(.vertical, 34)
            }
        }
        .padding(20)
        .frame(width: 476, alignment: .leading)
        .background(Palette.card)
        .sheet(item: $takingOver) { account in
            SwitchSheet(account: account, close: { takingOver = nil }).environmentObject(service)
        }
    }

    // MARK: 连接状态

    private func connection(_ desktop: DesktopConnection) -> some View {
        let wiring = DesktopWiring(desktop, current: current)
        return VStack(spacing: 0) {
            HStack(alignment: .top, spacing: 0) {
                end(caption: "AuthBaton") { BrandTile(size: 40).shadow(color: .black.opacity(0.12), radius: 6, y: 5) }
                VStack(spacing: 7) {
                    RelayLine(style: wiring.plain ? .idle : wiring.attention ? .blocked : .open, thickness: 2, arrow: false)
                    chip(wiring)
                }
                .padding(.top, 13)
                .frame(maxWidth: .infinity)
                end(caption: "Codex 桌面") {
                    Icon(.codex, size: 22)
                        .frame(width: 40, height: 40)
                        .background(Palette.card, in: RoundedRectangle(cornerRadius: 11, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 11, style: .continuous).strokeBorder(Palette.edge, lineWidth: 1))
                        .shadow(color: .black.opacity(0.08), radius: 6, y: 5)
                }
            }
            Text(wiring.plain ? "热切换关着：换号前要先退出 Codex 桌面。打开下面的热切换后再连接。"
                 : wiring.ownLogin && desktop.selected == nil ? "接管后，桌面的登录由 AuthBaton 维护。"
                 : !desktop.managed && !desktop.message.isEmpty ? desktop.message
                 : "连上后，换号不用退出桌面；自动换号也靠它暂停和接续会话。")
                .font(.system(size: 11)).foregroundStyle(Palette.ink2).multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: 360)
                .padding(.top, 12)
            if desktop.canRelaunch || wiring.ownLogin {
                HStack(spacing: 7) {
                    if desktop.canRelaunch {
                        Button(desktop.busy ? "正在重新打开…" : "重新打开桌面") {
                            Task { await service.accountOperation("accounts.desktop_launch") }
                        }
                        .buttonStyle(.pill(.primary, height: 26))
                        .disabled(disabled || desktop.busy)
                    } else if wiring.ownLogin, let current {
                        Button("接管桌面") { takingOver = current }
                            .buttonStyle(.pill(.primary, height: 26))
                            .disabled(service.accountBusy || directory?.switchDisabled(for: current) == true)
                    }
                }
                .padding(.top, 12)
            }
        }
        .padding(.horizontal, 20).padding(.top, 17).padding(.bottom, 15)
        .frame(maxWidth: .infinity)
        .loopPanel(radius: 14)
    }

    private func end<Tile: View>(caption: String, @ViewBuilder tile: () -> Tile) -> some View {
        VStack(spacing: 6) {
            tile()
            Text(caption).font(.system(size: 11, weight: .medium)).foregroundStyle(Palette.ink2)
        }
        .frame(width: 76)
    }

    private func chip(_ wiring: DesktopWiring) -> some View {
        let text = wiring.plain ? "热切换关着"
            : wiring.lost ? wiring.short
            : wiring.desktop.managed ? "已连接 · 已接管" : "已连接 · 未接管"
        return Text(text)
            .font(.system(size: 11, weight: wiring.plain ? .regular : .semibold))
            .foregroundStyle(wiring.plain ? Palette.ink3 : wiring.attention ? Palette.attentionText : Palette.deep)
            .lineLimit(1).truncationMode(.tail)
            .padding(.horizontal, 9).frame(height: 20)
            .background(wiring.plain ? Palette.chip : wiring.attention ? Palette.attentionFill : Palette.wash, in: Capsule())
    }

    // MARK: 步骤

    private var steps: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("点「重新打开桌面」后会这样做").font(.system(size: 12, weight: .medium))
            HStack(alignment: .top, spacing: 14) {
                step("01", "退出 Codex 桌面", "只在没有任务运行时退出，不会替你强停任务。")
                step("02", "启动专用服务", "让桌面和 AuthBaton 连接同一个本机服务。")
                step("03", "连上后自动核对账号", "首次连接时，核对当前账号后点「接管桌面」。")
            }
        }
    }

    private func step(_ number: String, _ title: String, _ detail: String) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(number).font(.system(size: 11, weight: .bold, design: .rounded)).foregroundStyle(Palette.brand)
            Text(title).font(.system(size: 12, weight: .semibold)).padding(.top, 3)
            Text(detail).font(.system(size: 11)).foregroundStyle(Palette.ink3).fixedSize(horizontal: false, vertical: true).padding(.top, 2)
        }
        .frame(maxWidth: .infinity, alignment: .topLeading)
    }

    // MARK: 热切换

    private func hotSwitch(_ desktop: DesktopConnection) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 10) {
                Text("热切换").font(.system(size: 13, weight: .semibold))
                Spacer(minLength: 10)
                Toggle("热切换", isOn: Binding(get: { desktop.enabled }, set: { value in
                    // Remembered for coming back from 只用 CLI.
                    UserDefaults.standard.set(value, forKey: CodexUse.hotKey)
                    Task { await service.accountOperation("accounts.desktop", params: LoginParams(enabled: value)) }
                }))
                .labelsHidden().toggleStyle(.switch).controlSize(.small)
                .disabled(disabled || desktop.busy)
            }
            Text("开启时通过 Codex 桌面换号并支持自动换号；关掉后改用普通切换，换号前要自己退出桌面，见底时不再自动换号。")
                .font(.system(size: 11)).foregroundStyle(Palette.ink2).fixedSize(horizontal: false, vertical: true)
            if desktop.canRelaunch {
                Text("刚启动且没有任务的桌面会自动重新打开一次。已经在用的桌面需要手动重新打开。")
                    .font(.system(size: 11)).foregroundStyle(Palette.ink3).fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 2)
            }
        }
        .padding(.top, 14)
        .overlay(alignment: .top) { Rectangle().fill(Palette.divider).frame(height: 1) }
    }
}
