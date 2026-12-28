import AppKit
import SwiftUI

// 设置 (12-28): what the menu bar shows and how its panel opens, then AuthBaton's own habits.
struct SettingsPage: View {
    @EnvironmentObject private var service: ServiceController
    @ObservedObject private var reminders = ReminderModel.shared
    @ObservedObject private var login = LoginItem.shared
    @AppStorage(MenuBarShows.key) private var shows = MenuBarShows.follow
    @AppStorage(MenuBarShows.lastKey) private var last = ""
    @AppStorage(MenuBarShows.percentKey) private var percent = true
    @AppStorage(MenuBarShows.hoverKey) private var hover = true
    @State private var updates = AppUpdater.shared.automatic

    private var picks: [String] { MenuBarShows.picks(shows) }

    var body: some View {
        PageScaffold(title: "设置", spacing: 22, narrow: true) {
            Group {
                section("菜单栏") { menuBar }
                section("通用") { general }
            }
            .frame(maxWidth: 640, alignment: .leading)
        }
        .onAppear { login.reload() }
        // Back from System Settings, where the login item is allowed or taken off.
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in login.reload() }
    }

    @ViewBuilder private var menuBar: some View {
        let following = picks.isEmpty
        row("显示额度", note: following ? "显示最后打开的工具页，现在是 \(MenuBarShows.title(MenuBarShows.shown(shows, last: last)[0]))" : nil) {
            PillSegments(segments: [.init(value: true, title: "跟随主窗口"), .init(value: false, title: "自选")], selection: following) { follow in
                if follow { MenuBarShows.save([]) } else if following { MenuBarShows.pickAgain(service.directory) }
            }
        }
        if !following {
            HStack(spacing: 9) {
                Spacer(minLength: 0)
                slot(0)
                Button { MenuBarShows.save(picks.reversed()) } label: {
                    Icon(.relay, size: 14, color: picks.count > 1 ? Palette.ink2 : Palette.disabled)
                        .frame(width: 26, height: 26).contentShape(Rectangle())
                }
                .buttonStyle(.plain).disabled(picks.count < 2)
                .help("左右互换").accessibilityLabel("左右互换")
                slot(1)
            }
            .padding(.horizontal, 17).padding(.bottom, 13).padding(.top, -3)
        }
        divider
        row("显示百分号") { toggle("显示百分号", $percent) }
        divider
        row("悬停时展开面板", note: hover ? nil : "点图标展开") { toggle("悬停时展开面板", $hover) }
    }

    @ViewBuilder private var general: some View {
        row("登录 Mac 时启动", note: login.error ?? (login.state == .off ? "没在运行时，自动续期和自动接力都会停"
                                                    : login.state == .waiting ? "还要在系统设置里允许" : nil),
            attention: login.error != nil || login.state == .waiting) {
            if login.state == .waiting { Button("打开系统设置") { login.openSystemSettings() }.buttonStyle(.pill(.secondary)) }
            toggle("登录 Mac 时启动", Binding(get: { login.state != .off }, set: { login.set($0) }))
        }
        divider
        row("重置卡到期提醒") {
            Menu {
                Picker("重置卡到期提醒", selection: $reminders.days) {
                    ForEach([7, 3, 1, 0], id: \.self) { Text(Self.ahead($0)).tag($0) }
                }
                .pickerStyle(.inline).labelsHidden()
            } label: { UseMenuLabel(title: Self.ahead(reminders.days)) }
            .menuStyle(.button).buttonStyle(MenuFace()).menuIndicator(.hidden).fixedSize()
            .accessibilityLabel("重置卡到期提醒：\(Self.ahead(reminders.days))")
        }
        // Only a release build has a feed to check.
        if AppUpdater.enabled {
            divider
            row("自动检查更新") { toggle("自动检查更新", $updates) }
                .onChange(of: updates) { _, on in AppUpdater.shared.automatic = on }
        }
    }

    private static func ahead(_ days: Int) -> String { days == 0 ? "不提醒" : "提前 \(days) 天" }

    // One side of the menu bar: 0 left, 1 right. The right side can be empty.
    private func slot(_ side: Int) -> some View {
        let picks = picks
        let tool = side < picks.count ? picks[side] : nil
        return HStack(spacing: 6) {
            Text(MenuBarShows.sides[side]).font(.system(size: 11)).foregroundStyle(Palette.ink3)
            Menu {
                Picker(MenuBarShows.sides[side], selection: Binding(get: { tool }, set: { MenuBarShows.save(MenuBarShows.picking($0, side: side, in: picks)) })) {
                    ForEach(MenuBarShows.choices(service.directory, picks: picks), id: \.self) { choice in
                        // The other side's tool: picking it swaps the two.
                        let other = picks.firstIndex(of: choice).flatMap { $0 == side ? nil : MenuBarShows.sides[$0] }
                        Text(MenuBarShows.title(choice)).badge(other.map { Text($0) }).tag(String?.some(choice))
                    }
                    if side == 1 {
                        Divider()
                        Text("不显示").tag(String?.none)
                    }
                }
                .pickerStyle(.inline).labelsHidden()
            } label: {
                HStack(spacing: 6) {
                    if let tool { Icon(.provider(tool), size: 13) }
                    Text(tool.map(MenuBarShows.title) ?? "不显示")
                    Spacer(minLength: 5)
                    Icon(.chevronDown, size: 9, color: Palette.ink3, weight: 2.4)
                }
                .font(.system(size: 12)).foregroundStyle(Palette.ink2)
                .padding(.horizontal, 11).frame(width: 122, height: 27)
                .background(Capsule().fill(Palette.card))
                .overlay(Capsule().strokeBorder(Palette.ring, lineWidth: 1))
                .contentShape(Capsule())
            }
            .menuStyle(.button).buttonStyle(MenuFace()).menuIndicator(.hidden).fixedSize()
            .accessibilityLabel("\(MenuBarShows.sides[side])：\(tool.map(MenuBarShows.title) ?? "不显示")")
        }
    }

    private func section<Rows: View>(_ title: String, @ViewBuilder rows: () -> Rows) -> some View {
        VStack(alignment: .leading, spacing: 9) {
            Text(title).font(.system(size: 13, weight: .semibold)).padding(.horizontal, 3.5)
            VStack(spacing: 0) { rows() }.padding(.vertical, 5).loopCard()
        }
    }

    private func row<Control: View>(_ title: String, note: String? = nil, attention: Bool = false, @ViewBuilder control: () -> Control) -> some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.system(size: 12))
                if let note {
                    Text(note).font(.system(size: 11)).foregroundStyle(attention ? Palette.attentionText : Palette.ink3)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 14)
            control()
        }
        .padding(.horizontal, 17).padding(.vertical, 8)
        .frame(minHeight: 48)
    }

    private func toggle(_ title: String, _ on: Binding<Bool>) -> some View {
        Toggle(title, isOn: on).labelsHidden().toggleStyle(.switch).controlSize(.small)
    }

    private var divider: some View { Rectangle().fill(Palette.divider).frame(height: 1).padding(.horizontal, 17) }
}

// A menu closed without a choice never tells its button it was let go: the plain style would stay dimmed.
private struct MenuFace: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View { configuration.label }
}
