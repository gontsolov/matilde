import XCTest
import MatildeKit

/// PERF-01: typing latency on large notes. These tests build a long generated document (no
/// real writing) and time the work the editors do on every keystroke. The thresholds are
/// deliberately generous (debug builds, shared CI machines); they catch a return to
/// whole-document work per keystroke, not small slowdowns. Timings are printed so a run on
/// a Mac can be compared with the numbers in the pull request.
final class EditorPerformanceTests: XCTestCase {
    /// About `words` words of mixed Markdown: paragraphs, headings, nested lists, tasks,
    /// quotes, fenced code, links and inline styles. Deterministic.
    static func document(words: Int) -> String {
        var generator = SeededGenerator(seed: 7)
        let vocabulary = ["quiet", "paper", "morning", "river", "letter", "garden", "window", "stone",
                          "harbour", "lamp", "winter", "orchard", "thread", "silver", "meadow", "page"]
        func sentence(_ count: Int) -> String {
            (0..<count).map { _ in vocabulary[Int(generator.next() % UInt64(vocabulary.count))] }.joined(separator: " ")
        }
        var blocks: [String] = []
        var written = 0
        var section = 0
        while written < words {
            switch section % 9 {
            case 0: blocks.append("## " + sentence(4)); written += 4
            case 1, 4, 7:
                blocks.append(sentence(40) + " **" + sentence(2) + "** and *" + sentence(2) + "* with `code` and [a link](https://matilde.page)."); written += 50
            case 2:
                blocks.append(["- " + sentence(6), "  - " + sentence(5), "    - " + sentence(4), "- " + sentence(6),
                               "1. " + sentence(5), "2. " + sentence(5), "- [ ] " + sentence(3), "- [x] " + sentence(3)].joined(separator: "\n"))
                written += 37
            case 3: blocks.append("> " + sentence(20) + "\n> " + sentence(12)); written += 32
            case 5: blocks.append("```\nlet value = \"" + sentence(5) + "\"\n```"); written += 6
            case 6: blocks.append("---"); written += 1
            default: blocks.append(sentence(25) + " https://example.com/" + sentence(1) + " " + sentence(10)); written += 36
            }
            section += 1
        }
        return blocks.joined(separator: "\n\n")
    }

    struct SeededGenerator: RandomNumberGenerator {
        var state: UInt64
        init(seed: UInt64) { state = seed }
        mutating func next() -> UInt64 {
            state = state &* 6364136223846793005 &+ 1442695040888963407
            return state >> 17
        }
    }

    /// Median seconds per call over `runs` runs.
    func measureMedian(_ label: String, runs: Int = 5, _ body: () -> Void) -> Double {
        var samples: [Double] = []
        for _ in 0..<runs {
            let start = DispatchTime.now().uptimeNanoseconds
            body()
            samples.append(Double(DispatchTime.now().uptimeNanoseconds - start) / 1e9)
        }
        let median = samples.sorted()[samples.count / 2]
        print(String(format: "PERF-01 %@: %.3f ms", label, median * 1000))
        return median
    }

    lazy var large = Self.document(words: 50_000)

    func testTypingAPlainLetterIsCheap() {
        let text = large
        let caret = (text as NSString).length / 2
        let time = measureMedian("insertText letter, 50k words") {
            _ = MarkdownEditing.insertText("e", in: text, selection: NSRange(location: caret, length: 0), options: .concealed)
        }
        XCTAssertLessThan(time, 0.05)
    }

    func testTypingASpaceIsCheap() {
        let text = large
        let caret = (text as NSString).length / 2
        let time = measureMedian("insertText space, 50k words") {
            _ = MarkdownEditing.insertText(" ", in: text, selection: NSRange(location: caret, length: 0), options: .concealed)
        }
        XCTAssertLessThan(time, 0.25)
    }

    func testBackspaceOnALargeNote() {
        let text = large
        let caret = (text as NSString).length / 2
        let time = measureMedian("deleteBackward, 50k words") {
            _ = MarkdownEditing.deleteBackward(in: text, selection: NSRange(location: caret, length: 0), options: .concealed)
        }
        XCTAssertLessThan(time, 0.5)
    }

