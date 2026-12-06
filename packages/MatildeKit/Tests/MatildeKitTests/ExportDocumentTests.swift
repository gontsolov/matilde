import XCTest
@testable import MatildeKit

/// DATA-04: the Markdown → export document mapping shared by the PDF and Word writers.
final class ExportDocumentTests: XCTestCase {
    func testBlocksMatchTheEditor() {
        let markdown = """
        ---
        title: Ignored here
        ---
        # Heading one
        A paragraph line.
        Another line, its own paragraph.

        ## Second level ##
        > A quote
        > > nested quote
        ---
        ![Paper](.assets/photo.png)
        ```swift
        let x = 1

        print(x)
        ```
        """
        XCTAssertEqual(MarkdownBlocks.parse(markdown), [
            .heading(level: 1, runs: [ExportRun("Heading one")]),
            .paragraph([ExportRun("A paragraph line.")]),
            .paragraph([ExportRun("Another line, its own paragraph.")]),
            .heading(level: 2, runs: [ExportRun("Second level")]),
            .quote([ExportRun("A quote")]),
            .quote([ExportRun("nested quote")]),
            .divider,
            .image(alt: "Paper", source: ".assets/photo.png"),
            .code(text: "let x = 1\n\nprint(x)", language: "swift"),
        ])
    }

    func testListsNestAndNumberPerList() {
        let markdown = "- one\n\t- nested\n  - [x] done\n- [ ] open\n\n1. first\n2. second\n\nText\n\n3) again"
        XCTAssertEqual(MarkdownBlocks.parse(markdown), [
            .listItem(kind: .bullet, level: 0, list: 1, runs: [ExportRun("one")]),
            .listItem(kind: .bullet, level: 1, list: 1, runs: [ExportRun("nested")]),
            .listItem(kind: .task(checked: true), level: 1, list: 1, runs: [ExportRun("done")]),
            .listItem(kind: .task(checked: false), level: 0, list: 1, runs: [ExportRun("open")]),
            .listItem(kind: .ordered(1), level: 0, list: 2, runs: [ExportRun("first")]),
            .listItem(kind: .ordered(2), level: 0, list: 2, runs: [ExportRun("second")]),
            .paragraph([ExportRun("Text")]),
            .listItem(kind: .ordered(3), level: 0, list: 3, runs: [ExportRun("again")]),
        ])
    }

    func testInlineStyles() {
        XCTAssertEqual(MarkdownRuns.parse("Plain **bold** and *italic* and ***both*** end"), [
            ExportRun("Plain "), ExportRun("bold", bold: true), ExportRun(" and "), ExportRun("italic", italic: true),
            ExportRun(" and "), ExportRun("both", bold: true, italic: true), ExportRun(" end"),
        ])
        XCTAssertEqual(MarkdownRuns.parse("**bold with *italic* inside**"), [
            ExportRun("bold with ", bold: true), ExportRun("italic", bold: true, italic: true), ExportRun(" inside", bold: true),
        ])
        XCTAssertEqual(MarkdownRuns.parse("Use `a * b` and ~~gone~~"), [
            ExportRun("Use "), ExportRun("a * b", code: true), ExportRun(" and "), ExportRun("gone", strikethrough: true),
        ])
        XCTAssertEqual(MarkdownRuns.parse("snake_case_name and _under_"), [
            ExportRun("snake_case_name and "), ExportRun("under", italic: true),
        ])
        XCTAssertEqual(MarkdownRuns.parse(#"A literal \*star\* and 2 * 3"#), [ExportRun("A literal *star* and 2 * 3")])
    }

    func testLinks() {
        XCTAssertEqual(MarkdownRuns.parse("See [the **site**](https://example.com) or <mailto:a@b.c>."), [
            ExportRun("See "), ExportRun("the ", link: "https://example.com"), ExportRun("site", bold: true, link: "https://example.com"),
            ExportRun(" or "), ExportRun("mailto:a@b.c", link: "mailto:a@b.c"), ExportRun("."),
        ])
        // Local or unknown destinations keep only their text.
        XCTAssertEqual(MarkdownRuns.parse("[Other note](Other.md) and ![pic](a.png)"), [ExportRun("Other note and pic")])
    }

    func testTitleAndGoalFollowTheOptions() {
        let full = ExportDocument(title: "Letter", goal: "Say thanks", markdown: "Hi", options: ExportOptions(includeTitle: true, includeGoal: true))
        XCTAssertEqual(full.title, "Letter")
        XCTAssertEqual(full.goal, "Say thanks")
        let bare = ExportDocument(title: "Letter", goal: "Say thanks", markdown: "Hi", options: ExportOptions(includeTitle: false, includeGoal: false))
        XCTAssertNil(bare.title)
        XCTAssertNil(bare.goal)
        XCTAssertNil(ExportDocument(title: "Letter", goal: "  ", markdown: "", options: ExportOptions(includeGoal: true)).goal)
        XCTAssertEqual(ExportOptions(), ExportOptions(includeTitle: true, includeGoal: false))
    }

    func testPDFStylesFollowTheEditorScale() {
        let style = PDFStyleSheet()
        XCTAssertEqual(style.headingSize(1), (style.bodySize * 1.423828125 * 2).rounded() / 2)
        XCTAssertGreaterThan(style.headingSize(1), style.headingSize(2))
        XCTAssertGreaterThan(style.headingSize(3), style.bodySize)
        XCTAssertEqual(style.headingSize(5), style.bodySize)
        XCTAssertGreaterThan(style.titleSize, style.headingSize(1))
        XCTAssertEqual(style.gap(after: .listItem(kind: .bullet, level: 0, list: 1, runs: []), before: .listItem(kind: .bullet, level: 0, list: 1, runs: [])),
                       (0.3 * style.bodySize).rounded())
        XCTAssertEqual(style.gap(after: .paragraph([]), before: .heading(level: 1, runs: [])), (2.0 * style.bodySize).rounded())
        XCTAssertEqual(style.indent(level: 2), style.listIndent * 3)
    }

    func testMarkdownExportAddsGoalAsFrontMatter() {
        XCTAssertEqual(NoteExport.markdown(text: "Body", goal: "Aim", options: ExportOptions(includeGoal: false)), "Body")
        let text = NoteExport.markdown(text: "Body", goal: "Say \"thanks\"", options: ExportOptions(includeGoal: true))
        XCTAssertEqual(text, "---\ngoal: \"Say \\\"thanks\\\"\"\n---\n\nBody")
        XCTAssertEqual(FrontMatter.split(text).fields["goal"], "Say \"thanks\"")
        XCTAssertEqual(NoteExport.fileName("A/B: C", format: .word), "A-B- C.docx")
        XCTAssertEqual(NoteExport.fileName("  ", format: .pdf), "Untitled.pdf")
    }

    func testVisibleAssets() {
        let (text, assets) = NoteExport.visibleAssets("Intro\n![Cat](.assets/cat.png)\n![Dog](https://x.dev/dog.png)")
        XCTAssertEqual(text, "Intro\n![Cat](assets/cat.png)\n![Dog](https://x.dev/dog.png)")
        XCTAssertEqual(assets, [".assets/cat.png"])
    }
}
