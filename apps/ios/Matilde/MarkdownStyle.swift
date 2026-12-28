import Foundation
import UIKit
import CoreText
import MatildeKit

/// IOS-05: how the editor dresses Markdown, close to the Mac editor (apps/macos
/// MarkdownEditor.swift) but simpler: the Markdown stays visible and editable; syntax marks are
/// faded rather than hidden, except a heading's `#` marks, which are hidden once the heading has
/// text, and a nested list item's indentation, which is shown as an indent by depth instead
/// (EDIT-31; the stored Markdown keeps both). Headings use Newsreader at the Mac's sizes, emphasis is
/// bold or italic, code is monospaced and quotes are indented.
///
/// `spans(in:)` is pure so tests can check it; `apply(to:)` turns spans into attributes.
enum MarkdownStyle {
    enum Kind: Equatable {
        case heading(Int)
        case bold
        case italic
        case code
        case quote
        case listMarker
        /// A list item's line: indented by its nesting depth, wrapped lines aligned after `marker`.
        case listItem(depth: Int, marker: String)
        case link
        /// Syntax characters (`**`, `` ` ``, `>`, link brackets): drawn faded.
        case mark
        /// A heading's `#` marks and their space once the heading has text: drawn at no width and
        /// in no colour, so the heading starts at the margin. The characters stay in the text.
        case hiddenMark
    }

    struct Span: Equatable {
        let kind: Kind
        let range: NSRange
    }

    static let textSize: CGFloat = 20

    /// Heading sizes on the Mac's modular scale (Typography.headingSize), for the body size (20 pt on iPhone, a point above the Mac's 19).
    static func headingSize(level: Int) -> CGFloat {
        let steps: [CGFloat] = [3, 2, 1, 0, 0, 0]
        let ratio: CGFloat = 1.125
        let step = steps[min(6, max(1, level)) - 1]
        return (textSize * pow(ratio, step) * 2).rounded() / 2
    }

