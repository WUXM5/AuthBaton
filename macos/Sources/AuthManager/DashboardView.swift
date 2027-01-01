import AppKit
import SwiftUI

enum Page: Hashable {
    case accounts, codex, claude, antigravity, grok, usage, clients, cloud, network, settings
}

// Shared so the menu bar panel can open the window on a specific page or account.
@MainActor
final class AppNavigation: ObservableObject {
    static let shared = AppNavigation()
    @Published var page: Page = .accounts
    // The account a page should point at: the Claude page shows it, the Codex page rings its card.
    @Published var selection: String?
    // The menu bar's 切网 asks the network page to open its picker (or the running switch).
    @Published var networkSheet = false
    // The Claude page shows this account in full (an AuthBaton account ID or a desktop handle); nil is the overview.
    @Published var claudeDetail: String?
    // The Codex page opens its Codex 桌面 connection sheet; the desktop has no page of its own.
    @Published var desktopSheet = false
    // The relay queue on the Codex or Claude page opens this account's line (见底线, 见底时, 参与) in place.
    @Published var ruleEditor: String?
    enum ClaudeLoginRoute: Equatable {
        case add(String)
        case renew(String)
        case desktop
    }
    @Published var codeLogin: ClaudeLoginRoute?

    func show(_ page: Page, select: String? = nil) {
        self.page = page
        if let select { selection = select }
        if page == .claude { claudeDetail = select }
    }

    func showDesktopConnection() {
        show(.codex)
        desktopSheet = true
    }

    // The page an account lives on.
    func show(account: ManagedAccount) {
        show(account.provider == "claude" ? .claude : .codex, select: account.id)
    }
}

extension AccountDirectory {
    // The number the sidebar and the menu bar show for Claude: the desktop's account when only Claude 桌面 is used.
    func claudeLowest(_ use: ClaudeUse) -> Int? {
        if use == .desktop {
            let current = claudeDesktop?.current
            if let account = relay("claude").first(where: { $0.id == current?.linkedAccount }) { return account.lowestPrimary }
            // Only signed in to Claude 桌面: what its own sign-in read, when that is turned on.
            return current?.tokenQuota?.primary.map(\.remaining).min()
        }
        return current("claude")?.lowestPrimary
    }
}

struct DashboardView: View {
    @EnvironmentObject private var service: ServiceController
    @ObservedObject private var nav = AppNavigation.shared

    init(initialPage: Page? = nil) {
        if let initialPage { AppNavigation.shared.page = initialPage }
    }

