import AppKit
import Combine
import SwiftUI

// Which tools the menu bar shows (11-25, Gemini 稿; two at once and 设置 12-28): by default the page last picked in
// the window; 设置 and the right-click menu can pick one or two instead, left to right.
enum MenuBarShows {
    // "follow", or the picked tools in order: "claude", "codex,claude".
    static let key = "menubar.shows"
    // The tools picked last, for coming back from 跟随主窗口.
    static let pickedKey = "menubar.picked"
    // The tool page last open in the window.
    static let lastKey = "menubar.lastPage"
    static let percentKey = "menubar.percent"
    static let hoverKey = "menubar.hover"
    static let follow = "follow"
    static let tools = ["codex", "claude", "antigravity", "grokbuild"]
    static let sides = ["左", "右"]

    @MainActor static func title(_ tool: String) -> String { tool == "claude" ? "Claude" : GlyphTile.name(tool) }

    // The picked tools; none while it follows the window. Grok was stored as "grok" before two could be picked.
    static func picks(_ setting: String) -> [String] {
        let picked = setting.split(separator: ",").map { $0 == "grok" ? "grokbuild" : String($0) }
        return picked.allSatisfy(tools.contains) ? Array(picked.prefix(2)) : []
    }

    static func shown(_ setting: String, last: String) -> [String] {
        let picked = picks(setting)
        return picked.isEmpty ? [tools.contains(last) ? last : "codex"] : picked
    }

    static func save(_ picks: [String]) {
        let defaults = UserDefaults.standard
        guard !picks.isEmpty else { return defaults.set(follow, forKey: key) }
        defaults.set(picks.joined(separator: ","), forKey: pickedKey)
        defaults.set(picks.joined(separator: ","), forKey: key)
    }

    // 自选 starts from what was picked last, or from the first two tools there are.
    @MainActor static func pickAgain(_ directory: AccountDirectory?) {
        let last = picks(UserDefaults.standard.string(forKey: pickedKey) ?? "")
        save(last.isEmpty ? Array(choices(directory).prefix(2)) : last)
    }

    // One side's tool changed. Picking the other side's tool swaps the two; nil empties the right side.
    static func picking(_ tool: String?, side: Int, in picks: [String]) -> [String] {
        guard let tool else { return Array(picks.prefix(1)) }
        guard side < picks.count else { return picks.contains(tool) ? picks : picks + [tool] }
        var picks = picks
        if let other = picks.firstIndex(of: tool) { picks.swapAt(side, other) } else { picks[side] = tool }
        return picks
    }

    // A click in the right-click menu: taken off, or added on the right. With both sides taken the rest are disabled.
    static func toggling(_ tool: String, in picks: [String]) -> [String] {
        picks.contains(tool) ? picks.filter { $0 != tool } : picks + [tool]
    }

    // What can be picked: the tools with accounts, and any picked already.
    static func choices(_ directory: AccountDirectory?, picks: [String] = []) -> [String] {
        let held = tools.filter { tool in
            switch tool {
            case "antigravity": directory?.antigravity?.accounts.isEmpty == false
            case "grokbuild": directory?.grok?.accounts.isEmpty == false
            case "claude": directory?.claudeDesktop?.accounts.isEmpty == false || directory?.accounts.contains { $0.provider == tool } == true
            default: directory?.accounts.contains { $0.provider == tool } == true
            }
        }
        return tools.filter { (held.isEmpty ? ["codex", "claude"] : held).contains($0) || picks.contains($0) }
    }

    private static func on(_ key: String) -> Bool { UserDefaults.standard.object(forKey: key) as? Bool ?? true }
    static var percent: Bool { on(percentKey) }
    static var hover: Bool { on(hoverKey) }
    static var setting: String { UserDefaults.standard.string(forKey: key) ?? follow }
    static var shown: [String] { shown(setting, last: UserDefaults.standard.string(forKey: lastKey) ?? "") }

