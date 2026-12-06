import Foundation

// DATA-04: import. Markdown and plain-text files, single or as a whole folder (an Obsidian vault,
// say), become ordinary Matilde notes: a `.md` file plus its `drafts` row, created through
// `Workspace.create`, so change tracking and sync pick them up like any note written here.
// Nothing existing is ever replaced: names count up ("Ideas 2") and a folder import lands in a
// new folder of its own.

/// A leading YAML front matter block, read as simple `key: value` pairs.
public enum FrontMatter {
    public static func split(_ text: String) -> (fields: [String: String], body: String) {
        var text = text
        if text.hasPrefix("\u{FEFF}") { text.removeFirst() }
        let lines = text.components(separatedBy: "\n")
        guard lines.first?.trimmingCharacters(in: .whitespaces) == "---" else { return ([:], text) }
        guard let close = lines.indices.dropFirst().first(where: {
            let line = lines[$0].trimmingCharacters(in: .whitespaces)
            return line == "---" || line == "..."
        }) else { return ([:], text) }
        var fields: [String: String] = [:]
        for line in lines[1..<close] {
            guard let first = line.first, !first.isWhitespace, first != "-", first != "#",
                  let colon = line.firstIndex(of: ":") else { continue }
            let key = line[..<colon].trimmingCharacters(in: .whitespaces).lowercased()
            var value = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
            if value.count >= 2, let quote = value.first, quote == "\"" || quote == "'", value.last == quote {
                value = String(value.dropFirst().dropLast())
                if quote == "\"" { value = value.replacingOccurrences(of: "\\\"", with: "\"") }
                else { value = value.replacingOccurrences(of: "''", with: "'") }
            }
            if !key.isEmpty, fields[key] == nil { fields[key] = value }
        }
        return (fields, lines[(close + 1)...].joined(separator: "\n"))
    }

    /// A front matter block with `fields` in order, values quoted where YAML needs it.
    public static func block(_ fields: [(String, String)]) -> String {
        guard !fields.isEmpty else { return "" }
        let lines = fields.map { key, value -> String in
            let escaped = value.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"")
                .replacingOccurrences(of: "\n", with: " ")
            return "\(key): \"\(escaped)\""
        }
        return "---\n" + lines.joined(separator: "\n") + "\n---\n\n"
    }
}

/// One file read for import.
public struct ImportedNote: Equatable {
    public var title: String
    public var goal: String
    public var body: String
    /// Embedded notes and images that couldn't come along.
    public var leftOut: Int
}

public enum NoteImportParser {
    public static let noteExtensions: Set<String> = ["md", "markdown", "mdown", "txt", "text"]
    public static let imageExtensions: Set<String> = ["png", "jpg", "jpeg", "gif", "webp", "heic", "tif", "tiff", "bmp"]

    /// Reads a file's text. `resolveImage` gets an image reference as written (a path relative to
    /// the file, or an Obsidian file name) and returns the Markdown path of the copy, or nil.
    public static func note(text: String, fileName: String, resolveImage: (String) -> String? = { _ in nil }) -> ImportedNote {
        let normalized = text.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
        let stem = (fileName as NSString).deletingPathExtension
        let isMarkdown = ((fileName as NSString).pathExtension.lowercased()).hasPrefix("m")
        guard isMarkdown else {
            var body = normalized
            if body.hasPrefix("\u{FEFF}") { body.removeFirst() }
            return ImportedNote(title: safeName(stem), goal: "", body: trimmed(body), leftOut: 0)
        }
        let (fields, rest) = FrontMatter.split(normalized)
        var leftOut = 0
        var lines = convert(rest, leftOut: &leftOut, resolveImage: resolveImage)
        while let first = lines.first, first.trimmingCharacters(in: .whitespaces).isEmpty { lines.removeFirst() }

        var title = fields["title"].map { MarkdownRuns.plain($0).trimmingCharacters(in: .whitespaces) } ?? ""
        if let first = lines.first, let heading = topHeading(first) {
            if title.isEmpty { title = heading }
            // The note's title lives in its name; don't repeat it as the first line.
            if heading.caseInsensitiveCompare(title) == .orderedSame {
                lines.removeFirst()
                while let next = lines.first, next.trimmingCharacters(in: .whitespaces).isEmpty { lines.removeFirst() }
            }
        }
        if title.isEmpty { title = stem }
        let goal = (fields["goal"] ?? fields["description"] ?? fields["summary"] ?? "").trimmingCharacters(in: .whitespaces)
        return ImportedNote(title: safeName(title), goal: goal, body: trimmed(lines.joined(separator: "\n")), leftOut: leftOut)
    }

