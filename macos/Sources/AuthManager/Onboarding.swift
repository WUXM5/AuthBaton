import SwiftUI

// First-run guidance for the Codex and Claude pages. It shows only to someone whose group had no account when they
// first opened it; turning it down ends it for good. Anyone who already had accounts never sees it.
// Codex: how this Mac uses it and the first account, then a line with the next step until two accounts relay.
// Claude (12-01, Gemini 稿 A1 / A2): a two-step card, Code accounts first and then 无感换号, until finished or turned down.
enum Onboarding {
    static let codexKey = "onboarding.codex"
    static let claudeKey = "onboarding.claude"
    static let started = "started"
    static let done = "done"
    // Claude's two steps: adding Code accounts, then 无感换号.
    static let guide = "guide"
    static let relayStep = "relay"
    // 无感换号 has been put to this Mac's user once (the guide's second step or the sheet that stands in for it); never again.
    static let relayOfferKey = "claude.relayOffer"
    static let asked = "asked"

    // The starter card replaces the empty page until the guide is finished or turned down.
    static func starting(_ state: String, empty: Bool) -> Bool { state != done && empty }

    // First sight decides: no account yet starts the guide, accounts already there mean it is not a first run.
    static func settle(_ state: String, empty: Bool, finished: Bool) -> String {
        if state.isEmpty { return empty ? started : done }
        return state == started && finished ? done : state
    }

    // Nothing left to point at: a spare account to switch to and the relay on.
    static func finished(_ directory: AccountDirectory, provider: String) -> Bool {
        directory.relay(provider).count >= 2 && directory.relayOn(provider)
    }

    // Claude's first sight decides as Codex's does, counting Code accounts only: one only signed in to Claude 桌面 cannot
    // show quota or relay. Before 12-01 "started" was the one-line hint after the first account; that hint is gone.
    static func settleClaude(_ state: String, noCode: Bool) -> String {
        state.isEmpty || state == started ? (noCode ? guide : done) : state
    }

    static func guiding(_ state: String) -> Bool { state == guide || state == relayStep }

    // The login this Mac already has, as 客户端与服务 reads it (~/.codex/auth.json, or Claude CLI signed in).
    @MainActor static func localLogin(_ service: ServiceController, provider: String) -> ProviderStatus? {
        service.snapshot?.providers.first { $0.id == provider && $0.state == "configured" }
    }
}

// After the first account: one line with the one next step, gone once dismissed.
struct OnboardingNext {
    enum Go { case add(String), relay(String) }
    let text: String
    let action: String
    let go: Go

    static func codex(_ directory: AccountDirectory, accounts: [ManagedAccount]) -> OnboardingNext? {
        // A desktop band about the connection speaks first; never two bands at once.
        if let desktop = directory.desktop, DesktopWiring(desktop, current: directory.current("codex")).attention { return nil }
        // With hot switching off Codex never switches on its own, so there is no relay to send anyone to.
        if accounts.count >= 2, directory.desktop?.enabled != true { return nil }
        return next(names: accounts.map(\.displayName), provider: "codex", directory: directory)
    }

    private static func next(names: [String], provider: String, directory: AccountDirectory) -> OnboardingNext? {
        if names.count == 1 {
            return OnboardingNext(text: "已添加「\(names[0])」。再加一个备用号，就能一键换号或开启自动接力。", action: "添加备用号", go: .add(provider))
        }
        if names.count >= 2, !directory.relayOn(provider) {
            return OnboardingNext(text: "已有 \(names.count) 个账号，想在额度见底时自动换号，可以开启自动接力。", action: "开启自动接力", go: .relay(provider))
        }
        return nil
    }
}

struct NextStrip: View {
    let next: OnboardingNext
    let open: (AccountSheet) -> Void
    let dismiss: () -> Void

    var body: some View {
        HStack(spacing: 9) {
            BrandMark(color: Palette.brand).frame(width: 14, height: 14)
            Text(next.text).font(.system(size: 12)).foregroundStyle(Palette.ink)
                .frame(maxWidth: .infinity, alignment: .leading)
                .fixedSize(horizontal: false, vertical: true)
            Button(next.action) {
                switch next.go {
                case .add(let provider): open(.login(provider: provider, accountID: nil))
                case .relay(let provider): open(.strategyStart(provider))
                }
            }
            .buttonStyle(.pill(.primary, height: 24))
            Button(action: dismiss) {
                Icon(.close, size: 9, color: Palette.deep, weight: 1.8).frame(width: 22, height: 22).contentShape(Circle())
            }
            .buttonStyle(.plain)
            .help("关掉，不再提示")
            .accessibilityLabel("关闭提示，不再显示")
        }
        .padding(.leading, 12).padding(.trailing, 7).frame(minHeight: 41)
        .background(Palette.wash, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Palette.brand.opacity(0.18), lineWidth: 1))
    }
}

// MARK: 起手卡

