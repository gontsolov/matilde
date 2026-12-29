import SwiftUI
import AppKit

/// Warm spot colours for the editorial proof marks and small vignettes: the vermilion pen mark,
/// deep indigo, botanical moss and muted ochre. They are drawn by hand in a couple of strokes,
/// never used for controls or signals, and lift a touch in a dark appearance so they stay readable
/// on dark paper such as Sumi.
enum SpotColor: Equatable {
    case vermilion, indigo, moss, ochre

    var hex: UInt32 {
        switch self {
        case .vermilion: return 0xb9432c
        case .indigo: return 0x3b5578
        case .moss: return 0x48634a
        case .ochre: return 0xc28a3a
        }
    }

    var darkHex: UInt32 {
        switch self {
        case .vermilion: return 0xd9705a
        case .indigo: return 0x7d99bd
        case .moss: return 0x87a487
        case .ochre: return 0xd9a560
        }
    }

    private var name: String {
        switch self {
        case .vermilion: return "vermilion"
        case .indigo: return "indigo"
        case .moss: return "moss"
        case .ochre: return "ochre"
        }
    }

    var nsColor: NSColor {
        let spot = self
        return NSColor(name: NSColor.Name("Matilde.spot." + spot.name)) { appearance in
            let dark = appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
            return PaperColor(hex: dark ? spot.darkHex : spot.hex).nsColor
        }
    }

    var color: Color { Color(nsColor) }
}

/// The tiny proof marks scattered through the app: a hand-drawn asterisk, a moss leaf or a
/// little indigo ink swirl. Decorative only.
enum ProofMarkKind {
    case asterisk, leaf, swirl
}

struct ProofMarkView: View {
    var kind: ProofMarkKind
    var color: Color

    var body: some View {
        Group {
            switch kind {
            case .asterisk:
                AsteriskShape()
                    .stroke(color, style: StrokeStyle(lineWidth: lineWidth, lineCap: .round))
            case .leaf:
                ZStack {
                    LeafShape().fill(color.opacity(0.14))
                    LeafShape().stroke(color, style: StrokeStyle(lineWidth: lineWidth, lineCap: .round, lineJoin: .round))
                    LeafVeinShape().stroke(color.opacity(0.8), style: StrokeStyle(lineWidth: lineWidth * 0.8, lineCap: .round))
                }
            case .swirl:
                InkSwirlShape()
                    .stroke(color, style: StrokeStyle(lineWidth: lineWidth, lineCap: .round, lineJoin: .round))
            }
        }
        .accessibilityHidden(true)
    }

    private var lineWidth: CGFloat { 1.15 }
}

// MARK: - Vignettes

/// A small fountain-pen nib with a breathing tilde swash. Shown quietly on the welcome screen.
struct NibFlourishView: View {
    var color: Color = SpotColor.vermilion.color
    var swash: Color = SpotColor.ochre.color

    var body: some View {
        GeometryReader { geometry in
            let height = geometry.size.height
            let nibWidth = height * 0.56
            let line = max(0.9, height * 0.04)
            let hole = max(2.2, height * 0.088)
            HStack(alignment: .center, spacing: height * 0.16) {
                ZStack {
                    NibOutlineShape()
                        .fill(color.opacity(0.10))
                    NibOutlineShape()
                        .stroke(color, style: StrokeStyle(lineWidth: line, lineCap: .round, lineJoin: .round))
                    NibSlitShape()
                        .stroke(color, style: StrokeStyle(lineWidth: line, lineCap: .round))
                    Circle()
                        .fill(color)
                        .frame(width: hole, height: hole)
                        .offset(y: -height * 0.10)
                }
                .frame(width: nibWidth, height: height)
                TildeFlourishShape()
                    .stroke(swash, style: StrokeStyle(lineWidth: line, lineCap: .round, lineJoin: .round))
                    .frame(width: max(6, geometry.size.width - nibWidth - height * 0.16), height: height * 0.52)
            }
        }
        .accessibilityHidden(true)
    }
}

/// A folded paper slip with a couple of quiet ink lines and a moss dot: the mark for an empty
/// shelf of notes.
struct FoldedSlipView: View {
    var paper: Color = SpotColor.ochre.color
    var ink: Color = SpotColor.indigo.color
    var dot: Color = SpotColor.moss.color

    var body: some View {
        GeometryReader { geometry in
            let w = geometry.size.width
            let h = geometry.size.height
            let line = max(0.9, h * 0.032)
            ZStack(alignment: .topLeading) {
                FoldedSlipShape()
                    .fill(paper.opacity(0.10))
                FoldedSlipShape()
                    .stroke(paper, style: StrokeStyle(lineWidth: line, lineCap: .round, lineJoin: .round))
                SlipFoldShape()
                    .stroke(paper, style: StrokeStyle(lineWidth: line * 0.85, lineCap: .round, lineJoin: .round))
                SlipTextLinesShape()
                    .stroke(ink.opacity(0.7), style: StrokeStyle(lineWidth: line, lineCap: .round))
                Circle()
                    .fill(dot)
                    .frame(width: max(2.4, w * 0.075), height: max(2.4, w * 0.075))
                    .offset(x: w * 0.63, y: h * 0.71)
            }
        }
        .accessibilityHidden(true)
    }
}

