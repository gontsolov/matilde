import XCTest
@testable import Matilde
import MatildeKit

/// DATA-04: export and import commands in the registry (menus and ⌘K palette).
@MainActor
final class NoteExchangeTests: XCTestCase {
    func testExportNeedsANoteAndImportAWorkspace() {
        let empty = CommandContext()
        let workspace = CommandContext(hasWorkspace: true)
        let writing = CommandContext(hasWorkspace: true, hasActive: true)
        for id in ["export-pdf", "export-word", "export-markdown"] {
            XCTAssertFalse(AppCommands[id].isEnabled(workspace), id)
            XCTAssertTrue(AppCommands[id].isEnabled(writing), id)
            XCTAssertTrue(AppCommands[id].inPalette, id)
            XCTAssertNil(AppCommands[id].shortcut, id)
        }
        XCTAssertFalse(AppCommands["import"].isEnabled(empty))
        XCTAssertTrue(AppCommands["import"].isEnabled(workspace))
        XCTAssertTrue(AppCommands["export-folder"].isEnabled(workspace))
    }

    func testMenuTitlesAreShortUnderExport() {
        XCTAssertEqual(AppCommands["export-pdf"].menuTitle, "PDF…")
        XCTAssertEqual(AppCommands["export-pdf"].title(CommandContext()), "Export as PDF…")
        XCTAssertNil(AppCommands["import"].menuTitle)
    }

    func testFormatsHaveFileTypes() {
        XCTAssertEqual(ExportFormat.pdf.contentType, .pdf)
        XCTAssertEqual(ExportFormat.word.contentType.preferredFilenameExtension, "docx")
        XCTAssertEqual(ExportFormat.markdown.contentType.preferredFilenameExtension, "md")
    }
}
