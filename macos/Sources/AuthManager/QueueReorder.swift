import Carbon.HIToolbox
import SwiftUI

// A list with the dragged row in the place of the one it is over; nil when that moves nothing.
func moved(_ id: String, to target: String, in ids: [String]) -> [String]? {
    guard id != target, let from = ids.firstIndex(of: id), let to = ids.firstIndex(of: target) else { return nil }
    var ids = ids
    ids.remove(at: from)
    ids.insert(id, at: to)
    return ids
}

// Reordering belongs to one list. A system drag can outlive the source window
// when Stage Manager moves it offstage between mouse-down and the first drag.
struct QueueDrag {
    let source: String
    private let frames: [String: CGRect]
    private(set) var target: String
    private var translation: CGFloat = 0
    private(set) var cancelled = false

    init?(at start: CGPoint, frames: [String: CGRect]) {
        guard let id = frames.first(where: { $0.value.contains(start) })?.key else { return nil }
        self.frames = frames
        source = id
        target = id
    }

    private func destination(at location: CGPoint) -> String {
        // In a gap or outside the list keep the last position the row passed over.
        frames.first(where: { $0.value.contains(location) })?.key ?? target
    }

    mutating func update(_ location: CGPoint, translation: CGFloat) {
        guard !cancelled else { return }
        self.translation = translation
        target = destination(at: location)
    }

    // Keep cancellation latched until mouse-up, even if focus comes back.
    mutating func cancel() { cancelled = true }

    func drop(at end: CGPoint) -> String? {
        let id = destination(at: end)
        return cancelled || id == source ? nil : id
    }

    // Shift neighbours out of the way without mutating the list or its hit areas.
    func offset(for id: String) -> CGFloat {
        if source == id { return translation }
        guard let from = frames[source], let to = frames[target], let row = frames[id] else { return 0 }
        let distance = from.height + QueueRowFrames.spacing
        if from.midY < row.midY, row.midY <= to.midY { return -distance }
        if to.midY <= row.midY, row.midY < from.midY { return distance }
        return 0
    }
}

private struct QueueRowFrames: PreferenceKey {
    static let spacing: CGFloat = 6
    static var defaultValue: [String: CGRect] { [:] }
    static func reduce(value: inout [String: CGRect], nextValue: () -> [String: CGRect]) {
        value.merge(nextValue(), uniquingKeysWith: { _, new in new })
    }
}

extension View {
    func queueRow(_ id: String, drag: QueueDrag?) -> some View {
        modifier(QueueRowMotion(id: id, drag: drag))
    }
}

private struct QueueRowMotion: ViewModifier {
    let id: String
    let drag: QueueDrag?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        let pickedUp = drag?.source == id
        let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
        content
            .background {
                if pickedUp {
                    shape.fill(Color(nsColor: .windowBackgroundColor))
                        .shadow(color: .black.opacity(0.15), radius: 9, y: 5)
                }
            }
            .overlay {
                if pickedUp { shape.strokeBorder(.tint, lineWidth: 1.5).allowsHitTesting(false) }
            }
            .scaleEffect(pickedUp && !reduceMotion ? 0.986 : 1)
            .animation(reduceMotion ? nil : .smooth(duration: 0.16), value: pickedUp)
            // The row in hand follows the pointer directly. Only its neighbours ease out of the way.
            .offset(y: drag?.offset(for: id) ?? 0)
            .animation(pickedUp || reduceMotion ? nil : .smooth(duration: 0.18), value: drag?.target)
            .background {
                GeometryReader { proxy in
                    Color.clear.preference(key: QueueRowFrames.self, value: [id: proxy.frame(in: .named("queueRows"))])
                }
            }
            .zIndex(pickedUp ? 1 : 0)
    }
}

struct QueueRows<Rows: View>: View {
    let enabled: Bool
    let move: (String, String) -> Void
    var layout: AnyLayout? = nil
    @ViewBuilder let rows: (QueueDrag?) -> Rows
    @State private var frames: [String: CGRect] = [:]
    // GestureState resets before onEnded. Keep the last preview until the drop is handled.
    @State private var drag: QueueDrag?
    @GestureState private var tracking = false
    @Environment(\.controlActiveState) private var activeState
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var canMove: Bool { enabled && activeState != .inactive }
    private var preview: QueueDrag? { canMove && drag?.cancelled == false ? drag : nil }

    var body: some View {
        let container = layout ?? AnyLayout(VStackLayout(spacing: QueueRowFrames.spacing))
        container { rows(preview) }
            .coordinateSpace(name: "queueRows")
            .onPreferenceChange(QueueRowFrames.self) { frames = $0 }
            // A drag starting on selectable account text belongs to the selection.
            .gesture(reorder, including: enabled ? .all : .subviews)
            .onChange(of: canMove) { _, allowed in
                if !allowed { drag?.cancel() }
            }
            .onChange(of: tracking) { _, tracking in
                if !tracking { drag = nil }
            }
            // During a mouse drag AppKit may not dispatch keyDown to the view.
            // Check only Escape, and only while this window is dragging a row.
            .task(id: preview != nil) {
                guard preview != nil else { return }
                while !Task.isCancelled {
                    if CGEventSource.keyState(.combinedSessionState, key: CGKeyCode(kVK_Escape)) {
                        drag?.cancel()
                        return
                    }
                    try? await Task.sleep(for: .milliseconds(16))
                }
            }
    }

    private var reorder: some Gesture {
        DragGesture(minimumDistance: 5)
            .updating($tracking) { _, active, _ in active = true }
            .onChanged { value in
                guard canMove else { return }
                if drag == nil { drag = QueueDrag(at: value.startLocation, frames: frames) }
                drag?.update(value.location, translation: value.translation.height)
            }
            .onEnded { value in
                // Commit the order and retire the preview in one transaction. Otherwise the
                // offset animates a second time from the row's new layout position.
                withAnimation(reduceMotion ? nil : .smooth(duration: 0.18)) {
                    if canMove, let drag, let target = drag.drop(at: value.location) {
                        move(drag.source, target)
                    }
                    drag = nil
                }
            }
    }
}
