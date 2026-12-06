import XCTest
@testable import MatildeKit

/// DATA-04: reading Markdown and Obsidian files for import, and importing into a workspace.
final class NoteImportTests: XCTestCase {
    private let fm = FileManager.default

    // MARK: Parsing

    func testFrontMatterFields() {
        let (fields, body) = FrontMatter.split("---\ntitle: \"Spring: notes\"\ntags:\n  - a\ngoal: 'It''s fine'\n---\nBody")
        XCTAssertEqual(fields["title"], "Spring: notes")
        XCTAssertEqual(fields["goal"], "It's fine")
        XCTAssertNil(fields["tags"].flatMap { $0.isEmpty ? nil : $0 })
        XCTAssertEqual(body, "Body")
        XCTAssertEqual(FrontMatter.split("--- not front matter").body, "--- not front matter")
        XCTAssertEqual(FrontMatter.split("---\nunclosed: yes\nBody").fields, [:])
    }

    func testTitleComesFromFrontMatterThenHeadingThenFileName() {
        let fromFrontMatter = NoteImportParser.note(text: "---\ntitle: Letters\ndescription: Say thanks\n---\n# Letters\n\nDear Anna", fileName: "2024-01-01.md")
        XCTAssertEqual(fromFrontMatter.title, "Letters")
        XCTAssertEqual(fromFrontMatter.goal, "Say thanks")
        XCTAssertEqual(fromFrontMatter.body, "Dear Anna", "a first heading repeating the title is dropped")

        let fromHeading = NoteImportParser.note(text: "\n# A *walk* home\nIt rained.", fileName: "walk.md")
        XCTAssertEqual(fromHeading.title, "A walk home")
        XCTAssertEqual(fromHeading.body, "It rained.")

        let differentHeading = NoteImportParser.note(text: "---\ntitle: Diary\n---\n# Monday\nText", fileName: "d.md")
        XCTAssertEqual(differentHeading.title, "Diary")
        XCTAssertEqual(differentHeading.body, "# Monday\nText")

        let fromFile = NoteImportParser.note(text: "Just text\n## Not a title", fileName: "Shopping list.md")
        XCTAssertEqual(fromFile.title, "Shopping list")
        XCTAssertEqual(fromFile.body, "Just text\n## Not a title")

        let plain = NoteImportParser.note(text: "# stays\n[[as is]]", fileName: "notes.txt")
        XCTAssertEqual(plain.title, "notes")
        XCTAssertEqual(plain.body, "# stays\n[[as is]]")
    }

    func testTitlesAreSafeFileNames() {
        XCTAssertEqual(NoteImportParser.safeName("A/B: C"), "A-B- C")
        XCTAssertEqual(NoteImportParser.safeName(".hidden"), "hidden")
        XCTAssertEqual(NoteImportParser.safeName("  "), "Untitled")
        XCTAssertEqual(NoteImportParser.safeName("Two\nlines"), "Two lines")
    }

    func testObsidianLinksBecomeText() {
        let note = NoteImportParser.note(text: "See [[Garden]], [[Recipes|my recipes]] and [[Trips#Italy]].\nAlso [the plan](Plans/Plan%20A.md) and [site](https://x.dev).", fileName: "a.md")
        XCTAssertEqual(note.body, "See Garden, my recipes and Trips › Italy.\nAlso the plan and [site](https://x.dev).")
        XCTAssertEqual(note.leftOut, 0)
    }

    func testEmbedsAreLeftOutWithAMarker() {
        let note = NoteImportParser.note(text: "Before\n![[Other note]]\n![[Missing.png]]", fileName: "a.md")
        XCTAssertEqual(note.body, "Before\n_Embedded note “Other note” was left out._\n(Image not found: Missing.png)")
        XCTAssertEqual(note.leftOut, 2)
    }

    func testImagesAreCopiedOntoTheirOwnLines() {
        var asked: [String] = []
        let note = NoteImportParser.note(text: "Look ![[cat.png]] there\n![Dog](img/dog%201.jpg)\n![Web](https://x.dev/a.png)", fileName: "a.md") { reference in
            asked.append(reference)
            return ".assets/\(asked.count).png"
        }
        XCTAssertEqual(asked, ["cat.png", "img/dog 1.jpg"])
        XCTAssertEqual(note.body, "Look\n![cat](.assets/1.png)\nthere\n![Dog](.assets/2.png)\n![Web](https://x.dev/a.png)")
    }