    /// The spans of the whole text or, with a `window` of whole lines, of those lines only
    /// (PERF-01): the same spans the whole text has there.
    static func spans(in text: String, window: NSRange? = nil) -> [Span] {
        let source = text as NSString
        let full = NSRange(location: 0, length: source.length)
        let window = window.map { NSIntersectionRange($0, full) } ?? full
        let isFull = window == full
        var spans: [Span] = []
        var code: [NSRange] = []
        var fenced = !isFull && isFenced(source, before: window.location)
        let depths = isFull ? MarkdownEditing.listDepths(in: text)
            : MarkdownRestyle.listDepths(in: source, range: window, fences: MarkdownFenceIndex(source))
        // The window's own lines, enumerated in a copy of the window so no line outside it is visited.
        let lines = isFull ? source : source.substring(with: window) as NSString
        lines.enumerateSubstrings(in: NSRange(location: 0, length: lines.length), options: [.byLines, .substringNotRequired]) { _, local, _, _ in
            let lineRange = NSRange(location: local.location + window.location, length: local.length)
            let line = source.substring(with: lineRange)
            let offset = lineRange.location
            if line.hasPrefix("```") {
                fenced.toggle()
                spans.append(Span(kind: .mark, range: lineRange)); code.append(lineRange)
                return
            }
            if fenced {
                spans.append(Span(kind: .code, range: lineRange)); code.append(lineRange)
                return
            }
            if let match = first("^(#{1,6}) ", in: line) {
                spans.append(Span(kind: .heading(match.range(at: 1).length), range: lineRange))
                let marker = NSRange(location: offset, length: match.range.length)
                // "## " alone shows its marks, so a new heading can be seen while it is empty.
                let empty = (line as NSString).substring(from: match.range.length).trimmingCharacters(in: .whitespaces).isEmpty
                spans.append(Span(kind: empty ? .mark : .hiddenMark, range: marker))
            } else if let match = first("^> ?", in: line) {
                spans.append(Span(kind: .quote, range: lineRange))
                spans.append(Span(kind: .mark, range: NSRange(location: offset, length: match.range.length)))
            } else if let match = first("^([ \\t]*)(?:[-*+] \\[[ xX]\\]|[-*+]|[0-9]+[.)]) ", in: line) {
                // Nesting is shown by depth, so the raw indentation is hidden like heading marks.
                let indent = match.range(at: 1).length
                if indent > 0 { spans.append(Span(kind: .hiddenMark, range: NSRange(location: offset, length: indent))) }
                let marker = NSRange(location: offset + indent, length: match.range.length - indent)
                spans.append(Span(kind: .listMarker, range: marker))
                spans.append(Span(kind: .listItem(depth: depths[offset] ?? 0, marker: source.substring(with: marker)), range: lineRange))
            }
        }
        for match in matches("`([^`\\n]+)`", in: text, range: window) where !intersects(match.range, code) {
            spans.append(Span(kind: .code, range: match.range(at: 1)))
            spans.append(Span(kind: .mark, range: NSRange(location: match.range.location, length: 1)))
            spans.append(Span(kind: .mark, range: NSRange(location: NSMaxRange(match.range) - 1, length: 1)))
            code.append(match.range)
        }
        for (pattern, kind, marker) in [
            ("(?<![\\\\*])\\*\\*([^*\\n]+)\\*\\*", Kind.bold, 2),
            ("(?<![\\\\_])__([^_\\n]+)__", .bold, 2),
            ("(?<![\\\\*])\\*([^*\\n]+)\\*(?!\\*)", .italic, 1),
            ("(?<![\\w\\\\_])_([^_\\n]+)_(?!\\w)", .italic, 1)
        ] {
            for match in matches(pattern, in: text, range: window) where !intersects(match.range, code) {
                // `**bold**` also matches the italic pattern's inner stars; skip those.
                if kind == .italic, spans.contains(where: { $0.kind == .bold && NSIntersectionRange($0.range, match.range).length > 0 }) { continue }
                spans.append(Span(kind: kind, range: match.range(at: 1)))
                spans.append(Span(kind: .mark, range: NSRange(location: match.range.location, length: marker)))
                spans.append(Span(kind: .mark, range: NSRange(location: NSMaxRange(match.range) - marker, length: marker)))
            }
        }
        for match in matches("\\[([^\\]\\n]+)\\]\\(([^)\\s]+)\\)", in: text, range: window) where !intersects(match.range, code) {
            let label = match.range(at: 1)
            spans.append(Span(kind: .link, range: label))
            spans.append(Span(kind: .mark, range: NSRange(location: match.range.location, length: 1)))
            spans.append(Span(kind: .mark, range: NSRange(location: NSMaxRange(label), length: NSMaxRange(match.range) - NSMaxRange(label))))
        }
        return spans
    }

    // MARK: Attributes

    /// Newsreader is a variable font: weight and optical size are set on its axes, as on the Mac
    /// (Paper.body), then scaled with Dynamic Type.
    static func bodyFont(_ size: CGFloat = textSize, bold: Bool = false, italic: Bool = false) -> UIFont {
        guard let base = UIFont(name: italic ? Paper.italicFace : Paper.regularFace, size: size) else {
            return UIFontMetrics(forTextStyle: .body).scaledFont(for: .systemFont(ofSize: size, weight: bold ? .semibold : .regular))
        }
        let axes: [NSNumber: NSNumber] = [
            NSNumber(value: 0x77676874): NSNumber(value: bold ? 600 : 400),   // wght
            NSNumber(value: 0x6F70737A): NSNumber(value: Double(size))      // opsz
        ]
        let descriptor = base.fontDescriptor.addingAttributes([UIFontDescriptor.AttributeName(rawValue: kCTFontVariationAttribute as String): axes])
        return UIFontMetrics(forTextStyle: .body).scaledFont(for: UIFont(descriptor: descriptor, size: size))
    }

    static func isBold(_ font: UIFont) -> Bool {
        let key = UIFontDescriptor.AttributeName(rawValue: kCTFontVariationAttribute as String)
        let axes = font.fontDescriptor.fontAttributes[key] as? [NSNumber: NSNumber]
        return (axes?[NSNumber(value: 0x77676874)]?.doubleValue ?? 400) >= 600 || font.fontDescriptor.symbolicTraits.contains(.traitBold)
    }

