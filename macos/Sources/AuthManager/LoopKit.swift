import SwiftUI

// The signature pieces of the 回环 design language: line icons and the brand mark drawn from the
// design's SVG data, seals, quota lines with a 见底线 notch, ring gauges, tickets and relay lines.

// MARK: SVG path data

// Reads the subset of SVG path data the design uses: M L H V C A Z, absolute and relative,
// with implicit repeats (a moveto followed by more pairs continues as lineto).
enum SVGPath {
    static func parse(_ data: String) -> Path {
        var path = Path()
        let tokens = tokenize(data)
        var index = 0
        var command: Character = "M"
        var current = CGPoint.zero
        var start = CGPoint.zero
        func numbers(_ count: Int) -> [CGFloat]? {
            guard index + count <= tokens.count else { return nil }
            var values: [CGFloat] = []
            for token in tokens[index..<index + count] {
                guard case .number(let value) = token else { return nil }
                values.append(value)
            }
            index += count
            return values
        }
        while index < tokens.count {
            if case .command(let letter) = tokens[index] {
                command = letter
                index += 1
                if letter == "Z" || letter == "z" {
                    path.closeSubpath()
                    current = start
                    continue
                }
            }
            let relative = command.isLowercase
            let base = relative ? current : .zero
            switch command.uppercased() {
            case "M":
                guard let v = numbers(2) else { return path }
                current = CGPoint(x: base.x + v[0], y: base.y + v[1])
                start = current
                path.move(to: current)
                command = relative ? "l" : "L"
            case "L":
                guard let v = numbers(2) else { return path }
                current = CGPoint(x: base.x + v[0], y: base.y + v[1])
                path.addLine(to: current)
            case "H":
                guard let v = numbers(1) else { return path }
                current = CGPoint(x: (relative ? current.x : 0) + v[0], y: current.y)
                path.addLine(to: current)
            case "V":
                guard let v = numbers(1) else { return path }
                current = CGPoint(x: current.x, y: (relative ? current.y : 0) + v[0])
                path.addLine(to: current)
            case "C":
                guard let v = numbers(6) else { return path }
                let end = CGPoint(x: base.x + v[4], y: base.y + v[5])
                path.addCurve(to: end, control1: CGPoint(x: base.x + v[0], y: base.y + v[1]),
                              control2: CGPoint(x: base.x + v[2], y: base.y + v[3]))
                current = end
            case "A":
                guard let v = numbers(7) else { return path }
                let end = CGPoint(x: base.x + v[5], y: base.y + v[6])
                arc(&path, from: current, to: end, rx: v[0], ry: v[1], rotation: v[2], large: v[3] != 0, sweep: v[4] != 0)
                current = end
            default:
                index += 1
            }
        }
        return path
    }

    private enum Token { case command(Character), number(CGFloat) }

    private static func tokenize(_ data: String) -> [Token] {
        var tokens: [Token] = []
        let chars = Array(data)
        var i = 0
        while i < chars.count {
            let c = chars[i]
            if c.isLetter && c != "e" && c != "E" {
                tokens.append(.command(c))
                i += 1
            } else if c.isNumber || c == "-" || c == "+" || c == "." {
                var text = String(c)
                var dot = c == "."
                i += 1
                while i < chars.count {
                    let d = chars[i]
                    if d.isNumber { text.append(d) }
                    else if d == "." && !dot { dot = true; text.append(d) }
                    else if (d == "e" || d == "E") && i + 1 < chars.count {
                        text.append(d)
                        if chars[i + 1] == "-" || chars[i + 1] == "+" { i += 1; text.append(chars[i]) }
                    } else { break }
                    i += 1
                }
                if let value = Double(text) { tokens.append(.number(CGFloat(value))) }
            } else {
                i += 1
            }
        }
        return tokens
    }

    // SVG endpoint arcs to a centre arc (SVG 1.1 F.6.5). Path angles grow towards +y, as in SVG,
    // so the sweep flag maps straight onto the sign of the delta.
    private static func arc(_ path: inout Path, from p1: CGPoint, to p2: CGPoint, rx: CGFloat, ry: CGFloat,
                            rotation: CGFloat, large: Bool, sweep: Bool) {
        var rx = abs(rx), ry = abs(ry)
        guard rx > 0, ry > 0, p1 != p2 else { path.addLine(to: p2); return }
        let phi = rotation * .pi / 180
        let c = cos(phi), s = sin(phi)
        let dx = (p1.x - p2.x) / 2, dy = (p1.y - p2.y) / 2
        let x1 = c * dx + s * dy, y1 = -s * dx + c * dy
        let lambda = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry)
        if lambda > 1 { rx *= sqrt(lambda); ry *= sqrt(lambda) }
        let numerator = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1
        let denominator = rx * rx * y1 * y1 + ry * ry * x1 * x1
        var coefficient = sqrt(max(0, numerator / denominator))
        if large == sweep { coefficient = -coefficient }
        let cx1 = coefficient * rx * y1 / ry, cy1 = -coefficient * ry * x1 / rx
        let center = CGPoint(x: c * cx1 - s * cy1 + (p1.x + p2.x) / 2, y: s * cx1 + c * cy1 + (p1.y + p2.y) / 2)
        func angle(_ ux: CGFloat, _ uy: CGFloat, _ vx: CGFloat, _ vy: CGFloat) -> CGFloat {
            atan2(ux * vy - uy * vx, ux * vx + uy * vy)
        }
        let ux = (x1 - cx1) / rx, uy = (y1 - cy1) / ry
        let vx = (-x1 - cx1) / rx, vy = (-y1 - cy1) / ry
        let begin = angle(1, 0, ux, uy)
        var delta = angle(ux, uy, vx, vy)
        if !sweep && delta > 0 { delta -= 2 * .pi } else if sweep && delta < 0 { delta += 2 * .pi }
        let transform = CGAffineTransform(translationX: center.x, y: center.y).rotated(by: phi).scaledBy(x: rx, y: ry)
        path.addRelativeArc(center: .zero, radius: 1, startAngle: .radians(begin), delta: .radians(delta), transform: transform)
    }
}