    var body: some View {
        WindowColumns(sidebar: 182) {
            Sidebar()
                .frame(width: 182)
                .frame(maxHeight: .infinity)
                .background(Palette.rail)
                .overlay(alignment: .trailing) { Rectangle().fill(Palette.railEdge).frame(width: 1) }
            VStack(spacing: 0) {
                if let error = service.errorText {
                    Banner(glyph: .server, text: error) {
                        if !service.isConnected { ReconnectButton() }
                    }
                    // Clear of the hidden title bar, where the window is dragged.
                    .padding(.horizontal, 16).padding(.top, 34)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                page
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
                    .pageTipOverlay()
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            .background(Palette.ground)
        }
        .ignoresSafeArea(.container, edges: .top)
        .frame(minWidth: 833, minHeight: 527)
        .foregroundStyle(Palette.ink)
        .tint(Palette.solid)
        // What changed in this version, over the whole window (12-01).
        .overlay { ChangelogOverlay() }
        .onAppear {
            ChangelogModel.shared.windowAppeared()
            // Today's cost beside 用量 in the sidebar, kept current while the window is open.
            UsageStore.shared.watch()
        }
        .onDisappear {
            ChangelogModel.shared.windowGone()
            UsageStore.shared.stopWatching()
        }
    }

    @ViewBuilder private var page: some View {
        switch nav.page {
        case .accounts: AccountsView()
        case .codex: CodexPage()
        case .claude: ClaudeHomePage()
        case .antigravity: AntigravityPage()
        case .grok: GrokPage()
        case .usage: UsagePage()
        case .clients: ClientsPage()
        case .cloud: CloudPage()
        case .network: NetworkPage()
        case .settings: SettingsPage()
        }
    }
}

// The sidebar and the page next to it. An HStack would first ask the page how narrow and how wide it can
// be, and the window asks its content for its smallest size on every update; each of those lays out the
// whole page at a width it is never shown at. This layout takes the size it is offered without asking,
// and lays the page out once, at the width it gets.
private struct WindowColumns: Layout {
    let sidebar: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        proposal.replacingUnspecifiedDimensions(by: CGSize(width: 1020, height: 660))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews[0].place(at: bounds.origin, proposal: ProposedViewSize(width: sidebar, height: bounds.height))
        subviews[1].place(at: CGPoint(x: bounds.minX + sidebar, y: bounds.minY),
                          proposal: ProposedViewSize(width: max(0, bounds.width - sidebar), height: bounds.height))
    }
}

// MARK: 侧边栏

private struct Sidebar: View {
    @EnvironmentObject private var service: ServiceController
    @ObservedObject private var nav = AppNavigation.shared
    @ObservedObject private var reminders = ReminderModel.shared
    @ObservedObject private var usage = UsageStore.shared
    @AppStorage(ClaudeUse.key) private var useSetting = "auto"