    static func baseAttributes() -> [NSAttributedString.Key: Any] {
        let paragraph = NSMutableParagraphStyle()
        paragraph.lineSpacing = 6
        paragraph.paragraphSpacing = 8
        return [.font: bodyFont(), .foregroundColor: UIColor(Paper.ink), .paragraphStyle: paragraph]
    }

    /// Restyles all of `storage`, or only the whole lines in `window` and their line breaks
    /// (PERF-01; returned). Only attributes change, never characters, so undo and the
    /// selection are untouched.
    @discardableResult
    static func apply(to storage: NSTextStorage, window: NSRange? = nil) -> NSRange {
        let length = storage.length
        let styled = window.map { NSRange(location: $0.location, length: min(NSMaxRange($0) + 1, length) - $0.location) }
            ?? NSRange(location: 0, length: length)
        storage.beginEditing()
        storage.setAttributes(baseAttributes(), range: styled)
        let muted = UIColor(Paper.muted)
        for span in spans(in: storage.string, window: window) where NSMaxRange(span.range) <= storage.length {
            switch span.kind {
            case .heading(let level):
                storage.addAttribute(.font, value: bodyFont(headingSize(level: level), bold: true), range: span.range)
            case .bold, .italic:
                storage.enumerateAttribute(.font, in: span.range) { value, range, _ in
                    let font = value as? UIFont ?? bodyFont()
                    let bold = span.kind == .bold || isBold(font)
                    let italic = span.kind == .italic || font.fontDescriptor.symbolicTraits.contains(.traitItalic) || font.fontName.contains("Italic")
                    // Scaled fonts are rebuilt from the unscaled size so Dynamic Type isn't applied twice.
                    let size = UIFontMetrics(forTextStyle: .body).scaledValue(for: 1) > 0 ? font.pointSize / UIFontMetrics(forTextStyle: .body).scaledValue(for: 1) : font.pointSize
                    storage.addAttribute(.font, value: bodyFont(size, bold: bold, italic: italic), range: range)
                }
            case .code:
                storage.addAttribute(.font, value: UIFontMetrics(forTextStyle: .body).scaledFont(for: .monospacedSystemFont(ofSize: 15, weight: .regular)), range: span.range)
            case .quote:
                let paragraph = NSMutableParagraphStyle()
                paragraph.lineSpacing = 6; paragraph.paragraphSpacing = 8
                paragraph.firstLineHeadIndent = 14; paragraph.headIndent = 14
                storage.addAttributes([.paragraphStyle: paragraph, .foregroundColor: muted], range: span.range)
            case .listMarker:
                storage.addAttribute(.foregroundColor, value: muted, range: span.range)
            case .listItem(let depth, let marker):
                let paragraph = NSMutableParagraphStyle()
                paragraph.lineSpacing = 6; paragraph.paragraphSpacing = 8
                paragraph.firstLineHeadIndent = CGFloat(depth) * listIndent
                paragraph.headIndent = paragraph.firstLineHeadIndent + (marker as NSString).size(withAttributes: [.font: bodyFont()]).width
                storage.addAttribute(.paragraphStyle, value: paragraph, range: span.range)
            case .link:
                storage.addAttributes([.foregroundColor: UIColor(Paper.accent), .underlineStyle: NSUnderlineStyle.single.rawValue], range: span.range)
            case .mark:
                storage.addAttribute(.foregroundColor, value: muted.withAlphaComponent(0.55), range: span.range)
            case .hiddenMark:
                storage.addAttributes([.font: hiddenFont, .foregroundColor: UIColor.clear], range: span.range)
            }
        }
        storage.endEditing()
        return styled
    }

    /// How far each nesting level of a list is indented.
    static let listIndent: CGFloat = 24

    /// Small enough that hidden heading marks take no visible room or line height.
    private static let hiddenFont = UIFont.systemFont(ofSize: 0.01)