// MARK: Line icons

// The design's 20 × 20 line icons. Strokes scale with the drawn size, like the SVG originals. Codex (under ChatGPT's
// mark, as its desktop app is), Claude and Antigravity are their makers' own marks instead: filled, on a 24 × 24 box,
// from Lobe Icons 1.107.0 (MIT, macos/LICENSE-lobe-icons.txt).
enum Glyph: Sendable {
    case accounts, relay, desktop, clients, cloud, refresh, plus, sun, shield, sync, info, clock, alert
    case check, chevronDown, chevronLeft, chevronRight, external, copy, server, mac, window, codex, claude
    case wifi, hotspot, key, phone, terminal, close
    // Claude 桌面's own two: a chat bubble for chat / work and </> for its Code tab; a tray for what sits out.
    case chat, code, tray, globe
    // An external source: two links of a chain.
    case link
    // The administrator password a system install asks for, and taking it back (12-01, 无感换号).
    case lock, undo
    // The queue in order of the week resets (⇅), and a switch back it waits to make (↺) (12-01, auto order).
    case sort, back
    case antigravity, grok
    // 用量 (v0.45): three bars; a price tag for the price table; a question mark for usage no account was found for.
    case usage, tag, question
    // 设置 (12-28): two sliders.
    case sliders

    fileprivate var data: [String] {
        switch self {
        case .accounts: [circle(7.5, 6.5, 3), "M2 16.5c.5-3 2.6-4.8 5.5-4.8s5 1.8 5.5 4.8", "M13 3.8a2.7 2.7 0 0 1 0 5.4", "M15 11.9c1.7.5 2.8 2 3.1 4.6"]
        case .relay: ["M3 7h13M12.5 3.5L16 7l-3.5 3.5", "M17 13H4M7.5 9.5L4 13l3.5 3.5"]
        case .desktop: [rect(2, 3.5, 16, 11, 2.5), "M7 17.5h6M10 14.5v3"]
        case .clients: [rect(3, 3, 5.5, 5.5, 1.5), rect(11.5, 3, 5.5, 5.5, 1.5), rect(3, 11.5, 5.5, 5.5, 1.5), rect(11.5, 11.5, 5.5, 5.5, 1.5)]
        case .cloud: ["M5.8 15.5h8.7a3.6 3.6 0 0 0 .4-7.2 5.2 5.2 0 0 0-10-.2 3.7 3.7 0 0 0 .9 7.4z"]
        case .refresh: ["M16.5 10a6.5 6.5 0 1 1-2-4.7", "M15 2.5v3.6h-3.6"]
        case .plus: ["M10 4v12M4 10h12"]
        case .sun: [circle(10, 11, 3.4), "M10 3.2v1.6M3.6 11H2M18 11h-1.6M5.1 6.1 4 5M14.9 6.1 16 5M3 16.5h14"]
        case .shield: ["M10 2.5l6 2.3v4.6c0 3.9-2.6 6.8-6 8.1-3.4-1.3-6-4.2-6-8.1V4.8z", "M7.4 10.1l1.8 1.8 3.5-3.6"]
        case .sync: ["M3.8 9a6.3 6.3 0 0 1 10.9-3.4L16 7", "M16 3.4V7h-3.6", "M16.2 11a6.3 6.3 0 0 1-10.9 3.4L4 13", "M4 16.6V13h3.6"]
        case .info: [circle(10, 10, 7.5), "M10 9v5M10 6.2v.1"]
        case .clock: [circle(10, 10, 7.2), "M10 6v4.2l2.8 1.8"]
        case .alert: [circle(10, 10, 7.5), "M10 6v4.6M10 13.6v.1"]
        case .check: ["M4 10.5l3.6 3.6L16 5.8"]
        case .chevronDown: ["M6 8l4 4 4-4"]
        case .chevronLeft: ["M12 5.5L7.5 10l4.5 4.5"]
        case .chevronRight: ["M8 5.5l4.5 4.5L8 14.5"]
        case .external: ["M8 4H4.5A1.5 1.5 0 0 0 3 5.5v10A1.5 1.5 0 0 0 4.5 17h10a1.5 1.5 0 0 0 1.5-1.5V12M11 3h6v6M17 3l-8 8"]
        case .copy: [rect(7, 7, 10, 10, 2), "M13 7V5a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v6a2 2 0 0 0 2 2h2"]
        case .server: [rect(3, 3, 14, 5.5, 1.8), rect(3, 11.5, 14, 5.5, 1.8), "M6 5.75h.1M6 14.25h.1"]
        case .mac: [rect(3, 4, 14, 9.5, 1.8), "M1.5 16h17"]
        case .window: [rect(2.5, 3.5, 15, 13, 3), "M7.5 3.5v13"]
        case .codex: ["M9.205 8.658v-2.26c0-.19 .072-.333 .238-.428l4.543-2.616c.619-.357 1.356-.523 2.117-.523 2.854 0 4.662 2.212 4.662 4.566 0 .167 0 .357-.024 .547l-4.71-2.759a.797 .797 0 0 0-.856 0l-5.97 3.473zm10.609 8.8V12.06c0-.333-.143-.57-.429-.737l-5.97-3.473 1.95-1.118a.433 .433 0 0 1 .476 0l4.543 2.617c1.309 .76 2.189 2.378 2.189 3.948 0 1.808-1.07 3.473-2.76 4.163zM7.802 12.703l-1.95-1.142c-.167-.095-.239-.238-.239-.428V5.899c0-2.545 1.95-4.472 4.591-4.472 1 0 1.927 .333 2.712 .928L8.23 5.067c-.285 .166-.428 .404-.428 .737v6.898zM12 15.128l-2.795-1.57v-3.33L12 8.658l2.795 1.57v3.33L12 15.128zm1.796 7.23c-1 0-1.927-.332-2.712-.927l4.686-2.712c.285-.166 .428-.404 .428-.737v-6.898l1.974 1.142c.167 .095 .238 .238 .238 .428v5.233c0 2.545-1.974 4.472-4.614 4.472zm-5.637-5.303l-4.544-2.617c-1.308-.761-2.188-2.378-2.188-3.948A4.482 4.482 0 0 1 4.21 6.327v5.423c0 .333 .143 .571 .428 .738l5.947 3.449-1.95 1.118a.432 .432 0 0 1-.476 0zm-.262 3.9c-2.688 0-4.662-2.021-4.662-4.519 0-.19 .024-.38 .047-.57l4.686 2.71c.286 .167 .571 .167 .856 0l5.97-3.448v2.26c0 .19-.07 .333-.237 .428l-4.543 2.616c-.619 .357-1.356 .523-2.117 .523zm5.899 2.83a5.947 5.947 0 0 0 5.827-4.756C22.287 18.339 24 15.84 24 13.296c0-1.665-.713-3.282-1.998-4.448 .119-.5 .19-.999 .19-1.498 0-3.401-2.759-5.947-5.946-5.947-.642 0-1.26 .095-1.88 .31A5.962 5.962 0 0 0 10.205 0a5.947 5.947 0 0 0-5.827 4.757C1.713 5.447 0 7.945 0 10.49c0 1.666 .713 3.283 1.998 4.448-.119 .5-.19 1-.19 1.499 0 3.401 2.759 5.946 5.946 5.946 .642 0 1.26-.095 1.88-.309a5.96 5.96 0 0 0 4.162 1.713z"]
        case .claude: ["M4.709 15.955l4.72-2.647 .08-.23-.08-.128H9.2l-.79-.048-2.698-.073-2.339-.097-2.266-.122-.571-.121L0 11.784l.055-.352 .48-.321 .686 .06 1.52 .103 2.278 .158 1.652 .097 2.449 .255h.389l.055-.157-.134-.098-.103-.097-2.358-1.596-2.552-1.688-1.336-.972-.724-.491-.364-.462-.158-1.008 .656-.722 .881 .06 .225 .061 .893 .686 1.908 1.476 2.491 1.833 .365 .304 .145-.103 .019-.073-.164-.274-1.355-2.446-1.446-2.49-.644-1.032-.17-.619a2.97 2.97 0 0 1-.104-.729L6.283 .134 6.696 0l.996 .134 .42 .364 .62 1.414 1.002 2.229 1.555 3.03 .456 .898 .243 .832 .091 .255h.158V9.01l.128-1.706 .237-2.095 .23-2.695 .08-.76 .376-.91 .747-.492 .584 .28 .48 .685-.067 .444-.286 1.851-.559 2.903-.364 1.942h.212l.243-.242 .985-1.306 1.652-2.064 .73-.82 .85-.904 .547-.431h1.033l.76 1.129-.34 1.166-1.064 1.347-.881 1.142-1.264 1.7-.79 1.36 .073 .11 .188-.02 2.856-.606 1.543-.28 1.841-.315 .833 .388 .091 .395-.328 .807-1.969 .486-2.309 .462-3.439 .813-.042 .03 .049 .061 1.549 .146 .662 .036h1.622l3.02 .225 .79 .522 .474 .638-.079 .485-1.215 .62-1.64-.389-3.829-.91-1.312-.329h-.182v.11l1.093 1.068 2.006 1.81 2.509 2.33 .127 .578-.322 .455-.34-.049-2.205-1.657-.851-.747-1.926-1.62h-.128v.17l.444 .649 2.345 3.521 .122 1.08-.17 .353-.608 .213-.668-.122-1.374-1.925-1.415-2.167-1.143-1.943-.14 .08-.674 7.254-.316 .37-.729 .28-.607-.461-.322-.747 .322-1.476 .389-1.924 .315-1.53 .286-1.9 .17-.632-.012-.042-.14 .018-1.434 1.967-2.18 2.945-1.726 1.845-.414 .164-.717-.37 .067-.662 .401-.589 2.388-3.036 1.44-1.882 .93-1.086-.006-.158h-.055L4.132 18.56l-1.13 .146-.487-.456 .061-.746 .231-.243 1.908-1.312-.006 .006z"]
        case .wifi: ["M2.5 8a11 11 0 0 1 15 0", "M5.2 10.9a7 7 0 0 1 9.6 0", "M7.9 13.7a3 3 0 0 1 4.2 0", "M10 16.4v.1"]
        case .hotspot: ["M8.3 11.7a3.3 3.3 0 0 0 4.7 0l2.8-2.8a3.3 3.3 0 0 0-4.7-4.7l-1 1", "M11.7 8.3a3.3 3.3 0 0 0-4.7 0l-2.8 2.8a3.3 3.3 0 0 0 4.7 4.7l1-1"]
        case .key: [circle(7, 12.5, 3.5), "M9.5 10l7-7M14 5.5l2 2M12 7.5l1.5 1.5"]
        case .phone: [rect(6, 2.5, 8, 15, 2), "M9 15h2"]
        // Claude Code in a terminal: a prompt and a cursor, no frame, so it never reads as the desktop's screen.
        case .terminal: ["M4 5.5l4.5 4.5L4 14.5", "M11 15h5.5"]
        case .close: ["M5.5 5.5l9 9M14.5 5.5l-9 9"]
        case .sliders: ["M2.5 5.8h7.1M14.6 5.8h2.9", circle(12.1, 5.8, 2.5), "M2.5 14.2h2.9M10.4 14.2h7.1", circle(7.9, 14.2, 2.5)]
        // Claude 桌面's own 对话 icon: a big round bubble tailed bottom-left that opens where a small one sits bottom-right.
        case .chat: ["M14.71 9.64A6 6 0 1 0 3.89 12.04L3 15.4L7.4 14.43A6 6 0 0 0 9.84 14.51",
                     "M16.79 16.8L18.1 17.85L15.19 17.55A3.4 3.4 0 1 1 16.79 16.8Z"]
        case .code: ["M7 6.5 3.5 10 7 13.5", "M13 6.5l3.5 3.5-3.5 3.5", "M11.2 4.5 8.8 15.5"]
        case .tray: ["M3 9h14v5.5a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z", "M3 9l2-4.5h10L17 9", "M7.5 12h5"]
        case .globe: [circle(10, 10, 7.2), "M2.8 10h14.4", "M10 2.8a11 11 0 0 1 0 14.4", "M10 2.8a11 11 0 0 0 0 14.4"]
        case .link: ["M8.1 11.9 11.9 8.1", "M6.6 13.4a3.25 3.25 0 0 1 0-4.6l1.5-1.5a3.25 3.25 0 0 1 4.6 0", "M13.4 6.6a3.25 3.25 0 0 1 0 4.6l-1.5 1.5a3.25 3.25 0 0 1-4.6 0"]
        case .lock: [rect(4.5, 9, 11, 8.5, 2), "M6.8 9V6.6a3.2 3.2 0 0 1 6.4 0V9"]
        case .undo: ["M4.5 7.5h7.8a4 4 0 0 1 0 8H8.5", "M7.8 4.2 4.5 7.5l3.3 3.3"]
        case .sort: ["M7 16V4M4 7l3-3 3 3", "M13 4v12M10 13l3 3 3-3"]
        case .back: ["M3.5 10a6.5 6.5 0 1 0 2-4.7", "M5 2.5v3.6h3.6"]
        case .grok: ["M17.8 2.3 7.5 12.6M14.1 3.6a7.4 7.4 0 0 0-10.6 9.9L2 18l4.6-1.5a7.4 7.4 0 0 0 9.9-10.6"]
        case .antigravity: ["M21.751 22.607c1.34 1.005 3.35 .335 1.508-1.508C17.73 15.74 18.904 1 12.037 1 5.17 1 6.342 15.74 .815 21.1c-2.01 2.009 .167 2.511 1.507 1.506 5.192-3.517 4.857-9.714 9.715-9.714 4.857 0 4.522 6.197 9.714 9.715z"]
        case .usage: [rect(3.2, 10.2, 3.3, 6.3, 1.1), rect(8.35, 3.5, 3.3, 13, 1.1), rect(13.5, 7.2, 3.3, 9.3, 1.1)]
        case .tag: ["M3 10.2V4.6A1.6 1.6 0 0 1 4.6 3h5.6l6.8 6.8-7.2 7.2z", circle(7, 7, 1.1)]
        case .question: [circle(10, 10, 7.5), "M7.9 7.9a2.2 2.2 0 1 1 3 2c-.6.3-.9.8-.9 1.4v.3M10 14.1v.1"]
        }
    }