    func testCommentsCalloutsHighlightsAndBlockIDs() {
        let text = "Keep %%secret%% this\n%%\nhidden\nlines\n%%\n> [!warning] Mind the gap\n> Careful\n> [!note]\n==bright== idea ^abc123"
        let note = NoteImportParser.note(text: text, fileName: "a.md")
        XCTAssertEqual(note.body, "Keep  this\n> **Mind the gap**\n> Careful\n> **Note**\nbright idea")
    }

    func testCodeIsLeftExactlyAsWritten() {
        let text = "```\n[[not a link]] %%no%%\n```\nUse `[[raw]]` and [[Link]]"
        XCTAssertEqual(NoteImportParser.note(text: text, fileName: "a.md").body, "```\n[[not a link]] %%no%%\n```\nUse `[[raw]]` and Link")
    }

    func testSummaryMessage() {
        XCTAssertEqual(ImportSummary(notes: 42, folders: 5, skipped: 2).message, "Imported 42 notes into 5 folders, 2 skipped")
        XCTAssertEqual(ImportSummary(notes: 1).message, "Imported 1 note")
        XCTAssertEqual(ImportSummary(notes: 0, skipped: 3).message, "Nothing imported, 3 skipped")
        XCTAssertEqual(ImportSummary().message, "No notes found to import")
        XCTAssertNil(ImportSummary(notes: 1).detail)
        XCTAssertNotNil(ImportSummary(notes: 1, leftOut: 2).detail)
    }

    // MARK: Workspace import