// Two numbered steps on one card, the brand-ringed numbers joined by a thin line.
private struct StarterCard<Steps: View>: View {
    let provider: String
    let title: String
    let lead: String
    let dismiss: () -> Void
    @ViewBuilder var steps: Steps

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .top, spacing: 10) {
                Icon(.provider(provider), size: 17, color: Palette.brand)
                    .frame(width: 31, height: 31)
                    .background(Palette.wash, in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(.system(size: 14, weight: .bold))
                    Text(lead).font(.system(size: 11)).foregroundStyle(Palette.ink2).fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 10)
                Button("先不用", action: dismiss).buttonStyle(.plain).font(.system(size: 11)).foregroundStyle(Palette.ink3)
                    .help("收起引导，之后不再出现")
            }
            steps.padding(.top, 19)
            HStack(spacing: 6) {
                Icon(.relay, size: 12, color: Palette.brand)
                Text("加好两个以上账号后，可以开启额度见底时的自动接力（默认关闭）。")
                    .font(.system(size: 11)).foregroundStyle(Palette.ink3).fixedSize(horizontal: false, vertical: true)
            }
            .padding(.top, 12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .overlay(alignment: .top) { Rectangle().fill(Palette.divider).frame(height: 1) }
            .padding(.top, 19)
        }
        .padding(.horizontal, 26).padding(.top, 24).padding(.bottom, 19)
        .frame(maxWidth: 527)
        .loopCard(radius: 19, raised: true)
        .frame(maxWidth: .infinity)
    }
}

private struct StarterStep<Content: View>: View {
    let number: Int
    let title: String
    var hint: String? = nil
    var last = false
    @ViewBuilder var content: Content

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            VStack(spacing: 0) {
                Text("\(number)").font(.system(size: 10, weight: .bold, design: .rounded)).foregroundStyle(.white)
                    .frame(width: 17, height: 17).background(Palette.solid, in: Circle())
                if !last { Rectangle().fill(Palette.soft).frame(width: 1).frame(maxHeight: .infinity).padding(.vertical, 4) }
            }
            .frame(width: 17)
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 7) {
                    Text(title).font(.system(size: 12, weight: .semibold))
                    if let hint { Text(hint).font(.system(size: 11)).foregroundStyle(Palette.deep) }
                }
                .frame(minHeight: 17)
                content.padding(.top, 9)
            }
            .padding(.bottom, last ? 0 : 19)
        }
    }
}

// The login this Mac has, offered as one click; importing keeps the default login as it is.
private struct LocalLoginRow: View {
    @EnvironmentObject private var service: ServiceController
    let provider: String
    let glyph: Glyph
    let title: String
    let detail: String
    var primary = true
    var before: () -> Void = {}

    var body: some View {
        HStack(spacing: 10) {
            Icon(glyph, size: 15, color: primary ? Palette.deep : Palette.ink2)
                .frame(width: 27, height: 27)
                .background(primary ? Palette.card : Palette.field, in: RoundedRectangle(cornerRadius: 7.5, style: .continuous))
            VStack(alignment: .leading, spacing: 1) {
                Text(title).font(.system(size: 12, weight: .semibold))
                Text(detail).font(.system(size: 11)).foregroundStyle(Palette.ink2).lineLimit(2).fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Button(service.accountBusy ? "正在导入…" : primary ? "导入本机登录" : "导入") {
                before()
                Task { await service.accountOperation("accounts.import", params: LoginParams(provider: provider)) }
            }
            .buttonStyle(.pill(primary ? .primary : .secondary, height: 26))
            .disabled(service.accountBusy || service.directory?.busy == true)
        }
        .padding(.horizontal, 12).padding(.vertical, 10)
        .background(primary ? Palette.wash : Palette.panel, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(primary ? Palette.brand.opacity(0.18) : Palette.ring, lineWidth: 1))
    }
}

private struct NewLoginRow: View {
    let provider: String
    let prominent: Bool
    var note: String? = nil
    let open: (AccountSheet) -> Void