    fileprivate var isMark: Bool { self == .codex || self == .claude || self == .antigravity }

    // Antigravity's mark has no single colour: 8 × 8 samples of the official artwork, smoothed when drawn over it.
    fileprivate static let antigravityColours: CGImage = {
        let samples: [UInt32] = [
            0xA9D648, 0xC8D73F, 0xD2C734, 0xDFA031, 0xEC683B, 0xF7493E, 0xFB423E, 0xFC413D,
            0xADDA4D, 0xB6D74D, 0xA0C355, 0xA0A061, 0xC1745F, 0xE5534E, 0xF64542, 0xFB423E,
            0x90D357, 0x8ACB64, 0x69B484, 0x5D9AA4, 0x7D7EA3, 0xB36583, 0xDC5261, 0xEF484D,
            0x58C26E, 0x55B58D, 0x42A0BB, 0x3B8FDD, 0x4B85E1, 0x757BC9, 0xA46EA5, 0xC36185,
            0x2DAD91, 0x349EBE, 0x338FE5, 0x3388F7, 0x3987FA, 0x4D87F2, 0x6D85E2, 0x8880CE,
            0x229CBC, 0x2C8FE2, 0x3089F8, 0x3186FE, 0x3386FF, 0x3A88FD, 0x4A8AF9, 0x5C8BF2,
            0x2890E0, 0x2E89F6, 0x3187FE, 0x3186FF, 0x3186FF, 0x3387FF, 0x3988FE, 0x4189FC,
            0x2E89F6, 0x3187FD, 0x3186FF, 0x3186FF, 0x3186FF, 0x3186FF, 0x3386FF, 0x3587FE,
        ]
        let data = Data(samples.flatMap { [UInt8($0 >> 16 & 0xFF), UInt8($0 >> 8 & 0xFF), UInt8($0 & 0xFF), 0xFF] })
        return CGImage(width: 8, height: 8, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: 32, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                       bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue), provider: CGDataProvider(data: data as CFData)!,
                       decode: nil, shouldInterpolate: true, intent: .defaultIntent)!
    }()

    fileprivate var weight: CGFloat {
        switch self {
        case .plus, .check, .terminal: 1.9
        case .alert, .refresh, .back: 1.7
        case .usage: 1.5
        default: 1.6
        }
    }

    var tint: Color? {
        switch self {
        case .codex, .grok: Palette.ink
        case .claude: Palette.claude
        case .antigravity: Palette.antigravity
        default: nil
        }
    }

    static func provider(_ id: String) -> Glyph { id == "grokbuild" || id == "xai" ? .grok : id == "claude" ? .claude : id == "antigravity" ? .antigravity : .codex }

    private func circle(_ cx: CGFloat, _ cy: CGFloat, _ r: CGFloat) -> String {
        "M\(cx - r) \(cy)a\(r) \(r) 0 1 0 \(2 * r) 0a\(r) \(r) 0 1 0 \(-2 * r) 0z"
    }

    private func rect(_ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat, _ r: CGFloat) -> String {
        "M\(x + r) \(y)h\(w - 2 * r)a\(r) \(r) 0 0 1 \(r) \(r)v\(h - 2 * r)a\(r) \(r) 0 0 1 \(-r) \(r)h\(2 * r - w)a\(r) \(r) 0 0 1 \(-r) \(-r)v\(2 * r - h)a\(r) \(r) 0 0 1 \(r) \(-r)z"
    }
}

