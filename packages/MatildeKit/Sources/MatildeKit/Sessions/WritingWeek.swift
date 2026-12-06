import Foundation

/// This week's writing (UI-32): one entry per day for the mini-chart, plus the totals. Weeks
/// follow the calendar's first weekday; a session belongs to the day it started.
public struct WritingWeek: Equatable, Sendable {
    public struct Day: Equatable, Identifiable, Sendable {
        /// Start of the day.
        public let date: Date
        public var seconds: Int = 0
        public var words: Int = 0
        public var sessions: Int = 0
        public var id: Date { date }
        public var minutes: Int { Int((Double(seconds) / 60).rounded()) }
        public var wrote: Bool { sessions > 0 }
    }

    public let interval: DateInterval
    /// Seven days, first weekday first.
    public let days: [Day]

    public var daysWritten: Int { days.filter(\.wrote).count }
    public var totalSeconds: Int { days.reduce(0) { $0 + $1.seconds } }
    public var totalMinutes: Int { Int((Double(totalSeconds) / 60).rounded()) }
    public var totalWords: Int { days.reduce(0) { $0 + $1.words } }
    public var isEmpty: Bool { daysWritten == 0 }

    /// Each day's share of the busiest day's minutes (0...1), for bar heights.
    public var levels: [Double] {
        let most = days.map(\.seconds).max() ?? 0
        guard most > 0 else { return days.map { _ in 0 } }
        return days.map { Double($0.seconds) / Double(most) }
    }

    /// The week around `date`.
    public static func interval(containing date: Date, calendar: Calendar = .current) -> DateInterval {
        if let week = calendar.dateInterval(of: .weekOfYear, for: date) { return week }
        let start = calendar.startOfDay(for: date)
        return DateInterval(start: start, duration: 7 * 86_400)
    }

    public init(containing date: Date, sessions: [WritingSessionRecord], calendar: Calendar = .current) {
        let week = Self.interval(containing: date, calendar: calendar)
        interval = week
        var days: [Day] = (0..<7).map { offset in
            Day(date: calendar.date(byAdding: .day, value: offset, to: week.start) ?? week.start.addingTimeInterval(Double(offset) * 86_400))
        }
        for session in sessions where week.contains(session.startedAt) && session.startedAt < week.end {
            let day = calendar.startOfDay(for: session.startedAt)
            guard let index = days.firstIndex(where: { $0.date == day }) else { continue }
            days[index].seconds += max(0, session.seconds)
            days[index].words += max(0, session.wordsAdded)
            days[index].sessions += 1
        }
        self.days = days
    }

    /// Index of `date` in `days`, nil outside this week.
    public func index(of date: Date, calendar: Calendar = .current) -> Int? {
        let day = calendar.startOfDay(for: date)
        return days.firstIndex { $0.date == day }
    }
}

extension Workspace {
    /// The week around `date`, from this device's session history.
    public func writingWeek(containing date: Date = Date(), calendar: Calendar = .current) throws -> WritingWeek {
        let interval = WritingWeek.interval(containing: date, calendar: calendar)
        return WritingWeek(containing: date, sessions: try writingSessions(in: interval), calendar: calendar)
    }
}
