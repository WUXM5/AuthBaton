import AppKit
import SwiftUI

enum AgSheet: Identifiable {
    // Sign a new account in (or one again) in the browser.
    case add
    case switchTo(String)
    case card(String)
    case relay(Bool)
    case remove(String)
    case rename(String)
    case records
    // The personal cloud's own sheets, as Codex's and Claude's accounts open them.
    case toCloud(String)
    case cloudRemove(String)

    var id: String {
        switch self {
        case .add: "add"
        case let .switchTo(id): "switch-\(id)"
        case let .card(id): "card-\(id)"
        case let .relay(on): "relay-\(on)"
        case let .remove(id): "remove-\(id)"
        case let .rename(id): "rename-\(id)"
        case .records: "records"
        case let .toCloud(id): "to-cloud-\(id)"
        case let .cloudRemove(id): "cloud-remove-\(id)"
        }
    }
}

struct AgSheetView: View {
    @EnvironmentObject private var service: ServiceController
    let item: AgSheet
    let close: () -> Void
    let present: (AgSheet) -> Void

    var body: some View {
        if let status = service.directories.antigravity {
            switch item {
            case .add: AgLoginSheet(status: status, close: close)
            case let .switchTo(id):
                if let account = status.account(id) { AgSwitchSheet(status: status, account: account, close: close) } else { gone }
            case let .card(id):
                if let account = status.account(id) { AgCardSheet(status: status, account: account, close: close) } else { gone }
            case let .relay(on): AgRelaySheet(status: status, on: on, close: close)
            case let .remove(id):
                if let account = status.account(id) { AgRemoveSheet(account: account, close: close) } else { gone }
            case let .rename(id):
                if let account = status.account(id) { AgRenameSheet(account: account, close: close) } else { gone }
            case .records: AgRecordsSheet(status: status, close: close)
            case let .toCloud(id):
                if let account = status.account(id) {
                    if service.directory?.cloud?.paired == true {
                        ToCloudSheet(account: status.managed(account), close: close)
                    } else {
                        PairFirstSheet(account: status.managed(account), close: close)
                    }
                } else { gone }
            case let .cloudRemove(id):
                if let account = status.account(id) { CloudRemoveSheet(account: status.managed(account), close: close) } else { gone }
            }
        } else {
            gone
        }
    }

    private var gone: some View {
        SheetScaffold(title: "这个账号已经不在了") {
            EmptyView()
        } actions: {
            Button("关闭", action: close).buttonStyle(.pill(.primary, height: 27)).keyboardShortcut(.defaultAction)
        }
    }
}

// MARK: 添加账号

// 等 Google 登录 → 账号已添加 (name it) or 没有添加. The sign-in runs in a private Antigravity server, never the desktop's.
struct AgLoginSheet: View {
    @EnvironmentObject private var service: ServiceController
    let status: AntigravityStatus
    let close: () -> Void
    @State private var name = ""
    @State private var named: String?
    @State private var cancelling = false

    private var operation: AntigravityStatus.Operation? { status.operation.flatMap { $0.kind == "login" ? $0 : nil } }

    var body: some View {
        if let operation, !operation.running, operation.ok == true, let id = operation.account, let account = status.account(id) {
            added(account, message: operation.message)
        } else if let operation, !operation.running {
            stopped(operation.message)
        } else if operation == nil, let error = service.accountError {
            stopped(error)
        } else {
            waiting(operation?.loginUrl)
        }
    }

    private func waiting(_ url: String?) -> some View {
        SheetScaffold(title: url == nil ? "正在准备登录…" : "等 Google 登录",
                      lead: "在浏览器里登录要添加的 Google 账号，登录完会回到这里。桌面在用的账号不受影响。") {
            VStack(spacing: 8) {
                Button {
                    if let url, let link = URL(string: url) { NSWorkspace.shared.open(link) }
                } label: {
                    HStack(spacing: 6) {
                        Icon(.external, size: 12, color: .white)
                        Text("在浏览器里登录")
                    }
                    .frame(maxWidth: .infinity)
                }
                .buttonStyle(.pill(.primary, height: 30)).disabled(url == nil)
                Button {
                    guard let url else { return }
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(url, forType: .string)
                } label: {
                    Text("复制登录链接").frame(maxWidth: .infinity)
                }
                .buttonStyle(.pill(.secondary, height: 30)).disabled(url == nil)
                .help("在别的浏览器或配置里登录时用")
            }
        } actions: {
            Button(cancelling ? "正在取消…" : "取消") {
                cancelling = true
                Task { await service.antigravity("login_cancel") }
            }
            .buttonStyle(.pill(.secondary, height: 27)).disabled(cancelling)
            .keyboardShortcut(.cancelAction)
        }
    }

