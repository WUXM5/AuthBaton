// swiftc -parse-as-library macos/Sources/AuthManager/QueueReorder.swift scripts/queue-reorder-smoke.swift -o /tmp/queue-reorder-smoke
import Foundation

@main struct QueueReorderSmoke {
    static func main() {
        // The current account is shorter than the other rows.
        let frames = [
            "current": CGRect(x: 0, y: 0, width: 400, height: 32),
            "a": CGRect(x: 0, y: 38, width: 400, height: 56),
            "b": CGRect(x: 0, y: 100, width: 400, height: 56)
        ]
        let order = ["current", "a", "b"]
        let current = CGPoint(x: 14, y: 16)
        let a = CGPoint(x: 220, y: 66)
        let b = CGPoint(x: 220, y: 128)
        let gap = CGPoint(x: 220, y: 96)
        let outside = CGPoint(x: 510, y: 66)
        precondition(QueueDrag(at: gap, frames: frames) == nil)
        precondition(QueueDrag(at: outside, frames: frames) == nil)

        var drag = QueueDrag(at: b, frames: frames)!
        precondition(drag.source == "b" && drag.drop(at: b) == nil)
        drag.update(a, translation: -62)
        precondition(drag.offset(for: "b") == -62 && drag.offset(for: "a") == 62)
        precondition(drag.offset(for: "current") == 0)
        precondition(drag.drop(at: gap) == "a" && drag.drop(at: outside) == "a")
        // Mouse-up may land on a different row than the last mouseDragged.
        precondition(drag.drop(at: current) == "current")
        precondition(moved(drag.source, to: drag.drop(at: current)!, in: order) == ["b", "current", "a"])
        drag.update(b, translation: 0)
        precondition(drag.drop(at: b) == nil && drag.offset(for: "a") == 0)

        // Stage Manager can deliver more events after the window loses focus.
        // Neither a late movement nor returning to the window revives a cancelled drag.
        drag.update(current, translation: -112)
        drag.cancel()
        drag.update(a, translation: -62)
        precondition(drag.drop(at: a) == nil && drag.drop(at: outside) == nil)

        var next = QueueDrag(at: current, frames: frames)!
        next.update(b, translation: 112)
        precondition(next.offset(for: "a") == -38 && next.offset(for: "b") == -38)
        precondition(moved(next.source, to: next.drop(at: b)!, in: order) == ["a", "b", "current"])
        print("Queue reorder OK")
    }
}