// MARK: - Shapes

/// A fountain-pen nib: pointed at the bottom, shoulders high on either side and a narrow collar.
struct NibOutlineShape: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        func point(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            CGPoint(x: rect.minX + rect.width * x, y: rect.minY + rect.height * y)
        }
        path.move(to: point(0.5, 0.97))
        path.addCurve(to: point(0.86, 0.31), control1: point(0.65, 0.84), control2: point(0.86, 0.57))
        path.addQuadCurve(to: point(0.71, 0.09), control: point(0.86, 0.15))
        path.addLine(to: point(0.29, 0.09))
        path.addQuadCurve(to: point(0.14, 0.31), control: point(0.14, 0.15))
        path.addCurve(to: point(0.5, 0.97), control1: point(0.14, 0.57), control2: point(0.35, 0.84))
        path.closeSubpath()
        return path
    }
}

struct NibSlitShape: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        path.move(to: CGPoint(x: rect.minX + rect.width * 0.5, y: rect.minY + rect.height * 0.46))
        path.addLine(to: CGPoint(x: rect.minX + rect.width * 0.5, y: rect.minY + rect.height * 0.94))
        return path
    }
}

/// A hand-drawn tilde: one rising, wobbling stroke with a little lift at the end.
struct TildeFlourishShape: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        func point(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            CGPoint(x: rect.minX + rect.width * x, y: rect.minY + rect.height * y)
        }
        path.move(to: point(0.04, 0.7))
        path.addCurve(to: point(0.5, 0.46), control1: point(0.22, 0.16), control2: point(0.34, 0.84))
        path.addCurve(to: point(0.96, 0.3), control1: point(0.68, 0.06), control2: point(0.82, 0.62))
        return path
    }
}

/// A paper slip with a dog-eared top-right corner.
struct FoldedSlipShape: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        func point(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            CGPoint(x: rect.minX + rect.width * x, y: rect.minY + rect.height * y)
        }
        path.move(to: point(0.08, 0.10))
        path.addLine(to: point(0.68, 0.10))
        path.addLine(to: point(0.92, 0.34))
        path.addLine(to: point(0.92, 0.90))
        path.addLine(to: point(0.08, 0.90))
        path.closeSubpath()
        return path
    }
}

struct SlipFoldShape: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        func point(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            CGPoint(x: rect.minX + rect.width * x, y: rect.minY + rect.height * y)
        }
        path.move(to: point(0.68, 0.10))
        path.addLine(to: point(0.68, 0.34))
        path.addLine(to: point(0.92, 0.34))
        return path
    }
}

struct SlipTextLinesShape: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        func point(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            CGPoint(x: rect.minX + rect.width * x, y: rect.minY + rect.height * y)
        }
        for (y, end) in [(0.50 as CGFloat, 0.62 as CGFloat), (0.62, 0.76), (0.74, 0.48)] {
            path.move(to: point(0.22, y))
            path.addLine(to: point(end, y))
        }
        return path
    }
}

/// A small hand-drawn asterisk, slightly tilted so it never reads as a font glyph.
struct AsteriskShape: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        let center = CGPoint(x: rect.midX, y: rect.midY)
        let radius = min(rect.width, rect.height) * 0.42
        let tilt: CGFloat = 0.16
        for index in 0..<3 {
            let angle = CGFloat.pi / 3 * CGFloat(index) + tilt
            let dx = cos(angle) * radius
            let dy = sin(angle) * radius
            path.move(to: CGPoint(x: center.x - dx, y: center.y - dy))
            path.addLine(to: CGPoint(x: center.x + dx, y: center.y + dy))
        }
        return path
    }
}

struct LeafShape: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        func point(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            CGPoint(x: rect.minX + rect.width * x, y: rect.minY + rect.height * y)
        }
        path.move(to: point(0.16, 0.86))
        path.addCurve(to: point(0.86, 0.14), control1: point(0.16, 0.36), control2: point(0.42, 0.14))
        path.addCurve(to: point(0.16, 0.86), control1: point(0.86, 0.62), control2: point(0.58, 0.86))
        path.closeSubpath()
        return path
    }
}

struct LeafVeinShape: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        path.move(to: CGPoint(x: rect.minX + rect.width * 0.24, y: rect.minY + rect.height * 0.78))
        path.addLine(to: CGPoint(x: rect.minX + rect.width * 0.72, y: rect.minY + rect.height * 0.3))
        return path
    }
}

struct InkSwirlShape: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        func point(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            CGPoint(x: rect.minX + rect.width * x, y: rect.minY + rect.height * y)
        }
        path.move(to: point(0.14, 0.62))
        path.addCurve(to: point(0.62, 0.18), control1: point(0.22, 0.28), control2: point(0.46, 0.08))
        path.addCurve(to: point(0.86, 0.54), control1: point(0.8, 0.26), control2: point(0.94, 0.38))
        path.addCurve(to: point(0.46, 0.78), control1: point(0.8, 0.74), control2: point(0.6, 0.84))
        path.addCurve(to: point(0.3, 0.54), control1: point(0.36, 0.73), control2: point(0.24, 0.62))
        return path
    }
}
