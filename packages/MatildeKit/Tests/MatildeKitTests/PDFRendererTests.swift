#if canImport(CoreText) && canImport(PDFKit)
import XCTest
import PDFKit
@testable import MatildeKit

/// DATA-04: the PDF export (CoreText, so Apple platforms only).
final class PDFRendererTests: XCTestCase {
    func testRendersTextOnPagesOfTheRegionSize() throws {
        let markdown = """
        # Chapter
        A paragraph with **bold**, *italic*, `code`, ~~gone~~ and a [link](https://matilde.page).
        - one
        - [x] done
        1. first
        > A quote
        ```
        let x = 1
        ```
        ---
        ![Missing](.assets/none.png)
        """
        let document = ExportDocument(title: "Letter", goal: "Say thanks", markdown: markdown, options: ExportOptions(includeTitle: true, includeGoal: true))
        let data = PDFRenderer.data(document, page: .a4)
        XCTAssertTrue(data.starts(with: Array("%PDF".utf8)))
        let pdf = try XCTUnwrap(PDFDocument(data: data))
        XCTAssertEqual(pdf.pageCount, 1)
        let bounds = try XCTUnwrap(pdf.page(at: 0)).bounds(for: .mediaBox)
        XCTAssertEqual(bounds.width, 595.3, accuracy: 0.1)
        let text = pdf.string ?? ""
        for expected in ["Letter", "Say thanks", "Chapter", "bold", "first", "A quote", "let x = 1", "Missing"] {
            XCTAssertTrue(text.contains(expected), "\(expected) missing from \(text)")
        }
        let annotations = try XCTUnwrap(pdf.page(at: 0)).annotations
        XCTAssertTrue(annotations.contains { $0.url?.absoluteString == "https://matilde.page" })
    }

    func testLongNotesBreakAcrossPages() throws {
        let markdown = (1...200).map { "Line \($0) of a long note that keeps going." }.joined(separator: "\n")
        let data = PDFRenderer.data(ExportDocument(title: "Long", goal: "", markdown: markdown), page: .letter)
        let pdf = try XCTUnwrap(PDFDocument(data: data))
        XCTAssertGreaterThan(pdf.pageCount, 3)
        XCTAssertTrue(pdf.page(at: pdf.pageCount - 1)?.string?.contains("Line 200") ?? false)
    }
}
#endif
