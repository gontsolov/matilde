import XCTest
@testable import MatildeKit

/// PERF-01: the editors restyle only the lines an edit can change. These tests check the
/// incremental pieces against whole-text computations on random documents and edits.
final class MarkdownRestyleTests: XCTestCase {
    static let lineKinds = [
        "", "", "", "plain words here", "another line", "  indented continuation", "\tcontinued with a tab",
        "- item", "  - nested item", "    - deeper", "\t- tab nested", "1. first", "   2) second", "- [ ] task", "- [x] done",
        "> quote", "> - quoted item", ">   - quoted nested", "> > deep quote", "# Heading", "### Small heading",
        "```", "```swift", "~~~", "  ```", "\u{00A0}~~~", "``x", "`code` and **bold**", "---", "![Image](a.png)",
        "emoji 👩🏽‍💻 here", "e\u{301}clair", "   ", "\t"
    ]

    static func randomDocument(_ generator: inout EditorPerformanceTests.SeededGenerator, lines: Int) -> String {
        (0..<lines).map { _ in lineKinds[Int(generator.next() % UInt64(lineKinds.count))] }.joined(separator: "\n")
    }

    static let insertions = ["a", " ", "\n", "\n\n", "```", "\n```\n", "~~~\n", "- ", "  ", "\t", "> ", "# ", "x\ny", "👩🏽‍💻", "\u{301}", ""]

