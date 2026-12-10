import Foundation

/// PERF-01: what the editors need to restyle only the lines an edit can change, instead of the
/// whole note on every keystroke. Lines here are separated by `\n` only, as in `MarkdownLines`
/// and the Mac styler; all locations are UTF-16 offsets.

/// A fence line (```` ``` ```` or `~~~` after optional spaces), with the line's start and its
/// three-character marker.
public struct MarkdownFence: Equatable, Sendable {
    public var location: Int
    public var marker: String

    public init(location: Int, marker: String) {
        self.location = location
        self.marker = marker
    }
}

/// Every fence line of a text, in order, and which fenced block is open at any line. The fence
/// rule is the one `MarkdownLines` and the Mac styler use: a line whose text, trimmed of spaces
/// and tabs, starts with ```` ``` ```` or `~~~` is a fence line; it opens a block when none is
/// open and closes the open block when its marker matches. Building it reads each line's start
/// only, so it stays cheap on long notes.
public struct MarkdownFenceIndex: Equatable, Sendable {
    public private(set) var fences: [MarkdownFence]
    /// The open block's marker after each fence line (nil when it closed one).
    private var openAfter: [String?]

    public init(_ source: NSString) {
        fences = Self.scan(source)
        var open: String?
        openAfter = fences.map { fence in
            if open == nil { open = fence.marker } else if open == fence.marker { open = nil }
            return open
        }
    }

    public static let empty = MarkdownFenceIndex(NSString())

    /// The marker of the block open at the start of the line beginning at `lineStart`, or nil.
    public func openFence(atLineStart lineStart: Int) -> String? {
        guard let index = lastFence(before: lineStart) else { return nil }
        return openAfter[index]
    }

    public func isFenceLine(_ lineStart: Int) -> Bool {
        guard let index = lastFence(before: lineStart + 1) else { return false }
        return fences[index].location == lineStart
    }

    /// True for fence lines and the lines inside fenced blocks: no Markdown applies there.
    public func isCode(lineStart: Int) -> Bool {
        isFenceLine(lineStart) || openFence(atLineStart: lineStart) != nil
    }

    /// True when an edit left every block as it was: the fence lines outside the edited range
    /// (`edited` in the new text; the text grew by `changeInLength`) are `previous`'s, moved
    /// by the edit, and no other line became or stopped being a fence line.
    public func matches(_ previous: MarkdownFenceIndex, edited: NSRange, changeInLength: Int) -> Bool {
        let oldEnd = NSMaxRange(edited) - changeInLength
        var moved: [MarkdownFence] = []
        moved.reserveCapacity(previous.fences.count)
        for fence in previous.fences {
            if fence.location < edited.location {
                moved.append(fence)
            } else if fence.location >= oldEnd {
                moved.append(MarkdownFence(location: fence.location + changeInLength, marker: fence.marker))
            } else {
                return false
            }
        }
        return moved == fences
    }

    private func lastFence(before location: Int) -> Int? {
        var low = 0, high = fences.count
        while low < high {
            let middle = (low + high) / 2
            if fences[middle].location < location { low = middle + 1 } else { high = middle }
        }
        return low > 0 ? low - 1 : nil
    }

    private static func scan(_ source: NSString) -> [MarkdownFence] {
        let length = source.length
        guard length > 0 else { return [] }
        var result: [MarkdownFence] = []
        let chunk = 16_384
        var buffer = [unichar](repeating: 0, count: min(chunk, length))
        var lineStart = 0
        var atLineHead = true
        var position = 0
        while position < length {
            let count = min(chunk, length - position)
            buffer.withUnsafeMutableBufferPointer { pointer in
                source.getCharacters(pointer.baseAddress!, range: NSRange(location: position, length: count))
            }
            for offset in 0..<count {
                let unit = buffer[offset]
                if unit == 10 {
                    lineStart = position + offset + 1
                    atLineHead = true
                    continue
                }
                guard atLineHead else { continue }
                if MarkdownText.isSpace(unit) { continue }
                atLineHead = false
                // Only lines whose first visible character is ` or ~ can be fences.
                if unit == 0x60 || unit == 0x7E, let marker = MarkdownText.fenceMarker(source, lineStart: lineStart) {
                    result.append(MarkdownFence(location: lineStart, marker: marker))
                }
            }
            position += count
        }
        return result
    }
}