    private func added(_ account: AntigravityAccount, message: String?) -> some View {
        SheetScaffold(title: "账号已添加", lead: (message.map { $0 + "。" } ?? "") + "额度读出来就会显示在页面上，桌面在用的账号没变。") {
            VStack(alignment: .leading, spacing: 6) {
                Text("账号名称（可改）").font(.system(size: 11, weight: .semibold)).foregroundStyle(Palette.ink2)
                LoopField(placeholder: account.email, text: $name)
            }
            .onAppear { if named != account.id { name = account.label; named = account.id } }
        } actions: {
            Button("完成") {
                let trimmed = name.trimmingCharacters(in: .whitespaces)
                Task {
                    if trimmed != account.label {
                        await service.antigravity("rename", account: account.id, label: trimmed.isEmpty || trimmed == account.email ? nil : trimmed)
                    }
                    await service.antigravity("dismiss")
                }
                close()
            }
            .buttonStyle(.pill(.primary, height: 27)).keyboardShortcut(.defaultAction)
        }
    }

    private func stopped(_ message: String?) -> some View {
        SheetScaffold(title: "没有添加账号", lead: (message.map { $0 + "。" } ?? "") + "桌面现在的登录没有动。") {
            EmptyView()
        } actions: {
            Button("重新登录") {
                cancelling = false
                service.clearAccountError()
                Task { await service.antigravity("login") }
            }
            .buttonStyle(.pill(.secondary, height: 27)).disabled(!status.installed || status.running)
            Button("关闭") {
                Task { await service.antigravity("dismiss") }
                close()
            }
            .buttonStyle(.pill(.primary, height: 27)).keyboardShortcut(.defaultAction)
        }
    }
}

// MARK: 换号

struct AgSwitchSheet: View {
    @EnvironmentObject private var service: ServiceController
    let status: AntigravityStatus
    let account: AntigravityAccount
    let close: () -> Void

    var body: some View {
        let from = status.currentAccount
        let low = status.lowest(account).map { $0 <= account.rule.below } ?? false
        SheetScaffold(title: "换上 \(account.label)？") {
            VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 10) {
                    side(from?.label ?? (status.unknownLogin.map { $0.isEmpty ? "没存的登录" : $0 } ?? "没有登录"),
                         from.flatMap { status.lowest($0) }.map { "当前在用 · Gemini 剩 \($0)%" } ?? "当前在用", trailing: false)
                    Icon(.chevronRight, size: 13, color: Palette.solid, weight: 2.2)
                    side(account.label, summary(account), trailing: true)
                }
                .padding(12)
                .background(Palette.panel, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Palette.ring, lineWidth: 1))
                VStack(alignment: .leading, spacing: 8) {
                    CheckItem(kind: .system, text: from == nil && status.unknownLogin != nil
                              ? "桌面现在的登录还没存，会先存成一个新账号，再写入 \(account.label)。"
                              : "先把\(from.map { " \($0.label) " } ?? "")现在的登录存回去，再写入新账号。")
                    CheckItem(kind: .system, text: status.desktopRunning
                              ? "Antigravity 桌面开着，几秒内就换上，不用退出或重开；窗口里显示的账号最多 10 分钟后才跟上，按 ⌘R 立即刷新。"
                              : "桌面没开：登录先写好，下次打开桌面就用这个号。")
                    if low {
                        CheckItem(kind: .you, text: "它的 Gemini 额度已到见底线，换上后很快又会见底。")
                    }
                    if status.agyRunning {
                        CheckItem(kind: .you, text: "agy 正在运行，现在换号会被它写回旧登录。先关掉终端里的 agy。")
                    }
                }
            }
        } actions: {
            Button("取消", action: close).buttonStyle(.pill(.secondary, height: 27)).keyboardShortcut(.cancelAction)
            Button("确认换上") {
                service.clearAccountError()
                Task { await service.antigravity("switch", account: account.id, confirm: true) }
                close()
            }
            .buttonStyle(.pill(.primary, height: 27)).keyboardShortcut(.defaultAction)
            .disabled(!status.canSwitch || account.needsLogin)
        }
    }

    private func side(_ title: String, _ caption: String, trailing: Bool) -> some View {
        VStack(alignment: trailing ? .trailing : .leading, spacing: 3) {
            AccountText(name: title).font(.system(size: 12, weight: .semibold)).lineLimit(1)
            Text(caption).font(.system(size: 11)).foregroundStyle(Palette.ink3).monospacedDigit().lineLimit(1)
        }
        .frame(maxWidth: .infinity, alignment: trailing ? .trailing : .leading)
    }

    private func summary(_ account: AntigravityAccount) -> String {
        status.lowest(account).map { "Gemini 剩 \($0)%" } ?? "还没查到额度"
    }
}

// MARK: 用重置卡