    var body: some View {
        HStack(spacing: 9) {
            Button("登录新账号") { open(.login(provider: provider, accountID: nil)) }
                .buttonStyle(.pill(prominent ? .primary : .secondary, height: 26))
            Text(note ?? (prominent ? "浏览器授权单独保存，不会影响本机其他客户端。" : "浏览器授权单独保存，不影响当前登录"))
                .font(.system(size: 11)).foregroundStyle(Palette.ink3)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

struct CodexStarter: View {
    @EnvironmentObject private var service: ServiceController
    @AppStorage(CodexUse.key) private var useSetting = "auto"
    let directory: AccountDirectory
    let use: CodexUse
    let open: (AccountSheet) -> Void
    let dismiss: () -> Void

    var body: some View {
        let local = Onboarding.localLogin(service, provider: "codex")
        StarterCard(provider: "codex", title: "开始管理 Codex 账号",
                    lead: CodexUse.desktopInstalled ? "已检测到本机装有 Codex 桌面，选好使用方式就能导入账号。" : "选好使用方式，就能导入或登录账号。",
                    dismiss: dismiss) {
            StarterStep(number: 1, title: "平时怎么用 Codex？", hint: CodexUse(rawValue: useSetting) == nil ? "按本机预选" : nil) {
                PillSegments(segments: [.init(value: CodexUse.cli, title: "只用 CLI"), .init(value: .desktop, title: "只用桌面"), .init(value: .both, title: "CLI 与桌面")],
                             selection: use, select: { CodexUse.choose($0, service: service) }, fill: true)
                Text(note(use)).font(.system(size: 11)).foregroundStyle(Palette.ink3).fixedSize(horizontal: false, vertical: true).padding(.top, 7)
            }
            StarterStep(number: 2, title: "放入第一个账号", last: true) {
                VStack(alignment: .leading, spacing: 9) {
                    if let local {
                        LocalLoginRow(provider: "codex", glyph: .codex, title: "本机已有 Codex 登录",
                                      detail: "来自 \(local.source.replacingOccurrences(of: FileManager.default.homeDirectoryForCurrentUser.path, with: "~")) · 导入不会换掉现在的默认登录")
                    }
                    NewLoginRow(provider: "codex", prominent: local == nil, open: open)
                }
            }
        }
    }

    private func note(_ use: CodexUse) -> String {
        switch use {
        case .both: "桌面、CLI、VS Code 插件" + (service.snapshot?.piFollows == true ? "、pi " : "") + "共用 ~/.codex/auth.json；连上桌面可热切换。"
        case .desktop: "通过调试端口连上 Codex 桌面后，换号不用退出窗口。"
        case .cli: "仅改写 ~/.codex/auth.json，不连接桌面，换号前先退出 CLI。"
        }
    }
}

// MARK: Claude 首次使用（12-01，Gemini 稿 A1 / A2）

// One card, two steps. 1: Chat and Code are two sign-ins; a Code account comes from a desktop account's own email,
// this Mac's Claude Code login or a new one, and the step stays open to add another. 2, only where it can do something
// (Claude 桌面 here, a Code account, 无感换号 off and not blocked): 无感换号, ticked, a click and one password prompt
// away; unticked, the button only finishes. Nothing is installed without that click (11-19).
struct ClaudeGuide: View {
    @EnvironmentObject private var service: ServiceController
    @AppStorage(Onboarding.claudeKey) private var state = ""
    @AppStorage(Onboarding.relayOfferKey) private var offer = ""
    @AppStorage(ClaudeUse.key) private var useSetting = "auto"
    let directory: AccountDirectory
    let open: (ClaudeSheet) -> Void
    @State private var ticked = true
    @State private var working = false

    var body: some View {
        if state == Onboarding.relayStep && Self.offersRelay(directory) { relayStep } else { accountsStep }
    }

    // 无感换号 could be turned on here: Claude 桌面 installed, its plugin not blocked by the organization, not on yet.
    static func relayPossible(_ directory: AccountDirectory) -> Bool {
        guard let desktop = directory.claudeDesktop, desktop.installed, let relay = desktop.codeRelay else { return false }
        return !relay.enabled && relay.installState != "blocked_remote"
    }

    // ...and there is a Code account for it to lend.
    static func offersRelay(_ directory: AccountDirectory) -> Bool {
        relayPossible(directory) && !directory.relay("claude").isEmpty
    }

    // Whoever skipped the guide, or had accounts before it: the first time two Code accounts meet Claude 桌面 with
    // 无感换号 off, it is offered once on this Mac (12-01, Gemini 稿 B). It still takes a click and the password.
    static func offerDue(_ directory: AccountDirectory, state: String, offer: String) -> Bool {
        offer.isEmpty && !Onboarding.guiding(state) && directory.relay("claude").count >= 2 && relayPossible(directory)
            && directory.claudeDesktop?.codeRelay?.busy != true
    }

    // Under the page title while the guide is up.
    static func subtitle(_ directory: AccountDirectory) -> String {
        let code = directory.relay("claude").count
        if code > 0 { return "已有 \(code) 个 Code 账号" }
        let desk = directory.claudeDesktop?.known.count ?? 0
        return desk > 0 ? "已认出 \(desk) 个桌面账号，尚无 Code 账号" : "还没有账号"
    }

    // MARK: 第 1 步

    private var accountsStep: some View {
        let code = directory.relay("claude").filter { $0.external == nil }
        let known = directory.claudeDesktop?.known ?? []
        let chatOnly = known.filter { desk in desk.linkedAccount.map { id in !code.contains { $0.id == id } } ?? true }
        // This Mac's Claude Code login, until it is one of the accounts here.
        let local = Onboarding.localLogin(service, provider: "claude") != nil && !code.contains(where: \.native)
        let possible = Self.relayPossible(directory)
        let installed = directory.claudeDesktop?.installed == true
        return GuideFrame(glyph: .claude, title: "开始管理 Claude",
                          lead: code.isEmpty ? "Chat 和 Code 是两套独立登录，先添加 Code 账号即可查额度与排队" : "已有 \(code.count) 个 Code 账号，可继续添加或进入下一步",
                          step: possible ? "1 / 2" : nil, skip: code.isEmpty ? "先不用" : nil, skipHelp: "收起引导，之后不再出现", skipAction: notNow) {
            VStack(alignment: .leading, spacing: 8) {
                kinds(code: code, known: known, installed: installed)
                if code.isEmpty {
                    Text("添加 Code 账号").font(.system(size: 11, weight: .semibold)).foregroundStyle(Palette.ink2).padding(.top, 8).padding(.leading, 2)
                }
                ForEach(code) { addedRow($0) }
                ForEach(Array(chatOnly.enumerated()), id: \.element.id) { index, desk in
                    deskRow(desk, pick: code.isEmpty && index == 0)
                }
                if local { localRow(primary: code.isEmpty && chatOnly.isEmpty) }
                if code.isEmpty {
                    HStack(spacing: 9) {
                        Button { open(.account(.login(provider: "claude", accountID: nil))) } label: {
                            HStack(spacing: 4) {
                                Icon(.plus, size: 10, color: Palette.ink, weight: 2.2)
                                Text("登录其他 Code 账号")
                            }
                        }
                        .buttonStyle(.pill(.secondary, height: 26))
                        .disabled(service.accountBusy)
                        Text("浏览器授权，不影响当前登录").font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
                        Spacer(minLength: 8)
                        if installed {
                            Button("我只用桌面 Chat", action: onlyChat).buttonStyle(.plain)
                                .font(.system(size: 11)).foregroundStyle(Palette.ink2)
                                .help("只用 Claude 桌面：只显示桌面部分")
                        }
                    }
                    .padding(.top, 13)
                    .overlay(alignment: .top) { Rectangle().fill(Palette.divider).frame(height: 1) }
                    .padding(.top, 6)
                } else {
                    GuideRow(kind: .dashed) {
                        Icon(.plus, size: 11, color: Palette.ink2, weight: 2.2)
                            .frame(width: 26, height: 26)
                            .overlay(RoundedRectangle(cornerRadius: 7, style: .continuous).strokeBorder(Palette.dash, style: StrokeStyle(lineWidth: 1, dash: [3, 2.5])))
                        Text("再添加一个 Code 账号").font(.system(size: 12, weight: .semibold))
                        Spacer(minLength: 8)
                        Button("登录新账号") { open(.account(.login(provider: "claude", accountID: nil))) }
                            .buttonStyle(.pill(.secondary, height: 26))
                            .disabled(service.accountBusy)
                    }
                    HStack(spacing: 9) {
                        if possible { Text("同 Team 账号可在桌面无感换号").font(.system(size: 11)).foregroundStyle(Palette.ink3) }
                        Spacer(minLength: 8)
                        Button(Self.offersRelay(directory) ? "下一步" : "完成") {
                            state = Self.offersRelay(directory) ? Onboarding.relayStep : Onboarding.done
                        }
                        .buttonStyle(.pill(.primary, height: 27))
                    }
                    .padding(.top, 13)
                    .overlay(alignment: .top) { Rectangle().fill(Palette.divider).frame(height: 1) }
                    .padding(.top, 6)
                }
            }
        }
    }

    // Chat and Code side by side: what each sign-in is for, and how far each is.
    private func kinds(code: [ManagedAccount], known: [ClaudeDesktopStatus.Account], installed: Bool) -> some View {
        let compact = !code.isEmpty
        let chat: String = !installed ? "没找到" : known.isEmpty ? "还没登录"
            : compact ? (directory.claudeDesktop?.current?.display ?? "已认出 \(known.count) 个") : "已认出 \(known.count) 个"
        return HStack(alignment: .top, spacing: 10) {
            kind(.desktop, "Claude Chat", focus: false, compact: compact, detail: "桌面自带登录，用于 Chat / Cowork；换号时需重启桌面。") {
                Pill(chat, small: true).fixedSize()
            }
            kind(.code, "Claude Code", focus: true, compact: compact, detail: "终端与桌面 Code 共用；额度、重置卡与自动接力按这里算。") {
                DotPill(code.isEmpty ? "待添加" : "已加 \(code.count) 个", brand: !code.isEmpty)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    private func kind<Chip: View>(_ glyph: Glyph, _ title: String, focus: Bool, compact: Bool, detail: String,
                                  @ViewBuilder chip: () -> Chip) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 6) {
                Icon(glyph, size: 13, color: focus ? Palette.deep : Palette.ink2, weight: 1.8)
                Text(title).font(.system(size: 12, weight: .semibold)).foregroundStyle(focus ? Palette.deep : Palette.ink).lineLimit(1)
                Spacer(minLength: 6)
                chip()
            }
            if !compact {
                Text(detail).font(.system(size: 11)).foregroundStyle(focus ? Palette.deep : Palette.ink2).fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.horizontal, 12).padding(.vertical, compact ? 9 : 11)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(focus ? Palette.wash : Palette.panel, in: RoundedRectangle(cornerRadius: 11, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 11, style: .continuous).strokeBorder(focus ? Palette.brand.opacity(0.22) : Palette.ring, lineWidth: 1))
    }

    private func addedRow(_ account: ManagedAccount) -> some View {
        let linked = directory.claudeDesktop?.known.contains { $0.linkedAccount == account.id } == true
        return GuideRow(kind: .added) {
            Seal(account.displayName, style: .standby, size: 26)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(accountName: account.displayName).font(.system(size: 12, weight: .semibold)).lineLimit(1)
                    if let plan = account.plan, !plan.isEmpty { Pill(plan.uppercased(), small: true).fixedSize() }
                }
                Text(linked ? "Chat 和 Code 都已就绪" : account.native ? "本机 Claude Code 在用这个号" : "可以查额度、进队列了")
                    .font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
            }
            Spacer(minLength: 8)
            HStack(spacing: 4) {
                Icon(.check, size: 10, color: Palette.deep, weight: 2.4)
                Text("已加入 Code")
            }
            .font(.system(size: 11, weight: .semibold)).foregroundStyle(Palette.deep)
            .padding(.horizontal, 9).frame(height: 22)
            .background(Palette.wash, in: Capsule())
            .fixedSize()
        }
    }

    // Signed in to Claude 桌面 only: the same email, once more through Claude Code.
    private func deskRow(_ desk: ClaudeDesktopStatus.Account, pick: Bool) -> some View {
        GuideRow(kind: pick ? .pick : .plain) {
            Seal(desk.display, style: pick ? .inUse : .standby, size: 26)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(accountName: desk.loginEmail).font(.system(size: 12, weight: .semibold)).lineLimit(1)
                    Pill("桌面已登录 · 仅 Chat", style: .attention, small: true).fixedSize()
                }
                Text("用同一个邮箱再登一次 Claude Code，即可查额度、进队列").font(.system(size: 11)).foregroundStyle(Palette.ink3)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 8)
            Button("用此号登录 Code") { open(.codeLogin(desk.loginEmail)) }
                .buttonStyle(.pill(pick ? .primary : .secondary, height: 27))
                .disabled(service.accountBusy)
                .help("在浏览器里用 \(desk.loginEmail) 登录 Claude Code")
        }
    }