    private static func trimmed(_ text: String) -> String {
        var result = text
        while let last = result.last, last.isWhitespace { result.removeLast() }
        while result.hasPrefix("\n") { result.removeFirst() }
        return result
    }

    private static func topHeading(_ line: String) -> String? {
        guard line.hasPrefix("# ") else { return nil }
        let text = MarkdownRuns.plain(String(line.dropFirst(2))).trimmingCharacters(in: .whitespaces)
        return text.isEmpty ? nil : text
    }

    /// A title usable as a file name: no slashes, colons, leading dots or line breaks.
    public static func safeName(_ title: String) -> String {
        var name = title.replacingOccurrences(of: "/", with: "-").replacingOccurrences(of: ":", with: "-")
            .replacingOccurrences(of: "\\", with: "-").replacingOccurrences(of: "\0", with: "")
        name = name.components(separatedBy: .newlines).joined(separator: " ").trimmingCharacters(in: .whitespaces)
        while name.hasPrefix(".") { name.removeFirst() }
        if name.lowercased().hasSuffix(".md") { name = String(name.dropLast(3)) }
        name = name.trimmingCharacters(in: .whitespaces)
        if name.count > 120 { name = String(name.prefix(120)).trimmingCharacters(in: .whitespaces) }
        return name.isEmpty ? "Untitled" : name
    }

    // MARK: Obsidian and Markdown conversion