    // Two numbers in the menu bar, each behind its tool's icon. The icons are drawn in the menu bar's own label colour.
    @MainActor static func label(_ readings: [(tool: String, text: String)]) -> NSAttributedString {
        let label = NSMutableAttributedString()
        for reading in readings {
            let icon = NSTextAttachment()
            icon.image = Glyph.provider(reading.tool).image(size: 13, color: .labelColor)
            icon.bounds = CGRect(x: 0, y: -2, width: 13, height: 13)
            label.append(NSAttributedString(string: label.length == 0 ? " " : "  "))
            label.append(NSAttributedString(attachment: icon))
            // Kerning does nothing after an attachment: a quarter-em space keeps the number off the icon.
            label.append(NSAttributedString(string: "\u{2005}\(reading.text)"))
        }
        label.addAttributes([.font: NSFont.monospacedDigitSystemFont(ofSize: NSFont.systemFontSize, weight: .regular), .foregroundColor: NSColor.labelColor],
                            range: NSRange(location: 0, length: label.length))
        return label
    }
}

// The menu bar item. Hovering opens the panel and moving away closes it; a click keeps it open until a click
// elsewhere; a right click offers what it shows, refresh, the window and quit.
@MainActor
final class MenuBarController: NSObject, ObservableObject, NSPopoverDelegate {
    static let shared = MenuBarController()
    // 退出 from the right-click menu while cloud accounts are in use: the panel asks, as its own 退出 does.
    @Published var quitAsked = false
    private var item: NSStatusItem?
    private let popover = NSPopover()
    private var pinned = false
    private var overButton = false
    private var overPanel = false
    private var pending: DispatchWorkItem?
    private var outside: [Any] = []
    private var resignKey: NSObjectProtocol?
    private var watching: Set<AnyCancellable> = []
    private var openWindow: () -> Void = {}
    // What two tools read like now, so an unchanged label is not drawn again.
    private var pair = ""

    func start(openWindow: @escaping () -> Void) {
        guard item == nil else { return }
        self.openWindow = openWindow
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        self.item = item
        if let button = item.button {
            button.target = self
            button.action = #selector(clicked)
            button.sendAction(on: [.leftMouseUp, .rightMouseUp])
            button.imagePosition = .imageLeading
            button.font = .monospacedDigitSystemFont(ofSize: NSFont.systemFontSize, weight: .regular)
            let hover = HoverArea { [weak self] inside in
                self?.overButton = inside
                self?.settle()
            }
            hover.frame = button.bounds
            hover.autoresizingMask = [.width, .height]
            button.addSubview(hover)
        }
        let panel = MenuBarPanel(openWindow: { [weak self] in self?.showWindow() })
            .onHover { [weak self] inside in
                self?.overPanel = inside
                self?.settle()
            }
            .environmentObject(ServiceController.shared)
        let host = NSHostingController(rootView: panel)
        // The panel grows and shrinks as rows open; the popover follows its height.
        host.sizingOptions = [.preferredContentSize]
        popover.contentViewController = host
        popover.behavior = .applicationDefined
        popover.delegate = self
        watch()
        refresh()
    }

    // The label redraws when the service publishes, the window changes page, or the setting changes.
    private func watch() {
        let service = ServiceController.shared
        AppNavigation.shared.$page
            .sink { page in
                let tool: String? = switch page {
                case .codex: "codex"
                case .claude: "claude"
                case .antigravity: "antigravity"
                case .grok: "grokbuild"
                default: nil
                }
                if let tool { UserDefaults.standard.set(tool, forKey: MenuBarShows.lastKey) }
            }
            .store(in: &watching)
        Publishers.MergeMany(
            DisplayClock.changes.eraseToAnyPublisher(),
            service.directories.changes.eraseToAnyPublisher(),
            service.objectWillChange.map { _ in () }.eraseToAnyPublisher(),
            NotificationCenter.default.publisher(for: UserDefaults.didChangeNotification).map { _ in () }.eraseToAnyPublisher()
        )
        // objectWillChange fires before the change: read it on the next turn of the run loop.
        .receive(on: RunLoop.main)
        .sink { [weak self] in self?.refresh() }
        .store(in: &watching)
    }