    func testFullListDepths() {
        let text = large
        let time = measureMedian("listDepths full, 50k words") { _ = MarkdownEditing.listDepths(in: text) }
        XCTAssertLessThan(time, 2.0)
    }

    func testWritingEditDiff() {
        let old = large
        let source = old as NSString
        let new = source.replacingCharacters(in: NSRange(location: source.length / 2, length: 0), with: "e")
        let time = measureMedian("WritingEdit.between, 50k words") { _ = WritingEdit.between(old, new) }
        XCTAssertEqual(WritingEdit.between(old, new).range, NSRange(location: source.length / 2, length: 0))
        XCTAssertLessThan(time, 1.0)
    }

    /// How the iPhone editor finds what changed since its last restyle.
    func testChangedRangeOnALargeNote() {
        let old = large as NSString
        let new = old.replacingCharacters(in: NSRange(location: old.length / 2, length: 0), with: "e") as NSString
        let time = measureMedian("changedRange, 50k words") { _ = MarkdownRestyle.changedRange(from: old, to: new) }
        XCTAssertEqual(MarkdownRestyle.changedRange(from: old, to: new)?.range, NSRange(location: old.length / 2, length: 1))
        XCTAssertLessThan(time, 1.0)
    }

    /// What the editors do per keystroke to restyle: find the fenced blocks, check they are
    /// unchanged, pick the lines to restyle and their list depths. The window stays a few
    /// lines long however long the note is.
    func testIncrementalRestylePlanStaysLocal() {
        let old = large as NSString
        let previous = MarkdownFenceIndex(old)
        let caret = old.length / 2
        let new = old.replacingCharacters(in: NSRange(location: caret, length: 0), with: "e") as NSString
        let edited = NSRange(location: caret, length: 1)
        var window = NSRange()
        let time = measureMedian("restyle plan (fences, window, depths), 50k words") {
            let fences = MarkdownFenceIndex(new)
            let changed = !fences.matches(previous, edited: edited, changeInLength: 1)
            window = MarkdownRestyle.window(in: new, edited: edited, fences: fences, fencesChanged: changed)
            _ = MarkdownRestyle.listDepths(in: new, range: window, fences: fences)
        }
        XCTAssertLessThan(window.length, 2_000, "an edit in a paragraph restyles a few lines, not the note")
        XCTAssertLessThan(time, 0.1)
        // Inside a list the window covers the list, still far from the whole note.
        let list = (new as NSString).range(of: "  - ", options: [], range: NSRange(location: caret, length: new.length - caret))
        let listWindow = MarkdownRestyle.window(in: new, edited: NSRange(location: list.location + 4, length: 0),
                                                fences: MarkdownFenceIndex(new), fencesChanged: false)
        XCTAssertLessThan(listWindow.length, 2_000)
        XCTAssertGreaterThan(listWindow.length, 0)
    }

    /// Opening a code fence restyles to the end of the note: everything after it changed.
    func testOpeningAFenceRestylesTheRest() {
        let old = large as NSString
        let previous = MarkdownFenceIndex(old)
        let paragraph = old.range(of: "\n\n", options: [], range: NSRange(location: old.length / 2, length: old.length / 2))
        let insertion = "\n```\n"
        let new = old.replacingCharacters(in: NSRange(location: paragraph.location, length: 0), with: insertion) as NSString
        let edited = NSRange(location: paragraph.location, length: (insertion as NSString).length)
        let fences = MarkdownFenceIndex(new)
        XCTAssertFalse(fences.matches(previous, edited: edited, changeInLength: edited.length))
        let window = MarkdownRestyle.window(in: new, edited: edited, fences: fences, fencesChanged: true)
        XCTAssertEqual(NSMaxRange(window), new.length)
    }

    func testReviewRevisionCost() {
        let input = ReviewInput(title: "Title", goal: "", body: large)
        let time = measureMedian("WritingReview.revision, 50k words") { _ = WritingReview.revision(input) }
        XCTAssertLessThan(time, 1.0)
    }
}