/// Line helpers on UTF-16 text.
enum MarkdownText {
    /// `CharacterSet.whitespaces` (spaces and tabs), for one UTF-16 unit.
    static func isSpace(_ unit: unichar) -> Bool {
        if unit == 32 || unit == 9 { return true }
        guard unit >= 0x80, let scalar = Unicode.Scalar(unit) else { return false }
        return CharacterSet.whitespaces.contains(scalar)
    }

    static func lineStart(_ source: NSString, at location: Int) -> Int {
        var index = min(max(0, location), source.length)
        while index > 0, source.character(at: index - 1) != 10 { index -= 1 }
        return index
    }

    /// The end of the line containing `location`, before its newline.
    static func lineEnd(_ source: NSString, at location: Int) -> Int {
        let length = source.length
        var index = min(max(0, location), length)
        while index < length, source.character(at: index) != 10 { index += 1 }
        return index
    }

    static func line(_ source: NSString, start: Int) -> String {
        source.substring(with: NSRange(location: start, length: lineEnd(source, at: start) - start))
    }

    /// The fence rule for one line (the same as `MarkdownLines`): its marker, or nil.
    static func fenceMarker(_ source: NSString, lineStart: Int) -> String? {
        fenceMarker(line(source, start: lineStart))
    }

    static func fenceMarker(_ line: String) -> String? {
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        guard trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") else { return nil }
        return String(trimmed.prefix(3))
    }

    static func isBlank(_ line: String) -> Bool {
        line.trimmingCharacters(in: .whitespaces).isEmpty
    }
}

/// How list nesting depth is worked out line by line (`MarkdownEditing.listDepths`). Code lines
/// and lines that are neither items, blank, nor indented continuations end every open list.
struct MarkdownListDepths {
    private var stack: [Int] = []
    private var quote: String?

    /// The depth of the line if it is a list item.
    mutating func visit(_ text: String, code: Bool) -> Int? {
        guard !code else { stack = []; return nil }
        let prefix = MarkdownLinePrefix.parse(text)
        if prefix.isListItem {
            if prefix.quote != quote { stack = []; quote = prefix.quote }
            while let top = stack.last, top >= prefix.indentColumns { stack.removeLast() }
            defer { stack.append(prefix.indentColumns) }
            return stack.count
        }
        if !MarkdownText.isBlank(text) {
            let rest = text.dropFirst(prefix.quote.count)
            if !(rest.first == " " || rest.first == "\t") { stack = [] }
        }
        return nil
    }

    /// True for a line after which the depths don't depend on anything above it: a code line,
    /// a line that ends lists, or a top-level item.
    static func isBoundary(_ text: String, code: Bool) -> Bool {
        guard !code else { return true }
        let prefix = MarkdownLinePrefix.parse(text)
        if prefix.isListItem { return prefix.indentColumns == 0 }
        if MarkdownText.isBlank(text) { return false }
        let rest = text.dropFirst(prefix.quote.count)
        return !(rest.first == " " || rest.first == "\t")
    }
}

public enum MarkdownRestyle {
    /// The whole lines to restyle after an edit (`edited`, in the new text): the edited lines;
    /// back to the previous non-blank line, whose spacing depends on the line after it; forward
    /// through the rest of a list whose nesting can follow from the edit; and to the end of the
    /// text when the fenced blocks changed. Returned as the range from the first line's start
    /// to the last line's end (without its newline).
    public static func window(in source: NSString, edited: NSRange, fences: MarkdownFenceIndex, fencesChanged: Bool) -> NSRange {
        let length = source.length
        let location = min(max(0, edited.location), length)
        var start = MarkdownText.lineStart(source, at: location)
        var end = fencesChanged ? length : MarkdownText.lineEnd(source, at: min(max(location, NSMaxRange(edited)), length))
        while start > 0 {
            let previous = MarkdownText.lineStart(source, at: start - 1)
            let text = source.substring(with: NSRange(location: previous, length: start - 1 - previous))
            start = previous
            if !MarkdownText.isBlank(text) || fences.openFence(atLineStart: previous) != nil { break }
        }
        while end < length {
            let next = end + 1
            let nextEnd = MarkdownText.lineEnd(source, at: next)
            let text = source.substring(with: NSRange(location: next, length: nextEnd - next))
            if MarkdownListDepths.isBoundary(text, code: fences.isCode(lineStart: next)) { break }
            end = nextEnd
        }
        return NSRange(location: start, length: end - start)
    }

