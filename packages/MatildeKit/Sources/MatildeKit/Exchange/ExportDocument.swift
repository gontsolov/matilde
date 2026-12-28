import Foundation

// DATA-04: export. A note's Markdown read into a small, renderer-neutral document: blocks the
// editor knows (headings, paragraphs, lists, checklists, quotes, code, dividers, local images)
// with inline runs (bold, italic, code, strikethrough, links). The PDF and Word writers both
// render this model, so they agree on what a note contains.
//
// Like the editor, every line is its own paragraph: a writer's line breaks are kept, and
// blank lines only separate blocks (the space between blocks comes from the styles).

/// A piece of text with one combination of inline styles.
public struct ExportRun: Equatable, Sendable {
    public var text: String
    public var bold = false
    public var italic = false
    public var code = false
    public var strikethrough = false
    /// A web or mail link (`http`, `https`, `mailto`); other destinations stay plain text.
    public var link: String?

    public init(_ text: String, bold: Bool = false, italic: Bool = false, code: Bool = false,
                strikethrough: Bool = false, link: String? = nil) {
        self.text = text; self.bold = bold; self.italic = italic; self.code = code
        self.strikethrough = strikethrough; self.link = link
    }

    func sameStyle(as other: ExportRun) -> Bool {
        bold == other.bold && italic == other.italic && code == other.code
            && strikethrough == other.strikethrough && link == other.link
    }
}

public enum ExportListKind: Equatable, Sendable {
    case bullet
    case ordered(Int)
    case task(checked: Bool)
}

public enum ExportBlock: Equatable, Sendable {
    case heading(level: Int, runs: [ExportRun])
    case paragraph([ExportRun])
    /// One list item; `level` 0 is the outermost list. `list` numbers consecutive items of one
    /// list, so writers can restart numbering for each new list.
    case listItem(kind: ExportListKind, level: Int, list: Int, runs: [ExportRun])
    case quote([ExportRun])
    case code(text: String, language: String)
    case divider
    /// A standalone image line. `source` is the reference as written (relative to the note).
    case image(alt: String, source: String)

    /// The block's visible text, for tests and plain previews.
    public var plainText: String {
        switch self {
        case .heading(_, let runs), .paragraph(let runs), .quote(let runs), .listItem(_, _, _, let runs):
            return runs.map(\.text).joined()
        case .code(let text, _): return text
        case .divider: return ""
        case .image(let alt, _): return alt
        }
    }
}

/// What an export includes besides the writing itself.
public struct ExportOptions: Equatable, Sendable {
    public var includeTitle: Bool
    public var includeGoal: Bool

    public init(includeTitle: Bool = true, includeGoal: Bool = false) {
        self.includeTitle = includeTitle
        self.includeGoal = includeGoal
    }

    /// UserDefaults keys the Mac and iPhone apps remember the choices under.
    public static let includeTitleKey = "export.includeTitle"
    public static let includeGoalKey = "export.includeGoal"

    public static func stored(_ defaults: UserDefaults = .standard) -> ExportOptions {
        ExportOptions(includeTitle: defaults.object(forKey: includeTitleKey) as? Bool ?? true,
                      includeGoal: defaults.object(forKey: includeGoalKey) as? Bool ?? false)
    }

    public func store(_ defaults: UserDefaults = .standard) {
        defaults.set(includeTitle, forKey: Self.includeTitleKey)
        defaults.set(includeGoal, forKey: Self.includeGoalKey)
    }
}

public struct ExportDocument: Equatable, Sendable {
    /// Shown above the writing when the options include it.
    public var title: String?
    public var goal: String?
    public var blocks: [ExportBlock]

    public init(title: String?, goal: String?, blocks: [ExportBlock]) {
        self.title = title; self.goal = goal; self.blocks = blocks
    }

    /// A note as exported: its title and goal (when included and not empty) and its Markdown.
    public init(title: String, goal: String, markdown: String, options: ExportOptions = ExportOptions()) {
        let title = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let goal = goal.trimmingCharacters(in: .whitespacesAndNewlines)
        self.init(title: options.includeTitle && !title.isEmpty ? title : nil,
                  goal: options.includeGoal && !goal.isEmpty ? goal : nil,
                  blocks: MarkdownBlocks.parse(markdown))
    }
}

// MARK: Block parsing