private struct GlyphShape: Shape {
    let glyph: Glyph
    func path(in rect: CGRect) -> Path {
        var path = Path()
        for part in glyph.data { path.addPath(SVGPath.parse(part)) }
        // A mark fills its box to the edge: the margin leaves it as large as the line icons beside it.
        let margin: CGFloat = glyph.isMark ? 1.3 : 0
        let scale = min(rect.width, rect.height) / (glyph.isMark ? 24 + 2 * margin : 20)
        return path.applying(CGAffineTransform(translationX: rect.minX, y: rect.minY).scaledBy(x: scale, y: scale).translatedBy(x: margin, y: margin))
    }
}

extension Glyph {
    // The same icon for AppKit's menus and the menu bar, in a colour looked up when it is drawn; without one, in its own.
    @MainActor func image(size: CGFloat, color: NSColor? = nil) -> NSImage {
        let path = GlyphShape(glyph: self).path(in: CGRect(x: 0, y: 0, width: size, height: size)).cgPath
        let width = weight * size / 20
        let mark = isMark, ink = color ?? tint.map { NSColor($0) } ?? .labelColor
        let colours = self == .antigravity && color == nil ? NSImage(cgImage: Self.antigravityColours, size: .zero) : nil
        return NSImage(size: NSSize(width: size, height: size), flipped: true) { rect in
            guard let context = NSGraphicsContext.current?.cgContext else { return false }
            context.addPath(path)
            if let colours {
                context.clip(using: .evenOdd)
                NSGraphicsContext.current?.imageInterpolation = .high
                colours.draw(in: rect, from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
                return true
            }
            if mark {
                context.setFillColor(ink.cgColor)
                context.fillPath(using: .evenOdd)
                return true
            }
            context.setStrokeColor(ink.cgColor)
            context.setLineWidth(width)
            context.setLineCap(.round)
            context.setLineJoin(.round)
            context.strokePath()
            return true
        }
    }
}

struct Icon: View {
    let glyph: Glyph
    var size: CGFloat = 15
    var color: Color? = nil
    var weight: CGFloat? = nil

