import XCTest
@testable import MatildeKit

/// DATA-04: Word export with real styles, numbering, links and images.
final class DocxWriterTests: XCTestCase {
    private func parts(_ data: Data) throws -> [String: Data] {
        let entries = try XCTUnwrap(ZipArchive.storedEntries(data))
        return Dictionary(uniqueKeysWithValues: entries.map { ($0.path, $0.data) })
    }

    private func text(_ parts: [String: Data], _ name: String) throws -> String {
        try XCTUnwrap(String(data: try XCTUnwrap(parts[name]), encoding: .utf8))
    }

    func testZipRoundTrip() {
        var archive = ZipArchive()
        archive.add("a.txt", "hello")
        archive.add("folder/ü.md", Data([0, 1, 2, 255]))
        let entries = ZipArchive.storedEntries(archive.data())
        XCTAssertEqual(entries, [ZipArchive.Entry(path: "a.txt", data: Data("hello".utf8)), ZipArchive.Entry(path: "folder/ü.md", data: Data([0, 1, 2, 255]))])
        XCTAssertEqual(CRC32.checksum(Data("123456789".utf8)), 0xCBF43926)
    }

    func testPackageHasEveryPart() throws {
        let document = ExportDocument(title: "Letter", goal: "Say thanks", markdown: "Hello", options: ExportOptions(includeGoal: true))
        let parts = try parts(DocxWriter.data(document, page: .a4))
        XCTAssertEqual(Set(parts.keys), ["[Content_Types].xml", "_rels/.rels", "docProps/core.xml", "docProps/app.xml", "word/document.xml",
                                         "word/styles.xml", "word/numbering.xml", "word/footer1.xml", "word/_rels/document.xml.rels"])
        let xml = try text(parts, "word/document.xml")
        XCTAssertTrue(xml.contains(#"<w:pStyle w:val="Title"/></w:pPr><w:r><w:t xml:space="preserve">Letter</w:t>"#))
        XCTAssertTrue(xml.contains(#"<w:pStyle w:val="Subtitle"/></w:pPr><w:r><w:t xml:space="preserve">Say thanks</w:t>"#))
        XCTAssertTrue(xml.contains(#"<w:pgSz w:w="11906" w:h="16838"/>"#))
        XCTAssertTrue(try text(parts, "docProps/core.xml").contains("<dc:title>Letter</dc:title>"))
        for style in ["Title", "Subtitle", "Heading1", "Heading2", "Heading3", "Quote", "ListParagraph", "CodeBlock", "Hyperlink"] {
            XCTAssertTrue(try text(parts, "word/styles.xml").contains("w:styleId=\"\(style)\""), style)
        }
    }

    func testBlocksMapToWordStyles() throws {
        let markdown = "# One\n## Two\n### Three\n> Quoted\nPlain **bold** *it* `code` ~~old~~\n```\na < b\n\tc\n```\n---"
        let xml = try text(parts(DocxWriter.data(ExportDocument(title: "T", goal: "", markdown: markdown, options: ExportOptions(includeTitle: false)))), "word/document.xml")
        XCTAssertFalse(xml.contains("w:val=\"Title\""))
        for style in ["Heading1", "Heading2", "Heading3", "Quote", "CodeBlock", "Divider"] {
            XCTAssertTrue(xml.contains("<w:pStyle w:val=\"\(style)\"/>"), style)
        }
        XCTAssertTrue(xml.contains(#"<w:rPr><w:b/></w:rPr><w:t xml:space="preserve">bold</w:t>"#))
        XCTAssertTrue(xml.contains(#"<w:rPr><w:i/></w:rPr><w:t xml:space="preserve">it</w:t>"#))
        XCTAssertTrue(xml.contains(#"<w:rPr><w:rStyle w:val="InlineCode"/></w:rPr><w:t xml:space="preserve">code</w:t>"#))
        XCTAssertTrue(xml.contains(#"<w:rPr><w:strike/></w:rPr><w:t xml:space="preserve">old</w:t>"#))
        XCTAssertTrue(xml.contains(#"a &lt; b</w:t></w:r><w:r><w:br/></w:r><w:r><w:t xml:space="preserve"></w:t><w:tab/><w:t xml:space="preserve">c</w:t>"#))
    }

    func testListsUseNumberingAndRestart() throws {
        let markdown = "- a\n  - b\n\n1. one\n2. two\n\nGap\n\n5. five\n- [x] done"
        let parts = try parts(DocxWriter.data(ExportDocument(title: "", goal: "", markdown: markdown)))
        let xml = try text(parts, "word/document.xml")
        XCTAssertTrue(xml.contains(#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>"#))
        XCTAssertTrue(xml.contains(#"<w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr>"#))
        XCTAssertTrue(xml.contains(#"<w:numId w:val="2"/>"#))
        XCTAssertTrue(xml.contains(#"<w:numId w:val="3"/>"#))
        XCTAssertTrue(xml.contains("☑"))
        let numbering = try text(parts, "word/numbering.xml")
        XCTAssertTrue(numbering.contains(#"<w:num w:numId="2"><w:abstractNumId w:val="1"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="1"/>"#))
        XCTAssertTrue(numbering.contains(#"<w:num w:numId="3"><w:abstractNumId w:val="1"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/>"#))
    }

    func testLinksBecomeHyperlinkRelationships() throws {
        let parts = try parts(DocxWriter.data(ExportDocument(title: "", goal: "", markdown: "[A](https://a.dev?x=1&y=2) [B](https://a.dev?x=1&y=2)")))
        let xml = try text(parts, "word/document.xml")
        XCTAssertEqual(xml.components(separatedBy: #"<w:hyperlink r:id="rIdLink1""#).count, 3)
        XCTAssertTrue(try text(parts, "word/_rels/document.xml.rels").contains(#"Id="rIdLink1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://a.dev?x=1&amp;y=2" TargetMode="External""#))
    }

    func testImagesAreEmbeddedAndScaledToTheTextWidth() throws {
        // A 2000×1000 PNG header is enough for the size.
        var png = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, 0x49, 0x48, 0x44, 0x52])
        png.append(contentsOf: [0, 0, 0x07, 0xD0, 0, 0, 0x03, 0xE8, 8, 6, 0, 0, 0])
        XCTAssertEqual(ImageSize.read(png), ImageSize(width: 2000, height: 1000, format: "png"))
        let markdown = "![Cat](.assets/cat.png)\n![Missing](.assets/none.png)"
        let parts = try parts(DocxWriter.data(ExportDocument(title: "", goal: "", markdown: markdown), page: .letter) { $0 == ".assets/cat.png" ? png : nil })
        XCTAssertEqual(parts["word/media/image1.png"], png)
        let xml = try text(parts, "word/document.xml")
        let width = (12240 - 2 * 1800) * 635
        XCTAssertTrue(xml.contains("<wp:extent cx=\"\(width)\" cy=\"\(width / 2)\"/>"))
        XCTAssertTrue(xml.contains(#"descr="Cat""#))
        XCTAssertTrue(xml.contains(#"<w:i/></w:rPr><w:t xml:space="preserve">Missing</w:t>"#))
        XCTAssertTrue(try text(parts, "[Content_Types].xml").contains(#"<Default Extension="png" ContentType="image/png"/>"#))
    }

    func testTextIsEscaped() {
        XCTAssertEqual(DocxWriter.escape("a & <b> \"c\"\u{1}"), "a &amp; &lt;b&gt; &quot;c&quot;")
    }
}