    private func localRow(primary: Bool) -> some View {
        let email = directory.clients?.first { $0.id == "claude" }?.identity.flatMap { $0.contains("@") ? $0 : nil }
        return GuideRow(kind: .plain) {
            Icon(.terminal, size: 13, color: Palette.ink2, weight: 1.9)
                .frame(width: 26, height: 26)
                .background(Palette.card, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 7, style: .continuous).strokeBorder(Palette.ring, lineWidth: 1))
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text("本机 Claude Code 登录").font(.system(size: 12, weight: .semibold)).lineLimit(1)
                    if let email { Text(email).font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1) }
                }
                Text("直接纳入管理，不改当前默认登录").font(.system(size: 11)).foregroundStyle(Palette.ink3)
            }
            Spacer(minLength: 8)
            Button(service.accountBusy ? "正在导入…" : "导入本机登录") {
                Task { await service.accountOperation("accounts.import", params: LoginParams(provider: "claude")) }
            }
            .buttonStyle(.pill(primary ? .primary : .secondary, height: 27))
            .disabled(service.accountBusy || directory.busy)
        }
    }

    // 先不用: the page takes over. With Claude 桌面's sign-ins and no Code account that is Code 与桌面, where Code's
    // slot says what a Code login would add (C1); a way of use picked before stays.
    private func notNow() {
        if ClaudeUse(rawValue: useSetting) == nil, directory.relay("claude").isEmpty, directory.claudeDesktop?.known.isEmpty == false {
            useSetting = ClaudeUse.both.rawValue
        }
        state = Onboarding.done
    }

    private func onlyChat() {
        useSetting = ClaudeUse.desktop.rawValue
        state = Onboarding.done
    }

    // MARK: 第 2 步

    private var relayStep: some View {
        let code = directory.relay("claude").filter { $0.external == nil }
        let joined = code.filter { directory.rule(for: $0.id)?.participate == true }.count
        let admin = directory.claudeDesktop?.codeRelay?.installState != "installed"
        return GuideFrame(glyph: .relay, title: "在桌面无感换号", lead: "让 Claude 桌面里的 Code 标签也用 AuthBaton 的账号",
                          step: "2 / 2", skip: "跳过", skipHelp: "先不开；之后可以在「换号与设置」里开", skipAction: skipRelay) {
            VStack(alignment: .leading, spacing: 12) {
                VStack(alignment: .leading, spacing: 0) {
                    Button { ticked.toggle() } label: {
                        HStack(alignment: .top, spacing: 10) {
                            TickBox(on: ticked).padding(.top, 1)
                            VStack(alignment: .leading, spacing: 3) {
                                Text("开启 Claude 桌面 Code 无感换号").font(.system(size: 13, weight: .semibold)).foregroundStyle(Palette.ink)
                                Text("同 Team 账号间切换不用重启 Claude 桌面，对话不断。").font(.system(size: 11)).foregroundStyle(Palette.ink2)
                            }
                            Spacer(minLength: 0)
                        }
                        .padding(.horizontal, 14).padding(.vertical, 12)
                        .background(ticked ? Palette.wash : Palette.card)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("开启 Claude 桌面 Code 无感换号")
                    .accessibilityAddTraits(ticked ? .isSelected : [])
                    Rectangle().fill(Palette.divider).frame(height: 1)
                    RelayAuthPoints(inline: true).padding(.horizontal, 14).padding(.vertical, 12)
                }
                .background(Palette.card)
                .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(ticked ? Palette.brand : Palette.ring, lineWidth: ticked ? 1.5 : 1))
                HStack(alignment: .top, spacing: 9) {
                    Icon(.relay, size: 13, color: Palette.brand, weight: 1.9).padding(.top, 1)
                    VStack(alignment: .leading, spacing: 3) {
                        HStack(spacing: 6) {
                            Text(code.count >= 2 ? "自动接力已就绪" : "自动接力").font(.system(size: 12, weight: .semibold))
                            if code.count >= 2, joined > 0 { Pill("\(joined) 个账号已入队", small: true).fixedSize() }
                        }
                        Text(code.count < 2 ? "再加 1 个 Code 账号后可在队列标题栏开启。"
                             : directory.relayOn("claude") ? "已开启，额度见底时按队列顺序接手。"
                             : "默认关闭；进入后可在「自动接力队列」标题栏打开，额度见底时按队列顺序接手。")
                            .font(.system(size: 11)).foregroundStyle(Palette.ink2).fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 0)
                }
                .padding(12)
                .loopPanel(radius: 12)
                if let error = service.accountError {
                    Text(error).font(.system(size: 11)).foregroundStyle(Palette.attentionText).fixedSize(horizontal: false, vertical: true)
                }
                HStack(spacing: 9) {
                    Button("上一步") { state = Onboarding.guide }.buttonStyle(.pill(.secondary, height: 27))
                    Spacer(minLength: 8)
                    Button(action: finish) {
                        HStack(spacing: 5) {
                            if ticked && admin && !working { Icon(.lock, size: 11, color: .white, weight: 2) }
                            Text(working ? "正在开启…" : !ticked ? "完成" : admin ? "授权并完成" : "开启并完成")
                        }
                    }
                    .buttonStyle(.pill(.primary, height: 27))
                    .disabled(working || service.accountBusy)
                    .help(ticked && admin ? "会弹一次 macOS 管理员密码框" : "")
                }
                .padding(.top, 13)
                .overlay(alignment: .top) { Rectangle().fill(Palette.divider).frame(height: 1) }
            }
        }
        .onAppear { service.clearAccountError() }
    }

    // Either way this was the one time 无感换号 is put to them. Ticked: the service installs it after the password prompt;
    // 取消 there leaves it off without a word (claude_desktop_relay).
    private func finish() {
        offer = Onboarding.asked
        guard ticked else {
            state = Onboarding.done
            return
        }
        working = true
        Task {
            await service.claudeDesktop("code_relay", enabled: true, confirm: true)
            working = false
            if service.accountError == nil { state = Onboarding.done }
        }
    }

    // 跳过 is not a no: with one Code account the sheet asks again once a second arrives; with two it has just been asked.
    private func skipRelay() {
        if directory.relay("claude").count >= 2 { offer = Onboarding.asked }
        state = Onboarding.done
    }
}

