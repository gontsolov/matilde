import Foundation

/// Counts the words a writer sees, not the Markdown around them (UI-32). Used by writing
/// sessions on the Mac and iPhone, so both count the same way.
///
/// - Markup is not a word: `#`, `**`, list markers and numbers, task boxes, `>` and backticks
///   never count.
/// - Link and image targets (`[text](target)`) and bare URLs count as nothing and one word.
/// - Apostrophes and hyphens inside a word keep it whole ("don't", "well-known"); so do
///   points and commas between digits ("3.14", "1,000").
/// - Chinese and Japanese characters count one each, since those scripts don't separate words
///   with spaces.
public enum WordCount {
    public static func count(_ text: String) -> Int {
        let scalars = Array(stripped(text).unicodeScalars)
        var count = 0
        var inWord = false
        for index in scalars.indices {
            let scalar = scalars[index]
            if isIdeograph(scalar) {
                count += 1
                inWord = false
            } else if isWordCharacter(scalar) {
                if !inWord { count += 1; inWord = true }
            } else if inWord, joinsWord(scalars, at: index) {
                continue
            } else {
                inWord = false
            }
        }
        return count
    }

    /// The text without link targets, and with each bare URL reduced to a single word.
    static func stripped(_ text: String) -> String {
        var result = text
        // List markers, ordered-list numbers and task boxes are markup, not words.
        result = result.replacingOccurrences(of: #"(?m)^[ \t]*(?:[-*+]|\d+[.)])[ \t]+(?:\[[ xX]\][ \t]+)?"#, with: "", options: .regularExpression)
        // `[label](target)` and `![alt](target)`: keep the label, drop the target.
        result = result.replacingOccurrences(of: #"\]\([^)\n]*\)"#, with: "]", options: .regularExpression)
        result = result.replacingOccurrences(of: #"(?:https?://|www\.)[^\s)>\]]+"#, with: "link", options: .regularExpression)
        return result
    }

    private static func isWordCharacter(_ scalar: Unicode.Scalar) -> Bool {
        CharacterSet.alphanumerics.contains(scalar)
    }

    /// An apostrophe or hyphen between letters, or a point or comma between digits.
    private static func joinsWord(_ scalars: [Unicode.Scalar], at index: Int) -> Bool {
        let scalar = scalars[index]
        guard index > 0, index + 1 < scalars.count else { return false }
        let before = scalars[index - 1], after = scalars[index + 1]
        switch scalar {
        case "'", "\u{2019}", "-", "\u{2010}", "\u{2011}":
            return isWordCharacter(before) && isWordCharacter(after) && !isIdeograph(after)
        case ".", ",":
            return CharacterSet.decimalDigits.contains(before) && CharacterSet.decimalDigits.contains(after)
        default:
            return false
        }
    }

    /// Han, Hiragana and Katakana: written without spaces between words.
    private static func isIdeograph(_ scalar: Unicode.Scalar) -> Bool {
        switch scalar.value {
        case 0x3040...0x30FF, // Hiragana, Katakana
             0x3400...0x4DBF, // CJK Extension A
             0x4E00...0x9FFF, // CJK Unified Ideographs
             0xF900...0xFAFF, // CJK Compatibility Ideographs
             0x20000...0x2FA1F: // Extensions B and later
            return true
        default:
            return false
        }
    }
}