    private func refresh() {
        guard let button = item?.button else { return }
        let service = ServiceController.shared
        let directory = service.directory
        let readings = MenuBarShows.shown.map { reading($0, directory) }
        let urgent = (directory?.attentionCount ?? 0) > 0
        let reminded = !ExpiryReminder.all(directory?.accounts ?? [], dismissed: ReminderStore.dismissed()).isEmpty
        let offline = !service.isConnected && !service.isConnecting
        let image = BrandArtwork.menuIcon(badge: offline || urgent ? .systemRed : reminded ? .systemOrange : nil)
        if button.image !== image { button.image = image }
        let pair = readings.count > 1 ? readings.map { "\($0.tool) \($0.text ?? "—")" }.joined(separator: ",") : ""
        if pair != self.pair || pair.isEmpty {
            self.pair = pair
            let title = readings.first?.text.map { " \($0)" } ?? ""
            if !pair.isEmpty {
                button.attributedTitle = MenuBarShows.label(readings.map { ($0.tool, $0.text ?? "—") })
            } else if button.title != title {
                button.title = title
            }
        }
        let detail = readings.compactMap(\.spoken).map { "，\($0)" }.joined()
        let label = offline ? "AuthBaton，后台服务未连接" : urgent ? "AuthBaton，有待处理的事项"
            : "AuthBaton" + detail
        if button.accessibilityLabel() != label { button.setAccessibilityLabel(label) }
    }

    // A tool's number in the menu bar, and the same for VoiceOver.
    private func reading(_ tool: String, _ directory: AccountDirectory?) -> (tool: String, text: String?, spoken: String?) {
        if tool == "codex", let credits = directory?.current("codex")?.prominentCredits { return (tool, "积分", "Codex \(credits.summary)") }
        let lowest = directory.flatMap { directory in
            switch tool {
            case "claude": directory.claudeLowest(ClaudeUse.resolve(UserDefaults.standard.string(forKey: ClaudeUse.key) ?? "auto", directory))
            case "grokbuild": directory.grok?.current?.usable?.percent
            case "antigravity": directory.antigravity?.lowest
            default: directory.current("codex")?.lowestPrimary
            }
        }
        return (tool, lowest.map { MenuBarShows.percent ? "\($0)%" : "\($0)" }, lowest.map { "\(GlyphTile.name(tool)) 剩 \($0)%" })
    }

    // Opening waits a moment so passing over the icon does nothing; closing waits so the pointer can cross
    // the gap between the icon and the panel. 设置 can turn opening on hover off; a click still opens it.
    private func settle() {
        pending?.cancel()
        guard !pinned else { return }
        let inside = overButton || overPanel
        guard inside != popover.isShown, !inside || MenuBarShows.hover else { return }
        let work = DispatchWorkItem { [weak self] in
            guard let self, !self.pinned else { return }
            if self.overButton || self.overPanel { self.show() } else { self.popover.performClose(nil) }
        }
        pending = work
        DispatchQueue.main.asyncAfter(deadline: .now() + (inside ? 0.18 : 0.25), execute: work)
    }

    private func show() {
        guard let button = item?.button, !popover.isShown else { return }
        popover.show(relativeTo: button.bounds, of: button, preferredEdge: .minY)
    }

    @objc private func clicked() {
        if let event = NSApp.currentEvent, event.type == .rightMouseUp || event.modifierFlags.contains(.control) {
            showMenu()
            return
        }
        pending?.cancel()
        if popover.isShown && pinned {
            popover.performClose(nil)
            return
        }
        // Kept open: a click anywhere else closes it.
        pinned = true
        watchOutside()
        show()
        AppUpdater.shared.personHere()
    }

    func popoverDidClose(_ notification: Notification) {
        pinned = false
        outside.forEach(NSEvent.removeMonitor)
        outside.removeAll()
        resignKey.map(NotificationCenter.default.removeObserver)
        resignKey = nil
    }

    // Light dismiss (12-04): a kept-open panel closes on a click anywhere else. The popover's transient behaviour
    // does not do it (both seen in a VM): set while the panel is already showing (hovered, then clicked) it never
    // starts watching, and it misses clicks in other apps while AuthBaton is not active. A click in another app
    // reaches the global monitor, one in AuthBaton's own window the local one. When the click itself opened the
    // panel, the panel is key and the first click elsewhere only takes that away, reaching neither monitor, so
    // losing key closes it too. Clicks in the panel, in its menus and on the icon, which toggles it, keep it.
    private func watchOutside() {
        guard outside.isEmpty else { return }
        let clicks: NSEvent.EventTypeMask = [.leftMouseDown, .rightMouseDown, .otherMouseDown]
        if let monitor = NSEvent.addGlobalMonitorForEvents(matching: clicks, handler: { [weak self] _ in
            MainActor.assumeIsolated { self?.popover.performClose(nil) }
        }) { outside.append(monitor) }
        if let monitor = NSEvent.addLocalMonitorForEvents(matching: clicks, handler: { [weak self] event in
            MainActor.assumeIsolated {
                if event.window?.canBecomeMain == true { self?.popover.performClose(nil) }
            }
            return event
        }) { outside.append(monitor) }
        resignKey = NotificationCenter.default.addObserver(forName: NSWindow.didResignKeyNotification, object: nil, queue: .main) { [weak self] note in
            let resigned = (note.object as AnyObject?).map(ObjectIdentifier.init)
            MainActor.assumeIsolated {
                guard let self, let window = self.popover.contentViewController?.view.window, resigned == ObjectIdentifier(window) else { return }
                self.popover.performClose(nil)
            }
        }
    }