private struct GuideFrame<Content: View>: View {
    let glyph: Glyph
    let title: String
    let lead: String
    let step: String?
    let skip: String?
    let skipHelp: String
    let skipAction: () -> Void
    @ViewBuilder var content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .top, spacing: 11) {
                Icon(glyph, size: 17, color: glyph == .claude ? Palette.claude : Palette.solid, weight: 1.9)
                    .frame(width: 34, height: 34)
                    .background(glyph == .claude ? Palette.claudeTile : Palette.wash, in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous).strokeBorder(Palette.ring, lineWidth: 1))
                VStack(alignment: .leading, spacing: 3) {
                    Text(title).font(.system(size: 15, weight: .bold))
                    Text(lead).font(.system(size: 11)).foregroundStyle(Palette.ink2).fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 10)
                HStack(spacing: 12) {
                    if let step {
                        Text(step).font(.system(size: 10, weight: .semibold)).monospacedDigit().foregroundStyle(Palette.ink2)
                            .padding(.horizontal, 7).frame(height: 18)
                            .background(Palette.chip, in: Capsule())
                    }
                    if let skip {
                        Button(skip, action: skipAction).buttonStyle(.plain).font(.system(size: 11)).foregroundStyle(Palette.ink3).help(skipHelp)
                    }
                }
                .padding(.top, 2)
            }
            content.padding(.top, 16)
        }
        .padding(.horizontal, 22).padding(.top, 20).padding(.bottom, 18)
        .frame(maxWidth: 527)
        .loopCard(radius: 19, raised: true)
        .frame(maxWidth: .infinity)
    }
}