    /// `MarkdownEditing.listDepths` for the list items in `range` only, reading back just far
    /// enough to know where their lists start.
    public static func listDepths(in source: NSString, range: NSRange, fences: MarkdownFenceIndex) -> [Int: Int] {
        let length = source.length
        let first = MarkdownText.lineStart(source, at: range.location)
        let last = min(NSMaxRange(range), length)
        var start = first
        while start > 0 {
            let text = MarkdownText.line(source, start: start)
            if MarkdownListDepths.isBoundary(text, code: fences.isCode(lineStart: start)) { break }
            start = MarkdownText.lineStart(source, at: start - 1)
        }
        var depths: [Int: Int] = [:]
        var tracker = MarkdownListDepths()
        var lineStart = start
        while lineStart <= last {
            let lineEnd = MarkdownText.lineEnd(source, at: lineStart)
            let text = source.substring(with: NSRange(location: lineStart, length: lineEnd - lineStart))
            if let depth = tracker.visit(text, code: fences.isCode(lineStart: lineStart)), lineStart >= first {
                depths[lineStart] = depth
            }
            guard lineEnd < length else { break }
            lineStart = lineEnd + 1
        }
        return depths
    }

    /// Where `new` differs from `old`: the changed range in `new` and how much the text grew,
    /// from the common UTF-16 prefix and suffix. For editors that learn of a change only after
    /// it happened (the iPhone's text view). Nil when the texts are equal.
    public static func changedRange(from old: NSString, to new: NSString) -> (range: NSRange, changeInLength: Int)? {
        let oldLength = old.length, newLength = new.length
        let shorter = min(oldLength, newLength)
        let chunk = 4096
        let left = UnsafeMutablePointer<unichar>.allocate(capacity: chunk)
        let right = UnsafeMutablePointer<unichar>.allocate(capacity: chunk)
        defer { left.deallocate(); right.deallocate() }
        var prefix = 0
        while prefix < shorter {
            let count = min(chunk, shorter - prefix)
            old.getCharacters(left, range: NSRange(location: prefix, length: count))
            new.getCharacters(right, range: NSRange(location: prefix, length: count))
            if memcmp(left, right, count * MemoryLayout<unichar>.size) == 0 { prefix += count; continue }
            var index = 0
            while left[index] == right[index] { index += 1 }
            prefix += index
            break
        }
        if prefix == shorter && oldLength == newLength { return nil }
        var suffix = 0
        let limit = shorter - prefix
        while suffix < limit {
            let count = min(chunk, limit - suffix)
            old.getCharacters(left, range: NSRange(location: oldLength - suffix - count, length: count))
            new.getCharacters(right, range: NSRange(location: newLength - suffix - count, length: count))
            if memcmp(left, right, count * MemoryLayout<unichar>.size) == 0 { suffix += count; continue }
            var index = count - 1
            while left[index] == right[index] { index -= 1 }
            suffix += count - 1 - index
            break
        }
        return (NSRange(location: prefix, length: newLength - suffix - prefix), newLength - oldLength)
    }

    /// Grows `pending` (an edited range in the text before this edit) by one more edit:
    /// `edited` in the new text, which grew by `changeInLength`. The result covers every
    /// character changed by both, in the new text.
    public static func union(_ pending: NSRange?, with edited: NSRange, changeInLength: Int) -> NSRange {
        guard let pending else { return edited }
        let oldEnd = NSMaxRange(edited) - changeInLength
        func map(_ location: Int, end: Bool) -> Int {
            if location < edited.location || (!end && location == edited.location) { return location }
            if location >= oldEnd { return location + changeInLength }
            return end ? NSMaxRange(edited) : edited.location
        }
        let start = min(map(pending.location, end: false), edited.location)
        let finish = max(map(NSMaxRange(pending), end: true), NSMaxRange(edited))
        return NSRange(location: start, length: max(0, finish - start))
    }
}