    private func scratch() throws -> (workspace: Workspace, source: URL) {
        let base = fm.temporaryDirectory.appendingPathComponent("matilde-import-tests-\(UUID().uuidString)", isDirectory: true)
        let root = base.appendingPathComponent("Writing", isDirectory: true)
        let source = base.appendingPathComponent("Sources", isDirectory: true)
        try fm.createDirectory(at: root, withIntermediateDirectories: true)
        try fm.createDirectory(at: source, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: base) }
        return (try Workspace(root: root, storeBase: base.appendingPathComponent("Store", isDirectory: true)), source)
    }

    private func write(_ text: String, _ path: String, in folder: URL) throws {
        let url = folder.appendingPathComponent(path)
        try fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try text.write(to: url, atomically: true, encoding: .utf8)
    }

    func testImportingAVaultKeepsItsFoldersAndNeverOverwrites() throws {
        let (workspace, source) = try scratch()
        let vault = source.appendingPathComponent("Vault", isDirectory: true)
        try write("# Home\nWelcome ![[pic.png]]", "Home.md", in: vault)
        try write("Plain", "Projects/Garden.md", in: vault)
        try write("Deep", "Projects/Old/Notes.txt", in: vault)
        try write("{}", ".obsidian/app.json", in: vault)
        try write("ignored", ".obsidian/workspace.md", in: vault)
        try write("binary", "Projects/report.pdf", in: vault)
        try Data([0x89, 0x50, 0x4E, 0x47]).write(to: vault.appendingPathComponent("Attachments/pic.png").creatingParent())
        _ = try workspace.create(name: "Existing", folder: "", goal: "", text: "Mine")

        try workspace.trackSyncChanges()
        let summary = try workspace.importItems([vault], into: "")
        // Imported notes are ordinary notes: the sync ledger picks them up.
        XCTAssertGreaterThanOrEqual(try workspace.trackSyncChanges().updated, 3)
        XCTAssertEqual(summary.notes, 3)
        XCTAssertEqual(summary.folders, 3)
        XCTAssertEqual(summary.images, 1)
        XCTAssertEqual(summary.leftOut, 0)
        XCTAssertEqual(summary.message, "Imported 3 notes into 3 folders")

        let drafts = try workspace.scan().drafts
        let paths = Set(drafts.map(\.path))
        XCTAssertTrue(paths.isSuperset(of: ["Existing.md", "Vault/Home.md", "Vault/Projects/Garden.md", "Vault/Projects/Old/Notes.md"]), "\(paths)")
        XCTAssertFalse(paths.contains { $0.contains(".obsidian") })
        let home = try XCTUnwrap(drafts.first { $0.path == "Vault/Home.md" })
        let text = try workspace.read(home)
        XCTAssertTrue(text.hasPrefix("Welcome\n![pic](.assets/"), text)
        let asset = try XCTUnwrap(Workspace.assetReferences(in: text).first)
        XCTAssertNotNil(workspace.imageData(asset, beside: home))
        XCTAssertEqual(summary.firstDraftID, home.id)

        // A second import lands beside the first, and single files count up instead of replacing.
        let again = try workspace.importItems([vault], into: "")
        XCTAssertEqual(again.notes, 3)
        try write("Theirs", "Existing.md", in: source)
        XCTAssertEqual(try workspace.importItems([source.appendingPathComponent("Existing.md")], into: "").notes, 1)
        let after = Set(try workspace.scan().drafts.map(\.path))
        XCTAssertTrue(after.isSuperset(of: ["Vault 2/Home.md", "Existing 2.md"]), "\(after)")
        let existing = try XCTUnwrap(try workspace.scan().drafts.first { $0.path == "Existing.md" })
        XCTAssertEqual(try workspace.read(existing), "Mine")
    }

    func testImportSkipsOtherFilesAndRefusesTheWorkspaceItself() throws {
        let (workspace, source) = try scratch()
        try write("x", "photo.jpg", in: source)
        try write("Hello", "hello.md", in: source)
        let summary = try workspace.importItems([source.appendingPathComponent("photo.jpg"), source.appendingPathComponent("hello.md")], into: "")
        XCTAssertEqual(summary.message, "Imported 1 note, 1 skipped")
        XCTAssertThrowsError(try workspace.importItems([workspace.root], into: ""))
    }

    func testMarkdownArchiveKeepsFoldersAndImages() throws {
        let (workspace, _) = try scratch()
        try workspace.createFolder(name: "Book", parent: "")
        try workspace.createFolder(name: "Part 1", parent: "Book")
        let chapter = try workspace.create(name: "Chapter", folder: "Book/Part 1", goal: "Begin", text: "Text\n![Map](.assets/map.png)")
        let assets = try workspace.url(for: "Book/Part 1/.assets")
        try fm.createDirectory(at: assets, withIntermediateDirectories: true)
        try Data([1, 2, 3]).write(to: assets.appendingPathComponent("map.png"))
        _ = try workspace.create(name: "Outside", folder: "", goal: "", text: "No")
        _ = chapter

        let data = try workspace.exportArchive(folder: "Book", format: .markdown, options: ExportOptions(includeGoal: true)) { _, _ in Data() }
        let entries = Dictionary(uniqueKeysWithValues: try XCTUnwrap(ZipArchive.storedEntries(data)).map { ($0.path, $0.data) })
        XCTAssertEqual(Set(entries.keys), ["Book/Part 1/Chapter.md", "Book/Part 1/assets/map.png"])
        XCTAssertEqual(String(decoding: entries["Book/Part 1/Chapter.md"]!, as: UTF8.self), "---\ngoal: \"Begin\"\n---\n\nText\n![Map](assets/map.png)")
        XCTAssertEqual(entries["Book/Part 1/assets/map.png"], Data([1, 2, 3]))
        XCTAssertEqual(NoteExport.imageData(".assets/map.png", root: workspace.root, folder: "Book/Part 1"), Data([1, 2, 3]))
        XCTAssertNil(NoteExport.imageData("../../../outside.png", root: workspace.root, folder: "Book/Part 1"))
        XCTAssertNil(NoteExport.imageData("https://x.dev/a.png", root: workspace.root, folder: ""))
    }
}

private extension URL {
    func creatingParent() throws -> URL {
        try FileManager.default.createDirectory(at: deletingLastPathComponent(), withIntermediateDirectories: true)
        return self
    }
}