    private static let fenceExpression = try! NSRegularExpression(pattern: #"^ {0,3}(`{3,}|~{3,})"#)
    private static let embedExpression = try! NSRegularExpression(pattern: #"!\[\[([^\]\n]+)\]\]"#)
    private static let wikilinkExpression = try! NSRegularExpression(pattern: #"\[\[([^\]\n]+)\]\]"#)
    private static let imageExpression = try! NSRegularExpression(pattern: #"!\[([^\]\n]*)\]\(<([^>\n]+)>\)|!\[([^\]\n]*)\]\(([^\s)]+)(?:\s+"[^"\n]*")?\)"#)
    private static let noteLinkExpression = try! NSRegularExpression(pattern: #"(?<!!)\[([^\]\n]+)\]\(<?([^\s)>]+\.(?:md|markdown))(#[^)\s>]*)?>?\)"#, options: [.caseInsensitive])
    private static let highlightExpression = try! NSRegularExpression(pattern: #"==([^=\n]+)=="#)
    private static let blockIDExpression = try! NSRegularExpression(pattern: #"\s+\^[A-Za-z0-9-]+\s*$"#)
    private static let calloutExpression = try! NSRegularExpression(pattern: #"^((?:>\s*)+)\[!([A-Za-z-]+)\][+-]?\s*(.*)$"#)
    private static let assetImage = try! NSRegularExpression(pattern: #"!\[[^\]\n]*\]\(\.assets/[^\s)]+\)"#)

    /// The body's lines with Obsidian syntax made plain: comments removed, wikilinks as their
    /// text, images copied (on their own lines, where the editor shows them), embedded notes
    /// replaced by a short line saying they were left out. Code is left exactly as written.
    static func convert(_ text: String, leftOut: inout Int, resolveImage: (String) -> String?) -> [String] {
        var output: [String] = []
        var fence: String?
        var inComment = false
        for raw in text.components(separatedBy: "\n") {
            if let marker = fence {
                output.append(raw)
                let trimmed = raw.trimmingCharacters(in: .whitespaces)
                if trimmed.hasPrefix(marker), trimmed.allSatisfy({ $0 == marker.first }) { fence = nil }
                continue
            }
            if !inComment, let match = fenceExpression.firstMatch(in: raw, range: NSRange(location: 0, length: (raw as NSString).length)) {
                fence = (raw as NSString).substring(with: match.range(at: 1))
                output.append(raw)
                continue
            }
            // %% Obsidian comments %%, possibly over several lines.
            var line = ""
            var rest = Substring(raw)
            var removedComment = false
            while true {
                if inComment {
                    guard let end = rest.range(of: "%%") else { rest = ""; removedComment = true; break }
                    rest = rest[end.upperBound...]; inComment = false; removedComment = true
                } else {
                    guard let start = rest.range(of: "%%") else { line += rest; break }
                    line += rest[..<start.lowerBound]; rest = rest[start.upperBound...]; inComment = true
                }
            }
            if removedComment, line.trimmingCharacters(in: .whitespaces).isEmpty { continue }
            output.append(contentsOf: convertLine(line, leftOut: &leftOut, resolveImage: resolveImage))
        }
        return output
    }

    private static func convertLine(_ line: String, leftOut: inout Int, resolveImage: (String) -> String?) -> [String] {
        // Inline code stays untouched: convert only the parts between code spans.
        var pieces: [(text: String, code: Bool)] = []
        var current = ""
        var index = line.startIndex
        while index < line.endIndex {
            if line[index] == "`", let close = line[line.index(after: index)...].firstIndex(of: "`") {
                pieces.append((current, false)); current = ""
                pieces.append((String(line[index...close]), true))
                index = line.index(after: close)
                continue
            }
            current.append(line[index])
            index = line.index(after: index)
        }
        pieces.append((current, false))

        var result = ""
        for piece in pieces {
            result += piece.code ? piece.text : convertText(piece.text, leftOut: &leftOut, resolveImage: resolveImage)
        }
        result = replace(blockIDExpression, in: result) { _ in "" }
        result = replace(calloutExpression, in: result) { groups in
            let title = groups[3].isEmpty ? groups[2].prefix(1).uppercased() + groups[2].dropFirst().lowercased() : groups[3]
            return groups[1] + "**" + title + "**"
        }
        return separatingImages(result)
    }

    private static func convertText(_ text: String, leftOut: inout Int, resolveImage: (String) -> String?) -> String {
        var count = 0
        var result = replace(embedExpression, in: text) { groups in
            let parts = groups[1].split(separator: "|", maxSplits: 1).map(String.init)
            let target = parts[0].trimmingCharacters(in: .whitespaces)
            let file = target.components(separatedBy: "#").first ?? target
            if imageExtensions.contains((file as NSString).pathExtension.lowercased()) {
                if let copy = resolveImage(file) {
                    return "![\(escapeAlt((file as NSString).deletingPathExtension.components(separatedBy: "/").last ?? file))](\(copy))"
                }
                count += 1
                return "(Image not found: \(file))"
            }
            count += 1
            return "_Embedded note “\(display(target))” was left out._"
        }
        result = replace(imageExpression, in: result) { groups in
            let angled = !groups[2].isEmpty
            let alt = angled ? groups[1] : groups[3]
            let destination = angled ? groups[2] : groups[4]
            if destination.contains(":") || destination.hasPrefix(".assets/") { return groups[0] }
            let decoded = destination.removingPercentEncoding ?? destination
            if let copy = resolveImage(decoded) { return "![\(alt)](\(copy))" }
            count += 1
            return alt.isEmpty ? "(Image not found: \(decoded))" : "(Image not found: \(alt))"
        }
        result = replace(noteLinkExpression, in: result) { groups in
            groups[2].contains("://") ? groups[0] : groups[1]
        }
        result = replace(wikilinkExpression, in: result) { groups in
            let parts = groups[1].split(separator: "|", maxSplits: 1).map(String.init)
            if parts.count == 2 { return parts[1].trimmingCharacters(in: .whitespaces) }
            return display(parts[0])
        }
        result = replace(highlightExpression, in: result) { $0[1] }
        leftOut += count
        return result
    }

    /// `Note#Heading` reads "Note › Heading"; block references and `#` alone are dropped.
    private static func display(_ target: String) -> String {
        let parts = target.trimmingCharacters(in: .whitespaces).components(separatedBy: "#")
        let note = (parts[0] as NSString).lastPathComponent
        let noteName = note.lowercased().hasSuffix(".md") ? String(note.dropLast(3)) : note
        let section = parts.dropFirst().joined(separator: " › ").trimmingCharacters(in: .whitespaces)
        if section.hasPrefix("^") || section.isEmpty { return noteName }
        return noteName.isEmpty ? section : noteName + " › " + section
    }

    private static func escapeAlt(_ text: String) -> String {
        text.replacingOccurrences(of: "[", with: "(").replacingOccurrences(of: "]", with: ")")
    }

    /// The editor shows images that stand on a line of their own; split mixed lines.
    private static func separatingImages(_ line: String) -> [String] {
        let source = line as NSString
        let matches = assetImage.matches(in: line, range: NSRange(location: 0, length: source.length))
        guard !matches.isEmpty, !(matches.count == 1 && line.trimmingCharacters(in: .whitespaces) == source.substring(with: matches[0].range)) else { return [line] }
        var lines: [String] = []
        var location = 0
        for match in matches {
            let before = source.substring(with: NSRange(location: location, length: match.range.location - location))
            if !before.trimmingCharacters(in: .whitespaces).isEmpty { lines.append(before.trimmingCharacters(in: .whitespaces)) }
            lines.append(source.substring(with: match.range))
            location = NSMaxRange(match.range)
        }
        let after = source.substring(from: location)
        if !after.trimmingCharacters(in: .whitespaces).isEmpty { lines.append(after.trimmingCharacters(in: .whitespaces)) }
        return lines
    }

    private static func replace(_ expression: NSRegularExpression, in text: String, with transform: ([String]) -> String) -> String {
        let source = text as NSString
        var result = ""
        var location = 0
        for match in expression.matches(in: text, range: NSRange(location: 0, length: source.length)) {
            result += source.substring(with: NSRange(location: location, length: match.range.location - location))
            let groups = (0..<match.numberOfRanges).map { index -> String in
                let range = match.range(at: index)
                return range.location == NSNotFound ? "" : source.substring(with: range)
            }
            result += transform(groups)
            location = NSMaxRange(match.range)
        }
        return result + source.substring(from: location)
    }
}

/// What an import did, for the short message shown afterwards.
public struct ImportSummary: Equatable {
    public var notes = 0
    public var folders = 0
    public var skipped = 0
    public var leftOut = 0
    public var images = 0
    /// The first imported note, to open afterwards.
    public var firstDraftID: String?

    public init(notes: Int = 0, folders: Int = 0, skipped: Int = 0, leftOut: Int = 0, images: Int = 0, firstDraftID: String? = nil) {
        self.notes = notes; self.folders = folders; self.skipped = skipped
        self.leftOut = leftOut; self.images = images; self.firstDraftID = firstDraftID
    }

    /// "Imported 42 notes into 5 folders, 2 skipped"
    public var message: String {
        guard notes > 0 else { return skipped > 0 ? "Nothing imported, \(skipped) skipped" : "No notes found to import" }
        var text = "Imported \(Self.count(notes, "note"))"
        if folders > 0 { text += " into \(Self.count(folders, "folder"))" }
        if skipped > 0 { text += ", \(skipped) skipped" }
        return text
    }

    /// A second line for embeds and images that stayed behind, or nil.
    public var detail: String? {
        guard leftOut > 0 else { return nil }
        return leftOut == 1 ? "One embedded note or image was left out; its place is marked in the note."
            : "\(leftOut) embedded notes or images were left out; their places are marked in the notes."
    }

    static func count(_ value: Int, _ noun: String) -> String { "\(value) \(noun)\(value == 1 ? "" : "s")" }
}

extension Workspace {
    /// Largest file read as a note, and largest image copied (the editor's own image limit).
    static let importNoteLimit = 10 * 1024 * 1024
    static let importImageLimit = 32 * 1024 * 1024

    /// Imports files and folders into `folder` (`""` is the top level). Markdown and text files
    /// become notes there; each folder becomes a new folder with its subfolders. Other files are
    /// skipped. Hidden files and folders (`.obsidian`, `.trash`, `.git`) are ignored.
    @discardableResult
    public func importItems(_ urls: [URL], into folder: String) throws -> ImportSummary {
        _ = try validFolder(folder)
        let fm = FileManager.default
        var summary = ImportSummary()
        for source in urls {
            let source = source.standardizedFileURL.resolvingSymlinksInPath()
            if source.path == root.path || source.path.hasPrefix(root.path + "/") {
                throw WorkspaceError.message("Choose files from outside your Matilde folder.")
            }
            var isDirectory: ObjCBool = false
            guard fm.fileExists(atPath: source.path, isDirectory: &isDirectory) else { summary.skipped += 1; continue }
            if isDirectory.boolValue {
                try importFolder(source, into: folder, summary: &summary)
            } else if NoteImportParser.noteExtensions.contains(source.pathExtension.lowercased()) {
                var images = ImageCopier(workspace: self, sourceRoot: source.deletingLastPathComponent(), index: [:])
                try importFile(source, from: source.deletingLastPathComponent(), into: folder, images: &images, summary: &summary)
                summary.images += images.copied
            } else {
                summary.skipped += 1
            }
        }
        return summary
    }

    private func importFolder(_ source: URL, into parent: String, summary: inout ImportSummary) throws {
        let fm = FileManager.default
        // List everything first, so files created by the import itself are never read back.
        var notes: [URL] = []
        var index: [String: [URL]] = [:]
        guard let enumerator = fm.enumerator(at: source, includingPropertiesForKeys: [.isDirectoryKey, .isSymbolicLinkKey], options: [.skipsHiddenFiles]) else {
            throw WorkspaceError.message("Could not read that folder.")
        }
        for case let file as URL in enumerator {
            let values = try? file.resourceValues(forKeys: [.isDirectoryKey, .isSymbolicLinkKey])
            if values?.isSymbolicLink == true { enumerator.skipDescendants(); continue }
            let resolved = file.standardizedFileURL.resolvingSymlinksInPath()
            if resolved.path == root.path || resolved.path.hasPrefix(root.path + "/") { enumerator.skipDescendants(); continue }
            if values?.isDirectory == true { continue }
            let ext = file.pathExtension.lowercased()
            if NoteImportParser.noteExtensions.contains(ext) { notes.append(resolved) }
            else if NoteImportParser.imageExtensions.contains(ext) { index[file.lastPathComponent.lowercased(), default: []].append(resolved) }
        }
        notes.sort { $0.path.localizedStandardCompare($1.path) == .orderedAscending }
        guard !notes.isEmpty else { return }

        let base = NoteImportParser.safeName(source.lastPathComponent)
        let top = try availableFolder(base, in: parent)
        try createFolder(name: (top as NSString).lastPathComponent, parent: parent)
        summary.folders += 1
        var created: Set<String> = [top]
        var images = ImageCopier(workspace: self, sourceRoot: source, index: index)
        let sourcePath = source.path
        for note in notes {
            let relativeDirectory = String(note.deletingLastPathComponent().path.dropFirst(sourcePath.count))
                .split(separator: "/").map { NoteImportParser.safeName(String($0)) }
            var destination = top
            for component in relativeDirectory {
                let next = destination + "/" + component
                if !created.contains(next) {
                    try createFolder(name: component, parent: destination)
                    created.insert(next)
                    summary.folders += 1
                }
                destination = next
            }
            try importFile(note, from: source, into: destination, images: &images, summary: &summary)
        }
        summary.images += images.copied
    }

    private func importFile(_ file: URL, from sourceRoot: URL, into folder: String, images: inout ImageCopier, summary: inout ImportSummary) throws {
        let size = (try? file.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0
        guard size <= Self.importNoteLimit, let data = try? Data(contentsOf: file),
              let text = String(data: data, encoding: .utf8) ?? (data.starts(with: [0xFF, 0xFE]) || data.starts(with: [0xFE, 0xFF]) ? String(data: data, encoding: .utf16) : nil)
        else { summary.skipped += 1; return }
        let noteDirectory = file.deletingLastPathComponent()
        let note = NoteImportParser.note(text: text, fileName: file.lastPathComponent) { reference in
            images.copy(reference, relativeTo: noteDirectory, into: folder)
        }
        let path = try availablePath(title: note.title, folder: folder)
        let name = (path as NSString).lastPathComponent
        let draft = try create(name: name, folder: folder, goal: note.goal, text: note.body)
        preserveDates(of: file, for: draft)
        summary.notes += 1
        summary.leftOut += note.leftOut
        if summary.firstDraftID == nil { summary.firstDraftID = draft.id }
    }

    /// The imported file keeps its creation and edit dates, so the sidebar's order stays meaningful.
    private func preserveDates(of source: URL, for draft: Draft) {
        guard let values = try? source.resourceValues(forKeys: [.creationDateKey, .contentModificationDateKey]),
              let modified = values.contentModificationDate, let target = try? url(for: draft.path) else { return }
        let created = min(values.creationDate ?? modified, modified)
        try? FileManager.default.setAttributes([.modificationDate: modified, .creationDate: created], ofItemAtPath: target.path)
        _ = try? db.execute("UPDATE draft_dates SET created=?, edited=? WHERE id=?",
                            [String(created.timeIntervalSince1970), String(modified.timeIntervalSince1970), draft.id])
    }

    /// `name`, or `name 2`, `name 3`, … : the first folder path in `parent` that doesn't exist.
    func availableFolder(_ name: String, in parent: String) throws -> String {
        var candidate = name
        var number = 2
        while true {
            let path = parent.isEmpty ? candidate : parent + "/" + candidate
            if !FileManager.default.fileExists(atPath: try url(for: path).path) { return path }
            candidate = "\(name) \(number)"; number += 1
        }
    }
}

/// Copies images an imported note refers to into the `.assets` folder beside it, once per
/// destination folder, under fresh names (nothing is ever replaced).
struct ImageCopier {
    let workspace: Workspace
    let sourceRoot: URL
    /// Image files of the imported folder by lowercased file name, for Obsidian's `![[name.png]]`.
    let index: [String: [URL]]
    var copies: [String: String] = [:]
    var copied = 0

    mutating func copy(_ reference: String, relativeTo directory: URL, into folder: String) -> String? {
        guard let source = locate(reference, relativeTo: directory) else { return nil }
        let key = folder + "\n" + source.path
        if let existing = copies[key] { return existing }
        let size = (try? source.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? Int.max
        guard size <= Workspace.importImageLimit else { return nil }
        let relative = ".assets/\(UUID().uuidString).\(source.pathExtension.lowercased())"
        do {
            let target = try workspace.url(for: folder.isEmpty ? relative : folder + "/" + relative)
            try FileManager.default.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
            try FileManager.default.copyItem(at: source, to: target)
        } catch { return nil }
        copies[key] = relative
        copied += 1
        return relative
    }

    private func locate(_ reference: String, relativeTo directory: URL) -> URL? {
        var reference = reference.trimmingCharacters(in: .whitespaces)
        guard !reference.isEmpty, !reference.contains(":") else { return nil }
        guard NoteImportParser.imageExtensions.contains((reference as NSString).pathExtension.lowercased()) else { return nil }
        while reference.hasPrefix("./") { reference.removeFirst(2) }
        let root = sourceRoot.standardizedFileURL.resolvingSymlinksInPath().path
        func inside(_ url: URL) -> URL? {
            let resolved = url.standardizedFileURL.resolvingSymlinksInPath()
            guard resolved.path.hasPrefix(root + "/"), FileManager.default.fileExists(atPath: resolved.path) else { return nil }
            return resolved
        }
        if !reference.hasPrefix("/") {
            if let found = inside(directory.appendingPathComponent(reference)) { return found }
            if let found = inside(sourceRoot.appendingPathComponent(reference)) { return found }
        }
        let name = (reference as NSString).lastPathComponent.lowercased()
        return index[name]?.first
    }
}