// Each kind of card the account has: until when, how many, what it fills, and why one cannot be used now.
struct AgCardSheet: View {
    @EnvironmentObject private var service: ServiceController
    let status: AntigravityStatus
    let account: AntigravityAccount
    let close: () -> Void
    @State private var picked: String?

    var body: some View {
        let chosen = picked ?? account.usableCards.min { ($0.expiresAt ?? .infinity) < ($1.expiresAt ?? .infinity) }?.id
        SheetScaffold(title: "选一张重置卡", tag: nil, width: 440) {
            VStack(alignment: .leading, spacing: 8) {
                AccountText(account.label).font(.system(size: 11, weight: .semibold)).foregroundStyle(Palette.ink3)
                ForEach(account.cards) { card in row(card, selected: card.id == chosen) }
            }
        } actions: {
            Text("用掉 1 张，不能撤回").font(.system(size: 11)).foregroundStyle(Palette.ink3)
            Button("取消", action: close).buttonStyle(.pill(.secondary, height: 27)).keyboardShortcut(.cancelAction)
            Button("用 1 张重置卡") {
                guard let chosen else { return }
                service.clearAccountError()
                Task { await service.antigravity("claim", account: account.id, resetID: chosen, confirm: true) }
                close()
            }
            .buttonStyle(.pill(.attention, height: 27)).keyboardShortcut(.defaultAction)
            .disabled(chosen == nil || status.running)
        }
    }

