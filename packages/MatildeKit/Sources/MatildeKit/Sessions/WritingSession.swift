import Foundation

/// What a writing session aims for (UI-32): a stretch of time, a number of new words, or nothing
/// at all.
public enum SessionGoal: Equatable, Hashable, Sendable {
    case none
    case minutes(Int)
    case words(Int)

    public static let minutePresets = [15, 25, 45]
    public static let wordPresets = [100, 300, 500]
    /// Bounds for a custom goal.
    public static let minuteRange = 1...240
    public static let wordRange = 10...10_000

    /// Stored in `writing_sessions.goal_kind`.
    public var kind: String {
        switch self {
        case .none: "none"
        case .minutes: "minutes"
        case .words: "words"
        }
    }

    public var value: Int {
        switch self {
        case .none: 0
        case .minutes(let minutes): minutes
        case .words(let words): words
        }
    }

    public init(kind: String, value: Int) {
        switch kind {
        case "minutes" where value > 0: self = .minutes(value)
        case "words" where value > 0: self = .words(value)
        default: self = .none
        }
    }

    /// A custom goal clamped to sensible bounds.
    public static func custom(minutes: Int) -> SessionGoal { .minutes(min(max(minutes, minuteRange.lowerBound), minuteRange.upperBound)) }
    public static func custom(words: Int) -> SessionGoal { .words(min(max(words, wordRange.lowerBound), wordRange.upperBound)) }
}

/// A running writing session: the clock (with pauses while the app is away on iPhone) and the
/// words added to each note it touched. A plain value, so the accounting is tested without a UI.
///
/// Words added are counted per note, as the note's word count now minus when the session first
/// saw it, never below zero: tidying one note doesn't take away words written in another.
public struct WritingSession: Equatable, Sendable {
    public struct NoteTally: Equatable, Sendable {
        public let draftID: String
        public var title: String
        public let startWords: Int
        public var currentWords: Int
        public var wordsAdded: Int { max(0, currentWords - startWords) }
    }

    public let id: UUID
    public let goal: SessionGoal
    public let startedAt: Date
    public private(set) var pausedSeconds: TimeInterval = 0
    public private(set) var pausedAt: Date?
    /// Notes in the order the session first saw them.
    public private(set) var notes: [NoteTally] = []

    public init(goal: SessionGoal, startedAt: Date, draftID: String, title: String, words: Int, id: UUID = UUID()) {
        self.id = id
        self.goal = goal
        self.startedAt = startedAt
        notes = [NoteTally(draftID: draftID, title: title, startWords: words, currentWords: words)]
    }

    /// The open note's current word count. A note seen for the first time starts its tally here.
    public mutating func record(draftID: String, title: String, words: Int) {
        if let index = notes.firstIndex(where: { $0.draftID == draftID }) {
            notes[index].currentWords = words
            if !title.isEmpty { notes[index].title = title }
        } else {
            notes.append(NoteTally(draftID: draftID, title: title, startWords: words, currentWords: words))
        }
    }

    public mutating func pause(at date: Date) {
        guard pausedAt == nil else { return }
        pausedAt = date
    }

    public mutating func resume(at date: Date) {
        guard let pausedAt else { return }
        pausedSeconds += max(0, date.timeIntervalSince(pausedAt))
        self.pausedAt = nil
    }

    public var isPaused: Bool { pausedAt != nil }

    /// Writing time so far, without pauses.
    public func elapsed(at date: Date) -> TimeInterval {
        let end = pausedAt ?? date
        return max(0, end.timeIntervalSince(startedAt) - pausedSeconds)
    }

    public var wordsAdded: Int { notes.reduce(0) { $0 + $1.wordsAdded } }

    /// Seconds left of a time goal, nil without one.
    public func remaining(at date: Date) -> TimeInterval? {
        guard case .minutes(let minutes) = goal else { return nil }
        return max(0, TimeInterval(minutes * 60) - elapsed(at: date))
    }

    /// 0...1 toward the goal, nil without one.
    public func progress(at date: Date) -> Double? {
        switch goal {
        case .none: return nil
        case .minutes(let minutes): return min(1, elapsed(at: date) / TimeInterval(max(1, minutes) * 60))
        case .words(let words): return min(1, Double(wordsAdded) / Double(max(1, words)))
        }
    }

    public func goalReached(at date: Date) -> Bool { (progress(at: date) ?? 0) >= 1 }

    /// The note the summary names: the one with the most words added; the first note on a tie.
    public var mainNote: NoteTally {
        notes.enumerated().max { left, right in
            left.element.wordsAdded != right.element.wordsAdded
                ? left.element.wordsAdded < right.element.wordsAdded
                : left.offset > right.offset
        }!.element
    }

    /// The finished session, ready to keep in the history.
    public func finish(at date: Date) -> WritingSessionRecord {
        let note = mainNote
        return WritingSessionRecord(id: id, draftID: note.draftID, noteTitle: note.title, startedAt: startedAt,
                                    endedAt: pausedAt ?? date, seconds: Int(elapsed(at: date).rounded()),
                                    wordsAdded: wordsAdded, goal: goal, goalReached: goalReached(at: date))
    }
}

/// A finished session, as kept in `writing_sessions` (workspace SQLite, never the Markdown).
public struct WritingSessionRecord: Identifiable, Equatable, Sendable {
    public let id: UUID
    public let draftID: String
    public let noteTitle: String
    public let startedAt: Date
    public let endedAt: Date
    public let seconds: Int
    public let wordsAdded: Int
    public let goal: SessionGoal
    public let goalReached: Bool

    public init(id: UUID = UUID(), draftID: String, noteTitle: String, startedAt: Date, endedAt: Date, seconds: Int,
                wordsAdded: Int, goal: SessionGoal = .none, goalReached: Bool = false) {
        self.id = id
        self.draftID = draftID
        self.noteTitle = noteTitle
        self.startedAt = startedAt
        self.endedAt = endedAt
        self.seconds = seconds
        self.wordsAdded = wordsAdded
        self.goal = goal
        self.goalReached = goalReached
    }

    /// Whole minutes, rounded.
    public var minutes: Int { Int((Double(seconds) / 60).rounded()) }

    /// A session opened and closed straight away isn't history.
    public var isWorthKeeping: Bool { seconds >= 60 || wordsAdded > 0 }
}