    private func showMenu() {
        pending?.cancel()
        popover.performClose(nil)
        let menu = NSMenu()
        // A third tool is greyed out while two are shown.
        menu.autoenablesItems = false
        let heading = NSMenuItem(title: "显示额度", action: nil, keyEquivalent: "")
        heading.isEnabled = false
        menu.addItem(heading)
        let picks = MenuBarShows.picks(MenuBarShows.setting)
        let follow = entry("跟随主窗口", key: "", action: #selector(followWindow))
        follow.state = picks.isEmpty ? .on : .off
        follow.indentationLevel = 1
        menu.addItem(follow)
        for tool in MenuBarShows.choices(ServiceController.shared.directory, picks: picks) {
            let glyph = Glyph.provider(tool)
            let entry = entry(MenuBarShows.title(tool), key: "", action: #selector(toggle(_:)))
            entry.representedObject = tool
            entry.image = glyph.image(size: 14, color: glyph.tint.map { NSColor($0) } ?? .labelColor)
            entry.indentationLevel = 1
            if let side = picks.firstIndex(of: tool) {
                entry.state = .on
                if picks.count > 1 { entry.badge = NSMenuItemBadge(string: MenuBarShows.sides[side]) }
            } else {
                entry.isEnabled = picks.count < 2
            }
            menu.addItem(entry)
        }
        menu.addItem(.separator())
        menu.addItem(entry("刷新额度", key: "r", action: #selector(refreshQuota)))
        menu.addItem(entry("打开 AuthBaton", key: "", action: #selector(openFromMenu)))
        menu.addItem(entry("设置…", key: ",", action: #selector(openSettings)))
        menu.addItem(.separator())
        menu.addItem(entry("退出 AuthBaton", key: "q", action: #selector(quit)))
        item?.menu = menu
        item?.button?.performClick(nil)
        // Cleared again so the next left click opens the panel, not the menu.
        item?.menu = nil
    }

    private func entry(_ title: String, key: String, action: Selector) -> NSMenuItem {
        let entry = NSMenuItem(title: title, action: action, keyEquivalent: key)
        entry.target = self
        return entry
    }

    @objc private func followWindow() { MenuBarShows.save([]) }

    @objc private func toggle(_ sender: NSMenuItem) {
        guard let tool = sender.representedObject as? String else { return }
        MenuBarShows.save(MenuBarShows.toggling(tool, in: MenuBarShows.picks(MenuBarShows.setting)))
    }

    @objc private func refreshQuota() {
        let service = ServiceController.shared
        Task {
            await service.refresh()
            await service.refreshQuota()
        }
    }

    @objc private func openFromMenu() { showWindow() }

    @objc private func openSettings() {
        AppNavigation.shared.show(.settings)
        showWindow()
    }

    @objc private func quit() {
        guard ServiceController.shared.directory?.cloudInUse.isEmpty == false else {
            NSApplication.shared.terminate(nil)
            return
        }
        pinned = true
        watchOutside()
        show()
        quitAsked = true
    }

    private func showWindow() {
        popover.performClose(nil)
        openWindow()
        NSApplication.shared.activate(ignoringOtherApps: true)
    }
}

// Tells the controller when the pointer enters or leaves the menu bar icon; clicks pass through to it.
private final class HoverArea: NSView {
    private let changed: (Bool) -> Void

    init(changed: @escaping (Bool) -> Void) {
        self.changed = changed
        super.init(frame: .zero)
    }

    required init?(coder: NSCoder) { nil }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        trackingAreas.forEach(removeTrackingArea)
        addTrackingArea(NSTrackingArea(rect: bounds, options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect], owner: self))
    }

    override func mouseEntered(with event: NSEvent) { changed(true) }
    override func mouseExited(with event: NSEvent) { changed(false) }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
}
