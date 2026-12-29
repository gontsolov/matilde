import Foundation

/// Words for focus sessions (UI-32; “writing session” in the code), shared by the Mac and iPhone. Warm and about the
/// writing; no streaks, scores or guilt.
public enum WritingSessionCopy {
    public static let startTitle = "Start Focus Session…"
    public static let endTitle = "End Focus Session"
    public static let weekTitle = "Your Week"
    public static let setupTitle = "Focus session"
    public static let setupPromise = "The sidebar and comments step aside, and Matilde stays quiet until you ask."
    public static let noGoal = "Just write"
    public static let timeGoal = "Time"
    public static let wordGoal = "Words"
    public static let custom = "Custom"
    public static let dimParagraphs = "Soften other paragraphs"
    public static let showProgress = "Show progress"
    public static let hideProgress = "Hide Progress"
    public static let start = "Start"
    public static let end = "End Session"
    public static let done = "Done"
    public static let seeWeek = "See Your Week"
    public static let escHint = "Press Esc to end the session."

    public static func goalLabel(_ goal: SessionGoal) -> String {
        switch goal {
        case .none: noGoal
        case .minutes(let minutes): "\(minutes) min"
        case .words(let words): "+\(words.formatted()) words"
        }
    }

    /// The small label beside the progress ring.
    public static func progress(_ session: WritingSession, at date: Date) -> String {
        switch session.goal {
        case .minutes:
            let left = session.remaining(at: date) ?? 0
            if left <= 0 { return "Time’s up" }
            if left < 60 { return "Under a minute left" }
            return "\(Int((left / 60).rounded(.up))) min left"
        case .words(let target):
            return "\(session.wordsAdded.formatted()) of \(target.formatted()) words"
        case .none:
            let minutes = Int(session.elapsed(at: date) / 60)
            return "\(minutes) min · \(words(session.wordsAdded))"
        }
    }

    /// Spoken by VoiceOver for the progress ring.
    public static func accessibilityProgress(_ session: WritingSession, at date: Date) -> String {
        "Focus session, " + progress(session, at: date).replacingOccurrences(of: " · ", with: ", ")
    }

    // MARK: Summary

    public static func summaryHeadline(_ record: WritingSessionRecord) -> String {
        if record.goalReached { return "You reached your goal." }
        if record.wordsAdded > 0 { return "More words on the page." }
        return "Thinking time counts too."
    }

    /// "25 minutes · 412 words added"
    public static func summaryDetail(_ record: WritingSessionRecord) -> String {
        "\(duration(seconds: record.seconds)) · \(words(record.wordsAdded)) added"
    }

    /// "In “Letter”"
    public static func summaryNote(_ record: WritingSessionRecord) -> String {
        let title = record.noteTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        return "In “\(title.isEmpty ? "Untitled" : title)”"
    }

    // MARK: Week

    public static func weekDays(_ week: WritingWeek) -> String {
        week.daysWritten == 1 ? "1 day of writing" : "\(week.daysWritten) days of writing"
    }

    public static let emptyWeek = "Your week starts whenever you do."

    public static func weekSummary(_ week: WritingWeek) -> String {
        week.isEmpty ? emptyWeek : "\(weekDays(week)) · \(duration(seconds: week.totalSeconds)) · \(words(week.totalWords))"
    }

    // MARK: Units

    public static func duration(seconds: Int) -> String {
        if seconds < 60 { return "Under a minute" }
        let minutes = Int((Double(seconds) / 60).rounded())
        if minutes < 60 { return minutes == 1 ? "1 minute" : "\(minutes) minutes" }
        let hours = minutes / 60, rest = minutes % 60
        let hourText = hours == 1 ? "1 hour" : "\(hours) hours"
        return rest == 0 ? hourText : "\(hourText) \(rest) min"
    }

    public static func words(_ count: Int) -> String {
        count == 1 ? "1 word" : "\(count.formatted()) words"
    }
}