    init(_ glyph: Glyph, size: CGFloat = 15, color: Color? = nil, weight: CGFloat? = nil) {
        self.glyph = glyph
        self.size = size
        self.color = color
        self.weight = weight
    }

    var body: some View {
        Group {
            if glyph == .antigravity, color == nil {
                Image(decorative: Glyph.antigravityColours, scale: 1).resizable().interpolation(.high)
                    .clipShape(GlyphShape(glyph: glyph), style: FillStyle(eoFill: true))
            } else if glyph.isMark {
                GlyphShape(glyph: glyph).fill(color ?? glyph.tint ?? Palette.ink2, style: FillStyle(eoFill: true))
            } else {
                GlyphShape(glyph: glyph)
                    .stroke(color ?? glyph.tint ?? Palette.ink2,
                            style: StrokeStyle(lineWidth: (weight ?? glyph.weight) * size / 20, lineCap: .round, lineJoin: .round))
            }
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

// Three dots for "更多操作".
struct MoreDots: View {
    var color: Color = Palette.ink3
    var body: some View {
        HStack(spacing: 2.2) {
            ForEach(0..<3, id: \.self) { _ in Circle().fill(color).frame(width: 2.8, height: 2.8) }
        }
        .frame(width: 14, height: 14)
        .accessibilityHidden(true)
    }
}

// MARK: Brand mark

// The 无垠 loop traced from Resources/BrandMark.png into a 100 × 100 outline, so it takes any colour.
private enum MarkData {
    static let outline = "M49 7.8 45.5 8.2 41 9.4 37.3 10.9 33.4 13.3 30.9 15.2 16 30.1 13.5 33.2 11.5 36.1 9.4 40.4 7.8 45.9 7.6 52.7 8.4 56.6 9.4 59.4 12.9 65.6 15 68.4 19.1 72.5 21.3 74.2 32.2 85.5 36.3 88.5 40.4 90.4 45.7 91.8 51.6 92 55.3 91.4 59.2 90.2 62.5 88.7 67 85.5 76 76.4 80.3 72.9 84.6 68.6 88.3 63.5 90.6 58.8 92 54.1 92.2 47.5 91.8 44.9 90.6 41 89.1 37.5 86.7 33.8 83.4 29.7 69.1 15.4 63.9 11.7 58.8 9.4 54.3 8.2ZM48.6 15.8 52.9 16 56.8 17 60.9 18.9 63.7 20.9 73 30.5 78.5 35.5 80.5 37.9 82.8 42 83.8 44.7 84.4 47.7 84.4 51.8 83.4 55.9 81.6 59.6 78.9 63.3 72.9 68.9 72.5 68.8 72.5 69.1 71.5 70.1 68.9 71.9 67 72.9 66.4 72.9 66 73.2 63.3 73.8 58.8 73.6 55.5 72.7 52.7 71.3 49.6 69.1 46.3 66.4 37.5 58.2 35 55.3 33.8 53.1 33.2 50.8 33.4 47.7 34.6 44.7 35.9 42.8 42 36.7 44.1 35.2 46.3 34.2 49.4 33.6 52.1 33.8 54.1 34.4 57.4 36.3 63.9 42.8 65.6 45.5 66.4 48 66.4 51.6 65.2 54.5 63.3 56.8 63.7 57 63.7 58.8 64.3 60.2 67.6 63.5 70.1 60.9 72.7 57.2 73.6 54.7 74.2 52.1 74.2 47.9 73.8 45.7 72.3 41.8 70.3 38.9 61.1 29.7 57 27.3 53.9 26.4 51.4 26 48.6 26 45.9 26.4 43.4 27.1 40.8 28.3 37.3 30.9 30.5 37.7 27.7 41.4 26.4 44.3 25.6 47.5 25.6 52.3 26.8 56.4 28.5 59.6 30.9 62.3 41.4 72.7 45.5 76 48.2 77.7 52.5 79.7 55.3 80.5 60 81.1 58.8 82 56.6 83 51.8 84.2 47.5 84.2 43.8 83.4 40.6 82 37.5 79.9 30.9 72.9 24.2 66.6 19.9 62.1 18.2 59.6 16.6 56.4 15.4 51.8 15.6 46.3 16.6 43 18.9 38.5 21.5 35.4 37.1 20.1 38.9 18.9 43 17 44.9 16.4Z"
    // The short segment where the inner loop crosses under the outer one, drawn half transparent.
    static let crossing = "M63.1 57 59.4 60.7 58.6 62.9 58.8 64.6 59.4 65.8 65.8 72.5 67 72.7 68.9 71.7 71.5 69.9 72.3 69.1 72.3 68.6 64.1 60.2 63.5 58.8 63.5 57Z"
}

private struct MarkShape: Shape {
    static let outline = SVGPath.parse(MarkData.outline)
    static let crossing = SVGPath.parse(MarkData.crossing)
    let path: Path
    func path(in rect: CGRect) -> Path {
        let scale = min(rect.width, rect.height) / 100
        return path.applying(CGAffineTransform(translationX: rect.minX, y: rect.minY).scaledBy(x: scale, y: scale))
    }
}

struct BrandMark: View {
    var color: Color = .white
    var body: some View {
        ZStack {
            MarkShape(path: MarkShape.outline).fill(color, style: FillStyle(eoFill: true))
            MarkShape(path: MarkShape.crossing).fill(color.opacity(0.5))
        }
        .aspectRatio(1, contentMode: .fit)
        .accessibilityLabel("AuthBaton · 无垠")
    }
}

// The mark in a brand-coloured tile, as in the sidebar, the menu bar and the desktop page.
struct BrandTile: View {
    var size: CGFloat = 26
    var body: some View {
        BrandMark()
            .frame(width: size * 0.72, height: size * 0.72)
            .frame(width: size, height: size)
            .background(Palette.brand, in: RoundedRectangle(cornerRadius: size * 0.27, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: size * 0.27, style: .continuous).strokeBorder(.black.opacity(0.12), lineWidth: 0.5))
    }
}

// MARK: Tool tiles

// A tool's glyph in its own light tile; the tool colour stays inside the tile.
struct GlyphTile: View {
    let provider: String
    var size: CGFloat = 26

    var body: some View {
        Group {
            if provider == "pi" {
                Text("π").font(.system(size: size * 0.56, weight: .semibold, design: .serif)).foregroundStyle(Palette.ink2)
            } else {
                Icon(.provider(provider), size: size * 0.6)
            }
        }
        .frame(width: size, height: size)
        .background(tile, in: RoundedRectangle(cornerRadius: size * 0.29, style: .continuous))
        .accessibilityHidden(true)
    }

    private var tile: Color {
        switch provider {
        case "claude": Palette.claudeTile
        case "antigravity": Palette.antigravityTile
        default: Palette.chip
        }
    }

    static func name(_ provider: String) -> String {
        switch provider {
        case "codex": "Codex"
        case "claude": "Claude Code"
        case "grokbuild", "xai": "Grok"
        case "antigravity": "Antigravity"
        default: "pi"
        }
    }
}

// MARK: Relay pointer

// The relay's pointer, a small filled triangle: Code moves to the account it marks once its own reaches the line.
struct PointerMark: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        path.move(to: CGPoint(x: rect.minX, y: rect.minY))
        path.addLine(to: CGPoint(x: rect.maxX, y: rect.midY))
        path.addLine(to: CGPoint(x: rect.minX, y: rect.maxY))
        path.closeSubpath()
        return path
    }
}

// The pointer against a bar: move Code on now, before its account reaches the line. Takes the label's colour.
struct SkipAheadMark: View {
    var size: CGFloat = 9