    var body: some View {
        let directory = service.directory
        let issues = directory?.issues(dismissed: reminders.dismissed).count ?? 0
        // Codex 桌面 lives on the Codex page now; its trouble shows as a dot on the Codex row.
        let wiring = directory?.desktop.map { DesktopWiring($0, current: directory?.current("codex")) }
        let codexHasAccounts = directory?.accounts.contains { $0.provider == "codex" } == true
        let desktopTrouble = codexHasAccounts && wiring?.attention == true
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 9) {
                BrandTile(size: 26)
                Text("AuthBaton").font(.system(size: 12, weight: .semibold)).kerning(-0.14)
            }
            .padding(.horizontal, 7)
            VStack(spacing: 2) {
                item(.accounts, "账号", glyph: .accounts) {
                    if issues > 0 {
                        Text("\(issues)").font(.system(size: 10, weight: .semibold)).monospacedDigit()
                            .foregroundStyle(Palette.attentionText)
                            .padding(.horizontal, 5).frame(minWidth: 17, minHeight: 15)
                            .background(Palette.attentionFill, in: Capsule())
                    }
                }
                .accessibilityLabel(issues > 0 ? "账号，\(issues) 件事要处理" : "账号")
                item(.codex, GlyphTile.name("codex"), glyph: .provider("codex")) {
                    HStack(spacing: 6) {
                        if desktopTrouble { Circle().fill(Palette.attentionDot).frame(width: 6, height: 6) }
                        if let credits = directory?.current("codex")?.prominentCredits {
                            trailingText("积分").help(credits.summary)
                        } else if let lowest = directory?.current("codex")?.lowestPrimary { trailingText("\(lowest)%") }
                    }
                }
                .accessibilityLabel(desktopTrouble ? "Codex，Codex 桌面\(wiring?.lost == true ? "没连上" : "还没接管")" : "Codex")
                // Claude Code and Claude 桌面 share one page; the dot is the desktop's own trouble.
                let claudeDesktop = directory?.claudeDesktop
                // Only Claude 桌面's sign-ins and no Code account (12-01, C1): nothing to count, only Chat.
                let chatOnly = directory.flatMap { $0.claudeChatOnly(ClaudeUse.resolve(useSetting, $0)) } != nil
                let relayUpdate = claudeDesktop?.codeRelay?.needsUpdate == true
                let codeSoon = directory?.current("claude")?.codeLoginDays != nil
                let advisory = claudeDesktop?.codeLogin.advisory == true
                item(.claude, "Claude", glyph: .provider("claude")) {
                    if claudeDesktop?.attention != nil || relayUpdate || codeSoon || advisory {
                        let infoOnly = advisory && !codeSoon && !relayUpdate && claudeDesktop?.attention == nil
                        HStack(spacing: 5) {
                            Circle().fill(infoOnly ? Palette.brand : Palette.attentionDot).frame(width: 6, height: 6)
                            if let lowest = claudeLowest(directory) { trailingText("\(lowest)%") }
                        }
                    } else if chatOnly {
                        HStack(spacing: 4) {
                            Circle().fill(Palette.attentionDot).frame(width: 5, height: 5)
                            Text("仅 Chat").font(.system(size: 11, weight: .medium)).foregroundStyle(Palette.attentionText)
                        }
                    } else if let lowest = claudeLowest(directory) {
                        trailingText("\(lowest)%")
                    }
                }
                .accessibilityLabel(["Claude", claudeDesktop?.attention, codeSoon ? "Code 登录即将到期" : nil,
                                     advisory ? "桌面登录需要更新" : nil, relayUpdate ? "无感换号插件要更新" : nil,
                                     chatOnly ? "仅 Chat：尚无 Code 账号" : nil].compactMap { $0 }.joined(separator: "，"))
                // Antigravity 桌面 (v0.43): there once it is installed or has accounts.
                if let antigravity = directory?.antigravity, antigravity.installed || !antigravity.accounts.isEmpty {
                    let trouble = antigravity.agyRunning || antigravity.unknownLogin != nil || !antigravity.loginsToRedo.isEmpty
                    item(.antigravity, "Antigravity", glyph: .antigravity) {
                        HStack(spacing: 6) {
                            if trouble { Circle().fill(Palette.attentionDot).frame(width: 6, height: 6) }
                            if let lowest = antigravity.lowest { trailingText("\(lowest)%") }
                        }
                    }
                    .accessibilityLabel(antigravity.agyRunning ? "Antigravity，agy 正在运行，暂时不能换号"
                                        : !antigravity.loginsToRedo.isEmpty ? "Antigravity，有账号要重新登录" : "Antigravity")
                }
                item(.grok, "Grok", glyph: .grok) {
                    if let grok = directory?.grok {
                        HStack(spacing: 6) {
                            if !grok.troubled.isEmpty { Circle().fill(Palette.attentionDot).frame(width: 6, height: 6) }
                            if let quota = grok.current?.quota { trailingText("\(quota.percent)%") }
                        }
                    }
                }
                .accessibilityLabel(directory?.grok?.troubled.isEmpty == false ? "Grok，有账号要处理" : "Grok")
                Color.clear.frame(height: 12)
                // What this Mac's sessions used today, priced at API rates (v0.45).
                item(.usage, "用量", glyph: .usage) {
                    if let today = usage.todayCost, today > 0 { trailingText(UsageFormat.dollars(today)) }
                }
                .accessibilityLabel(usage.todayCost.map { "用量，今天 \(UsageFormat.cost($0))" } ?? "用量")
                item(.clients, "客户端与服务", glyph: .clients) {
                    if !service.isConnected && !service.isConnecting {
                        Circle().fill(Palette.attentionDot).frame(width: 6, height: 6)
                    }
                }
                item(.cloud, "个人云端", glyph: .cloud) {
                    if directory?.cloud?.paired == true { trailingText("已配对") }
                }
                if let network = directory?.network, network.available {
                    Color.clear.frame(height: 12)
                    item(.network, "网络", glyph: .wifi) {
                        if network.switching {
                            ZStack {
                                Circle().stroke(Palette.soft, lineWidth: 2.5)
                                Circle().trim(from: 0, to: 0.7).stroke(Palette.brand, style: StrokeStyle(lineWidth: 2.5, lineCap: .round))
                                    .rotationEffect(.degrees(-90))
                            }
                            .frame(width: 10, height: 10)
                        }
                    }
                    .accessibilityLabel(network.switching ? "网络，正在等安全时机切换" : "网络")
                }
            }
            .padding(.top, 17)
            Spacer(minLength: 0)
            item(.settings, "设置", glyph: .sliders) {}
            VersionLink()
        }
        .selectionTrack(nav.page, sidebar: true)
        .padding(.horizontal, 8)
        .padding(.top, 43)
        .padding(.bottom, 10)
    }

    // The account in use where this Mac uses Claude: Claude Code's, or for desktop-only the desktop's linked one.
    private func claudeLowest(_ directory: AccountDirectory?) -> Int? {
        directory.flatMap { $0.claudeLowest(ClaudeUse.resolve(useSetting, $0)) }
    }

    private func trailingText(_ text: String) -> some View {
        Text(text).font(.system(size: 11)).foregroundStyle(Palette.ink3).monospacedDigit()
    }

    private func item<Trailing: View>(_ page: Page, _ title: String, glyph: Glyph, @ViewBuilder trailing: () -> Trailing) -> some View {
        let on = nav.page == page
        return Button { nav.show(page) } label: {
            HStack(spacing: 9) {
                Icon(glyph, size: 15, color: glyph.tint == nil ? (on ? Palette.solid : Palette.ink2) : nil)
                Text(title).font(.system(size: 12, weight: on ? .semibold : .regular)).foregroundStyle(Palette.ink)
                Spacer(minLength: 3.5)
                trailing()
            }
            .padding(.horizontal, 8)
            .frame(height: 29)
            .selectionBounds(on)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

// One reconnect at a time: a second click while the first waits for the old service would
// otherwise start a lock owner of its own.
struct ReconnectButton: View {
    @EnvironmentObject private var service: ServiceController
    // On an amber banner by default; the menu bar puts it on a plain card.
    var kind: PillButtonStyle.Kind = .onAttention

    var body: some View {
        Button(service.isConnecting ? "正在重新连接…" : "重新连接后台服务") { Task { await service.restart() } }
            .buttonStyle(.pill(kind, height: kind == .onAttention ? 20 : 24))
            .disabled(!service.canRestart)
    }
}

// MARK: 客户端与服务

struct ClientsPage: View {
    @EnvironmentObject private var service: ServiceController

    var body: some View {
        PageScaffold(title: "客户端与服务", subtitle: Text("官方客户端现在从哪里读登录"), narrow: true) {
            Button { Task { await service.refresh() } } label: {
                HStack(spacing: 5) {
                    Icon(.refresh, size: 12, color: Palette.ink2)
                    Text(service.isRefreshing ? "检查中" : "重新检查")
                }
            }
            .buttonStyle(.pill(.secondary, height: 27))
            .help("只检查本地凭据和 Claude CLI 的登录状态，不请求模型")
            .disabled(service.isRefreshing)
        } content: {
            if let grok = service.directories.grok, grok.installed { GrokClientCard(status: grok) }
            if let snapshot = service.snapshot {
                VStack(spacing: 0) {
                    ForEach(Array(snapshot.providers.enumerated()), id: \.element.id) { index, provider in
                        providerRow(provider)
                            .overlay(alignment: .top) { if index > 0 { Rectangle().fill(Palette.divider).frame(height: 1) } }
                    }
                }
                .loopCard()
                Text("\(snapshot.verification) 最近检查 \(When.text(snapshot.checkedAt))。")
                    .font(.system(size: 11)).foregroundStyle(Palette.ink3).padding(.horizontal, 3.5).padding(.top, -8)
                    .fixedSize(horizontal: false, vertical: true)
            } else {
                ProgressView("正在检查本地登录状态…").frame(maxWidth: .infinity).padding(.vertical, 51)
            }
            serviceCard
        }
    }

    private func providerRow(_ provider: ProviderStatus) -> some View {
        let configured = provider.state == "configured"
        let quiet = ["missing", "unavailable"].contains(provider.state)
        let codex = service.directory?.current("codex")
        let title = provider.name.components(separatedBy: " · ").first ?? provider.name
        return HStack(spacing: 12) {
            GlyphTile(provider: provider.id, size: 31)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 7) {
                    Text(title).font(.system(size: 13, weight: .semibold))
                    Pill(provider.authKind, small: true)
                }
                Group {
                    if provider.id == "pi", configured, provider.viaAuthBaton, let codex {
                        HStack(spacing: 5) {
                            Text("跟着 Codex 在用的账号：")
                            Seal(codex.displayName, style: .inUse, size: 14)
                            AccountText(name: codex.displayName).fontWeight(.semibold).foregroundStyle(Palette.ink)
                        }
                    } else {
                        Text(provider.summary)
                    }
                }
                .font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
                .help(provider.expiresAt.map { "本地 Access 到期 \(When.exact($0))" } ?? "")
            }
            Spacer(minLength: 7)
            Text(provider.source.replacingOccurrences(of: FileManager.default.homeDirectoryForCurrentUser.path, with: "~"))
                .font(.system(size: 10, design: .monospaced)).foregroundStyle(Palette.ink2)
                .lineLimit(1).truncationMode(.middle)
                .padding(.horizontal, 7.5).frame(height: 20)
                .background(Palette.field, in: RoundedRectangle(cornerRadius: 5, style: .continuous))
            HStack(spacing: 3.5) {
                if configured { Icon(.check, size: 11, color: Palette.ink2) }
                Text(provider.stateLabel)
            }
            .font(.system(size: 11, weight: configured || quiet ? .regular : .semibold))
            .foregroundStyle(configured ? Palette.ink2 : quiet ? Palette.ink3 : Palette.attentionText)
            .frame(width: 54, alignment: .trailing)
        }
        .padding(.horizontal, 17).padding(.vertical, 12)
        .frame(minHeight: 65)
    }

    private var serviceCard: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                Icon(.server, size: 16, color: Palette.solid)
                    .frame(width: 31, height: 31)
                    .background(Palette.wash, in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                VStack(alignment: .leading, spacing: 2) {
                    Text("后台服务").font(.system(size: 13, weight: .semibold))
                    Text(service.isConnected ? "正常" : service.isConnecting ? "正在连接" : "没连上")
                        .font(.system(size: 11)).foregroundStyle(service.isConnected ? Palette.ink3 : Palette.attentionText)
                }
                Spacer()
                Button(service.isConnecting ? "正在重新连接…" : "重新连接") { Task { await service.restart() } }
                    .buttonStyle(.pill(.secondary))
                    .disabled(!service.canRestart)
            }
            Grid(alignment: .leading, horizontalSpacing: 10, verticalSpacing: 7) {
                GridRow { Text("服务版本").foregroundStyle(Palette.ink3); Text(service.snapshot?.serviceVersion ?? "—").monospacedDigit() }
                GridRow { Text("连接方式").foregroundStyle(Palette.ink3); Text("本地 Unix socket · 协议 v1") }
                GridRow {
                    Text("服务地址").foregroundStyle(Palette.ink3)
                    Text(service.socketPath.replacingOccurrences(of: FileManager.default.homeDirectoryForCurrentUser.path, with: "~"))
                        .font(.system(size: 10, design: .monospaced)).foregroundStyle(Palette.ink2).textSelection(.enabled)
                }
            }
            .font(.system(size: 11))
            .padding(.top, 12)
            Rectangle().fill(Palette.divider).frame(height: 1).padding(.top, 12)
            Text("退出整个应用时，AuthBaton 启动的后台服务也会停止。")
                .font(.system(size: 11)).foregroundStyle(Palette.ink3)
                .padding(.top, 10)
        }
        .padding(.horizontal, 17).padding(.top, 15).padding(.bottom, 15)
        .loopCard()
    }
}