private struct GuideRow<Content: View>: View {
    // pick: the one to start with, ringed; added: done; dashed: room for one more.
    enum Kind { case pick, plain, added, dashed }
    let kind: Kind
    @ViewBuilder var content: Content

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
        HStack(spacing: 10) { content }
            .padding(.horizontal, 12).padding(.vertical, 9)
            .frame(minHeight: 50)
            .background(kind == .plain ? Palette.panel : kind == .dashed ? Color.clear : Palette.card, in: shape)
            .overlay {
                switch kind {
                case .pick: shape.strokeBorder(Palette.brand, lineWidth: 1.5)
                case .dashed: shape.strokeBorder(Palette.dash, style: StrokeStyle(lineWidth: 1, dash: [4, 3]))
                case .plain, .added: shape.strokeBorder(Palette.ring, lineWidth: 1)
                }
            }
    }
}

private struct TickBox: View {
    let on: Bool

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 4.5, style: .continuous)
        shape.fill(on ? Palette.solid : Palette.card)
            .overlay { if on { Icon(.check, size: 11, color: .white, weight: 2.4) } else { shape.strokeBorder(Palette.dashStrong, lineWidth: 1.3) } }
            .frame(width: 17, height: 17)
    }
}

// What turning 无感换号 on asks and puts on this Mac, in three points (12-01): why the password, what is installed,
// how to take it back. The guide's second step and the sheet say the same.
struct RelayAuthPoints: View {
    // The guide leads each sentence with its point; the sheet gives each point a line of its own.
    var inline = false

