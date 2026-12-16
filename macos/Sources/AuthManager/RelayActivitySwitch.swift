import AppKit
import SwiftUI

struct RelayPaceReply: Decodable, Sendable {
    let pending: Bool
    let sample: RelayPace?
}

struct RelayPace: Decodable, Sendable {
    struct Bands: Decodable, Sendable {
        let low: Double
        let high: Double
    }

    let tokens: Int
    let activeUntil: TimeInterval
    let bands: Bands?

    // Revolutions per second. A new installation starts at the normal speed until
    // another active minute is available for comparison.
    func rate(at now: TimeInterval) -> Double {
        guard tokens > 0, now < activeUntil else { return 0 }
        if let bands {
            if Double(tokens) < bands.low { return 1.0 / 8 }
            if Double(tokens) > bands.high { return 1.0 / 2 }
        }
        return 1.0 / 4
    }
}

// Integrate a short change in velocity from the current position. A rate change
// does not restart the lap, even when it interrupts a previous change.
struct RelaySweep {
    private static let ramp = 0.48
    private var start = 0.0
    private var origin = 0.18
    private var initial = 0.0
    private(set) var rate = 0.0

    func position(at time: TimeInterval) -> Double {
        let elapsed = max(0, time - start)
        let ramp = min(elapsed, Self.ramp)
        let distance = rate * elapsed + (initial - rate) * ramp * (1 - ramp / (2 * Self.ramp))
        return (origin + distance).truncatingRemainder(dividingBy: 1)
    }

    mutating func change(to next: Double, at time: TimeInterval) {
        guard next != rate else { return }
        let portion = min(1, max(0, (time - start) / Self.ramp))
        origin = position(at: time)
        initial = next == 0 ? 0 : initial + (rate - initial) * portion
        rate = next
        start = time
    }
}

struct RelayActivitySwitch: View {
    let provider: String
    let enabled: Bool
    let request: (Bool) -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.isEnabled) private var interactive
    @State private var visible = false
    @State private var sweep = RelaySweep()
    @State private var expiry: TimeInterval?

    private var watching: String? { enabled && visible && !reduceMotion ? provider : nil }

    var body: some View {
        HStack(spacing: 6) {
            Text("自动接力").font(.system(size: 11, weight: .semibold)).foregroundStyle(Palette.ink).fixedSize()
            Toggle("自动接力", isOn: Binding(get: { enabled }, set: { request($0) }))
                .labelsHidden().toggleStyle(.switch).controlSize(.mini)
                // Keep the native control for input and accessibility. Its intrinsic width
                // and inactive tint differ between macOS versions.
                .frame(width: 26, height: 15).clipShape(Capsule(style: .circular))
                .overlay { track.allowsHitTesting(false).accessibilityHidden(true) }
                .opacity(interactive ? 1 : 0.55)
                .help(enabled ? "关闭前会再确认一次" : "开启前会再确认一次")
        }
        .padding(.leading, 9).padding(.trailing, 6).frame(height: 26)
        .background(Palette.card, in: Capsule(style: .circular))
        .overlay {
            Canvas { context, size in
                let edge = enabled ? Palette.brandLine : (interactive ? Palette.RelaySwitch.offEdge : Palette.ring)
                let rect = CGRect(origin: .zero, size: size).insetBy(dx: 0.5, dy: 0.5)
                context.stroke(Path(roundedRect: rect, cornerRadius: rect.height / 2), with: .color(edge), lineWidth: 1)
            }
            .allowsHitTesting(false)
            if enabled {
                RelayLight(sweep: sweep, running: watching != nil && sweep.rate > 0)
                    .allowsHitTesting(false).accessibilityHidden(true)
            }
        }
        .background(RelayVisibility(visible: $visible).allowsHitTesting(false))
        .task(id: watching) { await observe(watching) }
        // Stop at the actual 60-second boundary, even while the next sample is in flight.
        .task(id: expiry) {
            guard let expiry else { return }
            try? await Task.sleep(for: .seconds(max(0, expiry - Date().timeIntervalSince1970)))
            if !Task.isCancelled { apply(nil) }
        }
    }

    private var track: some View {
        ZStack {
            Capsule(style: .circular).fill(enabled ? Palette.RelaySwitch.on : Palette.RelaySwitch.off)
            if !enabled && interactive {
                Circle().fill(Palette.RelaySwitch.reminder)
                    .frame(width: 3.5, height: 3.5)
                    .background(Circle().fill(Palette.RelaySwitch.reminder.opacity(0.14)).padding(-1.5))
                    .offset(x: 7)
            }
            Circle().fill(Palette.RelaySwitch.thumb).frame(width: 12.5, height: 12.5)
                .shadow(color: .black.opacity(0.2), radius: 1, y: 0.5)
                .offset(x: enabled ? 5.5 : -5.5)
        }
        .animation(reduceMotion ? nil : .easeOut(duration: 0.22), value: enabled)
    }

    private func observe(_ tool: String?) async {
        apply(nil)
        guard let tool, let backend = UsageStore.shared.backend else { return }
        while !Task.isCancelled {
            let reply = await backend.relayPace(provider: tool)
            guard !Task.isCancelled else { return }
            let pending = reply?.pending == true
            if !pending { apply(reply?.sample) }
            try? await Task.sleep(for: pending ? .milliseconds(400) : .seconds(5))
        }
    }

    private func apply(_ sample: RelayPace?) {
        let rate = sample?.rate(at: Date().timeIntervalSince1970) ?? 0
        expiry = rate > 0 ? sample?.activeUntil : nil
        if sweep.rate != rate { sweep.change(to: rate, at: ProcessInfo.processInfo.systemUptime) }
    }
}