    private func row(_ card: AntigravityAccount.Card, selected: Bool) -> some View {
        let usable = card.claimable && card.count > 0
        let shape = RoundedRectangle(cornerRadius: 10, style: .continuous)
        let due = card.expiresAt.flatMap { When.due(Date(timeIntervalSince1970: $0)) }
        let soon = card.expiresAt.map { $0 - DisplayClock.now.timeIntervalSince1970 <= 3600 } ?? false
        return Button { if usable { picked = card.id } } label: {
            HStack(alignment: .top, spacing: 10) {
                ZStack {
                    Circle().strokeBorder(usable ? (selected ? Palette.attention : Palette.dashStrong) : Palette.dash,
                                          style: StrokeStyle(lineWidth: 1.5, dash: usable ? [] : [2.5, 2]))
                    if selected { Circle().fill(Palette.attention).padding(4) }
                }
                .frame(width: 16, height: 16).padding(.top, 1)
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 6) {
                        Text(card.label).font(.system(size: 12, weight: .semibold)).foregroundStyle(usable ? Palette.ink : Palette.ink3)
                        Spacer(minLength: 6)
                        if let due {
                            Text(due.text("到期")).font(.system(size: 11, weight: soon ? .semibold : .regular)).monospacedDigit()
                                .foregroundStyle(soon && usable ? Palette.attentionText : Palette.ink3)
                        }
                        Text("剩 \(card.count) 张").font(.system(size: 11)).monospacedDigit().foregroundStyle(Palette.ink3)
                    }
                    if usable {
                        HStack(spacing: 5) {
                            ForEach(status.fills(card, of: account), id: \.self) { Pill($0, style: selected ? .attention : .neutral, small: true) }
                        }
                    } else {
                        Text("暂不可用" + (card.ineligible.map { "：\($0)" } ?? ""))
                            .font(.system(size: 11)).foregroundStyle(Palette.attentionText).fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
            .padding(12)
            .background(selected ? Palette.attentionWash : Palette.card, in: shape)
            .overlay(shape.strokeBorder(selected ? Palette.attention.opacity(0.7) : Palette.ring, lineWidth: selected ? 1.5 : 1))
            .contentShape(shape)
        }
        .buttonStyle(.plain)
        .disabled(!usable)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

// MARK: 自动接力开关

struct AgRelaySheet: View {
    @EnvironmentObject private var service: ServiceController
    let status: AntigravityStatus
    let on: Bool
    let close: () -> Void

    var body: some View {
        let resets = status.accounts.contains { $0.rule.participate && $0.rule.order.resets }
        SheetScaffold(title: on ? "开启 Antigravity 自动接力？" : "关闭 Antigravity 自动接力？") {
            VStack(alignment: .leading, spacing: 8) {
                if on {
                    CheckItem(kind: .system, text: "在用的号 Gemini 额度到见底线时，按它的规则\(resets ? "用重置卡或换号" : "换号")。")
                    CheckItem(kind: .system, text: "只换到刚查过额度、Gemini 高于自己见底线的账号；换号前先把桌面的登录存回原账号。")
                    if resets { CheckItem(kind: .system, text: "一轮见底最多用 1 张卡；30 分钟内到期、还能补回额度的卡会先用掉。") }
                    CheckItem(kind: .info, text: "Claude 与 GPT 模型的额度只显示，用完也不换号。")
                    CheckItem(kind: .info, text: "agy 在跑时不换号；需要重新登录或不参与的账号不会被换上。")
                } else {
                    CheckItem(kind: .info, text: "关掉后见底不会自动换号或用重置卡。手动换号、预热照常。")
                }
            }
        } actions: {
            Button("取消", action: close).buttonStyle(.pill(.secondary, height: 27)).keyboardShortcut(.cancelAction)
            Button(on ? "开启" : "关闭") {
                service.clearAccountError()
                Task { await service.antigravity("relay", enabled: on, confirm: on ? true : nil) }
                close()
            }
            .buttonStyle(.pill(.primary, height: 27)).keyboardShortcut(.defaultAction)
        }
    }
}

// MARK: 移除 / 改名

struct AgRemoveSheet: View {
    @EnvironmentObject private var service: ServiceController
    let account: AntigravityAccount
    let close: () -> Void

    var body: some View {
        // The desktop's own account goes too: it signs out (12-09).
        SheetScaffold(title: "移除 \(account.label)？",
                      lead: account.current ? "桌面正在用这个号：移除后删掉 AuthBaton 存的这份登录，并让桌面退出登录。不会退出 Google；agy 在跑时不能移除。"
                          : "只删掉 AuthBaton 存的这份登录，不会退出 Google，也不动 Antigravity 桌面。以后要用，再添加一次。") {
            EmptyView()
        } actions: {
            Button("取消", action: close).buttonStyle(.pill(.secondary, height: 27)).keyboardShortcut(.cancelAction)
            Button("移除") {
                service.clearAccountError()
                Task { await service.antigravity("remove", account: account.id, confirm: true) }
                close()
            }
            .buttonStyle(.pill(.destructive, height: 27))
        }
    }
}

struct AgRenameSheet: View {
    @EnvironmentObject private var service: ServiceController
    let account: AntigravityAccount
    let close: () -> Void
    @State private var name: String

    init(account: AntigravityAccount, close: @escaping () -> Void) {
        self.account = account
        self.close = close
        _name = State(initialValue: account.label)
    }

    var body: some View {
        SheetScaffold(title: "重命名", lead: "留空就用登录邮箱 \(account.email)。") {
            LoopField(placeholder: account.email, text: $name)
        } actions: {
            Button("取消", action: close).buttonStyle(.pill(.secondary, height: 27)).keyboardShortcut(.cancelAction)
            Button("保存") {
                let trimmed = name.trimmingCharacters(in: .whitespaces)
                service.clearAccountError()
                Task { await service.antigravity("rename", account: account.id, label: trimmed.isEmpty || trimmed == account.email ? nil : trimmed) }
                close()
            }
            .buttonStyle(.pill(.primary, height: 27)).keyboardShortcut(.defaultAction)
            .disabled(name.count > 64)
        }
    }
}

// MARK: 执行记录

struct AgRecordsSheet: View {
    let status: AntigravityStatus
    let close: () -> Void

    var body: some View {
        SheetScaffold(title: "Antigravity 执行记录", lead: status.records.isEmpty ? "还没有记录。" : "最近 \(status.records.count) 条，新的在上面。", width: 480) {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(status.records.enumerated()), id: \.offset) { index, record in
                        if index > 0 { Rectangle().fill(Palette.divider).frame(height: 1) }
                        HStack(alignment: .top, spacing: 9) {
                            Icon(record.ok ? .check : .alert, size: 13, color: record.ok ? Palette.solid : Palette.attention).padding(.top, 1)
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 6) {
                                    Text(Self.kind(record.kind)).font(.system(size: 11, weight: .semibold))
                                    if let name = status.account(record.account)?.label {
                                        AccountText(name: name).font(.system(size: 11)).foregroundStyle(Palette.ink2).lineLimit(1)
                                    }
                                    Spacer(minLength: 6)
                                    Text(When.text(record.at)).font(.system(size: 10)).foregroundStyle(Palette.ink3).monospacedDigit()
                                        .help(When.exact(record.at))
                                }
                                AccountText(record.message).font(.system(size: 11)).foregroundStyle(Palette.ink2).fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        .padding(.vertical, 8)
                    }
                }
            }
            .frame(maxHeight: 360)
        } actions: {
            Button("关闭", action: close).buttonStyle(.pill(.primary, height: 27)).keyboardShortcut(.defaultAction)
        }
    }

    static func kind(_ kind: String) -> String {
        switch kind {
        case "login": "添加账号"
        case "import": "保存登录"
        case "switch": "换号"
        case "relay": "自动接力"
        case "claim": "用重置卡"
        case "warm": "预热"
        case "warmup": "自动预热"
        case "remove": "移除"
        case "cloud": "个人云端"
        case "cloud_put": "同步到云端"
        case "cloud_remove": "从认证中心移除"
        default: kind
        }
    }
}