public enum MarkdownBlocks {
    private static let heading = try! NSRegularExpression(pattern: #"^ {0,3}(#{1,6})[ \t]+(.*?)(?:[ \t]+#+)?[ \t]*$"#)
    private static let divider = try! NSRegularExpression(pattern: #"^ {0,3}([-*_])(?:[ \t]*\1){2,}[ \t]*$"#)
    private static let image = try! NSRegularExpression(pattern: #"^[ \t]*!\[([^\]\n]*)\]\(<?([^\s)>]+)>?(?:[ \t]+"[^"]*")?\)[ \t]*$"#)
    private static let list = try! NSRegularExpression(pattern: #"^([ \t]*)([-*+]|\d{1,9}[.)])[ \t]+(?:\[([ xX])\][ \t]+)?(.*)$"#)
    private static let emptyList = try! NSRegularExpression(pattern: #"^([ \t]*)([-*+]|\d{1,9}[.)])(?:[ \t]+\[([ xX])\])?[ \t]*$"#)
    private static let fence = try! NSRegularExpression(pattern: #"^ {0,3}(`{3,}|~{3,})[ \t]*([^`\s]*)"#)

    /// The Markdown without a leading front matter block (`---` … `---`).
    public static func strippingFrontMatter(_ markdown: String) -> String {
        FrontMatter.split(markdown).body
    }

    public static func parse(_ markdown: String) -> [ExportBlock] {
        let text = strippingFrontMatter(markdown.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n"))
        let lines = text.components(separatedBy: "\n")
        var blocks: [ExportBlock] = []
        var listNumber = 0
        var topNumbered = false
        var depthStack: [Int] = []
        var inList = false { didSet { if !inList { depthStack = [] } } }
        var index = 0

        func groups(_ match: NSTextCheckingResult, in line: String) -> [String?] {
            let source = line as NSString
            return (0..<match.numberOfRanges).map { match.range(at: $0).location == NSNotFound ? nil : source.substring(with: match.range(at: $0)) }
        }
        func firstMatch(_ expression: NSRegularExpression, _ line: String) -> [String?]? {
            expression.firstMatch(in: line, range: NSRange(location: 0, length: (line as NSString).length)).map { groups($0, in: line) }
        }

        while index < lines.count {
            let line = lines[index]
            let trimmed = line.trimmingCharacters(in: .whitespaces)

            // Fenced code keeps its lines verbatim until the matching fence (or the end).
            if let open = firstMatch(fence, line), let marker = open[1] {
                var body: [String] = []
                index += 1
                while index < lines.count {
                    let candidate = lines[index].trimmingCharacters(in: .whitespaces)
                    if candidate.hasPrefix(marker), candidate.allSatisfy({ $0 == marker.first }) { break }
                    body.append(lines[index])
                    index += 1
                }
                index += 1
                blocks.append(.code(text: body.joined(separator: "\n"), language: open[2] ?? ""))
                inList = false
                continue
            }
            index += 1

            if trimmed.isEmpty { continue }
            if let match = firstMatch(heading, line) {
                let content = match[2] ?? ""
                if !content.isEmpty { blocks.append(.heading(level: (match[1] ?? "#").count, runs: MarkdownRuns.parse(content))) }
                inList = false
                continue
            }
            if firstMatch(divider, line) != nil {
                blocks.append(.divider); inList = false; continue
            }
            if let match = firstMatch(image, line) {
                blocks.append(.image(alt: match[1] ?? "", source: match[2] ?? "")); inList = false; continue
            }
            if let match = firstMatch(list, line) ?? firstMatch(emptyList, line) {
                let indent = match[1] ?? ""
                let marker = match[2] ?? "-"
                let content = match.count > 4 ? match[4] ?? "" : ""
                // Depth like the editor's renderers: by the indents of the open parent items.
                let columns = indentColumns(indent)
                if inList { while let top = depthStack.last, top >= columns { depthStack.removeLast() } }
                let level = inList ? min(5, depthStack.count) : 0
                let kind: ExportListKind
                if let box = match[3] { kind = .task(checked: box.lowercased() == "x") }
                else if let number = Int(marker.dropLast()) { kind = .ordered(number) }
                else { kind = .bullet }
                // A new list starts after other blocks, or where an outermost item switches
                // between numbered and unnumbered.
                let numbered: Bool
                if case .ordered = kind { numbered = true } else { numbered = false }
                if !inList || (level == 0 && numbered != topNumbered) {
                    listNumber += 1
                    inList = true
                }
                if level == 0 { topNumbered = numbered }
                depthStack.append(columns)
                blocks.append(.listItem(kind: kind, level: level, list: listNumber, runs: MarkdownRuns.parse(content)))
                continue
            }
            if trimmed.hasPrefix(">") {
                var content = Substring(trimmed)
                while content.hasPrefix(">") {
                    content = content.dropFirst().drop(while: { $0 == " " || $0 == "\t" })
                }
                let quoted = String(content).trimmingCharacters(in: .whitespaces)
                if !quoted.isEmpty { blocks.append(.quote(MarkdownRuns.parse(quoted))) }
                inList = false
                continue
            }
            blocks.append(.paragraph(MarkdownRuns.parse(trimmed)))
            inList = false
        }
        return blocks
    }

    /// Indent width in columns (a tab counts as four).
    static func indentColumns(_ indent: String) -> Int {
        indent.reduce(0) { $0 + ($1 == "\t" ? 4 : 1) }
    }
}

// MARK: Inline parsing

public enum MarkdownRuns {
    private struct Style {
        var bold = false, italic = false, strikethrough = false
        var link: String?
    }

    public static func parse(_ text: String) -> [ExportRun] {
        var runs: [ExportRun] = []
        parse(Array(text), Style(), into: &runs)
        return merged(runs)
    }

    /// Visible text only, for titles and plain previews.
    public static func plain(_ text: String) -> String { parse(text).map(\.text).joined() }

    private static func merged(_ runs: [ExportRun]) -> [ExportRun] {
        var result: [ExportRun] = []
        for run in runs where !run.text.isEmpty {
            if let last = result.last, last.sameStyle(as: run) { result[result.count - 1].text += run.text }
            else { result.append(run) }
        }
        return result
    }

    private static let escapable = Set("\\`*_{}[]()#+-.!|~=<>\"'")

    private static func parse(_ chars: [Character], _ style: Style, into runs: inout [ExportRun]) {
        var buffer = ""
        func flush() {
            guard !buffer.isEmpty else { return }
            runs.append(ExportRun(buffer, bold: style.bold, italic: style.italic, strikethrough: style.strikethrough, link: style.link))
            buffer = ""
        }
        var i = 0
        while i < chars.count {
            let c = chars[i]
            // Escapes.
            if c == "\\", i + 1 < chars.count, escapable.contains(chars[i + 1]) {
                buffer.append(chars[i + 1]); i += 2; continue
            }
            // Code spans: a run of backticks up to the same run.
            if c == "`" {
                let ticks = run(of: "`", in: chars, at: i)
                if let close = find(Array(repeating: "`", count: ticks), in: chars, from: i + ticks, exact: true) {
                    flush()
                    var code = String(chars[(i + ticks)..<close])
                    if code.count > 2, code.hasPrefix(" "), code.hasSuffix(" ") { code = String(code.dropFirst().dropLast()) }
                    runs.append(ExportRun(code, bold: style.bold, italic: style.italic, code: true, strikethrough: style.strikethrough, link: style.link))
                    i = close + ticks
                    continue
                }
                buffer.append(String(repeating: "`", count: ticks)); i += ticks; continue
            }
            // Inline images inside text: keep their description.
            if c == "!", i + 1 < chars.count, chars[i + 1] == "[", let link = linkSyntax(chars, at: i + 1) {
                buffer += String(chars[(i + 2)..<link.labelEnd]); i = link.end; continue
            }
            // Links: [label](destination).
            if c == "[", let link = linkSyntax(chars, at: i) {
                flush()
                var inner = style
                if style.link == nil, let destination = webDestination(link.destination) { inner.link = destination }
                parse(Array(chars[(i + 1)..<link.labelEnd]), inner, into: &runs)
                i = link.end
                continue
            }
            // Autolinks: <https://…>.
            if c == "<", let close = chars[(i + 1)...].firstIndex(of: ">") {
                let candidate = String(chars[(i + 1)..<close])
                if !candidate.contains(" "), let destination = webDestination(candidate.contains("@") && !candidate.contains(":") ? "mailto:" + candidate : candidate) {
                    flush()
                    var inner = style
                    if inner.link == nil { inner.link = destination }
                    runs.append(ExportRun(candidate, bold: inner.bold, italic: inner.italic, strikethrough: inner.strikethrough, link: inner.link))
                    i = close + 1
                    continue
                }
            }
            // Emphasis, strikethrough and highlight.
            if c == "*" || c == "_" || c == "~" || c == "=" {
                let count = run(of: c, in: chars, at: i)
                if let (length, close) = emphasis(chars, at: i, marker: c, count: count) {
                    flush()
                    var inner = style
                    switch (c, length) {
                    case ("~", _): inner.strikethrough = true
                    case ("=", _): break
                    case (_, 3): inner.bold = true; inner.italic = true
                    case (_, 2): inner.bold = true
                    default: inner.italic = true
                    }
                    parse(Array(chars[(i + length)..<close]), inner, into: &runs)
                    i = close + length
                    continue
                }
                buffer += String(repeating: c, count: count); i += count; continue
            }
            buffer.append(c)
            i += 1
        }
        flush()
    }

    private static func run(of character: Character, in chars: [Character], at index: Int) -> Int {
        var end = index
        while end < chars.count, chars[end] == character { end += 1 }
        return end - index
    }

    /// The first occurrence of `needle` at or after `start`. With `exact`, the occurrence may not
    /// be part of a longer run of the same character.
    private static func find(_ needle: [Character], in chars: [Character], from start: Int, exact: Bool = false) -> Int? {
        guard !needle.isEmpty, start <= chars.count - needle.count else { return nil }
        var i = start
        while i <= chars.count - needle.count {
            if Array(chars[i..<(i + needle.count)]) == needle {
                if exact {
                    let before = i > 0 && chars[i - 1] == needle[0] && i > start
                    let after = i + needle.count < chars.count && chars[i + needle.count] == needle[0]
                    if !before && !after { return i }
                    i += run(of: needle[0], in: chars, at: i)
                    continue
                }
                return i
            }
            i += 1
        }
        return nil
    }

    /// An emphasis span opening at `index`: the delimiter length used and where it closes.
    private static func emphasis(_ chars: [Character], at index: Int, marker: Character, count: Int) -> (Int, Int)? {
        let lengths: [Int]
        switch marker {
        case "~", "=": lengths = count == 2 ? [2] : []
        default: lengths = Array((1...min(count, 3)).reversed())
        }
        // Underscores only open and close at word boundaries (snake_case stays as it is).
        if marker == "_", index > 0, chars[index - 1].isLetter || chars[index - 1].isNumber { return nil }
        for length in lengths {
            let open = index + length
            guard open < chars.count, !chars[open].isWhitespace else { continue }
            var i = open
            while i < chars.count {
                if chars[i] == "\\" { i += 2; continue }
                if chars[i] == "`" {
                    let ticks = run(of: "`", in: chars, at: i)
                    if let close = find(Array(repeating: "`", count: ticks), in: chars, from: i + ticks, exact: true) { i = close + ticks; continue }
                    i += ticks; continue
                }
                guard chars[i] == marker else { i += 1; continue }
                let found = run(of: marker, in: chars, at: i)
                if found >= length, i > open, !chars[i - 1].isWhitespace {
                    let after = i + found
                    let wordFollows = after < chars.count && (chars[after].isLetter || chars[after].isNumber)
                    if !(marker == "_" && wordFollows) {
                        if found == length { return (length, i) }
                        // A longer run closes an inner span first (`**a *b***`); a lone double
                        // inside single emphasis belongs to a bold span of its own.
                        if !(length == 1 && found == 2) { return (length, i + found - length) }
                    }
                }
                i += found
            }
        }
        return nil
    }

    /// `[label](destination "title")` starting at `index` (the `[`).
    private static func linkSyntax(_ chars: [Character], at index: Int) -> (labelEnd: Int, destination: String, end: Int)? {
        guard chars[index] == "[" else { return nil }
        var depth = 0
        var i = index
        var labelEnd: Int?
        while i < chars.count {
            if chars[i] == "\\" { i += 2; continue }
            if chars[i] == "[" { depth += 1 }
            if chars[i] == "]" {
                depth -= 1
                if depth == 0 { labelEnd = i; break }
            }
            i += 1
        }
        guard let labelEnd, labelEnd + 1 < chars.count, chars[labelEnd + 1] == "(" else { return nil }
        var j = labelEnd + 2
        var parens = 0
        while j < chars.count {
            if chars[j] == "\\" { j += 2; continue }
            if chars[j] == "(" { parens += 1 }
            if chars[j] == ")" {
                if parens == 0 { break }
                parens -= 1
            }
            j += 1
        }
        guard j < chars.count else { return nil }
        var destination = String(chars[(labelEnd + 2)..<j]).trimmingCharacters(in: .whitespaces)
        if let space = destination.firstIndex(of: " "), destination[space...].contains("\"") { destination = String(destination[..<space]) }
        if destination.hasPrefix("<"), destination.hasSuffix(">") { destination = String(destination.dropFirst().dropLast()) }
        return (labelEnd, destination, j + 1)
    }

    static func webDestination(_ text: String) -> String? {
        guard let url = URL(string: text), let scheme = url.scheme?.lowercased(),
              ["http", "https", "mailto"].contains(scheme) else { return nil }
        if scheme != "mailto", url.host == nil { return nil }
        return text
    }
}