    /// The listDepths implementation before PERF-01, kept as the reference.
    static func referenceListDepths(_ text: String) -> [Int: Int] {
        let source = text as NSString
        var ranges: [NSRange] = []
        var start = 0
        for index in 0..<source.length where source.character(at: index) == 10 {
            ranges.append(NSRange(location: start, length: index - start)); start = index + 1
        }
        ranges.append(NSRange(location: start, length: source.length - start))
        var code: [Bool] = []
        var fence: String?
        for range in ranges {
            let trimmed = source.substring(with: range).trimmingCharacters(in: .whitespaces)
            if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") {
                let marker = String(trimmed.prefix(3))
                if fence == nil { fence = marker } else if fence == marker { fence = nil }
                code.append(true)
            } else { code.append(fence != nil) }
        }
        var depths: [Int: Int] = [:]
        var stack: [Int] = []
        var quote: String?
        for index in ranges.indices {
            guard !code[index] else { stack = []; continue }
            let text = source.substring(with: ranges[index])
            let prefix = MarkdownLinePrefix.parse(text)
            if prefix.isListItem {
                if prefix.quote != quote { stack = []; quote = prefix.quote }
                while let top = stack.last, top >= prefix.indentColumns { stack.removeLast() }
                depths[ranges[index].location] = stack.count
                stack.append(prefix.indentColumns)
            } else if !text.trimmingCharacters(in: .whitespaces).isEmpty {
                let rest = text.dropFirst(prefix.quote.count)
                if !(rest.first == " " || rest.first == "\t") { stack = [] }
            }
        }
        return depths
    }

    /// The Character-based diff before PERF-01, kept as the reference.
    static func referenceBetween(_ old: String, _ new: String) -> WritingEdit {
        let before = Array(old), after = Array(new)
        var prefix = 0
        while prefix < min(before.count, after.count), before[prefix] == after[prefix] { prefix += 1 }
        var suffix = 0
        while suffix < min(before.count, after.count) - prefix,
              before[before.count - suffix - 1] == after[after.count - suffix - 1] { suffix += 1 }
        return WritingEdit(range: NSRange(location: String(before.prefix(prefix)).utf16.count,
                                          length: String(before[prefix..<(before.count - suffix)]).utf16.count),
                           insertedLength: String(after[prefix..<(after.count - suffix)]).utf16.count)
    }

    struct Edit { var range: NSRange; var replacement: String }

    static func randomEdit(_ text: String, _ generator: inout EditorPerformanceTests.SeededGenerator) -> Edit {
        let source = text as NSString
        var location = Int(generator.next() % UInt64(source.length + 1))
        location = location < source.length ? source.rangeOfComposedCharacterSequence(at: location).location : location
        var end = min(source.length, location + Int(generator.next() % 12))
        if generator.next() % 2 == 0 { end = location }
        end = end < source.length ? source.rangeOfComposedCharacterSequence(at: end).location : end
        let replacement = insertions[Int(generator.next() % UInt64(insertions.count))]
        return Edit(range: NSRange(location: location, length: max(0, end - location)), replacement: replacement)
    }

    /// Everything the Mac styler reads to style one line: its text, whether it is code or a
    /// fence, its list depth, and for its paragraph spacing the next non-blank line and the
    /// blank lines before it.
    static func signatures(_ text: String) -> [Int: String] {
        let source = text as NSString
        let fences = MarkdownFenceIndex(source)
        let depths = MarkdownEditing.listDepths(in: text)
        var lines: [(start: Int, text: String, code: Bool)] = []
        var start = 0
        // Split on the newline unit itself: Foundation doesn't match a newline that a combining
        // mark follows, while the editor always ends the line there.
        let units = text.utf16.split(separator: 10, omittingEmptySubsequences: false)
        for line in units.map({ String(decoding: $0, as: UTF16.self) }) {
            lines.append((start, line, fences.isCode(lineStart: start)))
            start += (line as NSString).length + 1
        }
        func blank(_ index: Int) -> Bool { !lines[index].code && lines[index].text.trimmingCharacters(in: .whitespaces).isEmpty }
        var result: [Int: String] = [:]
        for index in lines.indices {
            var signature = "\(lines[index].text)|\(lines[index].code)|\(fences.isFenceLine(lines[index].start))|\(String(describing: fences.openFence(atLineStart: lines[index].start)))|\(String(describing: depths[lines[index].start]))"
            if !blank(index) {
                var next = index + 1
                while next < lines.count, blank(next) { next += 1 }
                signature += next < lines.count ? "|next:\(lines[next].text)|\(lines[next].code)|\(next - index)" : "|last"
            }
            result[lines[index].start] = signature
        }
        return result
    }

    func testListDepthsMatchTheReference() {
        var generator = EditorPerformanceTests.SeededGenerator(seed: 11)
        for _ in 0..<300 {
            let text = Self.randomDocument(&generator, lines: 40)
            XCTAssertEqual(MarkdownEditing.listDepths(in: text), Self.referenceListDepths(text), text)
        }
        let large = EditorPerformanceTests.document(words: 5_000)
        XCTAssertEqual(MarkdownEditing.listDepths(in: large), Self.referenceListDepths(large))
    }

    func testFenceIndexMatchesTheLineRules() {
        var generator = EditorPerformanceTests.SeededGenerator(seed: 12)
        for _ in 0..<300 {
            let text = Self.randomDocument(&generator, lines: 40)
            let lines = MarkdownLines(text)
            let fences = MarkdownFenceIndex(text as NSString)
            for index in 0..<lines.count {
                XCTAssertEqual(fences.isCode(lineStart: lines.ranges[index].location), lines.code[index], text)
            }
        }
    }

    func testWindowedListDepthsMatchTheWholeText() {
        var generator = EditorPerformanceTests.SeededGenerator(seed: 13)
        for _ in 0..<300 {
            let text = Self.randomDocument(&generator, lines: 40)
            let source = text as NSString
            let fences = MarkdownFenceIndex(source)
            let full = MarkdownEditing.listDepths(in: text)
            let a = Int(generator.next() % UInt64(source.length + 1)), b = Int(generator.next() % UInt64(source.length + 1))
            let range = NSRange(location: min(a, b), length: abs(a - b))
            let windowed = MarkdownRestyle.listDepths(in: source, range: range, fences: fences)
            var lineStart = range.location
            while lineStart > 0, source.character(at: lineStart - 1) != 10 { lineStart -= 1 }
            let expected = full.filter { $0.key >= lineStart && $0.key <= NSMaxRange(range) }
            XCTAssertEqual(windowed, expected, text)
        }
    }

    /// Lines outside the restyle window read exactly what they read before the edit, so their
    /// styling cannot have changed.
    func testRestyleWindowCoversEveryLineAnEditCanChange() {
        var generator = EditorPerformanceTests.SeededGenerator(seed: 14)
        for _ in 0..<1_500 {
            let old = Self.randomDocument(&generator, lines: 30)
            let edit = Self.randomEdit(old, &generator)
            let new = (old as NSString).replacingCharacters(in: edit.range, with: edit.replacement)
            let delta = (new as NSString).length - (old as NSString).length
            let edited = NSRange(location: edit.range.location, length: (edit.replacement as NSString).length)
            let before = MarkdownFenceIndex(old as NSString), after = MarkdownFenceIndex(new as NSString)
            let changed = !after.matches(before, edited: edited, changeInLength: delta)
            let window = MarkdownRestyle.window(in: new as NSString, edited: edited, fences: after, fencesChanged: changed)
            let oldLines = Self.signatures(old), newLines = Self.signatures(new)
            for (start, signature) in newLines where start < window.location || start > NSMaxRange(window) {
                let previous = start < window.location ? start : start - delta
                XCTAssertEqual(oldLines[previous], signature,
                               "line at \(start) outside \(window) changed; edit \(edit.range) \(edit.replacement.debugDescription)\n\(old.debugDescription)")
            }
        }
    }

    func testFenceChangesAreNoticed() {
        let old = "a\n```\ncode\n```\nb"
        let index = MarkdownFenceIndex(old as NSString)
        func after(_ range: NSRange, _ replacement: String) -> Bool {
            let new = (old as NSString).replacingCharacters(in: range, with: replacement)
            return MarkdownFenceIndex(new as NSString).matches(index, edited: NSRange(location: range.location, length: (replacement as NSString).length),
                                                               changeInLength: (replacement as NSString).length - range.length)
        }
        XCTAssertTrue(after(NSRange(location: 0, length: 0), "word "))
        XCTAssertTrue(after(NSRange(location: 7, length: 0), "more "))
        XCTAssertTrue(after(NSRange(location: 2, length: 0), "\n"))
        XCTAssertFalse(after(NSRange(location: 2, length: 0), "x"))
        XCTAssertFalse(after(NSRange(location: 4, length: 1), ""))
        XCTAssertFalse(after(NSRange(location: 15, length: 0), "~~~\n"))
    }

    func testPendingEditsUnion() {
        // Typing "ab" at 5, then a correction replacing 2...3 with "xyz".
        var pending = MarkdownRestyle.union(nil, with: NSRange(location: 5, length: 2), changeInLength: 2)
        XCTAssertEqual(pending, NSRange(location: 5, length: 2))
        pending = MarkdownRestyle.union(pending, with: NSRange(location: 2, length: 3), changeInLength: 2)
        XCTAssertEqual(pending, NSRange(location: 2, length: 7))
        // A later deletion after the pending range.
        pending = MarkdownRestyle.union(pending, with: NSRange(location: 20, length: 0), changeInLength: -4)
        XCTAssertEqual(pending, NSRange(location: 2, length: 18))
    }

    func testFastDiffMatchesTheCharacterDiff() {
        var generator = EditorPerformanceTests.SeededGenerator(seed: 15)
        for _ in 0..<2_000 {
            let old = Self.randomDocument(&generator, lines: 6)
            let edit = Self.randomEdit(old, &generator)
            let new = (old as NSString).replacingCharacters(in: edit.range, with: edit.replacement)
            let fast = WritingEdit.between(old, new), reference = Self.referenceBetween(old, new)
            XCTAssertEqual(fast.range, reference.range, "\(old.debugDescription) → \(new.debugDescription)")
            XCTAssertEqual(fast.insertedLength, reference.insertedLength, "\(old.debugDescription) → \(new.debugDescription)")
        }
        let cases: [(String, String)] = [("", "a"), ("a", ""), ("ab", "ab"), ("aa", "aaa"), ("ab", "a\u{301}b"),
                                         ("👍", "👍🏽"), ("x👍y", "x👎y"), ("e\u{301}", "e"), ("🇩🇪", "🇩🇪🇫🇷")]
        for (old, new) in cases {
            XCTAssertEqual(WritingEdit.between(old, new).range, Self.referenceBetween(old, new).range, "\(old) → \(new)")
            XCTAssertEqual(WritingEdit.between(old, new).insertedLength, Self.referenceBetween(old, new).insertedLength, "\(old) → \(new)")
        }
    }

    func testChangedRangeFindsTheEdit() {
        func reference(_ old: NSString, _ new: NSString) -> (NSRange, Int)? {
            guard !old.isEqual(to: new as String) else { return nil }
            var prefix = 0
            while prefix < min(old.length, new.length), old.character(at: prefix) == new.character(at: prefix) { prefix += 1 }
            var suffix = 0
            while suffix < min(old.length, new.length) - prefix,
                  old.character(at: old.length - 1 - suffix) == new.character(at: new.length - 1 - suffix) { suffix += 1 }
            return (NSRange(location: prefix, length: new.length - suffix - prefix), new.length - old.length)
        }
        var generator = EditorPerformanceTests.SeededGenerator(seed: 23)
        // Long enough to cross the scan's chunks.
        for lines in [3, 400] {
            for _ in 0..<300 {
                let old = Self.randomDocument(&generator, lines: lines) as NSString
                let edit = Self.randomEdit(old as String, &generator)
                let new = old.replacingCharacters(in: edit.range, with: edit.replacement) as NSString
                let fast = MarkdownRestyle.changedRange(from: old, to: new), expected = reference(old, new)
                XCTAssertEqual(fast?.range, expected?.0)
                XCTAssertEqual(fast?.changeInLength, expected?.1)
                if let fast {
                    // Replacing the changed range of the old text with it gives the new text.
                    let oldRange = NSRange(location: fast.range.location, length: fast.range.length - fast.changeInLength)
                    XCTAssertEqual(old.replacingCharacters(in: oldRange, with: new.substring(with: fast.range)), new as String)
                }
            }
        }
        XCTAssertNil(MarkdownRestyle.changedRange(from: "", to: ""))
        XCTAssertEqual(MarkdownRestyle.changedRange(from: "", to: "a")?.range, NSRange(location: 0, length: 1))
        XCTAssertEqual(MarkdownRestyle.changedRange(from: "aaa", to: "aa")?.range, NSRange(location: 2, length: 0))
    }

    func testTypingRulesSkipOrdinaryKeys() {
        let text = "- [ ] task\n[ ]"
        for key in ["a", "Z", "1", "-", "#", ">", "é", "👍"] {
            XCTAssertNil(MarkdownEditing.insertText(key, in: text, selection: NSRange(location: 3, length: 0), options: .concealed))
        }
        XCTAssertNil(MarkdownEditing.insertText(" ", in: text, selection: NSRange(location: 2, length: 0), options: .concealed))
        XCTAssertNotNil(MarkdownEditing.insertText(" ", in: text, selection: NSRange(location: 14, length: 0), options: .concealed))
    }
}