    var body: some View {
        VStack(alignment: .leading, spacing: inline ? 9 : 12) {
            point(.lock, Palette.attention, inline ? "为何输密码" : "为什么要输管理员密码",
                  Text(inline ? "需写入系统目录 " : "插件配置需写入系统目录 ") + path
                    + Text(inline ? "，点下方按钮后会弹一次 macOS 管理员密码框。" : "，点确认后会弹一次 macOS 密码框。"))
            point(.shield, Palette.solid, inline ? "装了什么" : "安装了什么",
                  Text(inline ? "仅登记 AuthBaton 插件，只作用于桌面 Code 标签（桌面提示「已加载托管配置」是正常的，不改其他设置）。"
                       : "仅登记 AuthBaton 换号插件，只作用于 Claude 桌面 Code 标签。开启后桌面提示「已加载托管配置」是正常的，不改其他设置。"))
            point(.undo, Palette.ink3, inline ? "随时可撤" : "能不能撤",
                  Text(inline ? "可随时在顶部「换号与设置」关掉，或在 Claude 页底部一键卸载插件。"
                       : "可随时在顶部「换号与设置」关掉，或在 Claude 页底部一键卸载；退出 AuthBaton 后自动恢复桌面默认登录。"))
        }
    }

    private var path: Text { Text("/Library/Application Support/ClaudeCode/").font(.system(size: 10.5, design: .monospaced)) }

    private func point(_ glyph: Glyph, _ tint: Color, _ title: String, _ text: Text) -> some View {
        HStack(alignment: .top, spacing: 9) {
            Icon(glyph, size: 14, color: tint, weight: 1.8).padding(.top, 1)
            Group {
                if inline {
                    Text(title + "：").fontWeight(.semibold).foregroundStyle(Palette.ink) + text
                } else {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(title).font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.ink)
                        text
                    }
                }
            }
            .font(.system(size: 11)).foregroundStyle(Palette.ink2).lineSpacing(2)
            .fixedSize(horizontal: false, vertical: true)
        }
    }
}

// MARK: 只有桌面账号（12-01，Gemini 稿 C1 / C2）

extension AccountDirectory {
    // Code 与桌面 with Claude 桌面's sign-ins and no Code account at all (C1): Code's slot, the sidebar and the menu bar
    // say a Code login is still needed and offer it per desktop account. nil otherwise.
    func claudeChatOnly(_ use: ClaudeUse) -> [ClaudeDesktopStatus.Account]? {
        guard use == .both, relay("claude").isEmpty, let known = claudeDesktop?.known, !known.isEmpty else { return nil }
        return known
    }

    // The account Chat uses when other accounts have Code logins and it has none (C2); linked_account says which Code
    // account is the same person.
    var claudeChatUnlinked: ClaudeDesktopStatus.Account? {
        let code = relay("claude")
        guard !code.isEmpty, let current = claudeDesktop?.current, current.known else { return nil }
        return current.linkedAccount.map { id in code.contains { $0.id == id } } == true ? nil : current
    }
}

extension ClaudeDesktopStatus.Account {
    // The address the browser is asked to sign in as.
    var loginEmail: String { email ?? display }
}

// A state with its dot: amber for what is missing (待添加, 尚无 Code 账号, 未登 Code), brand for what is there.
struct DotPill: View {
    let text: String
    var brand = false
    var outlined = false

    init(_ text: String, brand: Bool = false, outlined: Bool = false) {
        self.text = text
        self.brand = brand
        self.outlined = outlined
    }

    var body: some View {
        HStack(spacing: 4) {
            Circle().fill(brand ? Palette.brand : Palette.attentionDot).frame(width: 5, height: 5)
            Text(text).font(.system(size: 10, weight: .semibold)).lineLimit(1)
        }
        .foregroundStyle(brand ? Palette.deep : Palette.attentionText)
        .padding(.horizontal, 7).frame(height: 18)
        .background(brand ? Palette.wash : Palette.attentionFill, in: Capsule())
        .overlay { if outlined { Capsule().strokeBorder(Palette.attentionDash, lineWidth: 1) } }
        .fixedSize()
    }
}

// Code's slot when only Claude 桌面's sign-ins exist (C1): why Code shows nothing yet, each desktop account's way in,
// any other Code login, and the way out for whoever uses only Chat.
struct ChatOnlyCode: View {
    @EnvironmentObject private var service: ServiceController
    @AppStorage(ClaudeUse.key) private var useSetting = "auto"
    let accounts: [ClaudeDesktopStatus.Account]
    // With 无感换号 on the desktop's login is only Chat's (11-26).
    let chat: Bool
    let present: (ClaudeSheet) -> Void

