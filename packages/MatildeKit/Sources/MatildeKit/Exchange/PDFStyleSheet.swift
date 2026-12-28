import Foundation

/// DATA-04: the PDF's type and spacing scale, kept in step with the editor's `Typography`
/// (apps/macos): headings on a 1.125 scale over the body size, and space between blocks in ems
/// of the body size, collapsing like margins. Platform-neutral so it can be tested anywhere.
public struct PDFStyleSheet: Equatable, Sendable {
    /// Body text size in points (print sizes run smaller than the screen's 17 pt).
    public var bodySize: Double = 11.5
    /// Extra space between the lines of one paragraph, in points.
    public var lineSpacing: Double = 5
    /// Indent per list level, in points.
    public var listIndent: Double = 20

    public init() {}

    static let ratio = 1.125
    private static let headingSteps: [Double] = [3, 2, 1, 0, 0, 0]

    public func headingSize(_ level: Int) -> Double {
        let step = Self.headingSteps[min(6, max(1, level)) - 1]
        return (bodySize * pow(Self.ratio, step) * 2).rounded() / 2
    }

    /// The note's title, one step above the largest heading.
    public var titleSize: Double { (bodySize * pow(Self.ratio, 5) * 2).rounded() / 2 }
    public var goalSize: Double { bodySize }
    public var codeSize: Double { (bodySize * 0.85 * 2).rounded() / 2 }
    public var footerSize: Double { 8.5 }

    /// Start of a list item's text at `level` (0 is the outermost list).
    public func indent(level: Int) -> Double { listIndent * Double(level + 1) }

    enum Kind: Equatable { case paragraph, heading(Int), list, quote, code, divider, image }

    struct Spacing { let before: Double; let after: Double; let within: Double? }

    static func kind(_ block: ExportBlock) -> Kind {
        switch block {
        case .heading(let level, _): return .heading(level)
        case .paragraph: return .paragraph
        case .listItem: return .list
        case .quote: return .quote
        case .code: return .code
        case .divider: return .divider
        case .image: return .image
        }
    }

    static func spacing(_ kind: Kind) -> Spacing {
        switch kind {
        case .heading(let level):
            switch level {
            case 1: return Spacing(before: 2.0, after: 0.6, within: nil)
            case 2: return Spacing(before: 1.6, after: 0.5, within: nil)
            case 3: return Spacing(before: 1.3, after: 0.4, within: nil)
            default: return Spacing(before: 1.1, after: 0.3, within: nil)
            }
        case .paragraph: return Spacing(before: 0, after: 0.85, within: 0.85)
        case .list: return Spacing(before: 0, after: 0.85, within: 0.3)
        case .quote: return Spacing(before: 0, after: 0.85, within: 0.15)
        case .code: return Spacing(before: 0, after: 0.85, within: 0)
        case .divider: return Spacing(before: 1.0, after: 1.0, within: nil)
        case .image: return Spacing(before: 0, after: 0.85, within: nil)
        }
    }

    /// Space between two adjacent blocks, in points.
    public func gap(after previous: ExportBlock, before next: ExportBlock) -> Double {
        let a = Self.kind(previous), b = Self.kind(next)
        let above = Self.spacing(a), below = Self.spacing(b)
        if a == b, let within = above.within { return (within * bodySize).rounded() }
        return (max(above.after, below.before) * bodySize).rounded()
    }

    /// Space above the first block of the writing (after the title or goal), in points.
    public func gapAfterHeader() -> Double { (1.4 * bodySize).rounded() }
}
