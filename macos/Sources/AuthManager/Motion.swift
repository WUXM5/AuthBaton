import SwiftUI

enum Motion {
    static let disclosure = Animation.timingCurve(0.32, 0.72, 0, 1, duration: 0.32)
    static let fade = Animation.easeOut(duration: 0.14)
}

// The selection lives behind the whole control. Only the current button supplies a
// position, so the buttons themselves stay put and keep their native hit testing.
private enum SelectionBounds: PreferenceKey {
    static var defaultValue: Anchor<CGRect>? { nil }

    static func reduce(value: inout Anchor<CGRect>?, nextValue: () -> Anchor<CGRect>?) {
        value = nextValue() ?? value
    }
}

extension View {
    func selectionBounds(_ selected: Bool) -> some View {
        anchorPreference(key: SelectionBounds.self, value: .bounds) { selected ? $0 : nil }
    }

    func selectionTrack(_ selection: some Hashable & Sendable, sidebar: Bool = false) -> some View {
        backgroundPreferenceValue(SelectionBounds.self) { selected in
            if let selected {
                GeometryReader { proxy in
                    SelectionHighlight(selection: selection, rect: proxy[selected], sidebar: sidebar)
                }
                .allowsHitTesting(false)
                .accessibilityHidden(true)
            }
        }
        .transformPreference(SelectionBounds.self) { $0 = nil }
    }
}

private struct SelectionHighlight<Value: Hashable & Sendable>: View {
    let selection: Value
    let rect: CGRect
    let sidebar: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var highlight: some View {
        let shape = RoundedRectangle(cornerRadius: sidebar ? 9 : rect.height / 2, style: sidebar ? .continuous : .circular)
        return shape.fill(Palette.card)
            .shadow(color: .black.opacity(sidebar ? 0.08 : 0.12), radius: 1, y: 1)
            .overlay { if sidebar { shape.strokeBorder(Palette.ring, lineWidth: 0.5) } }
            .frame(width: rect.width, height: rect.height)
    }

    var body: some View {
        if reduceMotion {
            ZStack {
                highlight.position(x: rect.midX, y: rect.midY)
                    .id(selection)
                    .transition(.opacity)
            }
            .animation(Motion.fade, value: selection)
        } else {
            // Reach towards the new selection, then let the trailing edge catch up.
            // A change in bounds alone (resizing, scrolling) must not start a trip.
            highlight
                .keyframeAnimator(initialValue: CGFloat.zero, trigger: selection) { [sidebar] view, stretch in
                    view.scaleEffect(x: sidebar ? 1 - 0.018 * stretch : 1 + 0.20 * stretch,
                                     y: sidebar ? 1 + 0.18 * stretch : 1 - 0.12 * stretch)
                } keyframes: { _ in
                    CubicKeyframe(1, duration: 0.10)
                    CubicKeyframe(0, duration: 0.15)
                }
                .position(x: rect.midX, y: rect.midY)
                .animation(.easeInOut(duration: 0.25), value: selection)
        }
    }
}

// Only the two presentations of a single queue row share this namespace. The
// same login may also be visible in the desktop bar, current card and drawer.
private enum RelayIdentity: EnvironmentKey {
    static let defaultValue: Namespace.ID? = nil
}

private extension EnvironmentValues {
    var relayIdentity: Namespace.ID? {
        get { self[RelayIdentity.self] }
        set { self[RelayIdentity.self] = newValue }
    }
}

enum RelayPart: Hashable {
    case avatar, identity, disclosure
}

private struct RelayMatch: ViewModifier {
    @Environment(\.relayIdentity) private var namespace
    let part: RelayPart

    func body(content: Content) -> some View {
        if let namespace {
            content.matchedGeometryEffect(id: part, in: namespace, properties: part == .identity ? .position : .frame,
                                          anchor: .leading)
        } else {
            content
        }
    }
}

extension View {
    func relayPart(_ part: RelayPart) -> some View { modifier(RelayMatch(part: part)) }
}

struct RelayFold<Parts: View>: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Namespace private var identity
    let open: Bool
    let radius: CGFloat
    var enabled = true
    @ViewBuilder let content: Parts

    // Keep the header visible as it travels. The compact face takes over only
    // near its resting position so the rank never draws on top of the avatar.
    private struct Face: ViewModifier, Animatable {
        let card: Bool
        nonisolated var expansion: CGFloat
        nonisolated var animatableData: CGFloat {
            get { expansion }
            set { expansion = newValue }
        }

        func body(content: Content) -> some View {
            content.opacity((expansion >= 0.09) == card ? 1 : 0)
        }
    }

    private var handoff: AnyTransition {
        .modifier(active: Face(card: open, expansion: open ? 0 : 1),
                  identity: Face(card: open, expansion: open ? 1 : 0))
    }

    var body: some View {
        if enabled && !reduceMotion {
            let shape = RoundedRectangle(cornerRadius: open ? radius : 12, style: .continuous)
            ZStack(alignment: .topLeading) {
                content.transition(handoff)
            }
            .environment(\.relayIdentity, identity)
            .clipShape(shape)
            .background(Palette.card, in: shape)
        } else {
            content
        }
    }
}