private struct RelayLight: View {
    let sweep: RelaySweep
    let running: Bool

    var body: some View {
        TimelineView(.animation(minimumInterval: 1.0 / 30, paused: !running)) { _ in
            let head = sweep.position(at: ProcessInfo.processInfo.systemUptime)
            Canvas { context, size in
                let path = Capsule(style: .circular).path(in: CGRect(origin: .zero, size: size).insetBy(dx: 0.65, dy: 0.65))
                // Keep a single continuous trail as the light crosses the path's seam.
                func trace(_ length: Double, width: CGFloat, color: Color) {
                    let style = StrokeStyle(lineWidth: width, lineCap: .round)
                    if head < length {
                        context.stroke(path.trimmedPath(from: 1 + head - length, to: 1), with: .color(color), style: style)
                    }
                    context.stroke(path.trimmedPath(from: max(0, head - length), to: head), with: .color(color), style: style)
                }
                trace(0.12, width: 3, color: Palette.RelaySwitch.trail.opacity(0.09))
                for i in 1...16 {
                    trace(Double(17 - i) * 0.0155, width: 1.05 + Double(i) * 0.033,
                          color: Palette.RelaySwitch.trail.opacity(0.05 + Double(i) * 0.009))
                }
                trace(0.02, width: 1.45, color: Palette.RelaySwitch.tip.opacity(0.75))
                trace(0.002, width: 2.3, color: Palette.RelaySwitch.tip)
            }
        }
    }
}

// The user may be working in a terminal while keeping this window in view. Key focus
// alone is not a visibility signal. Stop sampling when covered, minimized or scrolled out.
private struct RelayVisibility: NSViewRepresentable {
    @Binding var visible: Bool

    func makeNSView(context: Context) -> Probe { Probe(visible: $visible) }
    func updateNSView(_ view: Probe, context: Context) {}

    final class Probe: NSView {
        private let visible: Binding<Bool>

        init(visible: Binding<Bool>) {
            self.visible = visible
            super.init(frame: .zero)
        }
        required init?(coder: NSCoder) { nil }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            let center = NotificationCenter.default
            center.removeObserver(self)
            if let window {
                center.addObserver(self, selector: #selector(check), name: NSWindow.didChangeOcclusionStateNotification, object: window)
                if let clip = enclosingScrollView?.contentView {
                    center.addObserver(self, selector: #selector(check), name: NSView.boundsDidChangeNotification, object: clip)
                }
            }
            check()
        }

        override func layout() { super.layout(); check() }

        @objc private func check() {
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                let shown = window?.occlusionState.contains(.visible) == true && visibleRect.intersects(bounds) && !isHiddenOrHasHiddenAncestor
                if visible.wrappedValue != shown { visible.wrappedValue = shown }
            }
        }
    }
}
