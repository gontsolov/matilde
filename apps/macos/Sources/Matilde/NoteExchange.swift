import SwiftUI
import AppKit
import UniformTypeIdentifiers
import MatildeKit

// DATA-04: export (PDF, Word, Markdown; one note or a folder as a zip) and import (Markdown and
// text files, or whole folders such as an Obsidian vault). The documents themselves are made
// in MatildeKit (`PDFRenderer`, `DocxWriter`, `Workspace.importItems`); this file adds the
// panels and the summary afterwards.

extension ExportFormat {
    var contentType: UTType {
        switch self {
        case .pdf: .pdf
        case .word: UTType("org.openxmlformats.wordprocessingml.document") ?? UTType(filenameExtension: "docx") ?? .data
        case .markdown: UTType("net.daringfireball.markdown") ?? UTType(filenameExtension: "md") ?? .plainText
        }
    }
}

extension PDFFonts {
    /// The editor's Newsreader, from the app's resources.
    static var newsreader: PDFFonts {
        PDFFonts(regular: MatildeResources.bundle.url(forResource: "Newsreader", withExtension: "ttf", subdirectory: "Fonts"),
                 italic: MatildeResources.bundle.url(forResource: "Newsreader-Italic", withExtension: "ttf", subdirectory: "Fonts"))
    }
}

extension AppModel {
    // MARK: Export

    /// Exports the open note, after saving it.
    func exportActive(_ format: ExportFormat) {
        guard let active else { return }
        attempt {
            try flush()
            guard let workspace else { return }
            let draft = try workspace.allDrafts().first { $0.id == active.id } ?? active
            let text = try workspace.read(draft)
            let panel = NSSavePanel()
            panel.title = "Export \(format.title)"
            panel.prompt = "Export"
            panel.nameFieldStringValue = NoteExport.fileName(draft.title, format: format)
            panel.allowedContentTypes = [format.contentType]
            panel.canCreateDirectories = true
            let accessory = ExportAccessory(options: .stored(), showsTitle: format != .markdown, formats: nil)
            panel.accessoryView = accessory.view
            guard panel.runModal() == .OK, let url = panel.url else { return }
            let options = accessory.options
            options.store()
            try Self.write(draft, text: text, format: format, options: options, workspace: workspace, to: url)
        }
    }

    /// Exports every note in `folder` and its subfolders (`""`: the whole workspace) as a zip.
    func exportFolder(_ folder: String) {
        attempt {
            try flush()
            guard let workspace else { return }
            guard try !workspace.exportableDrafts(in: folder).isEmpty else {
                error = "There are no notes in this folder yet."
                return
            }
            let name = folder.isEmpty ? "Matilde" : NoteImportParser.safeName((folder as NSString).lastPathComponent)
            let panel = NSSavePanel()
            panel.title = "Export Folder"
            panel.prompt = "Export"
            panel.nameFieldStringValue = name + ".zip"
            panel.allowedContentTypes = [.zip]
            panel.canCreateDirectories = true
            let stored = UserDefaults.standard.string(forKey: Self.folderFormatKey).flatMap(ExportFormat.init(rawValue:)) ?? .markdown
            let accessory = ExportAccessory(options: .stored(), showsTitle: true, formats: stored)
            panel.accessoryView = accessory.view
            guard panel.runModal() == .OK, let url = panel.url else { return }
            let options = accessory.options
            let format = accessory.format ?? .markdown
            options.store()
            UserDefaults.standard.set(format.rawValue, forKey: Self.folderFormatKey)
            let data = try workspace.exportArchive(folder: folder, format: format, options: options) { draft, text in
                try Self.render(draft, text: text, format: format, options: options, workspace: workspace)
            }
            try data.write(to: url, options: .atomic)
        }
    }

    /// The folder of the open note, or the whole workspace.
    func exportActiveFolder() { exportFolder(active?.folder ?? "") }

    static let folderFormatKey = "export.folderFormat"

    static func render(_ draft: Draft, text: String, format: ExportFormat, options: ExportOptions, workspace: Workspace) throws -> Data {
        let document = ExportDocument(title: draft.title, goal: draft.goal, markdown: text, options: options)
        let image: (String) -> Data? = { workspace.imageData($0, beside: draft) }
        switch format {
        case .pdf: return PDFRenderer.data(document, fonts: .newsreader, image: image)
        case .word: return DocxWriter.data(document, image: image)
        case .markdown: return Data(NoteExport.markdown(text: NoteExport.visibleAssets(text).text, goal: draft.goal, options: options).utf8)
        }
    }