    var body: some View {
        HStack(spacing: size * 0.12) {
            PointerMark().fill(.foreground).frame(width: size * 0.62, height: size * 0.86)
            RoundedRectangle(cornerRadius: size * 0.1).fill(.foreground).frame(width: size * 0.2, height: size * 0.86)
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

// 「第 N 位」 where the relay's pointer stops. Same height as a Pill, a squarer box with a brand outline.
struct PointerRank: View {
    let text: String
    var small = true
    var help: String? = nil

    var body: some View {
        HStack(spacing: 4) {
            PointerMark().fill(Palette.brand).frame(width: 5.5, height: 7)
            Text(text).font(.system(size: small ? 10 : 11, weight: .semibold)).monospacedDigit()
        }
        .foregroundStyle(Palette.deep)
        .lineLimit(1)
        .fixedSize()
        .padding(.horizontal, 6)
        .frame(height: small ? 17 : 19)
        .background(Palette.wash, in: RoundedRectangle(cornerRadius: 5, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 5, style: .continuous).strokeBorder(Palette.brandLine, lineWidth: 1))
        .help(help ?? Self.meaning)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(text)，\(help ?? Self.meaning)")
    }

    static let meaning = "Code 见底后换到这个号"
}

extension Text {
    // An account's name. A login email reads as its user part, with the domain (often the same for every account)
    // a shade lighter in regular weight; cut short at the end, it loses the domain first.
    init(accountName name: String) {
        if let at = name.firstIndex(of: "@"), at != name.startIndex, !name.contains(" ") {
            self = Text(String(name[..<at])) + Text(String(name[at...])).fontWeight(.regular).foregroundStyle(Palette.ink3)
        } else {
            self = Text(name)
        }
    }
}

// MARK: Seal

// An account's monogram on a square turned 45°: solid while in use, soft on the bench,
// a dashed outline when it does not take part in switching. An external source's account is an outlined
// hexagon instead, dashed when its quota cannot be read.
struct Seal: View {
    enum Style {
        case inUse, standby, spent, out, external, externalDim

        static func relay(_ account: ManagedAccount?, inUse: Bool, rule: CodexStrategyConfig.Rule? = nil) -> Self {
            guard let account else { return .out }
            if account.external != nil { return .external }
            if inUse { return .inUse }
            if rule?.participate == false { return .out }
            return account.mutedWeek ? .spent : .standby
        }
    }
    let letter: String
    var style: Style = .standby
    var size: CGFloat = 26

    init(_ name: String, style: Style = .standby, size: CGFloat = 26) {
        self.letter = String(name.trimmingCharacters(in: .whitespaces).first ?? "?").uppercased()
        self.style = style
        self.size = size
    }

    var body: some View {
        let side = size * 0.72
        let shape = RoundedRectangle(cornerRadius: side * 0.3, style: .continuous)
        ZStack {
            switch style {
            case .inUse: shape.fill(Palette.solid).frame(width: side, height: side).rotationEffect(.degrees(45))
            case .standby, .spent:
                shape.fill(style == .spent ? Palette.Low.seal : Palette.soft).frame(width: side, height: side).rotationEffect(.degrees(45))
            case .out:
                shape.strokeBorder(Palette.dashStrong, style: StrokeStyle(lineWidth: 1.5, dash: [3, 2.5]))
                    .frame(width: side, height: side).rotationEffect(.degrees(45))
            case .external, .externalDim:
                let dim = style == .externalDim
                Hexagon().fill(dim ? Palette.card : Palette.chip)
                    .overlay(Hexagon().stroke(dim ? Palette.dash : Palette.dashStrong.opacity(0.75),
                                              style: StrokeStyle(lineWidth: 1.2, dash: dim ? [2.5, 2] : [])))
                    .frame(width: size * 0.8, height: size * 0.9)
            }
            Text(letter)
                .font(.system(size: min(14, max(7, size * 0.4)), weight: .bold, design: .rounded))
                .foregroundStyle(style == .inUse ? Color.white : style == .out ? Palette.ink3 : style == .external ? Palette.ink2
                                 : style == .externalDim ? Palette.disabled : style == .spent ? Palette.Low.time : Palette.ink)
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

// Pointy-top hexagon filling its frame: the outline of an external source's account.
struct Hexagon: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        let quarter = rect.height / 4
        path.move(to: CGPoint(x: rect.midX, y: rect.minY))
        path.addLine(to: CGPoint(x: rect.maxX, y: rect.minY + quarter))
        path.addLine(to: CGPoint(x: rect.maxX, y: rect.maxY - quarter))
        path.addLine(to: CGPoint(x: rect.midX, y: rect.maxY))
        path.addLine(to: CGPoint(x: rect.minX, y: rect.maxY - quarter))
        path.addLine(to: CGPoint(x: rect.minX, y: rect.minY + quarter))
        path.closeSubpath()
        return path
    }
}

// MARK: Quota

// Each window is coloured independently. With no active rule, only an empty window is grey.
struct QuotaTint {
    let low: Bool

    init(_ remaining: Int, below: Int? = nil) {
        low = remaining <= (below ?? 0)
    }

    var number: Color { low ? Palette.Low.time : Palette.ink }
    var fill: Color { low ? Palette.Low.mark : Palette.brand }
    var track: Color { low ? Palette.Low.track : Palette.quotaTrack }
    var miniTrack: Color { low ? Palette.Low.track : Palette.miniTrack }
}

// What remains of a window. The notch marks the account's 见底线.
struct QuotaBar: View {
    let remaining: Int
    var below: Int? = nil
    var height: CGFloat = 7
    var showNotch = true

    var body: some View {
        let tint = QuotaTint(remaining, below: below)
        GeometryReader { geometry in
            let width = geometry.size.width
            let fraction = CGFloat(min(100, max(0, remaining))) / 100
            ZStack(alignment: .leading) {
                Capsule().fill(tint.track)
                Capsule().fill(tint.fill)
                    .frame(width: fraction > 0 ? max(height, width * fraction) : 0)
                if showNotch, let below {
                    RoundedRectangle(cornerRadius: 1).fill(tint.low ? Palette.Low.text : Palette.deep)
                        .frame(width: 2, height: height * 2)
                        .offset(x: width * CGFloat(min(100, max(0, below))) / 100 - 1)
                        .help("见底线：剩余 \(below)%")
                }
            }
        }
        .frame(height: height)
        .accessibilityElement()
        .accessibilityLabel(below.map { "剩余 \(remaining)%，见底线 \($0)%" } ?? "剩余 \(remaining)%")
    }
}

// The big rounded number with its percent sign.
struct Figure: View {
    let value: Int?
    var size: CGFloat = 49
    var below: Int? = nil

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 2) {
            Text(value.map(String.init) ?? "—").font(.system(size: size, weight: .semibold, design: .rounded)).monospacedDigit()
                .kerning(-size * 0.02)
            if value != nil {
                Text("%").font(.system(size: size * 0.42, weight: .semibold, design: .rounded)).foregroundStyle(Palette.ink3)
            }
        }
        .foregroundStyle(value.map { QuotaTint($0, below: below).number } ?? Palette.ink)
        .lineLimit(1)
        .fixedSize()
    }
}

// One ring per window; with two, the outer one is the first window and the centre shows the lower value.
struct Ring: View {
    let values: [Int]
    var size: CGFloat = 65
    var below: Int? = nil

    var body: some View {
        let scale = size / 76
        ZStack {
            if values.count >= 2 {
                arc(values[0], radius: 32, width: 6, color: Palette.brand)
                arc(values[1], radius: 23, width: 6, color: Palette.solid)
            } else {
                arc(values.first ?? 0, radius: 31, width: 7, color: Palette.brand)
            }
            HStack(alignment: .firstTextBaseline, spacing: 1) {
                Text(values.min().map(String.init) ?? "—")
                    .font(.system(size: (values.count >= 2 ? 17 : 22) * scale, weight: .semibold, design: .rounded)).monospacedDigit()
                    .foregroundStyle(values.min().map { QuotaTint($0, below: below).number } ?? Palette.ink)
                Text("%").font(.system(size: (values.count >= 2 ? 10 : 11) * scale, weight: .semibold, design: .rounded))
                    .foregroundStyle(Palette.ink3)
            }
        }
        .frame(width: size, height: size)
    }

    private func arc(_ value: Int, radius: CGFloat, width: CGFloat, color: Color) -> some View {
        let scale = size / 76
        let tint = QuotaTint(value, below: below)
        let fraction = CGFloat(min(100, max(0, value))) / 100
        return ZStack {
            Circle().stroke(tint.track, lineWidth: width * scale)
            Circle().trim(from: 0, to: fraction).stroke(tint.low ? tint.fill : color, style: StrokeStyle(lineWidth: width * scale, lineCap: .round))
                .rotationEffect(.degrees(-90))
        }
        .frame(width: radius * 2 * scale, height: radius * 2 * scale)
    }
}

// MARK: Ticket

// A reset chance: a chip with a half circle cut from each end.
struct TicketShape: Shape {
    var radius: CGFloat = 5
    var notch: CGFloat = 3.5

    func path(in r: CGRect) -> Path {
        var p = Path()
        let mid = r.midY
        p.move(to: CGPoint(x: r.minX + radius, y: r.minY))
        p.addLine(to: CGPoint(x: r.maxX - radius, y: r.minY))
        p.addArc(tangent1End: CGPoint(x: r.maxX, y: r.minY), tangent2End: CGPoint(x: r.maxX, y: r.minY + radius), radius: radius)
        p.addLine(to: CGPoint(x: r.maxX, y: mid - notch))
        p.addRelativeArc(center: CGPoint(x: r.maxX, y: mid), radius: notch, startAngle: .degrees(-90), delta: .degrees(-180))
        p.addLine(to: CGPoint(x: r.maxX, y: r.maxY - radius))
        p.addArc(tangent1End: CGPoint(x: r.maxX, y: r.maxY), tangent2End: CGPoint(x: r.maxX - radius, y: r.maxY), radius: radius)
        p.addLine(to: CGPoint(x: r.minX + radius, y: r.maxY))
        p.addArc(tangent1End: CGPoint(x: r.minX, y: r.maxY), tangent2End: CGPoint(x: r.minX, y: r.maxY - radius), radius: radius)
        p.addLine(to: CGPoint(x: r.minX, y: mid + notch))
        p.addRelativeArc(center: CGPoint(x: r.minX, y: mid), radius: notch, startAngle: .degrees(90), delta: .degrees(-180))
        p.addLine(to: CGPoint(x: r.minX, y: r.minY + radius))
        p.addArc(tangent1End: CGPoint(x: r.minX, y: r.minY), tangent2End: CGPoint(x: r.minX + radius, y: r.minY), radius: radius)
        p.closeSubpath()
        return p
    }
}

struct Ticket: View {
    let text: String
    var soon = false
    var large = false

    var body: some View {
        Text(text)
            .font(.system(size: large ? 12 : 11, weight: .semibold))
            .foregroundStyle(soon ? Palette.attentionText : large ? Palette.ink : Palette.ink2)
            .monospacedDigit()
            .lineLimit(1)
            .padding(.horizontal, large ? 11 : 9)
            .frame(height: large ? 24 : 20)
            .background(soon ? Palette.attentionFill : Palette.chip, in: TicketShape(radius: large ? 6 : 5, notch: large ? 4.5 : 3.5))
    }
}

// MARK: Relay line

// Between two stations: solid brand where a switch can happen, dashed amber where it cannot right now,
// dashed grey where a side does not take part.
struct RelayLine: View {
    enum Style { case open, blocked, idle }
    let style: Style
    var thickness: CGFloat = 2
    var arrow = true

    var body: some View {
        HStack(spacing: 0) {
            GeometryReader { geometry in
                Path { p in
                    p.move(to: CGPoint(x: 0, y: geometry.size.height / 2))
                    p.addLine(to: CGPoint(x: geometry.size.width, y: geometry.size.height / 2))
                }
                .stroke(color, style: StrokeStyle(lineWidth: thickness, lineCap: style == .open ? .round : .butt,
                                                  dash: style == .open ? [] : [thickness * 2.5, thickness * 2]))
            }
            .frame(height: thickness)
            if arrow && style != .idle {
                Icon(.chevronRight, size: 10, color: color, weight: 2.4).padding(.leading, -4)
            }
        }
        .accessibilityHidden(true)
    }

    private var color: Color {
        switch style {
        case .open: Palette.brand
        case .blocked: Palette.attentionDash
        case .idle: Palette.dash
        }
    }
}
