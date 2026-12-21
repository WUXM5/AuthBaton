import AppKit
import QuartzCore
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
    fileprivate static let ramp = 0.48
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

    // Grok reports quota snapshots, not per-minute token activity.
    private var watching: String? { enabled && visible && !reduceMotion && provider != "grokbuild" ? provider : nil }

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
            let edge = enabled ? Palette.brandLine : (interactive ? Palette.RelaySwitch.offEdge : Palette.ring)
            Capsule(style: .circular).strokeBorder(edge, lineWidth: 1).allowsHitTesting(false)
            // Idle keeps the blue switch. Remove the light instead of freezing a stray line.
            if watching != nil && sweep.rate > 0 {
                RelayLight(sweep: sweep)
                    .padding(-RelayLight.margin)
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

// Two system animations on a static path. The compositor repeats one trail dot with a
// small delay. No SwiftUI display link, per-frame path trimming or offscreen blur.
private struct RelayLight: NSViewRepresentable {
    static let margin: CGFloat = 7
    let sweep: RelaySweep

    func makeNSView(context: Context) -> LightView { LightView(frame: .zero) }
    func updateNSView(_ view: LightView, context: Context) { view.set(sweep) }

    final class LightView: NSView {
        private let trail = CAReplicatorLayer()
        private let dot = CALayer()
        private let beacon = CALayer()
        private var sweep = RelaySweep()
        private var lastSize = CGSize.zero

        override init(frame: NSRect) {
            super.init(frame: frame)
            wantsLayer = true
            layer?.masksToBounds = false
            trail.instanceCount = 45
            trail.instanceAlphaOffset = -1 / Float(trail.instanceCount)
            dot.bounds = CGRect(x: 0, y: 0, width: 1.9, height: 1.9)
            dot.cornerRadius = 0.95
            trail.addSublayer(dot)
            layer?.addSublayer(trail)
            beacon.bounds = CGRect(x: 0, y: 0, width: 15, height: 15)
            layer?.addSublayer(beacon)
            effectiveAppearance.performAsCurrentDrawingAppearance { updateColors() }
        }
        required init?(coder: NSCoder) { nil }

        override func viewDidChangeEffectiveAppearance() {
            super.viewDidChangeEffectiveAppearance()
            effectiveAppearance.performAsCurrentDrawingAppearance { updateColors() }
        }

        private func updateColors() {
            let tint = NSColor(Palette.RelaySwitch.light)
            dot.backgroundColor = tint.cgColor
            // A small, pre-drawn halo. A white core and a saturated rim stay distinct on white.
            let colors = [NSColor.white.cgColor, NSColor.white.cgColor, tint.cgColor,
                          tint.withAlphaComponent(0.85).cgColor, tint.withAlphaComponent(0.25).cgColor,
                          tint.withAlphaComponent(0).cgColor]
            guard let space = CGColorSpace(name: CGColorSpace.sRGB),
                  let gradient = CGGradient(colorsSpace: space, colors: colors as CFArray,
                                           locations: [0, 0.11, 0.18, 0.23, 0.38, 1]),
                  let image = CGContext(data: nil, width: 60, height: 60, bitsPerComponent: 8, bytesPerRow: 0,
                                       space: space, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return }
            let center = CGPoint(x: 30, y: 30)
            image.drawRadialGradient(gradient, startCenter: center, startRadius: 0, endCenter: center, endRadius: 30, options: [])
            beacon.contents = image.makeImage()
        }

        override func hitTest(_ point: NSPoint) -> NSView? { nil }

        func set(_ value: RelaySweep) {
            guard value.rate != sweep.rate else { return }
            sweep = value
            run()
        }

        override func layout() {
            super.layout()
            if lastSize != bounds.size { run() }
        }

        private func run() {
            let rect = bounds.insetBy(dx: Self.inset, dy: Self.inset)
            guard rect.width >= rect.height, rect.height > 0, sweep.rate > 0 else { return }
            lastSize = bounds.size
            let period = 1 / sweep.rate
            let now = ProcessInfo.processInfo.systemUptime
            let clock = CACurrentMediaTime()
            let tail = 0.22 * period
            let point = track(in: rect)
            // A slow lap moves only ~26 points per second. Avoid asking a high-refresh
            // display to composite this small highlight on every refresh.
            let fps: Float = period >= 8 ? 15 : 30
            func motion(from offset: Double, duration: Double, steps: Int) -> CAKeyframeAnimation {
                let animation = CAKeyframeAnimation(keyPath: "position")
                animation.preferredFrameRateRange = CAFrameRateRange(minimum: 15, maximum: fps, preferred: fps)
                animation.values = (0...steps).map { step in
                    let t = offset + duration * Double(step) / Double(steps)
                    // Fill the replicas behind the head even on the very first frame.
                    let phase = t < 0 ? sweep.position(at: now) + 1 + t / period : sweep.position(at: now + t)
                    return NSValue(point: point(phase.truncatingRemainder(dividingBy: 1)))
                }
                animation.duration = duration
                animation.beginTime = clock + offset
                return animation
            }
            let ramp = motion(from: -tail, duration: tail + RelaySweep.ramp, steps: 64)
            let lap = motion(from: RelaySweep.ramp, duration: period, steps: 128)
            lap.repeatCount = .infinity
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            trail.frame = bounds
            trail.instanceDelay = tail / Double(trail.instanceCount)
            for light in [dot, beacon] {
                light.add(ramp, forKey: "ramp")
                light.add(lap, forKey: "lap")
            }
            CATransaction.commit()
        }

        private static let inset = RelayLight.margin + 0.65

        // Distance along the capsule's two straights and two semicircles, clockwise in AppKit.
        private func track(in rect: CGRect) -> (Double) -> CGPoint {
            let r = rect.height / 2
            let line = rect.width - rect.height
            let half = line + .pi * r
            return { phase in
                let upper = phase < 0.5
                let d = phase * 2 * half - (upper ? 0 : half)
                let angle = max(0, d - line) / r
                let x = min(d, line) - line / 2 + r * sin(angle)
                let y = r * cos(angle)
                return CGPoint(x: rect.midX + (upper ? x : -x), y: rect.midY + (upper ? y : -y))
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