    var body: some View {
        let lead = accounts.first { $0.inUse }?.handle ?? accounts.first?.handle
        // The account Chat uses first, as on the bar above.
        let ordered = accounts.filter(\.inUse) + accounts.filter { !$0.inUse }
        VStack(alignment: .leading, spacing: 0) {
            VStack(spacing: 8) {
                HStack(alignment: .top, spacing: 8) {
                    Icon(.alert, size: 14, color: Palette.attention)
                    Text("桌面账号只用于 Chat。要查看额度和参与自动接力，需再用 Claude Code 登录一次。")
                        .font(.system(size: 12, weight: .medium)).foregroundStyle(Palette.attentionText)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 12).padding(.vertical, 10)
                .background(Palette.attentionWash, in: RoundedRectangle(cornerRadius: 11, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 11, style: .continuous).strokeBorder(Palette.attentionDash.opacity(0.5), lineWidth: 1))
                ForEach(ordered) { desk in row(desk, primary: desk.handle == lead) }
            }
            .padding(14)
            HStack(spacing: 8) {
                Button { present(.account(.login(provider: "claude", accountID: nil))) } label: {
                    HStack(spacing: 4) {
                        Icon(.plus, size: 10, color: Palette.solid, weight: 2.2)
                        Text("登录其他 Code 账号")
                    }
                }
                .buttonStyle(.pill(.link))
                .disabled(service.accountBusy)
                Spacer(minLength: 8)
                Button("我只用桌面 Chat，不显示 Code") { useSetting = ClaudeUse.desktop.rawValue }
                    .buttonStyle(.plain).font(.system(size: 11)).foregroundStyle(Palette.ink3)
                    .help("使用方式改成只用桌面；之后可在顶部改回")
            }
            .padding(.horizontal, 16).frame(height: 38)
            .overlay(alignment: .top) { Rectangle().fill(Palette.divider).frame(height: 1) }
        }
    }

    private func row(_ desk: ClaudeDesktopStatus.Account, primary: Bool) -> some View {
        HStack(spacing: 9) {
            Seal(desk.display, style: desk.inUse ? .inUse : .out, size: 24)
            Text(accountName: desk.display).font(.system(size: 12, weight: .semibold)).lineLimit(1)
            if let email = desk.email, email != desk.display {
                Text(email).font(.system(size: 11)).foregroundStyle(Palette.ink3).lineLimit(1)
            }
            if desk.inUse { Pill(chat ? "Chat 在用" : "桌面在用", small: true).fixedSize() }
            Pill("仅桌面", style: .attention, small: true).fixedSize()
            Spacer(minLength: 8)
            Button("用 \(desk.loginEmail) 登 Code") { present(.codeLogin(desk.loginEmail)) }
                .buttonStyle(.pill(primary ? .primary : .secondary, height: 26))
                .disabled(service.accountBusy)
        }
        .padding(.horizontal, 12).frame(minHeight: 46)
        .background(Palette.card, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Palette.ring, lineWidth: 1))
    }
}

// On the Claude Chat bar when the account Chat uses has no Code login and others do (C2): only a pill; a click opens
// what it means, its way in and 不再提醒 (remembered per account on this Mac).
struct ChatOnlyPill: View {
    static let quietKey = "claude.chatOnlyQuiet"
    @AppStorage(ChatOnlyPill.quietKey) private var quiet = ""
    let account: ClaudeDesktopStatus.Account
    let present: (ClaudeSheet) -> Void
    @State private var open = false

    private var hushed: [String] { quiet.split(separator: "\n").map(String.init) }

    var body: some View {
        if !hushed.contains(account.handle) {
            Button { open = true } label: { DotPill("未登 Code", outlined: true).contentShape(Capsule()) }
                .buttonStyle(.plain)
                .help("\(account.loginEmail) 还没登录 Claude Code")
                .accessibilityLabel("\(account.loginEmail) 未登 Code")
                .popover(isPresented: $open, arrowEdge: .bottom) { bubble }
        }
    }

    private var bubble: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("\(account.loginEmail) 仅用于桌面 Chat").font(.system(size: 13, weight: .semibold)).foregroundStyle(Palette.ink)
            Text("再用 Claude Code 登录一次，才能查看额度并加入自动接力队列。")
                .font(.system(size: 11)).foregroundStyle(Palette.ink2).fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 10) {
                Button("用 \(account.loginEmail) 登 Code") {
                    open = false
                    // The popover closes first, then the sheet opens on the page.
                    DispatchQueue.main.async { present(.codeLogin(account.loginEmail)) }
                }
                .buttonStyle(.pill(.primary, height: 26))
                Spacer(minLength: 8)
                Button("不再提醒") {
                    quiet = (hushed + [account.handle]).joined(separator: "\n")
                    open = false
                }
                .buttonStyle(.plain).font(.system(size: 11)).foregroundStyle(Palette.ink3)
            }
            .padding(.top, 6)
        }
        .padding(.horizontal, 16).padding(.vertical, 14)
        .frame(width: 340, alignment: .leading)
    }
}
