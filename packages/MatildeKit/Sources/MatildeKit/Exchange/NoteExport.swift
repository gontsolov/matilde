import Foundation

/// DATA-04: export formats and the pieces the Mac and iPhone apps share: file names, Markdown
/// with an optional goal, image lookup, and multi-note archives. Review comments are never part
/// of an export.
public enum ExportFormat: String, CaseIterable, Sendable {
    case pdf, word, markdown

    public var fileExtension: String {
        switch self {
        case .pdf: "pdf"
        case .word: "docx"
        case .markdown: "md"
        }
    }

    public var title: String {
        switch self {
        case .pdf: "PDF"
        case .word: "Word Document"
        case .markdown: "Markdown"
        }
    }
}

public enum NoteExport {
    /// The bytes of an image reference written in a note in `folder` of the workspace at
    /// `root`: inside the workspace and the editor's 32 MB image limit, else nil (remote
    /// images included). Usable off the main actor, as share sheets ask for files there.
    public static func imageData(_ reference: String, root: URL, folder: String) -> Data? {
        guard !reference.hasPrefix("/"), !reference.contains(":"), let decoded = reference.removingPercentEncoding else { return nil }
        let base = root.standardizedFileURL.resolvingSymlinksInPath()
        let directory = folder.isEmpty ? base : base.appendingPathComponent(folder, isDirectory: true)
        let target = directory.appendingPathComponent(decoded).standardizedFileURL.resolvingSymlinksInPath()
        guard target.path.hasPrefix(base.path + "/"),
              let size = try? target.resourceValues(forKeys: [.fileSizeKey]).fileSize, size <= Workspace.importImageLimit else { return nil }
        return try? Data(contentsOf: target)
    }

    /// A file name for `title` with `format`'s extension ("Untitled" when empty).
    public static func fileName(_ title: String, format: ExportFormat) -> String {
        NoteImportParser.safeName(title) + "." + format.fileExtension
    }

    /// The note as plain Markdown. The title is the file name; with `includeGoal`, the goal goes
    /// into front matter (which Matilde reads back on import).
    public static func markdown(text: String, goal: String, options: ExportOptions) -> String {
        let goal = goal.trimmingCharacters(in: .whitespacesAndNewlines)
        guard options.includeGoal, !goal.isEmpty else { return text }
        return FrontMatter.block([("goal", goal)]) + text
    }

    /// Rewrites Matilde's hidden `.assets/` image references to a visible `assets/` folder for
    /// exports, returning the referenced asset paths (as written) too.
    public static func visibleAssets(_ text: String) -> (text: String, assets: [String]) {
        let assets = Workspace.assetReferences(in: text)
        guard !assets.isEmpty else { return (text, []) }
        var result = text
        for asset in assets {
            let visible = "assets/" + asset.dropFirst(".assets/".count)
            result = result.replacingOccurrences(of: "](\(asset))", with: "](\(visible))")
            if let encoded = asset.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed), encoded != asset {
                result = result.replacingOccurrences(of: "](\(encoded))", with: "](\(visible))")
            }
        }
        return (result, assets)
    }
}

extension Workspace {
    /// The bytes of an image a note refers to (relative to its folder), within the workspace and
    /// the editor's 32 MB image limit; nil for anything else, remote images included.
    public func imageData(_ reference: String, beside draft: Draft) -> Data? {
        NoteExport.imageData(reference, root: root, folder: draft.folder)
    }

    /// The notes in `folder` and its subfolders (all drafts; `""` is the whole workspace),
    /// in sidebar path order.
    public func exportableDrafts(in folder: String) throws -> [Draft] {
        try scan().drafts.filter { folder.isEmpty || $0.folder == folder || $0.folder.hasPrefix(folder + "/") }
    }

    /// A zip of the notes in `folder`, keeping subfolders. Markdown notes bring their images
    /// along in `assets/` folders; PDF and Word files are made by `render`.
    public func exportArchive(folder: String, format: ExportFormat, options: ExportOptions,
                              render: (Draft, String) throws -> Data) throws -> Data {
        var archive = ZipArchive()
        var used: Set<String> = []
        var addedAssets: Set<String> = []
        let prefix = folder.isEmpty ? "" : folder + "/"
        let top = folder.isEmpty ? "Matilde" : NoteImportParser.safeName((folder as NSString).lastPathComponent)
        for draft in try exportableDrafts(in: folder) {
            guard let text = try? read(draft) else { continue }
            let relativeFolder = String(draft.folder.dropFirst(min(draft.folder.count, prefix.count)))
            let directory = top + (relativeFolder.isEmpty || draft.folder == folder ? "" : "/" + relativeFolder)
            var name = NoteExport.fileName(draft.title, format: format)
            var number = 2
            while used.contains(directory + "/" + name) {
                name = NoteExport.fileName("\(draft.title) \(number)", format: format); number += 1
            }
            used.insert(directory + "/" + name)
            switch format {
            case .markdown:
                let (visible, assets) = NoteExport.visibleAssets(text)
                archive.add(directory + "/" + name, NoteExport.markdown(text: visible, goal: draft.goal, options: options))
                for asset in assets {
                    let target = directory + "/assets/" + asset.dropFirst(".assets/".count)
                    guard !addedAssets.contains(target), let data = imageData(asset, beside: draft) else { continue }
                    addedAssets.insert(target)
                    archive.add(target, data)
                }
            case .pdf, .word:
                archive.add(directory + "/" + name, try render(draft, text))
            }
        }
        return archive.data()
    }
}