    /// The hidden heading marks (`## ` before a heading's text) on the line containing
    /// `location`, or nil when that line has none (no heading, or a heading with no text yet).
    /// Backspace at the end of this range removes it, and the caret is kept out of it.
    static func hiddenHeadingMarker(in text: String, at location: Int) -> NSRange? {
        let source = text as NSString
        guard location >= 0, location <= source.length else { return nil }
        var start = 0, end = 0, contentsEnd = 0
        source.getLineStart(&start, end: &end, contentsEnd: &contentsEnd, for: NSRange(location: location, length: 0))
        // A caret after a final newline sits on a new empty line, not the one before it.
        if location == source.length, location > 0, contentsEnd < location { return nil }
        let line = NSRange(location: start, length: contentsEnd - start)
        guard let match = first("^(#{1,6}) ", in: source.substring(with: line)) else { return nil }
        let marker = NSRange(location: start, length: match.range.length)
        let rest = source.substring(with: NSRange(location: NSMaxRange(marker), length: NSMaxRange(line) - NSMaxRange(marker)))
        guard !rest.trimmingCharacters(in: .whitespaces).isEmpty, !isFenced(source, before: start) else { return nil }
        return marker
    }

    /// The hidden indentation of a list item on the line containing `location`, or nil.
    static func hiddenListIndent(in text: String, at location: Int) -> NSRange? {
        let source = text as NSString
        guard location >= 0, location <= source.length else { return nil }
        var start = 0, end = 0, contentsEnd = 0
        source.getLineStart(&start, end: &end, contentsEnd: &contentsEnd, for: NSRange(location: location, length: 0))
        if location == source.length, location > 0, contentsEnd < location { return nil }
        let line = source.substring(with: NSRange(location: start, length: contentsEnd - start))
        guard let match = first("^([ \\t]+)(?:[-*+]|[0-9]+[.)]) ", in: line), !isFenced(source, before: start) else { return nil }
        return NSRange(location: start, length: match.range(at: 1).length)
    }

    /// Hidden marks at the start of the line containing `location` (a heading's `#` marks or a
    /// nested item's indentation), which the caret is kept out of.
    static func hiddenLineStart(in text: String, at location: Int) -> NSRange? {
        hiddenHeadingMarker(in: text, at: location) ?? hiddenListIndent(in: text, at: location)
    }

    /// Whether `location` falls inside a fenced code block (an odd number of ``` lines before it).
    /// Finds the fences directly instead of splitting the text into lines (PERF-01).
    private static func isFenced(_ source: NSString, before location: Int) -> Bool {
        fenceLines(in: source, before: location).count % 2 == 1
    }

    /// Starts of the lines beginning with ``` before `location` (the whole text by default):
    /// the fence lines of this editor's rule.
    static func fenceLines(in source: NSString, before location: Int? = nil) -> [Int] {
        let end = min(location ?? source.length, source.length)
        var lines: [Int] = []
        var search = NSRange(location: 0, length: end)
        while search.length > 0 {
            let found = source.range(of: "```", options: .literal, range: search)
            guard found.location != NSNotFound else { break }
            if found.location == 0 || isLineBreak(source.character(at: found.location - 1)) { lines.append(found.location) }
            search = NSRange(location: found.location + 3, length: end - found.location - 3)
        }
        return lines
    }

    /// The characters `CharacterSet.newlines` holds.
    static func isLineBreak(_ unit: unichar) -> Bool {
        (0x0A...0x0D).contains(unit) || unit == 0x85 || unit == 0x2028 || unit == 0x2029
    }

    // MARK: Helpers

    private static func intersects(_ range: NSRange, _ ranges: [NSRange]) -> Bool {
        ranges.contains { NSIntersectionRange($0, range).length > 0 }
    }
    private static func first(_ pattern: String, in string: String) -> NSTextCheckingResult? {
        regex(pattern)?.firstMatch(in: string, range: NSRange(location: 0, length: (string as NSString).length))
    }
    private static func matches(_ pattern: String, in string: String, range: NSRange) -> [NSTextCheckingResult] {
        regex(pattern)?.matches(in: string, range: range) ?? []
    }

    /// Compiled once per pattern (PERF-01), not for every line on every keystroke.
    nonisolated(unsafe) private static var compiled: [String: NSRegularExpression] = [:]
    private static let compiledLock = NSLock()
    private static func regex(_ pattern: String) -> NSRegularExpression? {
        compiledLock.lock()
        defer { compiledLock.unlock() }
        if let cached = compiled[pattern] { return cached }
        guard let expression = try? NSRegularExpression(pattern: pattern) else { return nil }
        compiled[pattern] = expression
        return expression
    }
}