    /// Writes one note. A Markdown file brings its images along in an `assets` folder beside it.
    static func write(_ draft: Draft, text: String, format: ExportFormat, options: ExportOptions, workspace: Workspace, to url: URL) throws {
        try render(draft, text: text, format: format, options: options, workspace: workspace).write(to: url, options: .atomic)
        guard format == .markdown else { return }
        let assets = NoteExport.visibleAssets(text).assets
        guard !assets.isEmpty else { return }
        let folder = url.deletingLastPathComponent().appendingPathComponent("assets", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        for asset in assets {
            let target = folder.appendingPathComponent(String(asset.dropFirst(".assets/".count)))
            guard !FileManager.default.fileExists(atPath: target.path), let data = workspace.imageData(asset, beside: draft) else { continue }
            try FileManager.default.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
            try data.write(to: target)
        }
    }

    // MARK: Import

    func importItems() {
        guard workspace != nil else { return }
        let panel = NSOpenPanel()
        panel.title = "Import"
        panel.message = "Choose Markdown or text files, or a folder such as an Obsidian vault."
        panel.prompt = "Import"
        panel.canChooseFiles = true
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = true
        guard panel.runModal() == .OK, !panel.urls.isEmpty else { return }
        importURLs(panel.urls, into: "")
    }

    /// Imports files and folders as new notes (nothing existing is replaced), opens the first
    /// one and says what happened.
    func importURLs(_ urls: [URL], into folder: String) {
        guard let workspace, !urls.isEmpty else { return }
        var summary: ImportSummary?
        attempt {
            try flush()
            summary = try workspace.importItems(urls, into: folder)
            try refresh()
        }
        guard let summary else { return }
        if summary.notes > 0 { SyncCenter.shared.localChange() }
        if let id = summary.firstDraftID, let draft = drafts.first(where: { $0.id == id }) {
            boardVisible = false; boardFlight = nil
            collapsedFolders.remove(draft.folder)
            select(draft)
        }
        let alert = NSAlert()
        alert.messageText = summary.message
        alert.informativeText = summary.detail ?? ""
        alert.addButton(withTitle: "OK")
        alert.runModal()
    }

    /// Files and folders dropped on the sidebar (from Finder).
    func importDropped(_ providers: [NSItemProvider]) -> Bool {
        let fileProviders = providers.filter { $0.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) }
        guard workspace != nil, !fileProviders.isEmpty else { return false }
        let group = DispatchGroup()
        let collected = DroppedURLs()
        for provider in fileProviders {
            group.enter()
            _ = provider.loadObject(ofClass: URL.self) { url, _ in
                if let url { collected.append(url) }
                group.leave()
            }
        }
        group.notify(queue: .main) {
            Task { @MainActor [weak self] in self?.importURLs(collected.urls, into: "") }
        }
        return true
    }
}

/// URLs gathered from drop item providers, which report on background queues.
private final class DroppedURLs: @unchecked Sendable {
    private let lock = NSLock()
    private var items: [URL] = []
    func append(_ url: URL) { lock.lock(); items.append(url); lock.unlock() }
    var urls: [URL] { lock.lock(); defer { lock.unlock() }; return items }
}

/// The options under the export panel: include the title and the goal, and for a folder the
/// format of the notes inside the zip.
@MainActor
final class ExportAccessory {
    let view: NSView
    private let titleBox: NSButton
    private let goalBox: NSButton
    private let formatPopup: NSPopUpButton?

    init(options: ExportOptions, showsTitle: Bool, formats selected: ExportFormat?) {
        titleBox = NSButton(checkboxWithTitle: "Include title", target: nil, action: nil)
        titleBox.state = options.includeTitle ? .on : .off
        goalBox = NSButton(checkboxWithTitle: "Include writing goal", target: nil, action: nil)
        goalBox.state = options.includeGoal ? .on : .off
        var views: [NSView] = []
        if let selected {
            let label = NSTextField(labelWithString: "Format:")
            let popup = NSPopUpButton(frame: .zero, pullsDown: false)
            popup.addItems(withTitles: ExportFormat.allCases.map(\.title))
            popup.selectItem(at: ExportFormat.allCases.firstIndex(of: selected) ?? 0)
            formatPopup = popup
            views += [label, popup]
        } else {
            formatPopup = nil
        }
        if showsTitle { views.append(titleBox) }
        views.append(goalBox)
        let stack = NSStackView(views: views)
        stack.orientation = .horizontal
        stack.alignment = .centerY
        stack.spacing = 16
        stack.edgeInsets = NSEdgeInsets(top: 12, left: 20, bottom: 12, right: 20)
        if let label = views.first, selected != nil { stack.setCustomSpacing(6, after: label) }
        stack.setFrameSize(stack.fittingSize)
        view = stack
    }

    var options: ExportOptions {
        ExportOptions(includeTitle: titleBox.state == .on, includeGoal: goalBox.state == .on)
    }

    var format: ExportFormat? {
        guard let formatPopup, formatPopup.indexOfSelectedItem >= 0 else { return nil }
        return ExportFormat.allCases[formatPopup.indexOfSelectedItem]
    }
}
